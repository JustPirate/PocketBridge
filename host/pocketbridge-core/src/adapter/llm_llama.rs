use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::net::{SocketAddr, TcpStream};
use std::process::Command;
use std::time::{Duration, Instant};

use super::traits::{AdapterExecutionResult, VerificationMode, WorkloadAdapter};
use crate::error::PocketBridgeError;
use crate::llm::runner::read_host_meminfo;
use crate::llm::{parse_llama_output, resolve_model_path, DistributedLayerPlan, GgufModel};
use crate::provisioner::RuntimeProvisioner;

pub const LLM_LLAMA_ADAPTER_ID: &str = "llm_pipeline.v1";

fn default_ctx_size() -> u64 {
    2048
}

fn default_tokens() -> usize {
    64
}

fn default_layers() -> usize {
    32
}

fn default_seed() -> u64 {
    0x1234_5678_9ABC_DEF0
}

fn default_rpc_port() -> u16 {
    50052
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LlmLlamaParams {
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default = "default_ctx_size")]
    pub ctx_size: u64,
    #[serde(default = "default_layers")]
    pub layers: usize,
    #[serde(default = "default_tokens", alias = "n_predict")]
    pub tokens: usize,
    #[serde(default = "default_seed")]
    pub seed: u64,
    #[serde(default = "default_rpc_port")]
    pub rpc_port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rpc_endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threads: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker_ram_mb: Option<u64>,
}

impl Default for LlmLlamaParams {
    fn default() -> Self {
        Self {
            model: String::new(),
            prompt: String::new(),
            ctx_size: default_ctx_size(),
            layers: default_layers(),
            tokens: default_tokens(),
            seed: default_seed(),
            rpc_port: default_rpc_port(),
            rpc_endpoint: None,
            threads: None,
            worker_ram_mb: None,
        }
    }
}

pub struct LlmLlamaAdapter;

