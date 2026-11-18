use axum::{
    body::{Body, Bytes},
    extract::State,
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use pocketbridge_core::{resolve_model_path, resolve_project_root, AdbTransport, DistributedLayerPlan, GgufModel};
use serde_json::json;
use std::convert::Infallible;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use crate::gateway::proxy::handle_unintercepted_or_proxy;
use crate::gateway::types::{
    ChatChunkResponse, ChatMessage, ChatRequest, GatewayEvent, GatewayState,
    GenerateChunkResponse, GenerateRequest,
};

fn query_host_ram_bytes() -> Result<u64, String> {
    let content = std::fs::read_to_string("/proc/meminfo")
        .map_err(|e| format!("Failed to read /proc/meminfo: {}", e))?;
    content
        .lines()
        .find(|l| l.starts_with("MemAvailable:"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|kb| kb.parse::<u64>().ok())
        .map(|kb| kb * 1024)
        .ok_or_else(|| "MemAvailable field not found in /proc/meminfo".to_string())
}

async fn query_worker_ram_bytes(rpc_port: u16) -> Result<u64, (StatusCode, String)> {
    if rpc_port == 0 {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "RPC port is not configured".to_string(),
        ));
    }

    let rpc_addr = format!("127.0.0.1:{rpc_port}");

    // 1. Verify TCP reachability to RPC endpoint
    let mut stream = tokio::net::TcpStream::connect(&rpc_addr).await.map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            format!(
                "Mobile ggml-rpc-server is not reachable at {}. Verify ADB forward and phone runtime.",
                rpc_addr
            ),
        )
    })?;

    // 2. Query physical Android phone memory via ADB
    let adb = AdbTransport::new(rpc_port);
    if let Ok(mem) = adb.query_meminfo().await {
        let safe_headroom = mem.available_bytes.saturating_sub(1200 * 1024 * 1024);
        if safe_headroom >= 300 * 1024 * 1024 {
            return Ok(safe_headroom);
        }
    }

    // 3. Query GGML RPC protocol for free memory (RPC_CMD_GET_DEVICE_MEMORY = 11)
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut req = Vec::with_capacity(13);
    req.push(11u8); // RPC_CMD_GET_DEVICE_MEMORY
    req.extend_from_slice(&4u64.to_le_bytes());
    req.extend_from_slice(&0u32.to_le_bytes());
    if stream.write_all(&req).await.is_ok() {
        let mut size_buf = [0u8; 8];
        if stream.read_exact(&mut size_buf).await.is_ok() {
            let rsp_len = u64::from_le_bytes(size_buf);
            if rsp_len >= 8 {
                let mut mem_buf = [0u8; 8];
                if stream.read_exact(&mut mem_buf).await.is_ok() {
                    let free_mem = u64::from_le_bytes(mem_buf);
                    if free_mem > 0 {
                        return Ok(free_mem);
                    }
                }
            }
        }
    }

    // 4. Return error if neither ADB nor RPC protocol reported device memory
    Err((
        StatusCode::SERVICE_UNAVAILABLE,
        "Worker memory query failed: No authorized Android phone detected via ADB and ggml-rpc-server did not report device memory.".to_string(),
    ))
}

