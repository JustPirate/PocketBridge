use axum::{
    body::{Body, Bytes},
    extract::State,
    http::{HeaderMap, Method, StatusCode, Uri},
    response::{IntoResponse, Response},
};
use futures_util::stream;
use pocketbridge_core::{
    resolve_model_path, resolve_project_root, DistributedLayerPlan, GgufModel, RuntimeProvisioner,
};
use serde_json::json;
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::gateway::proxy::handle_unintercepted_or_proxy;
use crate::gateway::types::{
    ChatChunkResponse, ChatMessage, ChatRequest, GatewayEvent, GatewayState, GenerateChunkResponse,
    GenerateRequest, InferenceParams,
};

const TRAILER_MARKERS: [&str; 4] = ["\n[ Prompt:", "[ Prompt:", "\nExiting...", "Exiting..."];
const MAX_TRAILER_LOOKBACK: usize = 16;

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

async fn query_ggml_rpc_free_memory(rpc_addr: &str, send_hello: bool) -> Option<u64> {
    let mut stream = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::net::TcpStream::connect(rpc_addr),
    )
    .await
    .ok()?
    .ok()?;

    if send_hello {
        let mut hello_msg = Vec::with_capacity(33);
        hello_msg.push(14u8); // RPC_CMD_HELLO
        hello_msg.extend_from_slice(&24u64.to_le_bytes());
        hello_msg.push(8u8);
        hello_msg.push(0u8);
        hello_msg.push(0u8);
        hello_msg.extend_from_slice(&[0u8; 21]);
        if tokio::time::timeout(Duration::from_secs(2), stream.write_all(&hello_msg))
            .await
            .ok()?
            .is_err()
        {
            return None;
        }
        let mut rsp_len_buf = [0u8; 8];
        if tokio::time::timeout(Duration::from_secs(2), stream.read_exact(&mut rsp_len_buf))
            .await
            .ok()?
            .is_err()
        {
            return None;
        }
        let rsp_len = u64::from_le_bytes(rsp_len_buf) as usize;
        if rsp_len > 1024 * 1024 {
            return None;
        }
        let mut rsp_buf = vec![0u8; rsp_len];
        if tokio::time::timeout(Duration::from_secs(2), stream.read_exact(&mut rsp_buf))
            .await
            .ok()?
            .is_err()
        {
            return None;
        }
    }

    let mut req = Vec::with_capacity(13);
    req.push(11u8); // RPC_CMD_GET_DEVICE_MEMORY
    req.extend_from_slice(&4u64.to_le_bytes());
    req.extend_from_slice(&0u32.to_le_bytes());

    if tokio::time::timeout(Duration::from_secs(2), stream.write_all(&req))
        .await
        .ok()?
        .is_err()
    {
        return None;
    }

    let mut size_buf = [0u8; 8];
    if tokio::time::timeout(Duration::from_secs(2), stream.read_exact(&mut size_buf))
        .await
        .ok()?
        .is_err()
    {
        return None;
    }
    let rsp_len = u64::from_le_bytes(size_buf);
    if rsp_len >= 8 {
        let mut mem_buf = [0u8; 8];
        if tokio::time::timeout(Duration::from_secs(2), stream.read_exact(&mut mem_buf))
            .await
            .ok()?
            .is_err()
        {
            return None;
        }
        let free_mem = u64::from_le_bytes(mem_buf);
        if free_mem > 0 {
            return Some(free_mem);
        }
    }
    None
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
    let _probe = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::net::TcpStream::connect(&rpc_addr),
    )
    .await
    .map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            format!(
                "Mobile ggml-rpc-server timed out at {}. Verify worker tunnel and runtime.",
                rpc_addr
            ),
        )
    })?
    .map_err(|_| {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            format!(
                "Mobile ggml-rpc-server is not reachable at {}. Verify worker tunnel and runtime.",
                rpc_addr
            ),
        )
    })?;
    drop(_probe);

    // 2. Query GGML RPC protocol for free memory (RPC_CMD_GET_DEVICE_MEMORY = 11)
    if let Some(free_mem) = query_ggml_rpc_free_memory(&rpc_addr, false).await {
        return Ok(free_mem);
    }

    // 3. Retry with explicit RPC_CMD_HELLO (14) handshake for raw ggml-rpc-server
    if let Some(free_mem) = query_ggml_rpc_free_memory(&rpc_addr, true).await {
        return Ok(free_mem);
    }

    Err((
        StatusCode::SERVICE_UNAVAILABLE,
        "Worker memory query failed: ggml-rpc-server did not report device memory.".to_string(),
    ))
}

fn is_banner_field_line(line: &str, key: &str) -> bool {
    if let Some(rest) = line.strip_prefix(key) {
        rest.trim_start().starts_with(':')
    } else {
        false
    }
}

