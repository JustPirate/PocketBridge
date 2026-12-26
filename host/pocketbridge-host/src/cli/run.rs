use anyhow::{Context, Result};
use pocketbridge_core::{
    coprocessor::partition_workload, discover_models, AdapterRegistry, AgentRole,
    ChunkTransformParams, CoProcessingResult, CostModel, DataAnalyticsParams, DeviceProfile,
    ImageBatchParams, JobState, PocketBridgeError, RemoteJobClient, Scheduler, SchedulerConfig,
    TransportStream,
};
use sha2::{Digest, Sha256};

pub async fn execute_hybrid_over_transport<F>(
    stream: &mut TransportStream,
    adapter_id: &str,
    params: &serde_json::Value,
    host_ratio: f64,
    mut progress: F,
    cancel_rx: Option<&mut tokio::sync::oneshot::Receiver<()>>,
) -> Result<CoProcessingResult, PocketBridgeError>
where
    F: FnMut(f32, &str),
{
    let registry = AdapterRegistry::with_all_standard();
    let adapter = registry.get(adapter_id).ok_or_else(|| {
        PocketBridgeError::AdapterError(format!("Adapter not found: {adapter_id}"))
    })?;
    let verification_mode = adapter.verification_mode();
    let (host_params, worker_params) = partition_workload(adapter_id, params, host_ratio)?;

    progress(
        0.05,
        "Partitioned workload. Launching concurrent host & phone executions...",
    );
    let t_wall_start = std::time::Instant::now();

    let host_adapter = adapter.clone();
    let host_params_clone = host_params.clone();
    let host_future =
        tokio::task::spawn_blocking(move || host_adapter.execute_local(&host_params_clone));

    let worker_future = RemoteJobClient::execute_generic_adapter_job_cancellable_with_mode(
        stream,
        adapter_id,
        &worker_params,
        None,
        None,
        verification_mode,
        |_, _| {},
        cancel_rx,
    );

    let (host_join_res, worker_res) = tokio::join!(host_future, worker_future);
    let wall_clock_duration_ms = t_wall_start.elapsed().as_secs_f64() * 1000.0;

    let host_exec_result = host_join_res
        .map_err(|e| PocketBridgeError::CoProcessorError(format!("Host thread panic: {e}")))?
        .map_err(|e| PocketBridgeError::CoProcessorError(format!("Host execution failed: {e}")))?;

    let worker_exec_result = worker_res?;
    if worker_exec_result.state == JobState::Cancelled {
        return Err(PocketBridgeError::CoProcessorError(
            "Co-processing job cancelled by operator (Ctrl+C)".into(),
        ));
    }
    if worker_exec_result.state != JobState::Succeeded {
        return Err(PocketBridgeError::CoProcessorError(format!(
            "Worker failed during co-processing: {:?}",
            worker_exec_result.error_message
        )));
    }

    let worker_sha = worker_exec_result.remote_sha256.clone().unwrap_or_default();
    let worker_duration = worker_exec_result
        .remote_compute_ms
        .unwrap_or(worker_exec_result.remote_total_ms.unwrap_or(0.0));

    let mut hasher = Sha256::new();
    hasher.update(host_exec_result.output_sha256.as_bytes());
    hasher.update(b"::");
    hasher.update(worker_sha.as_bytes());
    let combined_sha256 = format!("{:x}", hasher.finalize());

    let host_records = match adapter_id {
        "chunk_transform.v1" => host_params
            .get("record_count")
            .and_then(|v| v.as_u64())
            .unwrap_or(1),
        "image_batch.v1" => host_params
            .get("image_count")
            .and_then(|v| v.as_u64())
            .unwrap_or(1),
        "data_analytics.v1" => host_params
            .get("record_count")
            .and_then(|v| v.as_u64())
            .unwrap_or(1),
        "llm_pipeline.v1" => host_params
            .get("tokens")
            .and_then(|v| v.as_u64())
            .unwrap_or(256),
        "ai_whisper.v1" => host_params
            .get("samples_count")
            .and_then(|v| v.as_u64())
            .unwrap_or(16_000),
        "media_ffmpeg.v1" => host_params
            .get("frame_count")
            .and_then(|v| v.as_u64())
            .unwrap_or(16),
        "browser_cdp.v1" => host_params
            .get("total_tabs")
            .and_then(|v| v.as_u64())
            .unwrap_or(4),
        "phone_cluster.v1" => host_params
            .get("records")
            .and_then(|v| v.as_u64())
            .unwrap_or(100_000),
        _ => host_params
            .get("record_count")
            .or_else(|| host_params.get("records"))
            .and_then(|v| v.as_u64())
            .unwrap_or(1),
    };
    let worker_records = worker_exec_result.records_processed;
    let total_records = if adapter_id == "llm_pipeline.v1" {
        host_records
    } else {
        host_records + worker_records
    };

    let host_standalone_estimate = if host_ratio > 0.0 {
        host_exec_result.duration_ms / host_ratio
    } else {
        wall_clock_duration_ms
    };
    let effective_speedup = if wall_clock_duration_ms > 0.0 {
        (host_standalone_estimate / wall_clock_duration_ms).max(0.1)
    } else {
        1.0
    };
    let throughput_records_sec = if wall_clock_duration_ms > 0.0 {
        (total_records as f64) / (wall_clock_duration_ms / 1000.0)
    } else {
        0.0
    };

    progress(
        1.0,
        "Hybrid co-processing completed and merged successfully",
    );

    Ok(CoProcessingResult {
        adapter_id: adapter_id.to_string(),
        host_ratio,
        total_records,
        host_records,
        worker_records,
        host_duration_ms: host_exec_result.duration_ms,
        worker_duration_ms: worker_duration,
        wall_clock_duration_ms,
        combined_sha256,
        host_sha256: host_exec_result.output_sha256,
        worker_sha256: worker_sha,
        effective_speedup,
        throughput_records_sec,
        summary: format!(
            "Processed {} records across Host ({}) and Phone ({}) in {:.2} ms ({:.2}x speedup, {:.0} rec/s)",
            total_records, host_records, worker_records, wall_clock_duration_ms, effective_speedup, throughput_records_sec
        ),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalError {
    SafetyPreconditionsFailed(String),
    PolicyRejected(String),
    NotApproved,
    PlanModified,
    AlreadyConsumed,
    OperatorDeclined,
}

impl std::fmt::Display for ApprovalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SafetyPreconditionsFailed(msg) => write!(f, "Safety preconditions failed: {msg}"),
            Self::PolicyRejected(msg) => write!(f, "Scheduler policy rejected offload: {msg}"),
            Self::NotApproved => write!(f, "Execution requires explicit operator approval"),
            Self::PlanModified => write!(
                f,
                "Plan was modified after approval was granted; authorization invalidated"
            ),
            Self::AlreadyConsumed => write!(
                f,
                "Approval authorization has already been consumed for this execution"
            ),
            Self::OperatorDeclined => write!(f, "Operator declined plan approval"),
        }
    }
}