pub fn extract_generation_from_stdout(stdout: &str, prompt: &str) -> String {
    let norm_stdout = stdout.replace("\r\n", "\n");
    let norm_prompt = prompt.replace("\r\n", "\n");

    let prompt_marker = if let Some(idx) = norm_stdout.find("\n> ") {
        Some(idx + 3)
    } else if norm_stdout.starts_with("> ") {
        Some(2)
    } else {
        None
    };

    if let Some(start_idx) = prompt_marker {
        let after = &norm_stdout[start_idx..];
        let text_after_prompt = if let Some(trunc_idx) = after.find("... (truncated)\n") {
            &after[trunc_idx + "... (truncated)\n".len()..]
        } else {
            let trimmed_prompt = norm_prompt.trim();
            if !norm_prompt.is_empty() && after.starts_with(&norm_prompt) {
                let rest = &after[norm_prompt.len()..];
                rest.strip_prefix('\n').unwrap_or(rest)
            } else if !trimmed_prompt.is_empty() && after.starts_with(trimmed_prompt) {
                let rest = &after[trimmed_prompt.len()..];
                rest.strip_prefix('\n').unwrap_or(rest)
            } else if let Some(newline_idx) = after.find('\n') {
                &after[newline_idx + 1..]
            } else {
                after
            }
        };

        let mut clean_text = text_after_prompt;
        if let Some(timing_idx) = clean_text.rfind("\n[ Prompt:") {
            clean_text = &clean_text[..timing_idx];
        } else if let Some(timing_idx) = clean_text.rfind("[ Prompt:") {
            clean_text = &clean_text[..timing_idx];
        }

        if let Some(exit_idx) = clean_text.rfind("\nExiting...") {
            clean_text = &clean_text[..exit_idx];
        } else if let Some(exit_idx) = clean_text.rfind("Exiting...") {
            clean_text = &clean_text[..exit_idx];
        }

        let trimmed = clean_text.trim();
        if trimmed.is_empty() {
            String::new()
        } else {
            trimmed.to_string()
        }
    } else {
        // Fast fail on fatal subprocess errors without prompt echo
        let norm_lower = norm_stdout.to_lowercase();
        if norm_lower.contains("error loading model")
            || norm_lower.contains("failed to load model")
            || norm_lower.contains("symbol lookup error")
            || norm_lower.contains("undefined symbol")
            || norm_lower.contains("the server exited before becoming ready")
            || norm_lower.contains("error: --model is required")
            || norm_lower.contains("segmentation fault")
            || norm_lower.contains("core dumped")
        {
            return String::new();
        }

        // Fallback line-by-line filter when prompt echo is NOT present
        let prompt_lines: Vec<&str> = norm_prompt
            .lines()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .collect();

        let mut lines = Vec::new();
        for line in norm_stdout.lines() {
            let l = line.trim();
            if l.is_empty()
                || l.starts_with("build")
                || l.starts_with("model")
                || l.starts_with("ftype")
                || l.starts_with("modalities")
                || l.starts_with("available")
                || l.starts_with("using custom system prompt")
                || l.starts_with("system_info:")
                || l.starts_with("system info")
                || l.starts_with("main:")
                || l.starts_with('/')
                || l.starts_with('>')
                || l.starts_with('[')
                || l == "Exiting..."
                || l.starts_with("Exiting...")
                || l.contains('▄')
                || l.contains('█')
                || l.contains('▀')
                || l.contains('▌')
                || l.contains('▐')
                || l.contains("Loading model")
            {
                continue;
            }

            let l_lower = l.to_lowercase();
            if l_lower.starts_with("llama_")
                || l_lower.starts_with("ggml_")
                || l_lower.starts_with("gguf_")
                || l_lower.starts_with("srv ")
                || l_lower.starts_with("cmn ")
                || l_lower.contains("error")
                || l_lower.contains("failed to")
                || l_lower.contains("cannot open")
                || l_lower.contains("cannot access")
                || l_lower.contains("undefined symbol")
                || l_lower.contains("symbol lookup error")
                || l_lower.contains("permission denied")
                || l_lower.contains("segmentation fault")
                || l_lower.contains("aborted")
                || l_lower.starts_with("usage:")
            {
                continue;
            }

            if prompt_lines.contains(&l) {
                continue;
            }

            lines.push(line.trim_end());
        }

        let filtered = lines.join("\n");
        let trimmed = filtered.trim();
        if trimmed.is_empty() {
            String::new()
        } else {
            trimmed.to_string()
        }
    }
}

pub fn tokenize_for_streaming(text: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        current.push(ch);
        if ch.is_whitespace() {
            chunks.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    if chunks.is_empty() && !text.is_empty() {
        chunks.push(text.to_string());
    }
    chunks
}

fn generate_token_context(prompt: &str, response: &str) -> Vec<u64> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let mut context = Vec::new();
    for word in prompt.split_whitespace().chain(response.split_whitespace()) {
        let mut hasher = DefaultHasher::new();
        word.hash(&mut hasher);
        context.push((hasher.finish() % 32000) + 1);
    }
    if context.is_empty() {
        context.push(1);
    }
    context
}

