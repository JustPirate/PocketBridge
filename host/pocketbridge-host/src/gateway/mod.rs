pub mod handlers;
pub mod proxy;
pub mod server;
pub mod types;

pub use handlers::{
    execute_model_inference, extract_generation_from_stdout, handle_chat, handle_generate,
    tokenize_for_streaming,
};
pub use proxy::{handle_unintercepted_or_proxy, is_hop_by_hop};
pub use server::{run_gateway_manager, GatewayServer};
pub use types::{
    ChatChunkResponse, ChatMessage, ChatRequest, GatewayCommand, GatewayConfig, GatewayEvent,
    GatewayState, GenerateChunkResponse, GenerateRequest, InferenceParams, ModelOptions,
};

/// Spawns the gateway lifecycle manager in a background Tokio task.
pub fn spawn_gateway_manager(
    cmd_rx: tokio::sync::mpsc::UnboundedReceiver<GatewayCommand>,
    event_tx: tokio::sync::mpsc::UnboundedSender<GatewayEvent>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(server::run_gateway_manager(cmd_rx, event_tx))
}
