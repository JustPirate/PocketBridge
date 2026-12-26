use serde::{Deserialize, Serialize};
use std::path::PathBuf;

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone)]
pub struct InferenceParams {
    pub model_path: PathBuf,
    pub model_name: String,
    pub prompt: String,
    pub host_layers: usize,
    pub worker_layers: usize,
    pub rpc_port: u16,
    pub ctx_size: u64,
    pub num_predict: usize,
    pub num_threads: usize,
    pub is_chat: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GatewayCommand {
    Start {
        port: u16,
        upstream_port: Option<u16>,
    },
    Stop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GatewayEvent {
    Started {
        port: u16,
    },
    PortConflictResolved {
        requested_port: u16,
        active_port: u16,
        upstream_port: Option<u16>,
    },
    Stopped,
    RequestIntercepted {
        endpoint: String,
        model: String,
        host_layers: usize,
        worker_layers: usize,
    },
    TokenChunkGenerated {
        tokens: usize,
    },
    RequestCompleted {
        model: String,
        total_duration_ms: u64,
        prompt_eval_count: usize,
        eval_count: usize,
    },
    UpstreamProxied {
        endpoint: String,
        status: u16,
    },
    Error(String),
}

#[derive(Debug, Clone)]
pub struct GatewayConfig {
    pub port: u16,
    pub upstream_port: Option<u16>,
    pub rpc_port: u16,
    pub bind_addr: String,
}

impl Default for GatewayConfig {
    fn default() -> Self {
        Self {
            port: 11434,
            upstream_port: None,
            rpc_port: 50052,
            bind_addr: "127.0.0.1".to_string(),
        }
    }
}

#[derive(Clone)]
pub struct GatewayState {
    pub config: GatewayConfig,
    pub event_tx: tokio::sync::mpsc::UnboundedSender<GatewayEvent>,
    pub http_client: reqwest::Client,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelOptions {
    #[serde(default)]
    pub num_predict: Option<usize>,
    #[serde(default)]
    pub num_ctx: Option<u64>,
    #[serde(default)]
    pub temperature: Option<f32>,
    #[serde(default)]
    pub top_k: Option<u32>,
    #[serde(default)]
    pub top_p: Option<f32>,
    #[serde(default)]
    pub num_thread: Option<usize>,
    #[serde(default)]
    pub stop: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenerateRequest {
    pub model: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub system: Option<String>,
    #[serde(default)]
    pub template: Option<String>,
    #[serde(default)]
    pub context: Option<Vec<u64>>,
    #[serde(default = "default_true")]
    pub stream: bool,
    #[serde(default)]
    pub raw: bool,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub keep_alive: Option<String>,
    #[serde(default)]
    pub options: Option<ModelOptions>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
    #[serde(default)]
    pub images: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatRequest {
    pub model: String,
    #[serde(default)]
    pub messages: Vec<ChatMessage>,
    #[serde(default = "default_true")]
    pub stream: bool,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub keep_alive: Option<String>,
    #[serde(default)]
    pub options: Option<ModelOptions>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenerateChunkResponse {
    pub model: String,
    pub created_at: String,
    pub response: String,
    pub done: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub done_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<Vec<u64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_duration: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_duration: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_eval_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_eval_duration: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eval_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eval_duration: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatChunkResponse {
    pub model: String,
    pub created_at: String,
    pub message: ChatMessage,
    pub done: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub done_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_duration: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_duration: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_eval_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt_eval_duration: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eval_count: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eval_duration: Option<u64>,
}