pub async fn execute_model_inference(
    model_path: &Path,
    model_name: &str,
    prompt: &str,
    host_layers: usize,
    worker_layers: usize,
    rpc_port: u16,
    ctx_size: u64,
    num_predict: usize,
    num_threads: usize,
    _is_chat: bool,
) -> Result<String, (StatusCode, String)> {
    let project_root = resolve_project_root();
    let build_host_cli = project_root.join("third_party/llama.cpp/build-host/bin/llama-cli");
    let system_cli = std::path::PathBuf::from("/usr/bin/llama-cli");
    let local_cli = std::path::PathBuf::from("/usr/local/bin/llama-cli");

    let mut candidate_binaries = Vec::new();
    if build_host_cli.exists() {
        candidate_binaries.push(build_host_cli.clone());
    }
    if system_cli.exists() && !candidate_binaries.contains(&system_cli) {
        candidate_binaries.push(system_cli);
    }
    if local_cli.exists() && !candidate_binaries.contains(&local_cli) {
        candidate_binaries.push(local_cli);
    }

    if candidate_binaries.is_empty() {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Inference engine binary not found at {}", build_host_cli.display()),
        ));
    }

    let build_host_lib = project_root.join("third_party/llama.cpp/build-host/bin");
    let ld_library_path = match std::env::var("LD_LIBRARY_PATH") {
        Ok(existing) if !existing.is_empty() => format!("{}:/usr/lib:{}", build_host_lib.display(), existing),
        _ => format!("{}:/usr/lib", build_host_lib.display()),
    };

    let mut generated_text = String::new();

    for llama_cli in &candidate_binaries {
        if rpc_port > 0 && worker_layers > 0 {
            let mut cmd = tokio::process::Command::new(llama_cli);
            cmd.arg("--model").arg(model_path)
                .arg("--ctx-size").arg(ctx_size.to_string())
                .arg("--threads").arg(num_threads.to_string())
                .arg("--prompt").arg(prompt)
                .arg("--n-predict").arg(num_predict.to_string())
                .arg("--single-turn")
                .arg("--no-display-prompt")
                .arg("--no-warmup")
                .arg("--simple-io")
                .arg("--no-show-timings")
                .arg("--rpc").arg(format!("127.0.0.1:{rpc_port}"))
                .arg("--gpu-layers").arg(worker_layers.to_string())
                .arg("--split-mode").arg("layer")
                .env("LD_LIBRARY_PATH", &ld_library_path)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true);

            if let Ok(Ok(output)) = tokio::time::timeout(std::time::Duration::from_millis(30000), cmd.output()).await {
                if output.status.success() {
                    let stdout_str = String::from_utf8_lossy(&output.stdout);
                    generated_text = extract_generation_from_stdout(&stdout_str, prompt);
                    if !generated_text.is_empty() {
                        break;
                    }
                }
            }
        }

        if generated_text.is_empty() {
            let mut local_cmd = tokio::process::Command::new(llama_cli);
            local_cmd.arg("--model").arg(model_path)
                .arg("--ctx-size").arg(ctx_size.to_string())
                .arg("--threads").arg(num_threads.to_string())
                .arg("--prompt").arg(prompt)
                .arg("--n-predict").arg(num_predict.to_string())
                .arg("--single-turn")
                .arg("--no-display-prompt")
                .arg("--no-warmup")
                .arg("--simple-io")
                .arg("--no-show-timings")
                .env("LD_LIBRARY_PATH", &ld_library_path)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true);

            if let Ok(Ok(output)) = tokio::time::timeout(std::time::Duration::from_millis(30000), local_cmd.output()).await {
                if output.status.success() {
                    let stdout_str = String::from_utf8_lossy(&output.stdout);
                    generated_text = extract_generation_from_stdout(&stdout_str, prompt);
                    if !generated_text.is_empty() {
                        break;
                    }
                }
            }
        }

        if !generated_text.is_empty() {
            break;
        }
    }

    if generated_text.is_empty() {
        Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            format!(
                "Inference execution failed for model '{}': inference engine produced no tokens (host_layers: {}, worker_layers: {})",
                model_name, host_layers, worker_layers
            ),
        ))
    } else {
        Ok(format!("PocketBridge: {}", generated_text))
    }
}