fn is_banner_or_error_line(line: &str) -> bool {
    let l = line.trim();
    if l.is_empty()
        || is_banner_field_line(l, "build")
        || is_banner_field_line(l, "model")
        || is_banner_field_line(l, "ftype")
        || is_banner_field_line(l, "modalities")
        || is_banner_field_line(l, "available")
        || l.starts_with("available commands:")
        || l.starts_with("using custom system prompt")
        || l.starts_with("system_info:")
        || l.starts_with("system info")
        || l.starts_with("main:")
        || l.starts_with("/exit")
        || l.starts_with("/regen")
        || l.starts_with("/clear")
        || l.starts_with("/help")
        || l.starts_with('>')
        || l.starts_with("[ Prompt:")
        || l.starts_with("[info]")
        || l.starts_with("[error]")
        || l.starts_with("[warn]")
        || l == "Exiting..."
        || l.starts_with("Exiting...")
        || l.contains('▄')
        || l.contains('█')
        || l.contains('▀')
        || l.contains('▌')
        || l.contains('▐')
        || l.contains("Loading model")
    {
        return true;
    }

    let l_lower = l.to_lowercase();
    l_lower.starts_with("llama_")
        || l_lower.starts_with("ggml_")
        || l_lower.starts_with("gguf_")
        || l_lower.starts_with("srv ")
        || l_lower.starts_with("cmn ")
        || l_lower.starts_with("error:")
        || l_lower.starts_with("fatal:")
        || l_lower.starts_with("error loading")
        || l_lower.starts_with("error while")
        || l_lower.starts_with("failed to ")
        || l_lower.starts_with("cannot open ")
        || l_lower.starts_with("cannot access ")
        || l_lower.starts_with("usage:")
        || l_lower.starts_with("segmentation fault")
        || l_lower.starts_with("aborted")
        || l_lower.contains(": error:")
        || l_lower.contains(": fatal:")
        || l_lower.contains("symbol lookup error")
        || l_lower.contains("undefined symbol")
        || l_lower.contains("cannot open shared object file")
        || l_lower.contains("the server exited before becoming ready")
        || (l_lower.contains("permission denied")
            && (l_lower.starts_with("cannot ") || l_lower.contains(": permission denied")))
}

fn could_be_banner_prefix(partial: &str) -> bool {
    let t = partial.trim_start();
    if t.is_empty() {
        return true;
    }
    if t.contains('▄') || t.contains('█') || t.contains('▀') || t.contains('▌') || t.contains('▐')
    {
        return true;
    }
    let lower = t.to_lowercase();
    let starters = [
        "build:",
        "model:",
        "ftype:",
        "modalities:",
        "available:",
        "available commands:",
        "using custom system prompt",
        "system_info:",
        "system info",
        "main:",
        "/exit",
        "/regen",
        "/clear",
        "/help",
        ">",
        "[ prompt:",
        "[info]",
        "[error]",
        "[warn]",
        "exiting...",
        "loading model",
        "llama_",
        "ggml_",
        "gguf_",
        "srv ",
        "cmn ",
        "usage:",
        "error:",
        "fatal:",
        "error loading",
        "error while",
        "failed to ",
        "cannot open ",
        "cannot access ",
        "undefined symbol",
        "symbol lookup error",
        "segmentation fault",
        "aborted",
        "the server exited",
    ];
    starters
        .iter()
        .any(|s| s.starts_with(&lower) || lower.starts_with(s))
}

struct IncrementalStdoutFilter {
    in_generation: bool,
    stopped: bool,
    pending: String,
    utf8_buf: Vec<u8>,
    emitted_any: bool,
}

impl IncrementalStdoutFilter {
    fn new() -> Self {
        Self {
            in_generation: false,
            stopped: false,
            pending: String::new(),
            utf8_buf: Vec::new(),
            emitted_any: false,
        }
    }

    fn push_bytes(&mut self, bytes: &[u8]) -> Vec<String> {
        if self.stopped || bytes.is_empty() {
            return Vec::new();
        }
        self.utf8_buf.extend_from_slice(bytes);

        let decoded = loop {
            match std::str::from_utf8(&self.utf8_buf) {
                Ok(s) => {
                    let owned = s.to_string();
                    self.utf8_buf.clear();
                    break owned;
                }
                Err(e) => {
                    let valid_up_to = e.valid_up_to();
                    if valid_up_to > 0 {
                        let valid_str =
                            String::from_utf8_lossy(&self.utf8_buf[..valid_up_to]).to_string();
                        self.utf8_buf.drain(..valid_up_to);
                        if e.error_len().is_none() {
                            break valid_str;
                        }
                        // Replace invalid byte with replacement char and continue
                        self.utf8_buf.drain(..1);
                        let mut out = valid_str;
                        out.push('\u{FFFD}');
                        self.pending.push_str(&out);
                        continue;
                    } else if e.error_len().is_none() {
                        // Incomplete multi-byte UTF-8 sequence at end of buffer; wait for more bytes
                        break String::new();
                    } else {
                        self.utf8_buf.drain(..1);
                        self.pending.push('\u{FFFD}');
                    }
                }
            }
        };

        if !decoded.is_empty() {
            let norm = decoded.replace("\r\n", "\n");
            self.pending.push_str(&norm);
        }

        self.drain_ready(false)
    }

