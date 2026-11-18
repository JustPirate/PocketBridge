use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tracing::{debug, info, warn};
use crate::error::PocketBridgeError;
use crate::protocol::{read_envelope, write_envelope, AgentRole, Envelope, HelloPayload, MessageKind};
use super::adb::AdbTransport;
use super::aoa::{AoaStream, AoaTransport};

/// Identifier for the underlying physical or virtual transport mechanism.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransportKind {
    Aoa,
    Adb,
}

impl std::fmt::Display for TransportKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TransportKind::Aoa => write!(f, "AOA USB Bulk"),
            TransportKind::Adb => write!(f, "ADB Socket Tunnel"),
        }
    }
}

/// Preferred transport selection strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransportPreference {
    /// Automatically attempt high-throughput AOA USB bulk transfer first;
    /// transparently fall back to ADB socket tunnel if AOA is unavailable or permissions are declined.
    #[default]
    Auto,
    /// Enforce direct AOA USB bulk transport only (fails if AOA cannot be established).
    AoaOnly,
    /// Enforce ADB socket tunnel only.
    AdbOnly,
}

/// Unified bidirectional stream abstraction that can operate over either direct AOA USB endpoints
/// or forwarded TCP ADB sockets. Implements `AsyncRead` and `AsyncWrite`.
pub enum TransportStream {
    Aoa(AoaStream),
    Tcp(tokio::net::TcpStream),
}

impl TransportStream {
    pub fn kind(&self) -> TransportKind {
        match self {
            TransportStream::Aoa(_) => TransportKind::Aoa,
            TransportStream::Tcp(_) => TransportKind::Adb,
        }
    }

    pub fn is_aoa(&self) -> bool {
        matches!(self, TransportStream::Aoa(_))
    }

    pub fn is_adb(&self) -> bool {
        matches!(self, TransportStream::Tcp(_))
    }
}

