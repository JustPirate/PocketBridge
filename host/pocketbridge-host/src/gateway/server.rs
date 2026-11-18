use std::sync::Arc;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;

use crate::gateway::handlers::{handle_chat, handle_generate};
use crate::gateway::proxy::handle_unintercepted_or_proxy;
use crate::gateway::types::{GatewayCommand, GatewayConfig, GatewayEvent, GatewayState};

pub struct GatewayServer {
    pub config: GatewayConfig,
    pub event_tx: UnboundedSender<GatewayEvent>,
    pub http_client: reqwest::Client,
}

impl GatewayServer {
    pub fn new(config: GatewayConfig, event_tx: UnboundedSender<GatewayEvent>) -> Self {
        Self {
            config,
            event_tx,
            http_client: reqwest::Client::builder().build().unwrap_or_default(),
        }
    }

    pub fn create_router(state: Arc<GatewayState>) -> axum::Router {
        axum::Router::new()
            .route("/api/generate", axum::routing::post(handle_generate))
            .route("/api/chat", axum::routing::post(handle_chat))
            .fallback(handle_unintercepted_or_proxy)
            .with_state(state)
    }

    pub async fn run(self, stop_rx: oneshot::Receiver<()>) -> anyhow::Result<()> {
        let state = Arc::new(GatewayState {
            config: self.config.clone(),
            event_tx: self.event_tx.clone(),
            http_client: self.http_client,
        });

        let app = Self::create_router(state);
        let addr = format!("{}:{}", self.config.bind_addr, self.config.port);
        let mut listener_res = tokio::net::TcpListener::bind(&addr).await;
        if listener_res.is_err() {
            for _ in 0..15 {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                listener_res = tokio::net::TcpListener::bind(&addr).await;
                if listener_res.is_ok() {
                    break;
                }
            }
        }
        let listener = listener_res?;
        let local_addr = listener.local_addr()?;
        let actual_port = local_addr.port();

        let _ = self.event_tx.send(GatewayEvent::Started { port: actual_port });

        let graceful = async move {
            let _ = stop_rx.await;
        };

        if let Err(e) = axum::serve(listener, app).with_graceful_shutdown(graceful).await {
            let _ = self.event_tx.send(GatewayEvent::Error(format!("Gateway serve error: {e}")));
            return Err(e.into());
        }

        Ok(())
    }
}

pub async fn run_gateway_manager(
    mut cmd_rx: UnboundedReceiver<GatewayCommand>,
    event_tx: UnboundedSender<GatewayEvent>,
) {
    let mut stop_sender: Option<oneshot::Sender<()>> = None;
    let mut server_task: Option<tokio::task::JoinHandle<()>> = None;

    while let Some(cmd) = cmd_rx.recv().await {
        match cmd {
            GatewayCommand::Start { port, upstream_port } => {
                if let Some(stop_tx) = stop_sender.take() {
                    let _ = stop_tx.send(());
                }
                if let Some(task) = server_task.take() {
                    let _ = task.await;
                }

                let (stop_tx, stop_rx) = oneshot::channel::<()>();
                stop_sender = Some(stop_tx);

                let event_tx_clone = event_tx.clone();
                let config = GatewayConfig {
                    port,
                    upstream_port,
                    ..Default::default()
                };

                server_task = Some(tokio::spawn(async move {
                    let server = GatewayServer::new(config, event_tx_clone.clone());
                    if let Err(e) = server.run(stop_rx).await {
                        let _ = event_tx_clone.send(GatewayEvent::Error(e.to_string()));
                    }
                }));
            }
            GatewayCommand::Stop => {
                if let Some(stop_tx) = stop_sender.take() {
                    let _ = stop_tx.send(());
                }
                if let Some(task) = server_task.take() {
                    let _ = task.await;
                }
                let _ = event_tx.send(GatewayEvent::Stopped);
            }
        }
    }
}