impl WorkloadAdapter for LlmLlamaAdapter {
    fn adapter_id(&self) -> &'static str {
        LLM_LLAMA_ADAPTER_ID
    }

    fn description(&self) -> &'static str {
        "Distributed transformer LLM inference via llama.cpp GGML RPC layer offloading"
    }

    fn verification_mode(&self) -> VerificationMode {
        VerificationMode::SemanticStructural
    }

    fn validate_params(&self, params: &serde_json::Value) -> Result<(), PocketBridgeError> {
        let parsed: LlmLlamaParams = serde_json::from_value(params.clone())
            .map_err(|e| PocketBridgeError::AdapterError(format!("Invalid LlmLlamaParams: {e}")))?;

        if parsed.model.trim().is_empty() {
            return Err(PocketBridgeError::ModelError(
                "No GGUF model specified: 'model' parameter must be non-empty".into(),
            ));
        }
        if parsed.prompt.trim().is_empty() {
            return Err(PocketBridgeError::AdapterError(
                "Prompt cannot be empty for llm_pipeline.v1".into(),
            ));
        }
        if parsed.ctx_size == 0 || parsed.ctx_size > 131_072 {
            return Err(PocketBridgeError::AdapterError(format!(
                "ctx_size ({}) must be in range 1..=131072",
                parsed.ctx_size
            )));
        }
        if parsed.tokens == 0 || parsed.tokens > 32_768 {
            return Err(PocketBridgeError::AdapterError(format!(
                "tokens ({}) must be in range 1..=32768",
                parsed.tokens
            )));
        }
        Ok(())
    }

    fn estimate_payload_sizes(
        &self,
        params: &serde_json::Value,
    ) -> Result<(usize, usize), PocketBridgeError> {
        let parsed: LlmLlamaParams = serde_json::from_value(params.clone())
            .map_err(|e| PocketBridgeError::AdapterError(format!("Invalid LlmLlamaParams: {e}")))?;
        let in_bytes = parsed.prompt.len().max(64);
        let out_bytes = parsed.tokens.saturating_mul(16).max(64);
        Ok((in_bytes, out_bytes))
    }

    fn execute_local(
        &self,
        params: &serde_json::Value,
    ) -> Result<AdapterExecutionResult, PocketBridgeError> {
        let parsed: LlmLlamaParams = serde_json::from_value(params.clone())
            .map_err(|e| PocketBridgeError::AdapterError(format!("Invalid LlmLlamaParams: {e}")))?;
        self.validate_params(params)?;

        let t_start = Instant::now();

        let provisioner = RuntimeProvisioner::new();
        let llama_cli = provisioner.resolve_llama_cli().ok_or_else(|| {
            PocketBridgeError::ModelError(
                "llama-cli runtime not provisioned. Run `pocketbridge setup` or install llama-cli."
                    .into(),
            )
        })?;

        let model_path = resolve_model_path(&parsed.model)?;
        let gguf = GgufModel::open(&model_path)?;

        let (host_avail_bytes, _) = read_host_meminfo().unwrap_or((8 * 1024 * 1024 * 1024, 0));
        let worker_avail_bytes = parsed
            .worker_ram_mb
            .map(|mb| mb.saturating_mul(1024 * 1024))
            .unwrap_or(4 * 1024 * 1024 * 1024);

        let plan = DistributedLayerPlan::plan_with_context(
            &gguf,
            host_avail_bytes,
            worker_avail_bytes,
            parsed.ctx_size,
            480.0,
        );

        let rpc_addr = parsed
            .rpc_endpoint
            .clone()
            .unwrap_or_else(|| format!("127.0.0.1:{}", parsed.rpc_port));
        let rpc_active = parsed.rpc_endpoint.is_some()
            || rpc_addr
                .parse::<SocketAddr>()
                .ok()
                .and_then(|sa| TcpStream::connect_timeout(&sa, Duration::from_millis(200)).ok())
                .is_some();

        let threads = parsed
            .threads
            .unwrap_or_else(|| {
                std::thread::available_parallelism()
                    .map(|n| n.get().min(8))
                    .unwrap_or(4)
            })
            .max(1);

        let mut cmd = Command::new(&llama_cli);
        if let Some(bin_dir) = llama_cli.parent() {
            let existing = std::env::var("LD_LIBRARY_PATH").unwrap_or_default();
            let ld_path = if existing.is_empty() {
                bin_dir.display().to_string()
            } else {
                format!("{}:{}", bin_dir.display(), existing)
            };
            cmd.env("LD_LIBRARY_PATH", ld_path);
        }

        cmd.arg("--model")
            .arg(&model_path)
            .arg("--prompt")
            .arg(&parsed.prompt)
            .arg("--ctx-size")
            .arg(parsed.ctx_size.to_string())
            .arg("--n-predict")
            .arg(parsed.tokens.to_string())
            .arg("--seed")
            .arg(parsed.seed.to_string())
            .arg("--threads")
            .arg(threads.to_string())
            .arg("--no-display-prompt")
            .arg("--simple-io")
            .arg("--no-warmup");

        let used_rpc_port = if rpc_active {
            let gpu_layers = if plan.recommended_gpu_layers > 0 {
                plan.recommended_gpu_layers
            } else {
                parsed.layers.min(plan.total_layers.max(1))
            };
            cmd.arg("--rpc")
                .arg(&rpc_addr)
                .arg("--gpu-layers")
                .arg(gpu_layers.to_string());
            Some(parsed.rpc_port)
        } else {
            None
        };

        let output = cmd.output().map_err(|e| {
            PocketBridgeError::ModelError(format!(
                "Failed to execute llama-cli at {}: {e}",
                llama_cli.display()
            ))
        })?;

        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        let combined = format!("{stdout}\n{stderr}");

        if !output.status.success() {
            return Err(PocketBridgeError::ModelError(format!(
                "llama-cli exited with status {:?}: {}",
                output.status.code(),
                stderr.trim()
            )));
        }

        let parsed_res = parse_llama_output(
            &combined,
            &gguf.model_name,
            &model_path.display().to_string(),
            &parsed.prompt,
            plan.host_layers_count,
            plan.worker_layers_count,
            plan.recommended_gpu_layers,
            None,
            None,
            "",
            "",
        );

        let (text, prompt_tokens, gen_tokens) = match parsed_res {
            Some(r) => (r.generated_text, r.prompt_tokens, r.gen_tokens.max(1)),
            None => {
                let trimmed = stdout.trim().to_string();
                if trimmed.is_empty() {
                    return Err(PocketBridgeError::ModelError(
                        "llama-cli succeeded but produced empty output".into(),
                    ));
                }
                let p_tok = parsed.prompt.split_whitespace().count().max(1);
                let g_tok = trimmed.split_whitespace().count().max(1);
                (trimmed, p_tok, g_tok)
            }
        };

        let mut hasher = Sha256::new();
        hasher.update(text.as_bytes());
        let output_sha256 = format!("{:x}", hasher.finalize());
        let duration_ms = t_start.elapsed().as_secs_f64() * 1000.0;

        Ok(AdapterExecutionResult {
            adapter_id: LLM_LLAMA_ADAPTER_ID.to_string(),
            status: "succeeded".to_string(),
            duration_ms,
            bytes_processed: text.len(),
            output_sha256,
            summary: format!(
                "Generated {} tokens (prompt {}, host layers {}, worker layers {}, rpc={:?}) in {:.2} ms",
                gen_tokens,
                prompt_tokens,
                plan.host_layers_count,
                plan.worker_layers_count,
                used_rpc_port,
                duration_ms
            ),
            metadata: Some(serde_json::json!({
                "tokens_generated": gen_tokens,
                "prompt_tokens": prompt_tokens,
                "gen_tokens": gen_tokens,
                "text": text,
                "rpc_port": used_rpc_port,
                "host_layers": plan.host_layers_count,
                "worker_layers": plan.worker_layers_count,
                "model_name": gguf.model_name,
            })),
        })
    }
}