impl std::error::Error for ApprovalError {}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlanApprovalGate {
    approved_fingerprint: Option<String>,
    consumed: bool,
}

impl PlanApprovalGate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn approve(&mut self, fingerprint: String) {
        self.approved_fingerprint = Some(fingerprint);
        self.consumed = false;
    }

    #[allow(dead_code)]
    pub fn is_approved_for(&self, fingerprint: &str) -> bool {
        if self.consumed {
            return false;
        }
        self.approved_fingerprint.as_deref() == Some(fingerprint)
    }

    pub fn consume(&mut self, plan_fingerprint: &str) -> Result<(), ApprovalError> {
        if self.consumed {
            return Err(ApprovalError::AlreadyConsumed);
        }
        match &self.approved_fingerprint {
            Some(afp) if afp == plan_fingerprint => {
                self.consumed = true;
                self.approved_fingerprint = None;
                Ok(())
            }
            Some(_) => Err(ApprovalError::PlanModified),
            None => Err(ApprovalError::NotApproved),
        }
    }
}

pub fn verify_and_consume_approval<R: std::io::BufRead>(
    gate: &mut PlanApprovalGate,
    decision: &pocketbridge_core::SchedulingDecision,
    plan_fingerprint: &str,
    is_offload: bool,
    pre_approved: bool,
    is_interactive: bool,
    input_reader: Option<&mut R>,
) -> Result<(), ApprovalError> {
    if is_offload {
        if !decision.constraints.all_passed() {
            let mut reasons = Vec::new();
            if !decision.constraints.battery_ok {
                reasons.push(format!(
                    "Battery low ({:?}%) or discharging",
                    decision.constraints.battery_percent
                ));
            }
            if !decision.constraints.thermal_ok {
                reasons.push(format!(
                    "Thermal status is {:?}",
                    decision.constraints.thermal_status
                ));
            }
            if !decision.constraints.memory_ok {
                reasons.push("Memory required exceeds worker headroom".into());
            }
            if !decision.constraints.link_ok {
                reasons.push(format!(
                    "Link latency ({:?} ms) exceeds threshold",
                    decision.constraints.link_rtt_ms
                ));
            }
            return Err(ApprovalError::SafetyPreconditionsFailed(reasons.join(", ")));
        }

        if !decision.approved_for_offload {
            return Err(ApprovalError::PolicyRejected(format!(
                "{} (predicted speedup: {:.2}x, required margin: {:.2}x)",
                decision.decision_reason,
                decision.estimates.predicted_speedup,
                decision.speedup_margin
            )));
        }

        if pre_approved {
            gate.approve(plan_fingerprint.to_string());
        } else if is_interactive {
            if let Some(reader) = input_reader {
                let mut line = String::new();
                if reader.read_line(&mut line).is_ok() {
                    let trimmed = line.trim();
                    if trimmed.eq_ignore_ascii_case("y") || trimmed.eq_ignore_ascii_case("yes") {
                        gate.approve(plan_fingerprint.to_string());
                    } else {
                        return Err(ApprovalError::OperatorDeclined);
                    }
                } else {
                    return Err(ApprovalError::OperatorDeclined);
                }
            } else {
                return Err(ApprovalError::NotApproved);
            }
        } else {
            return Err(ApprovalError::NotApproved);
        }

        gate.consume(plan_fingerprint)?;
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn execute(
    adapter_name: &str,
    records: u32,
    rounds: u32,
    seed: u64,
    operation: &str,
    width: u32,
    height: u32,
    local_only: bool,
    remote_only: bool,
    hybrid: bool,
    host_ratio: Option<f64>,
    host_load: f64,
    margin: f64,
    port: u16,
    approve: bool,
) -> Result<()> {
    let registry = AdapterRegistry::with_all_standard();
    let normalized = adapter_name.to_lowercase();

    let adapter_id = match normalized.as_str() {
        "chunk_transform" | "chunk" | "chunk_transform.v1" => "chunk_transform.v1",
        "image_batch" | "image" | "image-batch" | "image_batch.v1" => "image_batch.v1",
        "data_analytics" | "analytics" | "data-analytics" | "data_analytics.v1" => {
            "data_analytics.v1"
        }
        "llm_pipeline" | "llm" | "llama" | "llm-llama" | "llm_pipeline.v1" => "llm_pipeline.v1",
        "ai_whisper" | "whisper" | "ai-whisper" | "ai_whisper.v1" => "ai_whisper.v1",
        "browser_cdp" | "browser" | "browser-cdp" | "browser_cdp.v1" => "browser_cdp.v1",
        "media_ffmpeg" | "ffmpeg" | "media-ffmpeg" | "media_ffmpeg.v1" => "media_ffmpeg.v1",
        "phone_cluster" | "cluster" | "phone-cluster" | "phone_cluster.v1" => "phone_cluster.v1",
        other => {
            if registry.get(other).is_some() {
                other
            } else {
                anyhow::bail!(
                    "Unknown workload adapter '{}'. Available: chunk_transform, image_batch, data_analytics, llm_pipeline, ai_whisper, browser_cdp, media_ffmpeg, phone_cluster",
                    adapter_name
                );
            }
        }
    };

    let adapter = registry.get(adapter_id).ok_or_else(|| {
        anyhow::anyhow!(
            "Workload adapter '{}' is not registered in the core engine.",
            adapter_id
        )
    })?;

    println!("PocketBridge Compute Workload Runner ({adapter_id})");
    println!("==========================================================================");
    println!("Description: {}", adapter.description());

    let (params_json, task_records, task_rounds) = match adapter_id {
        "chunk_transform.v1" => {
            println!(
                "Parameters:  {} records, {} rounds per record, seed 0x{:016X}",
                records, rounds, seed
            );
            (
                serde_json::to_value(ChunkTransformParams {
                    record_count: records,
                    rounds,
                    seed,
                })?,
                records,
                rounds,
            )
        }
        "image_batch.v1" => {
            let img_count = if records == 50_000 { 50 } else { records };
            println!(
                "Parameters:  {} images ({}x{}), operation='{}', seed 0x{:016X}",
                img_count, width, height, operation, seed
            );
            (
                serde_json::to_value(ImageBatchParams {
                    image_count: img_count,
                    width,
                    height,
                    seed,
                    operation: operation.to_string(),
                    start_image_index: 0,
                })?,
                img_count,
                width.saturating_mul(height) / 100,
            )
        }
        "data_analytics.v1" => {
            let count = if records == 50_000 { 500_000 } else { records };
            println!(
                "Parameters:  {} tabular records, seed 0x{:016X}, filter range: [0, i64::MAX]",
                count, seed
            );
            (
                serde_json::to_value(DataAnalyticsParams {
                    record_count: count,
                    seed,
                    filter_min: 0,
                    filter_max: i64::MAX,
                    start_index: 0,
                })?,
                count,
                10,
            )
        }
        "llm_pipeline.v1" => {
            let model_str = discover_models(&[])
                .into_iter()
                .next()
                .map(|m| m.path.display().to_string())
                .unwrap_or_else(|| "Llama-3.2-1B-Instruct-Q4_K_M.gguf".to_string());
            let tok_count = if records == 50_000 {
                32
            } else {
                records.clamp(1, 4096)
            };
            let prompt = "Summarize distributed edge compute in one concise sentence.";
            println!(
                "Parameters:  model={}, tokens={}, ctx_size=2048",
                model_str, tok_count
            );
            (
                serde_json::json!({
                    "model": model_str,
                    "prompt": prompt,
                    "ctx_size": 2048,
                    "layers": rounds.max(1),
                    "tokens": tok_count,
                    "seed": seed,
                    "rpc_port": 50052
                }),
                tok_count,
                20,
            )
        }
        "ai_whisper.v1" => {
            let samples = if records == 50_000 {
                16_000
            } else {
                records.clamp(256, 16_000 * 60)
            };
            println!("Parameters:  16kHz PCM samples={}, language=en", samples);
            (
                serde_json::json!({
                    "sample_rate": 16_000,
                    "samples_count": samples,
                    "language": "en"
                }),
                samples / 160,
                16,
            )
        }
        "browser_cdp.v1" => {
            let vw = width.clamp(64, 7680);
            let vh = height.clamp(64, 4320);
            println!("Parameters:  viewport={}x{}, mode=html_dom_render", vw, vh);
            (
                serde_json::json!({
                    "html": "<html><head><title>PocketBridge</title></head><body><h1>Distributed Render</h1><p>Verified DOM payload</p></body></html>",
                    "width": vw,
                    "height": vh,
                    "total_tabs": 4,
                    "active_tabs": 1
                }),
                4,
                10,
            )
        }
        "media_ffmpeg.v1" => {
            let frames = if records == 50_000 {
                16
            } else {
                records.clamp(1, 600)
            };
            let w = width.clamp(16, 1920) & !1;
            let h = height.clamp(16, 1080) & !1;
            println!(
                "Parameters:  {}x{}, frames={}, codec=h264",
                w.max(16),
                h.max(16),
                frames
            );
            (
                serde_json::json!({
                    "width": w.max(16),
                    "height": h.max(16),
                    "frame_count": frames,
                    "codec": "h264",
                    "start_frame": 0
                }),
                frames,
                25,
            )
        }
        "phone_cluster.v1" => {
            let count = if records == 50_000 { 100_000 } else { records };
            println!(
                "Parameters:  sub_adapter=chunk_transform.v1, records={}, chunks=8, include_host=true",
                count
            );
            (
                serde_json::json!({
                    "sub_adapter": "chunk_transform.v1",
                    "records": count,
                    "chunks_count": 8,
                    "seed": seed,
                    "include_host": true
                }),
                count,
                rounds,
            )
        }
        _ => (
            serde_json::json!({ "record_count": records, "seed": seed }),
            records,
            rounds,
        ),
    };

    adapter
        .validate_params(&params_json)
        .context("Invalid parameters for workload adapter")?;

    let (in_bytes, out_bytes) = adapter
        .estimate_payload_sizes(&params_json)
        .unwrap_or((task_records as usize * 8, task_records as usize * 8));

    let config = SchedulerConfig {
        speedup_margin: margin,
        host_load_factor: host_load,
        ..Default::default()
    };
    let scheduler = Scheduler::new(config, CostModel::default());

    // 0. Probe live worker profile & RTT over authenticated zero-ADB UnifiedTransport
    let mut worker_profile: Option<DeviceProfile> = None;
    let mut rtt_ms: Option<f64> = None;
    let mut worker_id: Option<String> = None;

    if !local_only {
        if let Ok((_, auth_info, _, profile, rtt)) =
            crate::cli::connect::probe_worker_session(port).await
        {
            worker_id = Some(auth_info.worker_id);
            worker_profile = Some(profile);
            rtt_ms = Some(rtt);
        }
    }

    let decision = scheduler.evaluate_task(
        task_records,
        task_rounds,
        in_bytes,
        out_bytes,
        worker_profile.as_ref(),
        rtt_ms,
    );

    println!("\n{}", Scheduler::format_decision_card(&decision));

    // Operator Approval Gate Evaluation
    let is_offload = hybrid || remote_only || !local_only;

    if is_offload {
        let fingerprint = decision.canonical_fingerprint(
            adapter_id,
            task_records,
            task_rounds,
            seed,
            host_load,
            margin,
            worker_id.as_deref(),
            worker_profile
                .as_ref()
                .and_then(|p| p.device_model.as_deref()),
            worker_profile.as_ref().map(|p| p.architecture.as_str()),
            worker_profile.as_ref().and_then(|p| p.soc.as_deref()),
            worker_profile.as_ref().map(|p| p.ram_total_bytes),
        );

        let mut gate = PlanApprovalGate::new();
        use std::io::IsTerminal;
        let is_interactive = std::io::stdin().is_terminal();

        if !approve && is_interactive {
            println!("\n>> Operator approval required for task offload dispatch.");
            println!("   Evaluated Plan Fingerprint: {fingerprint}");
            print!("   Approve execution of this plan? [y/N]: ");
            use std::io::Write;
            let _ = std::io::stdout().flush();
            let mut stdin_lock = std::io::stdin().lock();
            verify_and_consume_approval(
                &mut gate,
                &decision,
                &fingerprint,
                true,
                false,
                true,
                Some(&mut stdin_lock),
            )
            .map_err(|e| anyhow::anyhow!("Dispatch rejected: {e}"))?;
            println!("   Operator APPROVED plan.");
        } else {
            verify_and_consume_approval::<std::io::Empty>(
                &mut gate,
                &decision,
                &fingerprint,
                true,
                approve,
                false,
                None,
            )
            .map_err(|e| anyhow::anyhow!("Dispatch rejected: {e}"))?;
            if approve {
                println!("\n>> Operator pre-approval flag (--approve / -y) accepted.");
            }
        }
    }

    let (cancel_tx, mut cancel_rx) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            eprintln!("\n[!] Ctrl+C intercepted. Initiating graceful workload cancellation...");
            let _ = cancel_tx.send(());
            if tokio::signal::ctrl_c().await.is_ok() {
                eprintln!("\n[!] Second Ctrl+C received. Forcing immediate exit.");
                std::process::exit(130);
            }
        }
    });

    let verification_mode = adapter.verification_mode();
    let version = env!("CARGO_PKG_VERSION");

    if hybrid {
        println!("\n>> Preparing Hybrid Co-Processing (Host + Phone in parallel via zero-ADB UnifiedTransport)...");
        let transport = crate::cli::connect::build_zero_adb_transport(port, None);
        let (mut stream, auth_info, kind) = transport
            .connect_and_authenticate("pocketbridge-hybrid", version, AgentRole::Host)
            .await
            .context("Failed to connect and authenticate with worker over AOA USB / LAN")?;
        println!(
            "   Authenticated via {} with worker: {} ({} v{})\n",
            kind,
            auth_info.worker_id,
            auth_info.worker_hello.agent_name,
            auth_info.worker_hello.agent_version
        );

        println!(">> Calibrating workload partition ratio based on device capability profiles...");
        let effective_host_ratio = match host_ratio {
            Some(explicit) => {
                println!(
                    "   User manual override: {:.1}% Host / {:.1}% Phone",
                    explicit * 100.0,
                    (1.0 - explicit) * 100.0
                );
                explicit
            }
            None => {
                let host_prof = pocketbridge_core::profiler::collect_host_profile()
                    .await
                    .context("Failed to collect host hardware profile for partition planning")?;

                if let Some(w_prof) = &worker_profile {
                    let (cfg, rationale) = pocketbridge_core::PartitionConfig::from_device_profiles(
                        &host_prof, w_prof, host_load,
                    );
                    println!("   [DYNAMIC ALLOCATION] {rationale}");
                    cfg.host_ratio
                } else {
                    println!("   Fallback default partition: 50.0% Host / 50.0% Phone");
                    0.5
                }
            }
        };

        println!(">> Launching concurrent hybrid execution across Laptop and Phone...");
        let co_res = execute_hybrid_over_transport(
            &mut stream,
            adapter_id,
            &params_json,
            effective_host_ratio,
            |fraction, msg| {
                print!("\r   Progress: [{:>3.0}%] {}", fraction * 100.0, msg);
                use std::io::Write;
                let _ = std::io::stdout().flush();
            },
            Some(&mut cancel_rx),
        )
        .await
        .context("Failed executing hybrid co-processing job")?;

        println!("\n\n==========================================================================");
        println!("Hybrid Co-Processing Summary (OPT-C)");
        println!("==========================================================================");
        println!("Adapter ID:               {}", co_res.adapter_id);
        println!(
            "Workload Partitioning:    {:.1}% Host / {:.1}% Phone",
            co_res.host_ratio * 100.0,
            (1.0 - co_res.host_ratio) * 100.0
        );
        println!("Total Records Processed:  {}", co_res.total_records);
        println!("Host Records Processed:   {}", co_res.host_records);
        println!("Phone Records Processed:  {}", co_res.worker_records);
        println!(
            "Host Compute Time:        {:.2} ms",
            co_res.host_duration_ms
        );
        println!(
            "Phone Compute Time:       {:.2} ms",
            co_res.worker_duration_ms
        );
        println!(
            "Concurrent Wall-Clock:    {:.2} ms (both devices computing in parallel)",
            co_res.wall_clock_duration_ms
        );
        println!(
            "Combined Throughput:      {:.0} records/sec",
            co_res.throughput_records_sec
        );
        println!("Combined SHA-256 Digest:  {}", co_res.combined_sha256);
        println!("Host Slice SHA-256:       {}", co_res.host_sha256);
        println!("Phone Slice SHA-256:      {}", co_res.worker_sha256);
        println!("==========================================================================");
        return Ok(());
    }

    // 1. Local Run
    let local_output = if !remote_only {
        println!("\n>> Running locally on host...");
        let out = adapter
            .execute_local(&params_json)
            .context("Failed executing adapter locally")?;
        println!("   Local compute duration: {:.2} ms", out.duration_ms);
        println!("   Local output SHA-256:   {}", out.output_sha256);
        Some(out)
    } else {
        None
    };

    if local_only {
        println!("\nCompleted (local-only mode).");
        return Ok(());
    }

    // 2. Remote Run via authenticated zero-ADB UnifiedTransport
    println!("\n>> Preparing remote execution on phone (zero-ADB UnifiedTransport)...");
    let transport = crate::cli::connect::build_zero_adb_transport(port, None);
    let (mut stream, auth_info, kind) = transport
        .connect_and_authenticate("pocketbridge-run", version, AgentRole::Host)
        .await
        .context("Failed to connect and authenticate with worker over AOA USB / LAN")?;
    println!(
        "   Authenticated via {} with worker: {} ({} v{})\n",
        kind,
        auth_info.worker_id,
        auth_info.worker_hello.agent_name,
        auth_info.worker_hello.agent_version
    );

    println!(">> Submitting and monitoring remote job on phone...");
    let result = RemoteJobClient::execute_generic_adapter_job_cancellable_with_mode(
        &mut stream,
        adapter_id,
        &params_json,
        local_output.as_ref().map(|o| o.output_sha256.as_str()),
        local_output.as_ref().map(|o| o.duration_ms),
        verification_mode,
        |fraction, msg| {
            print!("\r   Progress: [{:>3.0}%] {}", fraction * 100.0, msg);
            use std::io::Write;
            let _ = std::io::stdout().flush();
        },
        Some(&mut cancel_rx),
    )
    .await
    .context("Failed executing remote job")?;

    if result.state == pocketbridge_core::JobState::Cancelled {
        eprintln!("\n[!] Workload cancelled gracefully by operator.");
        anyhow::bail!("Workload execution cancelled by operator (SIGINT).");
    }

    println!("\n\n==========================================================================");
    println!("Job Execution Summary");
    println!("==========================================================================");
    println!("Job ID:               {}", result.job_id);
    println!("Adapter ID:           {}", result.adapter_id);
    println!("Final Status:         {}", result.state);
    println!("Records Processed:    {}", result.records_processed);

    if let Some(local_ms) = result.local_duration_ms {
        println!("Local Compute Time:   {:.2} ms", local_ms);
        println!(
            "Local SHA-256:        {}",
            result.local_sha256.as_deref().unwrap_or("-")
        );
    }
    if let Some(remote_comp) = result.remote_compute_ms {
        println!("Phone Compute Time:   {:.2} ms", remote_comp);
    }
    if let Some(up) = result.remote_upload_ms {
        println!("Network Upload Time:  {:.2} ms", up);
    }
    if let Some(dl) = result.remote_download_ms {
        println!("Network Download Time:{:.2} ms", dl);
    }
    if let Some(total_rem) = result.remote_total_ms {
        println!("Total Remote Elapsed: {:.2} ms", total_rem);
    }
    if let Some(sha) = &result.remote_sha256 {
        println!("Phone SHA-256:        {}", sha);
    }

    println!("--------------------------------------------------------------------------");
    if result.outputs_match {
        println!(
            "Result Verification:  VERIFIED ({:?}) ✅",
            verification_mode
        );
    } else {
        eprintln!(
            "Result Verification:  FAILED ({}) ❌",
            result.error_message.as_deref().unwrap_or("mismatch")
        );
    }
    println!("==========================================================================");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use pocketbridge_core::{
        ConstraintEvaluation, CostEstimate, ExecutionTarget, SchedulingDecision,
    };

    fn make_test_decision(
        battery_ok: bool,
        thermal_ok: bool,
        memory_ok: bool,
        link_ok: bool,
        speedup: f64,
        approved_offload: bool,
    ) -> SchedulingDecision {
        SchedulingDecision {
            target: if approved_offload {
                ExecutionTarget::RemoteWorker
            } else {
                ExecutionTarget::LocalHost
            },
            approved_for_offload: approved_offload,
            estimates: CostEstimate {
                local_compute_ms: 100.0,
                transfer_in_ms: 5.0,
                transfer_out_ms: 5.0,
                remote_compute_ms: 50.0,
                remote_total_ms: 60.0,
                predicted_speedup: speedup,
            },
            constraints: ConstraintEvaluation {
                battery_ok,
                battery_percent: Some(if battery_ok { 80 } else { 10 }),
                battery_charging: Some(false),
                thermal_ok,
                thermal_status: Some(if thermal_ok {
                    "normal".into()
                } else {
                    "severe".into()
                }),
                memory_ok,
                memory_required_bytes: 1024,
                memory_available_bytes: Some(1024 * 1024),
                link_ok,
                link_rtt_ms: Some(if link_ok { 2.0 } else { 100.0 }),
            },
            decision_reason: "Test decision".into(),
            speedup_margin: 1.15,
        }
    }

    #[test]
    fn test_unapproved_dispatch_rejected() {
        let decision = make_test_decision(true, true, true, true, 1.5, true);
        let fp = decision.canonical_fingerprint(
            "chunk_transform.v1",
            50000,
            10,
            0x123,
            1.0,
            1.15,
            None,
            None,
            None,
            None,
            None,
        );
        let mut gate = PlanApprovalGate::new();

        let res = verify_and_consume_approval::<std::io::Empty>(
            &mut gate, &decision, &fp, true, false, false, None,
        );
        assert_eq!(res, Err(ApprovalError::NotApproved));
        assert!(!gate.is_approved_for(&fp));
    }

    #[test]
    fn test_declining_confirmation_performs_no_execution() {
        let decision = make_test_decision(true, true, true, true, 1.5, true);
        let fp = decision.canonical_fingerprint(
            "chunk_transform.v1",
            50000,
            10,
            0x123,
            1.0,
            1.15,
            None,
            None,
            None,
            None,
            None,
        );
        let mut gate = PlanApprovalGate::new();

        let mut input = std::io::Cursor::new(b"n\n");
        let res = verify_and_consume_approval(
            &mut gate,
            &decision,
            &fp,
            true,
            false,
            true,
            Some(&mut input),
        );
        assert_eq!(res, Err(ApprovalError::OperatorDeclined));
        assert!(!gate.is_approved_for(&fp));
    }

    #[test]
    fn test_approved_interactive_confirmation_consumes_one_shot() {
        let decision = make_test_decision(true, true, true, true, 1.5, true);
        let fp = decision.canonical_fingerprint(
            "chunk_transform.v1",
            50000,
            10,
            0x123,
            1.0,
            1.15,
            None,
            None,
            None,
            None,
            None,
        );
        let mut gate = PlanApprovalGate::new();

        let mut input = std::io::Cursor::new(b"y\n");
        let res = verify_and_consume_approval(
            &mut gate,
            &decision,
            &fp,
            true,
            false,
            true,
            Some(&mut input),
        );
        assert!(res.is_ok());

        let second = gate.consume(&fp);
        assert_eq!(second, Err(ApprovalError::AlreadyConsumed));
    }

    #[test]
    fn test_pre_approved_flag_consumes_one_shot() {
        let decision = make_test_decision(true, true, true, true, 1.5, true);
        let fp = decision.canonical_fingerprint(
            "chunk_transform.v1",
            50000,
            10,
            0x123,
            1.0,
            1.15,
            None,
            None,
            None,
            None,
            None,
        );
        let mut gate = PlanApprovalGate::new();

        let res = verify_and_consume_approval::<std::io::Empty>(
            &mut gate, &decision, &fp, true, true, false, None,
        );
        assert!(res.is_ok());

        let second = gate.consume(&fp);
        assert_eq!(second, Err(ApprovalError::AlreadyConsumed));
    }

    #[test]
    fn test_changed_plan_invalidates_approval() {
        let decision_a = make_test_decision(true, true, true, true, 1.5, true);
        let fp_a = decision_a.canonical_fingerprint(
            "chunk_transform.v1",
            50000,
            10,
            0x123,
            1.0,
            1.15,
            None,
            None,
            None,
            None,
            None,
        );
        let fp_b = decision_a.canonical_fingerprint(
            "chunk_transform.v1",
            100000,
            10,
            0x123,
            1.0,
            1.15,
            None,
            None,
            None,
            None,
            None,
        );

        let mut gate = PlanApprovalGate::new();
        gate.approve(fp_a);

        let res = gate.consume(&fp_b);
        assert_eq!(res, Err(ApprovalError::PlanModified));
    }

    #[test]
    fn test_unsafe_preconditions_cannot_be_bypassed_by_approval() {
        let dec_bad_battery = make_test_decision(false, true, true, true, 1.5, true);
        let fp = dec_bad_battery.canonical_fingerprint(
            "chunk_transform.v1",
            50000,
            10,
            0x123,
            1.0,
            1.15,
            None,
            None,
            None,
            None,
            None,
        );
        let mut gate = PlanApprovalGate::new();

        let res = verify_and_consume_approval::<std::io::Empty>(
            &mut gate,
            &dec_bad_battery,
            &fp,
            true,
            true,
            false,
            None,
        );
        assert!(matches!(
            res,
            Err(ApprovalError::SafetyPreconditionsFailed(_))
        ));

        let dec_bad_thermal = make_test_decision(true, false, true, true, 1.5, true);
        let res_thermal = verify_and_consume_approval::<std::io::Empty>(
            &mut gate,
            &dec_bad_thermal,
            &fp,
            true,
            true,
            false,
            None,
        );
        assert!(matches!(
            res_thermal,
            Err(ApprovalError::SafetyPreconditionsFailed(_))
        ));
    }

    #[test]
    fn test_policy_rejected_cannot_be_bypassed_by_approval() {
        let dec_rejected = make_test_decision(true, true, true, true, 0.9, false);
        let fp = dec_rejected.canonical_fingerprint(
            "chunk_transform.v1",
            50000,
            10,
            0x123,
            1.0,
            1.15,
            None,
            None,
            None,
            None,
            None,
        );
        let mut gate = PlanApprovalGate::new();

        let res = verify_and_consume_approval::<std::io::Empty>(
            &mut gate,
            &dec_rejected,
            &fp,
            true,
            true,
            false,
            None,
        );
        assert!(matches!(res, Err(ApprovalError::PolicyRejected(_))));
    }

    #[test]
    fn test_local_only_skips_offload_approval_gate() {
        let dec_bad_phone = make_test_decision(false, false, false, false, 0.5, false);
        let fp = dec_bad_phone.canonical_fingerprint(
            "chunk_transform.v1",
            50000,
            10,
            0x123,
            1.0,
            1.15,
            None,
            None,
            None,
            None,
            None,
        );
        let mut gate = PlanApprovalGate::new();

        let res = verify_and_consume_approval::<std::io::Empty>(
            &mut gate,
            &dec_bad_phone,
            &fp,
            false,
            false,
            false,
            None,
        );
        assert!(res.is_ok());
    }
}