    fn finish(&mut self, prompt: &str) -> Vec<String> {
        if !self.utf8_buf.is_empty() {
            let leftover = String::from_utf8_lossy(&self.utf8_buf).replace("\r\n", "\n");
            self.pending.push_str(&leftover);
            self.utf8_buf.clear();
        }
        if self.stopped {
            return Vec::new();
        }
        if !self.in_generation {
            let extracted = extract_generation_from_stdout(&self.pending, prompt);
            self.pending.clear();
            if extracted.is_empty() {
                return Vec::new();
            }
            self.in_generation = true;
            self.emitted_any = true;
            return vec![extracted];
        }
        self.drain_ready(true)
    }

    fn drain_ready(&mut self, eof: bool) -> Vec<String> {
        let mut out = Vec::new();
        if self.stopped {
            return out;
        }

        while !self.in_generation {
            if let Some(nl) = self.pending.find('\n') {
                let line = self.pending[..nl].to_string();
                let trimmed = line.trim_start();
                if trimmed.starts_with("> ") {
                    self.pending.drain(..=nl);
                    if let Some(rest) = self.pending.strip_prefix("... (truncated)\n") {
                        self.pending = rest.to_string();
                    }
                    self.in_generation = true;
                    break;
                } else if is_banner_or_error_line(&line) {
                    self.pending.drain(..=nl);
                    continue;
                } else {
                    self.in_generation = true;
                    break;
                }
            } else if (!eof && could_be_banner_prefix(&self.pending) && self.pending.len() < 128)
                || self.pending.is_empty()
            {
                return out;
            } else {
                self.in_generation = true;
                break;
            }
        }

        if self.in_generation && !self.pending.is_empty() {
            // Check for full trailer marker
            let mut earliest_trailer: Option<usize> = None;
            for marker in TRAILER_MARKERS {
                if let Some(idx) = self.pending.find(marker) {
                    earliest_trailer = Some(match earliest_trailer {
                        Some(prev) => prev.min(idx),
                        None => idx,
                    });
                }
            }

            if let Some(idx) = earliest_trailer {
                let slice = self.pending[..idx].to_string();
                let emit = if !self.emitted_any {
                    slice.trim_start().to_string()
                } else {
                    slice
                };
                if !emit.is_empty() {
                    self.emitted_any = true;
                    out.push(emit);
                }
                self.pending.clear();
                self.stopped = true;
                return out;
            }

            if eof {
                let mut slice = std::mem::take(&mut self.pending);
                if !self.emitted_any {
                    slice = slice.trim_start().to_string();
                }
                let trimmed_end = slice.trim_end().to_string();
                if !trimmed_end.is_empty() {
                    self.emitted_any = true;
                    out.push(trimmed_end);
                }
            } else if self.pending.len() > MAX_TRAILER_LOOKBACK {
                let mut split_at = self.pending.len() - MAX_TRAILER_LOOKBACK;
                while split_at > 0 && !self.pending.is_char_boundary(split_at) {
                    split_at -= 1;
                }
                if split_at > 0 {
                    let prefix: String = self.pending.drain(..split_at).collect();
                    let emit = if !self.emitted_any {
                        prefix.trim_start().to_string()
                    } else {
                        prefix
                    };
                    if !emit.is_empty() {
                        self.emitted_any = true;
                        out.push(emit);
                    }
                }
            }
        }

        out
    }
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

        let prompt_lines: Vec<&str> = norm_prompt
            .lines()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .collect();