impl AsyncRead for TransportStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            TransportStream::Aoa(s) => Pin::new(s).poll_read(cx, buf),
            TransportStream::Tcp(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for TransportStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            TransportStream::Aoa(s) => Pin::new(s).poll_write(cx, buf),
            TransportStream::Tcp(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            TransportStream::Aoa(s) => Pin::new(s).poll_flush(cx),
            TransportStream::Tcp(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            TransportStream::Aoa(s) => Pin::new(s).poll_shutdown(cx),
            TransportStream::Tcp(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

/// High-level dual-transport manager with automatic fallback between AOA USB and ADB.
#[derive(Debug, Clone)]
pub struct UnifiedTransport {
    adb: AdbTransport,
    aoa: AoaTransport,
    preference: TransportPreference,
}

impl Default for UnifiedTransport {
    fn default() -> Self {
        Self::new(super::adb::DEFAULT_PORT)
    }
}

impl UnifiedTransport {
    pub fn new(port: u16) -> Self {
        Self {
            adb: AdbTransport::new(port),
            aoa: AoaTransport::default(),
            preference: TransportPreference::Auto,
        }
    }

    pub fn with_preference(mut self, preference: TransportPreference) -> Self {
        self.preference = preference;
        self
    }

    pub fn adb(&self) -> &AdbTransport {
        &self.adb
    }

    pub fn aoa(&self) -> &AoaTransport {
        &self.aoa
    }

    pub fn preference(&self) -> TransportPreference {
        self.preference
    }

    /// Establish a connection according to the configured preference with automatic fallback.
    pub async fn connect(&self) -> Result<(TransportStream, TransportKind), PocketBridgeError> {
        match self.preference {
            TransportPreference::AdbOnly => self.connect_adb().await,
            TransportPreference::AoaOnly => self.connect_aoa_strict().await,
            TransportPreference::Auto => {
                debug!("Unified transport: trying direct AOA USB...");
                match self.aoa.connect().await {
                    Ok(aoa_stream) => {
                        info!("Connected via direct Android Open Accessory (AOA 2.0) USB");
                        Ok((TransportStream::Aoa(aoa_stream), TransportKind::Aoa))
                    }
                    Err(e) => {
                        warn!("AOA direct USB transfer not available ({e}). Falling back to ADB socket tunnel...");
                        self.connect_adb().await
                    }
                }
            }
        }
    }

    /// Connect directly via ADB tunnel.
    pub async fn connect_adb(&self) -> Result<(TransportStream, TransportKind), PocketBridgeError> {
        self.adb.setup_forwarding().await?;
        let tcp_stream = self.adb.connect_tcp().await?;
        info!("Connected via ADB socket tunnel (127.0.0.1:{})", self.adb.port());
        Ok((TransportStream::Tcp(tcp_stream), TransportKind::Adb))
    }

    /// Connect strictly via AOA USB.
    pub async fn connect_aoa_strict(&self) -> Result<(TransportStream, TransportKind), PocketBridgeError> {
        let aoa_stream = self.aoa.connect().await?;
        info!("Connected via direct AOA 2.0 USB");
        Ok((TransportStream::Aoa(aoa_stream), TransportKind::Aoa))
    }

    /// Connect and perform HELLO handshake.
    /// In `Auto` mode, if AOA connects at the USB layer but the worker app has not granted accessory
    /// permissions or fails to reply within the timeout, it transparently falls back to the ADB tunnel.
    pub async fn connect_and_handshake(
        &self,
        agent_name: &str,
        agent_version: &str,
        role: AgentRole,
    ) -> Result<(TransportStream, HelloPayload, TransportKind), PocketBridgeError> {
        match self.preference {
            TransportPreference::AdbOnly => {
                let (mut stream, kind) = self.connect_adb().await?;
                let reply = self.handshake_stream(&mut stream, agent_name, agent_version, role, Duration::from_millis(5000)).await?;
                Ok((stream, reply, kind))
            }
            TransportPreference::AoaOnly => {
                let (mut stream, kind) = self.connect_aoa_strict().await?;
                let reply = self.handshake_stream(&mut stream, agent_name, agent_version, role, Duration::from_millis(5000)).await?;
                Ok((stream, reply, kind))
            }
            TransportPreference::Auto => {
                // 1. Try AOA connect
                debug!("Unified transport: attempting AOA handshake...");
                match self.aoa.connect().await {
                    Ok(aoa_stream) => {
                        let mut transport_stream = TransportStream::Aoa(aoa_stream);
                        // Handshake with 2.5s timeout: if user didn't accept permission dialog, fallback to ADB!
                        match self.handshake_stream(
                            &mut transport_stream,
                            agent_name,
                            agent_version,
                            role,
                            Duration::from_millis(2500),
                        ).await {
                            Ok(reply) => {
                                info!("AOA handshake verified with worker: {} (v{})", reply.agent_name, reply.agent_version);
                                return Ok((transport_stream, reply, TransportKind::Aoa));
                            }
                            Err(e) => {
                                warn!("AOA handshake timed out or declined ({e}). Falling back to ADB tunnel...");
                            }
                        }
                    }
                    Err(e) => {
                        warn!("AOA USB device connection failed ({e}). Falling back to ADB tunnel...");
                    }
                }

                // 2. Fall back to ADB tunnel
                let (mut stream, kind) = self.connect_adb().await?;
                let reply = self.handshake_stream(
                    &mut stream,
                    agent_name,
                    agent_version,
                    role,
                    Duration::from_millis(5000),
                ).await?;
                Ok((stream, reply, kind))
            }
        }
    }

    async fn handshake_stream(
        &self,
        stream: &mut TransportStream,
        agent_name: &str,
        agent_version: &str,
        role: AgentRole,
        timeout: Duration,
    ) -> Result<HelloPayload, PocketBridgeError> {
        let handshake_fut = async {
            let hello = Envelope::hello(agent_name, agent_version, role);
            write_envelope(stream, &hello).await?;
            let reply = read_envelope(stream).await?;
            if reply.kind != MessageKind::Hello {
                return Err(PocketBridgeError::UnexpectedMessage {
                    expected: "HELLO".into(),
                    got: format!("{:?}", reply.kind),
                });
            }
            let payload: HelloPayload = serde_json::from_value(reply.payload)?;
            Ok(payload)
        };

        match tokio::time::timeout(timeout, handshake_fut).await {
            Ok(res) => res,
            Err(_) => Err(PocketBridgeError::Timeout(timeout)),
        }
    }
}