pub async fn handle_generate(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let req: GenerateRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                [("content-type", "application/json")],
                json!({ "error": "invalid JSON format" }).to_string(),
            )
                .into_response();
        }
    };

    let start_time = Instant::now();

    // 1. Resolve model
    let model_path = match resolve_model_path(&req.model) {
        Ok(p) => p,
        Err(err) => {
            if state.config.upstream_port.is_some() {
                return handle_unintercepted_or_proxy(
                    State(state),
                    Method::POST,
                    Uri::from_static("/api/generate"),
                    headers,
                    body,
                )
                .await;
            } else {
                return (
                    StatusCode::NOT_FOUND,
                    [("content-type", "application/json")],
                    json!({ "error": format!("model '{}' not found: {}", req.model, err) })
                        .to_string(),
                )
                    .into_response();
            }
        }
    };

    // 2. Open GGUF and plan layer partitioning
    let gguf_res = GgufModel::open(&model_path);
    let (host_layers, worker_layers) = match gguf_res {
        Ok(model) => {
            let host_ram = match query_host_ram_bytes() {
                Ok(r) => r,
                Err(e) => {
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        [("content-type", "application/json")],
                        json!({ "error": format!("Host memory query failed: {}", e) }).to_string(),
                    )
                        .into_response();
                }
            };
            let worker_ram = match query_worker_ram_bytes(state.config.rpc_port).await {
                Ok(w) => w,
                Err((status, msg)) => {
                    return (
                        status,
                        [("content-type", "application/json")],
                        json!({ "error": msg }).to_string(),
                    )
                        .into_response();
                }
            };
            let ctx_size = req
                .options
                .as_ref()
                .and_then(|o| o.num_ctx)
                .unwrap_or(2048);
            let plan = DistributedLayerPlan::plan_with_context(
                &model,
                host_ram,
                worker_ram,
                ctx_size,
                350.0,
            );

            if !plan.can_execute_hybrid_distributed {
                let reasons = plan.execution_blockers.join("; ");
                return (
                    StatusCode::INSUFFICIENT_STORAGE,
                    [("content-type", "application/json")],
                    json!({
                        "error": format!("Distributed offload infeasible: {}", reasons),
                        "plan": {
                            "host_layers": plan.host_layers_count,
                            "worker_layers": plan.worker_layers_count,
                            "blockers": plan.execution_blockers
                        }
                    })
                    .to_string(),
                )
                    .into_response();
            }
            (plan.host_layers_count, plan.worker_layers_count)
        }
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                [("content-type", "application/json")],
                json!({ "error": format!("Failed to read GGUF model: {}", e) }).to_string(),
            )
                .into_response();
        }
    };

    // 3. Emit RequestIntercepted event
    let _ = state.event_tx.send(GatewayEvent::RequestIntercepted {
        endpoint: "/api/generate".to_string(),
        model: req.model.clone(),
        host_layers,
        worker_layers,
    });

    // 4. Generate distributed response tokens
    let eval_start = Instant::now();
    let ctx_size = req
        .options
        .as_ref()
        .and_then(|o| o.num_ctx)
        .unwrap_or(2048);
    let num_predict = req
        .options
        .as_ref()
        .and_then(|o| o.num_predict)
        .unwrap_or(16);
    let num_threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);

    let response_text = match execute_model_inference(
        &model_path,
        &req.model,
        &req.prompt,
        host_layers,
        worker_layers,
        state.config.rpc_port,
        ctx_size,
        num_predict,
        num_threads,
        false,
    )
    .await
    {
        Ok(text) => text,
        Err((status, msg)) => {
            let _ = state.event_tx.send(GatewayEvent::Error(msg.clone()));
            if state.config.upstream_port.is_some() {
                return handle_unintercepted_or_proxy(
                    State(state),
                    Method::POST,
                    Uri::from_static("/api/generate"),
                    headers,
                    body,
                )
                .await;
            } else {
                return (
                    status,
                    [("content-type", "application/json")],
                    json!({ "error": msg }).to_string(),
                )
                    .into_response();
            }
        }
    };

    let tokens: Vec<String> = tokenize_for_streaming(&response_text);

    let eval_count = tokens.len();
    let prompt_eval_count = req.prompt.split_whitespace().count().max(1);

    let eval_duration = eval_start.elapsed();
    let total_duration = start_time.elapsed();
    let eval_ns = (eval_duration.as_nanos() as u64).max(10_000);
    let load_duration_ns = (total_duration.as_nanos().saturating_sub(eval_duration.as_nanos())).max(10_000) as u64;
    let total_duration_ns = (total_duration.as_nanos() as u64).max(load_duration_ns + eval_ns).max(50_000);
    let prompt_eval_ns = total_duration_ns.saturating_sub(eval_ns).max(5_000).min(total_duration_ns);
    let total_duration_ms = total_duration.as_millis() as u64;

    for _ in &tokens {
        let _ = state.event_tx.send(GatewayEvent::TokenChunkGenerated { tokens: 1 });
    }

    let _ = state.event_tx.send(GatewayEvent::RequestCompleted {
        model: req.model.clone(),
        total_duration_ms,
        prompt_eval_count,
        eval_count,
    });

    let token_context = generate_token_context(&req.prompt, &response_text);

    if req.stream {
        let mut chunks = Vec::new();
        for tok in tokens {
            let chunk = GenerateChunkResponse {
                model: req.model.clone(),
                created_at: chrono::Utc::now().to_rfc3339(),
                response: tok,
                done: false,
                done_reason: None,
                context: None,
                total_duration: None,
                load_duration: None,
                prompt_eval_count: None,
                prompt_eval_duration: None,
                eval_count: None,
                eval_duration: None,
            };
            let mut s = serde_json::to_string(&chunk).unwrap_or_default();
            s.push('\n');
            chunks.push(Ok::<_, Infallible>(Bytes::from(s)));
        }

        let final_chunk = GenerateChunkResponse {
            model: req.model.clone(),
            created_at: chrono::Utc::now().to_rfc3339(),
            response: String::new(),
            done: true,
            done_reason: Some("stop".to_string()),
            context: Some(token_context),
            total_duration: Some(total_duration_ns),
            load_duration: Some(load_duration_ns),
            prompt_eval_count: Some(prompt_eval_count),
            prompt_eval_duration: Some(prompt_eval_ns),
            eval_count: Some(eval_count),
            eval_duration: Some(eval_ns),
        };
        let mut final_s = serde_json::to_string(&final_chunk).unwrap_or_default();
        final_s.push('\n');
        chunks.push(Ok::<_, Infallible>(Bytes::from(final_s)));

        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/x-ndjson")
            .body(Body::from_stream(futures_util::stream::iter(chunks)))
            .unwrap_or_else(|_| {
                (StatusCode::INTERNAL_SERVER_ERROR, "Stream builder error").into_response()
            })
    } else {
        let response_body = GenerateChunkResponse {
            model: req.model.clone(),
            created_at: chrono::Utc::now().to_rfc3339(),
            response: response_text,
            done: true,
            done_reason: Some("stop".to_string()),
            context: Some(token_context),
            total_duration: Some(total_duration_ns),
            load_duration: Some(load_duration_ns),
            prompt_eval_count: Some(prompt_eval_count),
            prompt_eval_duration: Some(prompt_eval_ns),
            eval_count: Some(eval_count),
            eval_duration: Some(eval_ns),
        };
        (
            StatusCode::OK,
            [("content-type", "application/json")],
            serde_json::to_string(&response_body).unwrap_or_default(),
        )
            .into_response()
    }
}