        let mut lines = Vec::new();
        for line in norm_stdout.lines() {
            let l = line.trim();
            if is_banner_or_error_line(l) || prompt_lines.contains(&l) {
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

fn resolve_llama_cli_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let provisioner = RuntimeProvisioner::new();
    if let Some(resolved) = provisioner.resolve_llama_cli() {
        candidates.push(resolved);
    }
    let project_root = resolve_project_root();
    for p in [
        project_root.join("third_party/llama.cpp/build-host/bin/llama-cli"),
        PathBuf::from("/usr/bin/llama-cli"),
        PathBuf::from("/usr/local/bin/llama-cli"),
    ] {
        if p.is_file() && !candidates.contains(&p) {
            candidates.push(p);
        }
    }
    candidates
}

fn spawn_llama_inference_stream(
    params: InferenceParams,
) -> mpsc::Receiver<Result<String, (StatusCode, String, String)>> {
    let (tx, rx) = mpsc::channel(64);

    tokio::spawn(async move {
        if params.worker_layers > 0 && params.rpc_port == 0 {
            let _ = tx
                .send(Err((
                    StatusCode::SERVICE_UNAVAILABLE,
                    "Distributed offload requires a valid RPC port".to_string(),
                    format!(
                        "worker_layers={} requested but rpc_port=0",
                        params.worker_layers
                    ),
                )))
                .await;
            return;
        }

        let candidates = resolve_llama_cli_candidates();
        if candidates.is_empty() {
            let _ = tx
                .send(Err((
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Inference engine binary 'llama-cli' not found".to_string(),
                    "Run 'pocketbridge setup' to provision RPC-enabled llama.cpp".to_string(),
                )))
                .await;
            return;
        }

        let project_root = resolve_project_root();
        let build_host_lib = project_root.join("third_party/llama.cpp/build-host/bin");
        let existing_ld = std::env::var("LD_LIBRARY_PATH").unwrap_or_default();

        let mut last_linker_err: Option<(StatusCode, String, String)> = None;

        for llama_cli in &candidates {
            let cli_dir = llama_cli.parent().unwrap_or(&build_host_lib);
            let ld_library_path = if existing_ld.is_empty() {
                format!(
                    "{}:{}:/usr/lib",
                    cli_dir.display(),
                    build_host_lib.display()
                )
            } else {
                format!(
                    "{}:{}:/usr/lib:{}",
                    cli_dir.display(),
                    build_host_lib.display(),
                    existing_ld
                )
            };

            let mut cmd = tokio::process::Command::new(llama_cli);
            cmd.arg("--model")
                .arg(&params.model_path)
                .arg("--ctx-size")
                .arg(params.ctx_size.to_string())
                .arg("--threads")
                .arg(params.num_threads.to_string())
                .arg("--prompt")
                .arg(&params.prompt)
                .arg("--n-predict")
                .arg(params.num_predict.to_string())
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

            if params.worker_layers > 0 {
                cmd.arg("--rpc")
                    .arg(format!("127.0.0.1:{}", params.rpc_port))
                    .arg("--gpu-layers")
                    .arg(params.worker_layers.to_string())
                    .arg("--split-mode")
                    .arg("layer");
            }

            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => {
                    last_linker_err = Some((
                        StatusCode::INTERNAL_SERVER_ERROR,
                        format!("Failed to spawn llama-cli at {}", llama_cli.display()),
                        e.to_string(),
                    ));
                    continue;
                }
            };

            let mut stdout = match child.stdout.take() {
                Some(s) => s,
                None => {
                    let _ = tx
                        .send(Err((
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "Failed to capture llama-cli stdout pipe".to_string(),
                            String::new(),
                        )))
                        .await;
                    return;
                }
            };
            let stderr = child.stderr.take();
            let stderr_task = tokio::spawn(async move {
                let mut err_buf = Vec::new();
                if let Some(mut se) = stderr {
                    let _ = se.read_to_end(&mut err_buf).await;
                }
                String::from_utf8_lossy(&err_buf).to_string()
            });

            let mut filter = IncrementalStdoutFilter::new();
            let mut read_buf = [0u8; 256];
            let mut emitted_tokens = false;
            let mut timed_out = false;
            let deadline = Instant::now() + Duration::from_secs(60);

            loop {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    timed_out = true;
                    break;
                }

                match tokio::time::timeout(remaining, stdout.read(&mut read_buf)).await {
                    Ok(Ok(0)) => break,
                    Ok(Ok(n)) => {
                        let chunks = filter.push_bytes(&read_buf[..n]);
                        for chunk in chunks {
                            if !chunk.is_empty() {
                                emitted_tokens = true;
                                if tx.send(Ok(chunk)).await.is_err() {
                                    let _ = child.kill().await;
                                    return;
                                }
                            }
                        }
                    }
                    Ok(Err(_)) => break,
                    Err(_) => {
                        timed_out = true;
                        break;
                    }
                }
            }

            if timed_out {
                let _ = child.kill().await;
                let stderr_text = stderr_task.await.unwrap_or_default();
                let status_code = if params.worker_layers > 0 {
                    StatusCode::SERVICE_UNAVAILABLE
                } else {
                    StatusCode::GATEWAY_TIMEOUT
                };
                let _ = tx
                    .send(Err((
                        status_code,
                        format!(
                            "Inference timed out for model '{}' (host_layers: {}, worker_layers: {})",
                            params.model_name, params.host_layers, params.worker_layers
                        ),
                        stderr_text.trim().to_string(),
                    )))
                    .await;
                return;
            }

            let tail_chunks = filter.finish(&params.prompt);
            for chunk in tail_chunks {
                if !chunk.is_empty() {
                    emitted_tokens = true;
                    if tx.send(Ok(chunk)).await.is_err() {
                        let _ = child.kill().await;
                        return;
                    }
                }
            }

            let exit_status = tokio::time::timeout(Duration::from_secs(5), child.wait())
                .await
                .ok()
                .and_then(|r| r.ok());
            let stderr_text = stderr_task.await.unwrap_or_default();
            let exit_code = exit_status.and_then(|s| s.code());
            let is_linker_error = exit_code == Some(127)
                || stderr_text.contains("symbol lookup error")
                || stderr_text.contains("cannot open shared object file");

            if is_linker_error && !emitted_tokens {
                last_linker_err = Some((
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Linker error running {}", llama_cli.display()),
                    stderr_text.trim().to_string(),
                ));
                continue;
            }

            let succeeded = exit_status.map(|s| s.success()).unwrap_or(false);
            if !succeeded {
                let lower_err = stderr_text.to_lowercase();
                let is_rpc_err = params.worker_layers > 0
                    && (lower_err.contains("rpc")
                        || lower_err.contains("connection")
                        || lower_err.contains("socket")
                        || lower_err.contains("broken pipe")
                        || lower_err.contains("failed"));
                let status_code = if is_rpc_err {
                    StatusCode::SERVICE_UNAVAILABLE
                } else if params.worker_layers > 0 {
                    StatusCode::BAD_GATEWAY
                } else {
                    StatusCode::INTERNAL_SERVER_ERROR
                };
                let _ = tx
                    .send(Err((
                        status_code,
                        format!(
                            "Distributed inference failed for model '{}' (exit={:?}, host_layers={}, worker_layers={}): inference engine produced no valid completion",
                            params.model_name, exit_code, params.host_layers, params.worker_layers
                        ),
                        stderr_text.trim().to_string(),
                    )))
                    .await;
                return;
            }

            if !emitted_tokens {
                let status_code = if params.worker_layers > 0 {
                    StatusCode::BAD_GATEWAY
                } else {
                    StatusCode::INTERNAL_SERVER_ERROR
                };
                let _ = tx
                    .send(Err((
                        status_code,
                        format!(
                            "Inference execution failed for model '{}': inference engine produced no tokens (host_layers: {}, worker_layers: {})",
                            params.model_name, params.host_layers, params.worker_layers
                        ),
                        stderr_text.trim().to_string(),
                    )))
                    .await;
                return;
            }

            return;
        }

        if let Some(err) = last_linker_err {
            let _ = tx.send(Err(err)).await;
        }
    });

