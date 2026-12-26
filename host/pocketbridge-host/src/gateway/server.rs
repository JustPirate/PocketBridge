use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;

use crate::gateway::handlers::{handle_chat, handle_generate};
use crate::gateway::proxy::handle_unintercepted_or_proxy;
use crate::gateway::types::{GatewayCommand, GatewayConfig, GatewayEvent, GatewayState};

pub struct GatewayServer {
    pub config: GatewayConfig,
    pub event_tx: UnboundedSender<GatewayEvent>,
    pub http_client: reqwest::Client,
    pub conflict_fallback: bool,
}

impl GatewayServer {
    pub fn new(config: GatewayConfig, event_tx: UnboundedSender<GatewayEvent>) -> Self {
        Self {
            config,
            event_tx,
            http_client: reqwest::Client::builder().build().unwrap_or_default(),
            conflict_fallback: false,
        }
    }

    pub fn with_conflict_fallback(mut self, enabled: bool) -> Self {
        self.conflict_fallback = enabled;
        self
    }

    pub fn create_router(state: Arc<GatewayState>) -> axum::Router {
        axum::Router::new()
            .route("/api/generate", axum::routing::post(handle_generate))
            .route("/api/chat", axum::routing::post(handle_chat))
            .fallback(handle_unintercepted_or_proxy)
            .with_state(state)
    }

    async fn probe_existing_ollama(&self) -> bool {
        let probe_client = reqwest::Client::builder()
            .timeout(Duration::from_millis(500))
            .build()
            .unwrap_or_else(|_| self.http_client.clone());
        match probe_client
            .get("http://127.0.0.1:11434/api/version")
            .send()
            .await
        {
            Ok(resp) => resp.status().is_success(),
            Err(_) => false,
        }
    }

    pub async fn run(mut self, stop_rx: oneshot::Receiver<()>) -> anyhow::Result<()> {
        let addr = format!("{}:{}", self.config.bind_addr, self.config.port);
        let mut listener_res = tokio::net::TcpListener::bind(&addr).await;
        if let Err(ref e) = listener_res {
            if !(self.conflict_fallback
                && self.config.port == 11434
                && e.kind() == std::io::ErrorKind::AddrInUse)
            {
                for _ in 0..15 {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    listener_res = tokio::net::TcpListener::bind(&addr).await;
                    if listener_res.is_ok() {
                        break;
                    }
                }
            }
        }

        let listener = match listener_res {
            Ok(l) => l,
            Err(e)
                if self.conflict_fallback
                    && self.config.port == 11434
                    && e.kind() == std::io::ErrorKind::AddrInUse =>
            {
                let ollama_alive = self.probe_existing_ollama().await;
                let resolved_upstream = if ollama_alive {
                    self.config.upstream_port.or(Some(11434))
                } else {
                    self.config.upstream_port
                };

                let mut bound_listener = None;
                let mut bound_port = 0u16;
                for candidate in 11435..=11444 {
                    let cand_addr = format!("{}:{}", self.config.bind_addr, candidate);
                    if let Ok(l) = tokio::net::TcpListener::bind(&cand_addr).await {
                        bound_port = candidate;
                        bound_listener = Some(l);
                        break;
                    }
                }

                let l = bound_listener.ok_or_else(|| {
                    anyhow::anyhow!(
                        "Port 11434 is already in use and no fallback port in 11435..=11444 is available"
                    )
                })?;

                self.config.port = bound_port;
                self.config.upstream_port = resolved_upstream;
                let _ = self.event_tx.send(GatewayEvent::PortConflictResolved {
                    requested_port: 11434,
                    active_port: bound_port,
                    upstream_port: resolved_upstream,
                });
                l
            }
            Err(e) => return Err(anyhow::anyhow!("Failed to bind gateway on {addr}: {e}")),
        };

        let local_addr = listener.local_addr()?;
        let actual_port = local_addr.port();

        let state = Arc::new(GatewayState {
            config: self.config.clone(),
            event_tx: self.event_tx.clone(),
            http_client: self.http_client,
        });
        let app = Self::create_router(state);

        let _ = self
            .event_tx
            .send(GatewayEvent::Started { port: actual_port });

        let graceful = async move {
            let _ = stop_rx.await;
        };

        if let Err(e) = axum::serve(listener, app)
            .with_graceful_shutdown(graceful)
            .await
        {
            let _ = self
                .event_tx
                .send(GatewayEvent::Error(format!("Gateway serve error: {e}")));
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
            GatewayCommand::Start {
                port,
                upstream_port,
            } => {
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
                let enable_conflict_fallback = port == 11434;

                server_task = Some(tokio::spawn(async move {
                    let server = GatewayServer::new(config, event_tx_clone.clone())
                        .with_conflict_fallback(enable_conflict_fallback);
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