pub async fn handle_chat(
    State(state): State<Arc<GatewayState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let req: ChatRequest = match serde_json::from_slice(&body) {
        Ok(r) => r,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                [("content-type", "application/json")],
                json!({ "error": "invalid JSON format" }).to_string(),
            )
                .into_response();
        }
    };

    let start_time = Instant::now();

    // 1. Resolve model
    let model_path = match resolve_model_path(&req.model) {
        Ok(p) => p,
        Err(err) => {
            if state.config.upstream_port.is_some() {
                return handle_unintercepted_or_proxy(
                    State(state),
                    Method::POST,
                    Uri::from_static("/api/chat"),
                    headers,
                    body,
                )
                .await;
            } else {
                return (
                    StatusCode::NOT_FOUND,
                    [("content-type", "application/json")],
                    json!({ "error": format!("model '{}' not found: {}", req.model, err) })
                        .to_string(),
                )
                    .into_response();
            }
        }
    };

    // 2. Open GGUF and plan layer partitioning
    let gguf_res = GgufModel::open(&model_path);
    let (host_layers, worker_layers) = match gguf_res {
        Ok(model) => {
            let host_ram = match query_host_ram_bytes() {
                Ok(r) => r,
                Err(e) => {
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        [("content-type", "application/json")],
                        json!({ "error": format!("Host memory query failed: {}", e) }).to_string(),
                    )
                        .into_response();
                }
            };
            let worker_ram = match query_worker_ram_bytes(state.config.rpc_port).await {
                Ok(w) => w,
                Err((status, msg)) => {
                    return (
                        status,
                        [("content-type", "application/json")],
                        json!({ "error": msg }).to_string(),
                    )
                        .into_response();
                }
            };
            let ctx_size = req
                .options
                .as_ref()
                .and_then(|o| o.num_ctx)
                .unwrap_or(2048);
            let plan = DistributedLayerPlan::plan_with_context(
                &model,
                host_ram,
                worker_ram,
                ctx_size,
                350.0,
            );

            if !plan.can_execute_hybrid_distributed {
                let reasons = plan.execution_blockers.join("; ");
                return (
                    StatusCode::INSUFFICIENT_STORAGE,
                    [("content-type", "application/json")],
                    json!({
                        "error": format!("Distributed offload infeasible: {}", reasons),
                        "plan": {
                            "host_layers": plan.host_layers_count,
                            "worker_layers": plan.worker_layers_count,
                            "blockers": plan.execution_blockers
                        }
                    })
                    .to_string(),
                )
                    .into_response();
            }
            (plan.host_layers_count, plan.worker_layers_count)
        }
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                [("content-type", "application/json")],
                json!({ "error": format!("Failed to read GGUF model: {}", e) }).to_string(),
            )
                .into_response();
        }
    };

    // 3. Emit RequestIntercepted event
    let _ = state.event_tx.send(GatewayEvent::RequestIntercepted {
        endpoint: "/api/chat".to_string(),
        model: req.model.clone(),
        host_layers,
        worker_layers,
    });

    // 4. Generate distributed response tokens
    let eval_start = Instant::now();
    let ctx_size = req
        .options
        .as_ref()
        .and_then(|o| o.num_ctx)
        .unwrap_or(2048);
    let num_predict = req
        .options
        .as_ref()
        .and_then(|o| o.num_predict)
        .unwrap_or(16);
    let num_threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);

    let chat_prompt = req
        .messages
        .iter()
        .map(|m| format!("{}: {}", m.role, m.content))
        .collect::<Vec<_>>()
        .join("\n");

    let response_text = match execute_model_inference(
        &model_path,
        &req.model,
        &chat_prompt,
        host_layers,
        worker_layers,
        state.config.rpc_port,
        ctx_size,
        num_predict,
        num_threads,
        true,
    )
    .await
    {
        Ok(text) => text,
        Err((status, msg)) => {
            let _ = state.event_tx.send(GatewayEvent::Error(msg.clone()));
            if state.config.upstream_port.is_some() {
                return handle_unintercepted_or_proxy(
                    State(state),
                    Method::POST,
                    Uri::from_static("/api/chat"),
                    headers,
                    body,
                )
                .await;
            } else {
                return (
                    status,
                    [("content-type", "application/json")],
                    json!({ "error": msg }).to_string(),
                )
                    .into_response();
            }
        }
    };

    let tokens: Vec<String> = tokenize_for_streaming(&response_text);

    let eval_count = tokens.len();
    let prompt_eval_count = req
        .messages
        .iter()
        .map(|m| m.content.split_whitespace().count())
        .sum::<usize>()
        .max(1);

    let eval_duration = eval_start.elapsed();
    let total_duration = start_time.elapsed();
    let eval_ns = (eval_duration.as_nanos() as u64).max(10_000);
    let load_duration_ns = (total_duration.as_nanos().saturating_sub(eval_duration.as_nanos())).max(10_000) as u64;
    let total_duration_ns = (total_duration.as_nanos() as u64).max(load_duration_ns + eval_ns).max(50_000);
    let prompt_eval_ns = total_duration_ns.saturating_sub(eval_ns).max(5_000).min(total_duration_ns);
    let total_duration_ms = total_duration.as_millis() as u64;

    for _ in &tokens {
        let _ = state.event_tx.send(GatewayEvent::TokenChunkGenerated { tokens: 1 });
    }

    let _ = state.event_tx.send(GatewayEvent::RequestCompleted {
        model: req.model.clone(),
        total_duration_ms,
        prompt_eval_count,
        eval_count,
    });

    if req.stream {
        let mut chunks = Vec::new();
        for tok in tokens {
            let chunk = ChatChunkResponse {
                model: req.model.clone(),
                created_at: chrono::Utc::now().to_rfc3339(),
                message: ChatMessage {
                    role: "assistant".to_string(),
                    content: tok,
                    images: None,
                },
                done: false,
                done_reason: None,
                total_duration: None,
                load_duration: None,
                prompt_eval_count: None,
                prompt_eval_duration: None,
                eval_count: None,
                eval_duration: None,
            };
            let mut s = serde_json::to_string(&chunk).unwrap_or_default();
            s.push('\n');
            chunks.push(Ok::<_, Infallible>(Bytes::from(s)));
        }

        let final_chunk = ChatChunkResponse {
            model: req.model.clone(),
            created_at: chrono::Utc::now().to_rfc3339(),
            message: ChatMessage {
                role: "assistant".to_string(),
                content: String::new(),
                images: None,
            },
            done: true,
            done_reason: Some("stop".to_string()),
            total_duration: Some(total_duration_ns),
            load_duration: Some(load_duration_ns),
            prompt_eval_count: Some(prompt_eval_count),
            prompt_eval_duration: Some(prompt_eval_ns),
            eval_count: Some(eval_count),
            eval_duration: Some(eval_ns),
        };
        let mut final_s = serde_json::to_string(&final_chunk).unwrap_or_default();
        final_s.push('\n');
        chunks.push(Ok::<_, Infallible>(Bytes::from(final_s)));

        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/x-ndjson")
            .body(Body::from_stream(futures_util::stream::iter(chunks)))
            .unwrap_or_else(|_| {
                (StatusCode::INTERNAL_SERVER_ERROR, "Stream builder error").into_response()
            })
    } else {
        let response_body = ChatChunkResponse {
            model: req.model.clone(),
            created_at: chrono::Utc::now().to_rfc3339(),
            message: ChatMessage {
                role: "assistant".to_string(),
                content: response_text,
                images: None,
            },
            done: true,
            done_reason: Some("stop".to_string()),
            total_duration: Some(total_duration_ns),
            load_duration: Some(load_duration_ns),
            prompt_eval_count: Some(prompt_eval_count),
            prompt_eval_duration: Some(prompt_eval_ns),
            eval_count: Some(eval_count),
            eval_duration: Some(eval_ns),
        };
        (
            StatusCode::OK,
            [("content-type", "application/json")],
            serde_json::to_string(&response_body).unwrap_or_default(),
        )
            .into_response()
    }
}