    rx
}

pub async fn execute_model_inference(
    params: &InferenceParams,
) -> Result<String, (StatusCode, String)> {
    let mut rx = spawn_llama_inference_stream(params.clone());
    let mut collected = String::new();
    while let Some(item) = rx.recv().await {
        match item {
            Ok(chunk) => collected.push_str(&chunk),
            Err((status, msg, details)) => {
                let full_msg = if details.is_empty() {
                    msg
                } else {
                    format!("{msg}: {details}")
                };
                return Err((status, full_msg));
            }
        }
    }

    let trimmed = collected.trim();
    if trimmed.is_empty() {
        Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            format!(
                "Inference execution failed for model '{}': inference engine produced no tokens (host_layers: {}, worker_layers: {})",
                params.model_name, params.host_layers, params.worker_layers
            ),
        ))
    } else {
        Ok(trimmed.to_string())
    }
}

fn json_error_response(status: StatusCode, error: &str, details: &str) -> Response {
    let body = if details.is_empty() {
        json!({ "error": error, "details": error })
    } else {
        json!({ "error": error, "details": details })
    };
    (
        status,
        [("content-type", "application/json")],
        body.to_string(),
    )
        .into_response()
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
                    return json_error_response(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        &format!("Host memory query failed: {}", e),
                        &e,
                    );
                }
            };
            let worker_ram = match query_worker_ram_bytes(state.config.rpc_port).await {
                Ok(w) => w,
                Err((status, msg)) => {
                    let _ = state.event_tx.send(GatewayEvent::Error(msg.clone()));
                    return json_error_response(status, &msg, "");
                }
            };
            let ctx_size = req.options.as_ref().and_then(|o| o.num_ctx).unwrap_or(2048);
            let plan = DistributedLayerPlan::plan_with_context(
                &model, host_ram, worker_ram, ctx_size, 350.0,
            );

            if !plan.can_execute_hybrid_distributed {
                let reasons = plan.execution_blockers.join("; ");
                let err_msg = format!("Distributed offload infeasible: {}", reasons);
                let _ = state.event_tx.send(GatewayEvent::Error(err_msg.clone()));
                return (
                    StatusCode::INSUFFICIENT_STORAGE,
                    [("content-type", "application/json")],
                    json!({
                        "error": err_msg,
                        "details": reasons,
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
            let msg = format!("Failed to read GGUF model: {}", e);
            return json_error_response(StatusCode::INTERNAL_SERVER_ERROR, &msg, &e.to_string());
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
    let ctx_size = req.options.as_ref().and_then(|o| o.num_ctx).unwrap_or(2048);
    let num_predict = req
        .options
        .as_ref()
        .and_then(|o| o.num_predict)
        .unwrap_or(16);
    let num_threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);

    let params = InferenceParams {
        model_path,
        model_name: req.model.clone(),
        prompt: req.prompt.clone(),
        host_layers,
        worker_layers,
        rpc_port: state.config.rpc_port,
        ctx_size,
        num_predict,
        num_threads,
        is_chat: false,
    };

    let prompt_eval_count = req.prompt.split_whitespace().count().max(1);

    if req.stream {
        let mut rx = spawn_llama_inference_stream(params);
        let first_item = rx.recv().await;
        let first_chunk = match first_item {
            Some(Ok(chunk)) => chunk,
            Some(Err((status, msg, details))) => {
                let event_msg = if details.is_empty() {
                    msg.clone()
                } else {
                    format!("{msg}: {details}")
                };
                let _ = state.event_tx.send(GatewayEvent::Error(event_msg));
                return json_error_response(status, &msg, &details);
            }
            None => {
                let msg = format!(
                    "Inference execution failed for model '{}': inference engine produced no tokens",
                    req.model
                );
                let _ = state.event_tx.send(GatewayEvent::Error(msg.clone()));
                return json_error_response(StatusCode::BAD_GATEWAY, &msg, "");
            }
        };

        struct StreamState {
            rx: mpsc::Receiver<Result<String, (StatusCode, String, String)>>,
            pending_bytes: std::collections::VecDeque<Bytes>,
            model: String,
            prompt: String,
            collected: String,
            eval_count: usize,
            prompt_eval_count: usize,
            start_time: Instant,
            eval_start: Instant,
            event_tx: mpsc::UnboundedSender<GatewayEvent>,
            finished: bool,
        }

        let mut initial_queue = std::collections::VecDeque::new();
        let mut initial_eval = 0usize;
        for tok in tokenize_for_streaming(&first_chunk) {
            initial_eval += 1;
            let _ = state
                .event_tx
                .send(GatewayEvent::TokenChunkGenerated { tokens: 1 });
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
            initial_queue.push_back(Bytes::from(s));
        }

        let stream_state = StreamState {
            rx,
            pending_bytes: initial_queue,
            model: req.model.clone(),
            prompt: req.prompt.clone(),
            collected: first_chunk,
            eval_count: initial_eval,
            prompt_eval_count,
            start_time,
            eval_start,
            event_tx: state.event_tx.clone(),
            finished: false,
        };

        let body_stream = stream::unfold(stream_state, |mut st| async move {
            if let Some(b) = st.pending_bytes.pop_front() {
                return Some((Ok::<_, Infallible>(b), st));
            }
            if st.finished {
                return None;
            }
            match st.rx.recv().await {
                Some(Ok(text)) => {
                    st.collected.push_str(&text);
                    for tok in tokenize_for_streaming(&text) {
                        st.eval_count += 1;
                        let _ = st
                            .event_tx
                            .send(GatewayEvent::TokenChunkGenerated { tokens: 1 });
                        let chunk = GenerateChunkResponse {
                            model: st.model.clone(),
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
                        st.pending_bytes.push_back(Bytes::from(s));
                    }
                    let next = st.pending_bytes.pop_front();
                    next.map(|b| (Ok::<_, Infallible>(b), st))
                }
                Some(Err((_, msg, details))) => {
                    let event_msg = if details.is_empty() {
                        msg.clone()
                    } else {
                        format!("{msg}: {details}")
                    };
                    let _ = st.event_tx.send(GatewayEvent::Error(event_msg.clone()));
                    st.finished = true;
                    let mut err_line =
                        json!({ "error": msg, "details": details, "done": true }).to_string();
                    err_line.push('\n');
                    Some((Ok::<_, Infallible>(Bytes::from(err_line)), st))
                }
                None => {
                    st.finished = true;
                    let eval_duration = st.eval_start.elapsed();
                    let total_duration = st.start_time.elapsed();
                    let eval_ns = (eval_duration.as_nanos() as u64).max(10_000);
                    let load_duration_ns = (total_duration
                        .as_nanos()
                        .saturating_sub(eval_duration.as_nanos()))
                    .max(10_000) as u64;
                    let total_duration_ns = (total_duration.as_nanos() as u64)
                        .max(load_duration_ns + eval_ns)
                        .max(50_000);
                    let prompt_eval_ns = total_duration_ns
                        .saturating_sub(eval_ns)
                        .max(5_000)
                        .min(total_duration_ns);
                    let total_duration_ms = total_duration.as_millis() as u64;

                    let _ = st.event_tx.send(GatewayEvent::RequestCompleted {
                        model: st.model.clone(),
                        total_duration_ms,
                        prompt_eval_count: st.prompt_eval_count,
                        eval_count: st.eval_count,
                    });

                    let token_context = generate_token_context(&st.prompt, &st.collected);
                    let final_chunk = GenerateChunkResponse {
                        model: st.model.clone(),
                        created_at: chrono::Utc::now().to_rfc3339(),
                        response: String::new(),
                        done: true,
                        done_reason: Some("stop".to_string()),
                        context: Some(token_context),
                        total_duration: Some(total_duration_ns),
                        load_duration: Some(load_duration_ns),
                        prompt_eval_count: Some(st.prompt_eval_count),
                        prompt_eval_duration: Some(prompt_eval_ns),
                        eval_count: Some(st.eval_count),
                        eval_duration: Some(eval_ns),
                    };
                    let mut final_s = serde_json::to_string(&final_chunk).unwrap_or_default();
                    final_s.push('\n');
                    Some((Ok::<_, Infallible>(Bytes::from(final_s)), st))
                }
            }
        });

        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/x-ndjson")
            .body(Body::from_stream(body_stream))
            .unwrap_or_else(|_| {
                (StatusCode::INTERNAL_SERVER_ERROR, "Stream builder error").into_response()
            })
    } else {
        let response_text = match execute_model_inference(&params).await {
            Ok(text) => text,
            Err((status, msg)) => {
                let _ = state.event_tx.send(GatewayEvent::Error(msg.clone()));
                return json_error_response(status, &msg, "");
            }
        };

        let tokens: Vec<String> = tokenize_for_streaming(&response_text);
        let eval_count = tokens.len();

        let eval_duration = eval_start.elapsed();
        let total_duration = start_time.elapsed();
        let eval_ns = (eval_duration.as_nanos() as u64).max(10_000);
        let load_duration_ns = (total_duration
            .as_nanos()
            .saturating_sub(eval_duration.as_nanos()))
        .max(10_000) as u64;
        let total_duration_ns = (total_duration.as_nanos() as u64)
            .max(load_duration_ns + eval_ns)
            .max(50_000);
        let prompt_eval_ns = total_duration_ns
            .saturating_sub(eval_ns)
            .max(5_000)
            .min(total_duration_ns);
        let total_duration_ms = total_duration.as_millis() as u64;

        for _ in &tokens {
            let _ = state
                .event_tx
                .send(GatewayEvent::TokenChunkGenerated { tokens: 1 });
        }

        let _ = state.event_tx.send(GatewayEvent::RequestCompleted {
            model: req.model.clone(),
            total_duration_ms,
            prompt_eval_count,
            eval_count,
        });

        let token_context = generate_token_context(&req.prompt, &response_text);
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
                    return json_error_response(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        &format!("Host memory query failed: {}", e),
                        &e,
                    );
                }
            };
            let worker_ram = match query_worker_ram_bytes(state.config.rpc_port).await {
                Ok(w) => w,
                Err((status, msg)) => {
                    let _ = state.event_tx.send(GatewayEvent::Error(msg.clone()));
                    return json_error_response(status, &msg, "");
                }
            };
            let ctx_size = req.options.as_ref().and_then(|o| o.num_ctx).unwrap_or(2048);
            let plan = DistributedLayerPlan::plan_with_context(
                &model, host_ram, worker_ram, ctx_size, 350.0,
            );

            if !plan.can_execute_hybrid_distributed {
                let reasons = plan.execution_blockers.join("; ");
                let err_msg = format!("Distributed offload infeasible: {}", reasons);
                let _ = state.event_tx.send(GatewayEvent::Error(err_msg.clone()));
                return (
                    StatusCode::INSUFFICIENT_STORAGE,
                    [("content-type", "application/json")],
                    json!({
                        "error": err_msg,
                        "details": reasons,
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
            let msg = format!("Failed to read GGUF model: {}", e);
            return json_error_response(StatusCode::INTERNAL_SERVER_ERROR, &msg, &e.to_string());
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
    let ctx_size = req.options.as_ref().and_then(|o| o.num_ctx).unwrap_or(2048);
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

    let prompt_eval_count = req
        .messages
        .iter()
        .map(|m| m.content.split_whitespace().count())
        .sum::<usize>()
        .max(1);

    let params = InferenceParams {
        model_path,
        model_name: req.model.clone(),
        prompt: chat_prompt,
        host_layers,
        worker_layers,
        rpc_port: state.config.rpc_port,
        ctx_size,
        num_predict,
        num_threads,
        is_chat: true,
    };

    if req.stream {
        let mut rx = spawn_llama_inference_stream(params);
        let first_item = rx.recv().await;
        let first_chunk = match first_item {
            Some(Ok(chunk)) => chunk,
            Some(Err((status, msg, details))) => {
                let event_msg = if details.is_empty() {
                    msg.clone()
                } else {
                    format!("{msg}: {details}")
                };
                let _ = state.event_tx.send(GatewayEvent::Error(event_msg));
                return json_error_response(status, &msg, &details);
            }
            None => {
                let msg = format!(
                    "Inference execution failed for model '{}': inference engine produced no tokens",
                    req.model
                );
                let _ = state.event_tx.send(GatewayEvent::Error(msg.clone()));
                return json_error_response(StatusCode::BAD_GATEWAY, &msg, "");
            }
        };

        struct ChatStreamState {
            rx: mpsc::Receiver<Result<String, (StatusCode, String, String)>>,
            pending_bytes: std::collections::VecDeque<Bytes>,
            model: String,
            eval_count: usize,
            prompt_eval_count: usize,
            start_time: Instant,
            eval_start: Instant,
            event_tx: mpsc::UnboundedSender<GatewayEvent>,
            finished: bool,
        }

        let mut initial_queue = std::collections::VecDeque::new();
        let mut initial_eval = 0usize;
        for tok in tokenize_for_streaming(&first_chunk) {
            initial_eval += 1;
            let _ = state
                .event_tx
                .send(GatewayEvent::TokenChunkGenerated { tokens: 1 });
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
            initial_queue.push_back(Bytes::from(s));
        }

        let stream_state = ChatStreamState {
            rx,
            pending_bytes: initial_queue,
            model: req.model.clone(),
            eval_count: initial_eval,
            prompt_eval_count,
            start_time,
            eval_start,
            event_tx: state.event_tx.clone(),
            finished: false,
        };

        let body_stream = stream::unfold(stream_state, |mut st| async move {
            if let Some(b) = st.pending_bytes.pop_front() {
                return Some((Ok::<_, Infallible>(b), st));
            }
            if st.finished {
                return None;
            }
            match st.rx.recv().await {
                Some(Ok(text)) => {
                    for tok in tokenize_for_streaming(&text) {
                        st.eval_count += 1;
                        let _ = st
                            .event_tx
                            .send(GatewayEvent::TokenChunkGenerated { tokens: 1 });
                        let chunk = ChatChunkResponse {
                            model: st.model.clone(),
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
                        st.pending_bytes.push_back(Bytes::from(s));
                    }
                    let next = st.pending_bytes.pop_front();
                    next.map(|b| (Ok::<_, Infallible>(b), st))
                }
                Some(Err((_, msg, details))) => {
                    let event_msg = if details.is_empty() {
                        msg.clone()
                    } else {
                        format!("{msg}: {details}")
                    };
                    let _ = st.event_tx.send(GatewayEvent::Error(event_msg));
                    st.finished = true;
                    let mut err_line =
                        json!({ "error": msg, "details": details, "done": true }).to_string();
                    err_line.push('\n');
                    Some((Ok::<_, Infallible>(Bytes::from(err_line)), st))
                }
                None => {
                    st.finished = true;
                    let eval_duration = st.eval_start.elapsed();
                    let total_duration = st.start_time.elapsed();
                    let eval_ns = (eval_duration.as_nanos() as u64).max(10_000);
                    let load_duration_ns = (total_duration
                        .as_nanos()
                        .saturating_sub(eval_duration.as_nanos()))
                    .max(10_000) as u64;
                    let total_duration_ns = (total_duration.as_nanos() as u64)
                        .max(load_duration_ns + eval_ns)
                        .max(50_000);
                    let prompt_eval_ns = total_duration_ns
                        .saturating_sub(eval_ns)
                        .max(5_000)
                        .min(total_duration_ns);
                    let total_duration_ms = total_duration.as_millis() as u64;

                    let _ = st.event_tx.send(GatewayEvent::RequestCompleted {
                        model: st.model.clone(),
                        total_duration_ms,
                        prompt_eval_count: st.prompt_eval_count,
                        eval_count: st.eval_count,
                    });

                    let final_chunk = ChatChunkResponse {
                        model: st.model.clone(),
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
                        prompt_eval_count: Some(st.prompt_eval_count),
                        prompt_eval_duration: Some(prompt_eval_ns),
                        eval_count: Some(st.eval_count),
                        eval_duration: Some(eval_ns),
                    };
                    let mut final_s = serde_json::to_string(&final_chunk).unwrap_or_default();
                    final_s.push('\n');
                    Some((Ok::<_, Infallible>(Bytes::from(final_s)), st))
                }
            }
        });

        Response::builder()
            .status(StatusCode::OK)
            .header("content-type", "application/x-ndjson")
            .body(Body::from_stream(body_stream))
            .unwrap_or_else(|_| {
                (StatusCode::INTERNAL_SERVER_ERROR, "Stream builder error").into_response()
            })
    } else {
        let response_text = match execute_model_inference(&params).await {
            Ok(text) => text,
            Err((status, msg)) => {
                let _ = state.event_tx.send(GatewayEvent::Error(msg.clone()));
                return json_error_response(status, &msg, "");
            }
        };

        let tokens: Vec<String> = tokenize_for_streaming(&response_text);
        let eval_count = tokens.len();

        let eval_duration = eval_start.elapsed();
        let total_duration = start_time.elapsed();
        let eval_ns = (eval_duration.as_nanos() as u64).max(10_000);
        let load_duration_ns = (total_duration
            .as_nanos()
            .saturating_sub(eval_duration.as_nanos()))
        .max(10_000) as u64;
        let total_duration_ns = (total_duration.as_nanos() as u64)
            .max(load_duration_ns + eval_ns)
            .max(50_000);
        let prompt_eval_ns = total_duration_ns
            .saturating_sub(eval_ns)
            .max(5_000)
            .min(total_duration_ns);
        let total_duration_ms = total_duration.as_millis() as u64;

        for _ in &tokens {
            let _ = state
                .event_tx
                .send(GatewayEvent::TokenChunkGenerated { tokens: 1 });
        }

        let _ = state.event_tx.send(GatewayEvent::RequestCompleted {
            model: req.model.clone(),
            total_duration_ms,
            prompt_eval_count,
            eval_count,
        });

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_filter_preserves_error_prose_and_filters_diagnostics() {
        let mut filter = IncrementalStdoutFilter::new();
        let mut chunks = Vec::new();
        chunks
            .extend(filter.push_bytes(b"Rust uses Result<T, E> for recoverable error handling.\n"));
        chunks.extend(filter.push_bytes(b"Use the ? operator to propagate errors cleanly."));
        chunks.extend(filter.finish("Explain Rust error handling."));
        assert_eq!(
            chunks.concat(),
            "Rust uses Result<T, E> for recoverable error handling.\nUse the ? operator to propagate errors cleanly."
        );

        let mut single = IncrementalStdoutFilter::new();
        let mut out = single.push_bytes(b"An error in reasoning occurred while parsing.");
        out.extend(single.finish("Why did it fail?"));
        assert_eq!(
            out.concat(),
            "An error in reasoning occurred while parsing."
        );

        let mut diag = IncrementalStdoutFilter::new();
        let mut diag_out =
            diag.push_bytes(b"error: --model is required\nusage: llama-cli -m m.gguf\n");
        diag_out.extend(diag.finish("hi"));
        assert_eq!(diag_out.concat(), "");

        let mut prose_starts = IncrementalStdoutFilter::new();
        let mut ps_out = prose_starts
            .push_bytes(b"Build a reliable CLI.\nModels can emit errors.\nAvailable tools help.");
        ps_out.extend(prose_starts.finish("tips"));
        assert_eq!(
            ps_out.concat(),
            "Build a reliable CLI.\nModels can emit errors.\nAvailable tools help."
        );
    }
}
