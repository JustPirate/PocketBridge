use std::collections::HashMap;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot, Mutex};
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::auth::{
    handshake_and_authenticate_host, AuthOptions, AuthenticatedSessionInfo, PairedDevicesStore,
};
use crate::error::PocketBridgeError;
use crate::protocol::{
    read_envelope, write_envelope, AgentRole, Envelope, HeartbeatPayload, HelloPayload,
    MessageKind, RpcControlRequestPayload, RpcControlResponsePayload, RpcTunnelClosePayload,
    RpcTunnelDataPayload, RpcTunnelOpenResponsePayload,
};

use super::adb::AdbTransport;
use super::aoa::{AoaStream, AoaTransport};
use super::lan::{LanDiscoveredDevice, LanTransport};

const RPC_TUNNEL_CHUNK_SIZE: usize = 48 * 1024;

/// Identifier for the underlying physical or virtual transport mechanism.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransportKind {
    Aoa,
    Lan,
    Adb,
}

impl std::fmt::Display for TransportKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TransportKind::Aoa => write!(f, "AOA USB Bulk"),
            TransportKind::Lan => write!(f, "LAN Direct TCP"),
            TransportKind::Adb => write!(f, "ADB Socket Tunnel"),
        }
    }
}

/// Preferred transport selection strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransportPreference {
    /// Zero-ADB default: try direct AOA USB bulk transfer first, then guided LAN TCP.
    /// Falls back to ADB only if `adb_fallback` is explicitly enabled on `UnifiedTransport`.
    #[default]
    Auto,
    /// Enforce direct AOA USB bulk transport only (fails if AOA cannot be established).
    AoaOnly,
    /// Enforce guided LAN TCP transport only.
    LanOnly,
    /// Enforce zero-ADB transports only (AOA USB or LAN TCP, never ADB).
    AoaOrLan,
    /// Enforce legacy ADB socket tunnel only.
    AdbOnly,
}

/// Unified bidirectional stream abstraction that can operate over direct AOA USB endpoints,
/// LAN TCP sockets, or forwarded ADB TCP sockets. Implements `AsyncRead` and `AsyncWrite`.
pub enum TransportStream {
    Aoa(AoaStream),
    Lan(tokio::net::TcpStream),
    Tcp(tokio::net::TcpStream),
}

impl std::fmt::Debug for TransportStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TransportStream::Aoa(_) => f.debug_tuple("TransportStream::Aoa").finish(),
            TransportStream::Lan(_) => f.debug_tuple("TransportStream::Lan").finish(),
            TransportStream::Tcp(_) => f.debug_tuple("TransportStream::Tcp").finish(),
        }
    }
}

impl TransportStream {
    pub fn kind(&self) -> TransportKind {
        match self {
            TransportStream::Aoa(_) => TransportKind::Aoa,
            TransportStream::Lan(_) => TransportKind::Lan,
            TransportStream::Tcp(_) => TransportKind::Adb,
        }
    }

    pub fn is_aoa(&self) -> bool {
        matches!(self, TransportStream::Aoa(_))
    }

    pub fn is_lan(&self) -> bool {
        matches!(self, TransportStream::Lan(_))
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
            TransportStream::Lan(s) => Pin::new(s).poll_read(cx, buf),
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
            TransportStream::Lan(s) => Pin::new(s).poll_write(cx, buf),
            TransportStream::Tcp(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            TransportStream::Aoa(s) => Pin::new(s).poll_flush(cx),
            TransportStream::Lan(s) => Pin::new(s).poll_flush(cx),
            TransportStream::Tcp(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            TransportStream::Aoa(s) => Pin::new(s).poll_shutdown(cx),
            TransportStream::Lan(s) => Pin::new(s).poll_shutdown(cx),
            TransportStream::Tcp(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

/// High-level zero-ADB-first transport manager supporting AOA 2.0 USB, LAN TCP,
/// mutual HMAC-SHA256 authentication, and optional explicit legacy ADB fallback.
#[derive(Debug, Clone)]
pub struct UnifiedTransport {
    adb: AdbTransport,
    aoa: AoaTransport,
    lan: Option<LanTransport>,
    preference: TransportPreference,
    adb_fallback: bool,
    require_auth: bool,
    pairing_code: Option<String>,
    paired_store_path: Option<PathBuf>,
    lan_discovery_timeout: Duration,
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
            lan: None,
            preference: TransportPreference::Auto,
            adb_fallback: false,
            require_auth: true,
            pairing_code: None,
            paired_store_path: None,
            lan_discovery_timeout: Duration::from_millis(800),
        }
    }

    pub fn with_preference(mut self, preference: TransportPreference) -> Self {
        self.preference = preference;
        if preference == TransportPreference::AdbOnly {
            self.adb_fallback = true;
        }
        self
    }

    pub fn with_lan_host(mut self, host: impl Into<String>, port: u16) -> Self {
        self.lan = Some(LanTransport::new(host, port));
        self
    }

    pub fn with_adb_fallback(mut self, enabled: bool) -> Self {
        self.adb_fallback = enabled;
        self
    }

    /// Test-only opt-out for unauthenticated mock harnesses; never use in production.
    pub fn with_require_auth(mut self, require_auth: bool) -> Self {
        self.require_auth = require_auth;
        self
    }

    pub fn with_pairing_code(mut self, code: impl Into<String>) -> Self {
        self.pairing_code = Some(code.into());
        self
    }

    pub fn with_paired_store_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.paired_store_path = Some(path.into());
        self
    }

    pub fn with_lan_discovery_timeout(mut self, timeout: Duration) -> Self {
        self.lan_discovery_timeout = timeout;
        self
    }

    pub fn adb(&self) -> &AdbTransport {
        &self.adb
    }

    pub fn aoa(&self) -> &AoaTransport {
        &self.aoa
    }

    pub fn lan(&self) -> Option<&LanTransport> {
        self.lan.as_ref()
    }

    pub fn preference(&self) -> TransportPreference {
        self.preference
    }

    pub fn adb_fallback_enabled(&self) -> bool {
        self.adb_fallback
    }

    pub fn require_auth(&self) -> bool {
        self.require_auth
    }

    fn load_store(&self) -> Result<PairedDevicesStore, PocketBridgeError> {
        match &self.paired_store_path {
            Some(p) => PairedDevicesStore::load(p),
            None => PairedDevicesStore::load_default(),
        }
    }

    /// Establish a raw transport stream according to the configured preference.
    pub async fn connect(&self) -> Result<(TransportStream, TransportKind), PocketBridgeError> {
        match self.preference {
            TransportPreference::AdbOnly => self.connect_adb().await,
            TransportPreference::AoaOnly => self.connect_aoa_strict().await,
            TransportPreference::LanOnly => {
                let (s, _, _) = self.connect_lan().await?;
                Ok((s, TransportKind::Lan))
            }
            TransportPreference::AoaOrLan | TransportPreference::Auto => {
                debug!("Unified transport: trying direct AOA USB...");
                match self.aoa.connect().await {
                    Ok(aoa_stream) => {
                        info!("Connected via direct Android Open Accessory (AOA 2.0) USB");
                        return Ok((TransportStream::Aoa(aoa_stream), TransportKind::Aoa));
                    }
                    Err(e) => {
                        debug!("AOA direct USB transfer not available ({e}). Trying LAN...");
                    }
                }

                match self.connect_lan().await {
                    Ok((lan_stream, _, _)) => {
                        return Ok((lan_stream, TransportKind::Lan));
                    }
                    Err(e) => {
                        debug!("LAN transport not available ({e}).");
                        if self.preference == TransportPreference::AoaOrLan || !self.adb_fallback {
                            return Err(PocketBridgeError::ConnectionFailed(format!(
                                "No PocketBridge worker reachable via AOA USB or LAN ({e})"
                            )));
                        }
                    }
                }

                warn!("AOA and LAN unavailable; falling back to explicit legacy ADB tunnel...");
                self.connect_adb().await
            }
        }
    }

    /// Connect directly via LAN TCP (explicit host or mDNS / paired_devices.json hint).
    pub async fn connect_lan(
        &self,
    ) -> Result<(TransportStream, Option<String>, Option<u16>), PocketBridgeError> {
        if let Some(ref lan) = self.lan {
            let tcp = lan.connect().await?;
            return Ok((
                TransportStream::Lan(tcp),
                lan.host().map(|h| h.to_string()),
                Some(lan.port()),
            ));
        }

        // Try mDNS discovery for `_pocketbridge._tcp.local.`
        if let Ok(found) = LanTransport::discover(self.lan_discovery_timeout).await {
            if let Some(first) = found.into_iter().next() {
                let tcp = LanTransport::connect_host_port(
                    &first.host,
                    first.port,
                    Duration::from_secs(4),
                )
                .await?;
                return Ok((
                    TransportStream::Lan(tcp),
                    Some(first.host),
                    Some(first.port),
                ));
            }
        }

        // Try remembered LAN hints in paired_devices.json
        if let Ok(store) = self.load_store() {
            for rec in store.list_workers() {
                if let Some(ref host) = rec.host_hint {
                    let port = rec.port_hint.unwrap_or(self.adb.port());
                    if let Ok(tcp) =
                        LanTransport::connect_host_port(host, port, Duration::from_secs(2)).await
                    {
                        return Ok((TransportStream::Lan(tcp), Some(host.clone()), Some(port)));
                    }
                }
            }
        }

        Err(PocketBridgeError::ConnectionFailed(
            "No PocketBridge worker discovered on LAN".into(),
        ))
    }

    /// Connect directly via ADB tunnel.
    pub async fn connect_adb(&self) -> Result<(TransportStream, TransportKind), PocketBridgeError> {
        self.adb.setup_forwarding().await?;
        let tcp_stream = self.adb.connect_tcp().await?;
        info!(
            "Connected via ADB socket tunnel (127.0.0.1:{})",
            self.adb.port()
        );
        Ok((TransportStream::Tcp(tcp_stream), TransportKind::Adb))
    }

    /// Connect strictly via AOA USB.
    pub async fn connect_aoa_strict(
        &self,
    ) -> Result<(TransportStream, TransportKind), PocketBridgeError> {
        let aoa_stream = self.aoa.connect().await?;
        info!("Connected via direct AOA 2.0 USB");
        Ok((TransportStream::Aoa(aoa_stream), TransportKind::Aoa))
    }

    /// Connect, perform HELLO + mutual HMAC-SHA256 authentication handshake, and return the
    /// authenticated stream + `HelloPayload` + `TransportKind`.
    ///
    /// Never silently falls back to ADB if AOA or LAN connects and fails authentication
    /// (`AuthRequired` or `AuthenticationFailed`).
    pub async fn connect_and_handshake(
        &self,
        agent_name: &str,
        agent_version: &str,
        role: AgentRole,
    ) -> Result<(TransportStream, HelloPayload, TransportKind), PocketBridgeError> {
        let (stream, auth_info, kind) = self
            .connect_and_authenticate(agent_name, agent_version, role)
            .await?;
        Ok((stream, auth_info.worker_hello, kind))
    }

    /// Connect, perform HELLO + mutual HMAC-SHA256 authentication, and return full auth metadata.
    pub async fn connect_and_authenticate(
        &self,
        agent_name: &str,
        agent_version: &str,
        _role: AgentRole,
    ) -> Result<(TransportStream, AuthenticatedSessionInfo, TransportKind), PocketBridgeError> {
        match self.preference {
            TransportPreference::AdbOnly => {
                let (mut stream, kind) = self.connect_adb().await?;
                let auth_info = self
                    .authenticate_stream(
                        &mut stream,
                        agent_name,
                        agent_version,
                        None,
                        Some(self.adb.port()),
                        Duration::from_millis(5000),
                    )
                    .await?;
                Ok((stream, auth_info, kind))
            }
            TransportPreference::AoaOnly => {
                let (mut stream, kind) = self.connect_aoa_strict().await?;
                let auth_info = self
                    .authenticate_stream(
                        &mut stream,
                        agent_name,
                        agent_version,
                        None,
                        None,
                        Duration::from_millis(5000),
                    )
                    .await?;
                Ok((stream, auth_info, kind))
            }
            TransportPreference::LanOnly => {
                let (mut stream, host_hint, port_hint) = self.connect_lan().await?;
                let auth_info = self
                    .authenticate_stream(
                        &mut stream,
                        agent_name,
                        agent_version,
                        host_hint.as_deref(),
                        port_hint,
                        Duration::from_millis(5000),
                    )
                    .await?;
                Ok((stream, auth_info, TransportKind::Lan))
            }
            TransportPreference::AoaOrLan | TransportPreference::Auto => {
                // 1. Try AOA USB
                debug!("Unified transport: attempting AOA handshake...");
                match self.aoa.connect().await {
                    Ok(aoa_stream) => {
                        let mut stream = TransportStream::Aoa(aoa_stream);
                        match self
                            .authenticate_stream(
                                &mut stream,
                                agent_name,
                                agent_version,
                                None,
                                None,
                                Duration::from_millis(3000),
                            )
                            .await
                        {
                            Ok(auth_info) => {
                                info!(
                                    "AOA authenticated handshake verified with worker: {} (v{})",
                                    auth_info.worker_hello.agent_name,
                                    auth_info.worker_hello.agent_version
                                );
                                return Ok((stream, auth_info, TransportKind::Aoa));
                            }
                            Err(e @ PocketBridgeError::AuthRequired(_))
                            | Err(e @ PocketBridgeError::AuthenticationFailed(_)) => {
                                // Never fall back to ADB/LAN on explicit auth rejection or missing pairing!
                                return Err(e);
                            }
                            Err(e) => {
                                warn!("AOA handshake failed ({e}); trying LAN transport...");
                            }
                        }
                    }
                    Err(e) => {
                        debug!("AOA USB connection unavailable ({e}); trying LAN transport...");
                    }
                }

                // 2. Try LAN TCP
                match self.connect_lan().await {
                    Ok((mut stream, host_hint, port_hint)) => {
                        match self
                            .authenticate_stream(
                                &mut stream,
                                agent_name,
                                agent_version,
                                host_hint.as_deref(),
                                port_hint,
                                Duration::from_millis(5000),
                            )
                            .await
                        {
                            Ok(auth_info) => {
                                info!(
                                    "LAN authenticated handshake verified with worker: {} (v{})",
                                    auth_info.worker_hello.agent_name,
                                    auth_info.worker_hello.agent_version
                                );
                                return Ok((stream, auth_info, TransportKind::Lan));
                            }
                            Err(e @ PocketBridgeError::AuthRequired(_))
                            | Err(e @ PocketBridgeError::AuthenticationFailed(_)) => {
                                return Err(e);
                            }
                            Err(e) => {
                                warn!("LAN handshake failed ({e})");
                                if self.preference == TransportPreference::AoaOrLan
                                    || !self.adb_fallback
                                {
                                    return Err(e);
                                }
                            }
                        }
                    }
                    Err(e) => {
                        if self.preference == TransportPreference::AoaOrLan || !self.adb_fallback {
                            return Err(e);
                        }
                    }
                }

                // 3. Explicit legacy ADB fallback only when enabled
                warn!("Falling back to explicit legacy ADB transport...");
                let (mut stream, kind) = self.connect_adb().await?;
                let auth_info = self
                    .authenticate_stream(
                        &mut stream,
                        agent_name,
                        agent_version,
                        None,
                        Some(self.adb.port()),
                        Duration::from_millis(5000),
                    )
                    .await?;
                Ok((stream, auth_info, kind))
            }
        }
    }

    /// Connect, authenticate, and wrap the stream in a multiplexed `StreamMux`.
    pub async fn connect_multiplexed(
        &self,
        agent_name: &str,
        agent_version: &str,
        role: AgentRole,
    ) -> Result<(Arc<StreamMux>, AuthenticatedSessionInfo, TransportKind), PocketBridgeError> {
        let (stream, auth_info, kind) = self
            .connect_and_authenticate(agent_name, agent_version, role)
            .await?;
        let mux = Arc::new(StreamMux::new(stream));
        Ok((mux, auth_info, kind))
    }

    /// Discover LAN workers via mDNS.
    pub async fn discover_lan(&self) -> Result<Vec<LanDiscoveredDevice>, PocketBridgeError> {
        LanTransport::discover(self.lan_discovery_timeout).await
    }

    async fn authenticate_stream(
        &self,
        stream: &mut TransportStream,
        agent_name: &str,
        agent_version: &str,
        host_hint: Option<&str>,
        port_hint: Option<u16>,
        timeout: Duration,
    ) -> Result<AuthenticatedSessionInfo, PocketBridgeError> {
        let mut store = self.load_store()?;
        let opts = AuthOptions {
            pairing_code: self.pairing_code.as_deref(),
            host_hint,
            port_hint,
            require_auth: self.require_auth,
        };
        match tokio::time::timeout(
            timeout,
            handshake_and_authenticate_host(stream, agent_name, agent_version, &mut store, opts),
        )
        .await
        {
            Ok(res) => res,
            Err(_) => Err(PocketBridgeError::Timeout(timeout)),
        }
    }
}

/// Shared session broker / multiplexer over a single active `TransportStream` (`AoaStream`,
/// LAN `TcpStream`, or ADB `TcpStream`).
///
/// Prevents USB AOA Interface 0 contention by allowing one reader task and one writer task
/// to own the physical pipe while concurrently multiplexing:
/// - Serialized control / heartbeat / job / plugin-sync envelopes
/// - Full-duplex `RPC_TUNNEL_OPEN` / `RPC_TUNNEL_DATA` / `RPC_TUNNEL_CLOSE` channels
pub struct StreamMux {
    kind: TransportKind,
    alive: Arc<AtomicBool>,
    writer_tx: mpsc::Sender<Envelope>,
    control_lock: Arc<Mutex<()>>,
    control_rx: Arc<Mutex<mpsc::UnboundedReceiver<Envelope>>>,
    heartbeat_waiters: Arc<Mutex<Vec<oneshot::Sender<Envelope>>>>,
    rpc_control_waiters: Arc<Mutex<Vec<oneshot::Sender<Envelope>>>>,
    tunnel_open_waiters: Arc<Mutex<HashMap<String, oneshot::Sender<RpcTunnelOpenResponsePayload>>>>,
    active_tunnels: Arc<Mutex<HashMap<String, mpsc::Sender<Vec<u8>>>>>,
    reader_task: tokio::task::JoinHandle<()>,
    writer_task: tokio::task::JoinHandle<()>,
}

impl StreamMux {
    pub fn new(stream: TransportStream) -> Self {
        let kind = stream.kind();
        let (mut reader, mut writer) = tokio::io::split(stream);
        let alive = Arc::new(AtomicBool::new(true));

        let (writer_tx, mut writer_rx) = mpsc::channel::<Envelope>(512);
        let (control_tx, control_rx) = mpsc::unbounded_channel::<Envelope>();

        let heartbeat_waiters: Arc<Mutex<Vec<oneshot::Sender<Envelope>>>> =
            Arc::new(Mutex::new(Vec::new()));
        let rpc_control_waiters: Arc<Mutex<Vec<oneshot::Sender<Envelope>>>> =
            Arc::new(Mutex::new(Vec::new()));
        let tunnel_open_waiters: Arc<
            Mutex<HashMap<String, oneshot::Sender<RpcTunnelOpenResponsePayload>>>,
        > = Arc::new(Mutex::new(HashMap::new()));
        let active_tunnels: Arc<Mutex<HashMap<String, mpsc::Sender<Vec<u8>>>>> =
            Arc::new(Mutex::new(HashMap::new()));

        let alive_w = Arc::clone(&alive);
        let writer_task = tokio::spawn(async move {
            while let Some(env) = writer_rx.recv().await {
                if let Err(e) = write_envelope(&mut writer, &env).await {
                    debug!("StreamMux writer error: {e}");
                    break;
                }
            }
            alive_w.store(false, Ordering::SeqCst);
        });

        let alive_r = Arc::clone(&alive);
        let hb_waiters_r = Arc::clone(&heartbeat_waiters);
        let rpc_waiters_r = Arc::clone(&rpc_control_waiters);
        let open_waiters_r = Arc::clone(&tunnel_open_waiters);
        let tunnels_r = Arc::clone(&active_tunnels);
        let writer_tx_r = writer_tx.clone();

        let reader_task = tokio::spawn(async move {
            loop {
                match read_envelope(&mut reader).await {
                    Ok(env) => match env.kind {
                        MessageKind::RpcTunnelOpen => {
                            if let Ok(resp) =
                                serde_json::from_value::<RpcTunnelOpenResponsePayload>(env.payload)
                            {
                                if let Some(tx) =
                                    open_waiters_r.lock().await.remove(&resp.tunnel_id)
                                {
                                    let _ = tx.send(resp);
                                }
                            }
                        }
                        MessageKind::RpcTunnelData => {
                            if let Ok(data) =
                                serde_json::from_value::<RpcTunnelDataPayload>(env.payload)
                            {
                                if let Ok(bytes) = base64::engine::general_purpose::STANDARD
                                    .decode(data.data_base64.as_bytes())
                                {
                                    let tx_opt =
                                        tunnels_r.lock().await.get(&data.tunnel_id).cloned();
                                    if let Some(tx) = tx_opt {
                                        if tx
                                            .send_timeout(bytes, Duration::from_millis(500))
                                            .await
                                            .is_err()
                                        {
                                            warn!(
                                                "Closing stalled/dead RPC tunnel {}",
                                                data.tunnel_id
                                            );
                                            tunnels_r.lock().await.remove(&data.tunnel_id);
                                            let _ =
                                                writer_tx_r.try_send(Envelope::rpc_tunnel_close(
                                                    &data.tunnel_id,
                                                    Some(
                                                        "tunnel receiver stalled or closed".into(),
                                                    ),
                                                ));
                                        }
                                    }
                                }
                            }
                        }
                        MessageKind::RpcTunnelClose => {
                            if let Ok(close) =
                                serde_json::from_value::<RpcTunnelClosePayload>(env.payload)
                            {
                                tunnels_r.lock().await.remove(&close.tunnel_id);
                            }
                        }
                        MessageKind::Heartbeat => {
                            let mut waiters = hb_waiters_r.lock().await;
                            deliver_to_waiters(&mut waiters, env, &control_tx);
                        }
                        MessageKind::RpcControl => {
                            let mut waiters = rpc_waiters_r.lock().await;
                            deliver_to_waiters(&mut waiters, env, &control_tx);
                        }
                        MessageKind::JobError => {
                            let mut waiters = rpc_waiters_r.lock().await;
                            waiters.retain(|w| !w.is_closed());
                            if !waiters.is_empty() {
                                deliver_to_waiters(&mut waiters, env, &control_tx);
                            } else {
                                let _ = control_tx.send(env);
                            }
                        }
                        _ => {
                            let _ = control_tx.send(env);
                        }
                    },
                    Err(e) => {
                        debug!("StreamMux reader terminated: {e}");
                        break;
                    }
                }
            }
            alive_r.store(false, Ordering::SeqCst);
            tunnels_r.lock().await.clear();
            open_waiters_r.lock().await.clear();
            hb_waiters_r.lock().await.clear();
            rpc_waiters_r.lock().await.clear();
        });

        Self {
            kind,
            alive,
            writer_tx,
            control_lock: Arc::new(Mutex::new(())),
            control_rx: Arc::new(Mutex::new(control_rx)),
            heartbeat_waiters,
            rpc_control_waiters,
            tunnel_open_waiters,
            active_tunnels,
            reader_task,
            writer_task,
        }
    }

    pub fn kind(&self) -> TransportKind {
        self.kind
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    /// Send an envelope through the multiplexed writer.
    pub async fn send_envelope(&self, env: Envelope) -> Result<(), PocketBridgeError> {
        if !self.is_alive() {
            return Err(PocketBridgeError::ConnectionFailed(
                "StreamMux transport connection closed".into(),
            ));
        }
        self.writer_tx.send(env).await.map_err(|_| {
            PocketBridgeError::ConnectionFailed("StreamMux writer channel closed".into())
        })
    }

    /// Send a `HEARTBEAT` and await the worker's `HEARTBEAT` telemetry response.
    pub async fn request_heartbeat(
        &self,
        uptime_ms: u64,
        timeout: Duration,
    ) -> Result<HeartbeatPayload, PocketBridgeError> {
        let (tx, rx) = oneshot::channel();
        {
            let mut waiters = self.heartbeat_waiters.lock().await;
            waiters.retain(|w| !w.is_closed());
            waiters.push(tx);
        }

        let hb = Envelope::heartbeat(HeartbeatPayload {
            uptime_ms,
            cpu_usage_percent: None,
            memory_used_bytes: None,
            memory_total_bytes: None,
            temperature_celsius: None,
            battery_percent: None,
            battery_charging: None,
            thermal_status: None,
        });
        if let Err(e) = self.send_envelope(hb).await {
            drop(rx);
            self.heartbeat_waiters
                .lock()
                .await
                .retain(|w| !w.is_closed());
            return Err(e);
        }

        let reply = tokio::time::timeout(timeout, rx)
            .await
            .map_err(|_| PocketBridgeError::Timeout(timeout))?
            .map_err(|_| {
                PocketBridgeError::ConnectionFailed("StreamMux closed waiting for HEARTBEAT".into())
            })?;

        let payload: HeartbeatPayload = serde_json::from_value(reply.payload)?;
        Ok(payload)
    }

    /// Send an `RPC_CONTROL` request (`start` / `stop` / `status`) and await the worker's response.
    pub async fn rpc_control(
        &self,
        action: &str,
        threads: u32,
        port: u16,
        timeout: Duration,
    ) -> Result<RpcControlResponsePayload, PocketBridgeError> {
        let (tx, rx) = oneshot::channel();
        {
            let mut waiters = self.rpc_control_waiters.lock().await;
            waiters.retain(|w| !w.is_closed());
            waiters.push(tx);
        }

        let req = Envelope::rpc_control_request(RpcControlRequestPayload {
            action: action.to_string(),
            threads,
            port,
        });
        if let Err(e) = self.send_envelope(req).await {
            drop(rx);
            self.rpc_control_waiters
                .lock()
                .await
                .retain(|w| !w.is_closed());
            return Err(e);
        }

        let reply = tokio::time::timeout(timeout, rx)
            .await
            .map_err(|_| PocketBridgeError::Timeout(timeout))?
            .map_err(|_| {
                PocketBridgeError::ConnectionFailed(
                    "StreamMux closed waiting for RPC_CONTROL".into(),
                )
            })?;

        if reply.kind == MessageKind::JobError {
            let err: crate::protocol::JobErrorPayload = serde_json::from_value(reply.payload)?;
            return Err(PocketBridgeError::ConnectionFailed(format!(
                "RPC_CONTROL error: {} ({})",
                err.message, err.error_code
            )));
        }

        let payload: RpcControlResponsePayload = serde_json::from_value(reply.payload)?;
        Ok(payload)
    }

    /// Acquire an exclusive handle to the control/job envelope lane inside `StreamMux`.
    pub async fn acquire_control_channel(&self) -> ControlChannel {
        let guard = Arc::clone(&self.control_lock).lock_owned().await;
        let mut rx_guard = Arc::clone(&self.control_rx).lock_owned().await;
        // Drain any stale unconsumed messages before starting a fresh control transaction
        while rx_guard.try_recv().is_ok() {}
        ControlChannel {
            _guard: guard,
            writer_tx: self.writer_tx.clone(),
            control_rx: rx_guard,
            alive: Arc::clone(&self.alive),
        }
    }

    /// Execute a serialized control/job/plugin-sync exchange on the multiplexed stream.
    /// Guarantees only one control-plane request-response sequence uses `control_rx` at a time,
    /// while `RPC_TUNNEL_*` traffic continues concurrently without blocking.
    pub async fn with_control_channel<F, Fut, T>(&self, f: F) -> Result<T, PocketBridgeError>
    where
        F: FnOnce(ControlChannel) -> Fut,
        Fut: std::future::Future<Output = Result<T, PocketBridgeError>>,
    {
        let ch = self.acquire_control_channel().await;
        f(ch).await
    }

    /// Open a local `127.0.0.1:0` TCP listener (`LocalRpcTunnel`) that bridges raw `ggml-rpc`
    /// TCP connections over this `StreamMux` to the worker's `remote_rpc_port` without ADB.
    pub async fn open_rpc_tunnel(
        self: &Arc<Self>,
        remote_rpc_port: u16,
    ) -> Result<LocalRpcTunnel, PocketBridgeError> {
        LocalRpcTunnel::start(Arc::clone(self), remote_rpc_port).await
    }

    async fn open_tunnel_channel(
        &self,
        tunnel_id: String,
        target_port: u16,
        timeout: Duration,
    ) -> Result<mpsc::Receiver<Vec<u8>>, PocketBridgeError> {
        let (open_tx, open_rx) = oneshot::channel();
        self.tunnel_open_waiters
            .lock()
            .await
            .insert(tunnel_id.clone(), open_tx);

        let (data_tx, data_rx) = mpsc::channel::<Vec<u8>>(256);
        self.active_tunnels
            .lock()
            .await
            .insert(tunnel_id.clone(), data_tx);

        if let Err(e) = self
            .send_envelope(Envelope::rpc_tunnel_open_request(&tunnel_id, target_port))
            .await
        {
            self.tunnel_open_waiters.lock().await.remove(&tunnel_id);
            self.active_tunnels.lock().await.remove(&tunnel_id);
            return Err(e);
        }

        let resp = match tokio::time::timeout(timeout, open_rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => {
                self.active_tunnels.lock().await.remove(&tunnel_id);
                return Err(PocketBridgeError::ConnectionFailed(
                    "Mux closed while opening RPC tunnel".into(),
                ));
            }
            Err(_) => {
                self.tunnel_open_waiters.lock().await.remove(&tunnel_id);
                self.active_tunnels.lock().await.remove(&tunnel_id);
                return Err(PocketBridgeError::Timeout(timeout));
            }
        };

        if !resp.opened {
            self.active_tunnels.lock().await.remove(&tunnel_id);
            return Err(PocketBridgeError::ConnectionFailed(
                resp.error
                    .unwrap_or_else(|| "Worker refused RPC tunnel".into()),
            ));
        }

        Ok(data_rx)
    }

    pub fn shutdown(&self) {
        self.alive.store(false, Ordering::SeqCst);
        self.reader_task.abort();
        self.writer_task.abort();
    }
}

impl Drop for StreamMux {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn deliver_to_waiters(
    waiters: &mut Vec<oneshot::Sender<Envelope>>,
    mut env: Envelope,
    control_tx: &mpsc::UnboundedSender<Envelope>,
) {
    waiters.retain(|w| !w.is_closed());
    while !waiters.is_empty() {
        let tx = waiters.remove(0);
        if tx.is_closed() {
            continue;
        }
        match tx.send(env) {
            Ok(()) => return,
            Err(returned) => {
                env = returned;
            }
        }
    }
    let _ = control_tx.send(env);
}

/// Exclusive handle to the control/job envelope lane inside `StreamMux`.
pub struct ControlChannel {
    _guard: tokio::sync::OwnedMutexGuard<()>,
    writer_tx: mpsc::Sender<Envelope>,
    control_rx: tokio::sync::OwnedMutexGuard<mpsc::UnboundedReceiver<Envelope>>,
    alive: Arc<AtomicBool>,
}

impl ControlChannel {
    pub async fn write(&self, env: Envelope) -> Result<(), PocketBridgeError> {
        if !self.alive.load(Ordering::SeqCst) {
            return Err(PocketBridgeError::ConnectionFailed(
                "ControlChannel closed".into(),
            ));
        }
        self.writer_tx
            .send(env)
            .await
            .map_err(|_| PocketBridgeError::ConnectionFailed("StreamMux writer closed".into()))
    }

    pub async fn read(&mut self) -> Result<Envelope, PocketBridgeError> {
        self.control_rx.recv().await.ok_or_else(|| {
            PocketBridgeError::ConnectionFailed("StreamMux control channel closed".into())
        })
    }
}

/// Local TCP listener (`127.0.0.1:<port>`) bridging raw `ggml-rpc` TCP bytes over
/// `RPC_TUNNEL_OPEN` / `RPC_TUNNEL_DATA` / `RPC_TUNNEL_CLOSE` frames on `StreamMux`.
pub struct LocalRpcTunnel {
    local_port: u16,
    remote_port: u16,
    shutdown_tx: Option<oneshot::Sender<()>>,
    accept_task: tokio::task::JoinHandle<()>,
}

impl LocalRpcTunnel {
    pub async fn start(mux: Arc<StreamMux>, remote_port: u16) -> Result<Self, PocketBridgeError> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let local_port = listener.local_addr()?.port();
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

        let accept_task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    accept_res = listener.accept() => {
                        let (tcp_stream, _) = match accept_res {
                            Ok(pair) => pair,
                            Err(_) => break,
                        };
                        let _ = tcp_stream.set_nodelay(true);
                        let mux_conn = Arc::clone(&mux);
                        tokio::spawn(async move {
                            Self::bridge_connection(mux_conn, tcp_stream, remote_port).await;
                        });
                    }
                }
            }
        });

        info!(
            "LocalRpcTunnel listening on 127.0.0.1:{} -> remote RPC port {}",
            local_port, remote_port
        );

        Ok(Self {
            local_port,
            remote_port,
            shutdown_tx: Some(shutdown_tx),
            accept_task,
        })
    }

    pub fn local_port(&self) -> u16 {
        self.local_port
    }

    pub fn remote_port(&self) -> u16 {
        self.remote_port
    }

    pub fn local_addr(&self) -> String {
        format!("127.0.0.1:{}", self.local_port)
    }

    pub async fn shutdown(mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        self.accept_task.abort();
    }

    async fn bridge_connection(
        mux: Arc<StreamMux>,
        tcp_stream: tokio::net::TcpStream,
        remote_port: u16,
    ) {
        let tunnel_id = Uuid::new_v4().to_string();
        let mut from_remote_rx = match mux
            .open_tunnel_channel(tunnel_id.clone(), remote_port, Duration::from_secs(5))
            .await
        {
            Ok(rx) => rx,
            Err(e) => {
                warn!("Failed to open RPC tunnel {tunnel_id}: {e}");
                return;
            }
        };

        let (mut tcp_read, mut tcp_write) = tokio::io::split(tcp_stream);
        let mux_w = Arc::clone(&mux);
        let tid_w = tunnel_id.clone();

        let mut local_to_mux = tokio::spawn(async move {
            let mut buf = vec![0u8; RPC_TUNNEL_CHUNK_SIZE];
            loop {
                match tcp_read.read(&mut buf).await {
                    Ok(0) => {
                        let _ = mux_w
                            .send_envelope(Envelope::rpc_tunnel_close(
                                &tid_w,
                                Some("local client EOF".into()),
                            ))
                            .await;
                        break;
                    }
                    Ok(n) => {
                        let b64 = base64::engine::general_purpose::STANDARD.encode(&buf[..n]);
                        if mux_w
                            .send_envelope(Envelope::rpc_tunnel_data(&tid_w, b64))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(_) => {
                        let _ = mux_w
                            .send_envelope(Envelope::rpc_tunnel_close(
                                &tid_w,
                                Some("local read error".into()),
                            ))
                            .await;
                        break;
                    }
                }
            }
        });

        let mux_m = Arc::clone(&mux);
        let tid_m = tunnel_id.clone();

        let mut mux_to_local = tokio::spawn(async move {
            let mut write_err = false;
            while let Some(bytes) = from_remote_rx.recv().await {
                if tcp_write.write_all(&bytes).await.is_err() {
                    write_err = true;
                    break;
                }
                if tcp_write.flush().await.is_err() {
                    write_err = true;
                    break;
                }
            }
            if write_err {
                let _ = mux_m
                    .send_envelope(Envelope::rpc_tunnel_close(
                        &tid_m,
                        Some("local write error".into()),
                    ))
                    .await;
            }
            let _ = tcp_write.shutdown().await;
        });

        tokio::select! {
            _ = &mut local_to_mux => {
                mux_to_local.abort();
            },
            _ = &mut mux_to_local => {
                local_to_mux.abort();
            },
        }
        mux.active_tunnels.lock().await.remove(&tunnel_id);
    }
}

impl Drop for LocalRpcTunnel {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        self.accept_task.abort();
    }
}

/// Process-wide session broker holding active `StreamMux` instances by worker ID so
/// concurrent host subsystems share a single AOA Interface 0 / LAN TCP pipe.
#[derive(Default)]
pub struct SessionBroker {
    sessions: Mutex<HashMap<String, Arc<StreamMux>>>,
}

impl SessionBroker {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn get(&self, worker_id: &str) -> Option<Arc<StreamMux>> {
        let mut map = self.sessions.lock().await;
        if let Some(mux) = map.get(worker_id) {
            if mux.is_alive() {
                return Some(Arc::clone(mux));
            }
            map.remove(worker_id);
        }
        None
    }

    pub async fn insert(&self, worker_id: impl Into<String>, mux: Arc<StreamMux>) {
        self.sessions.lock().await.insert(worker_id.into(), mux);
    }

    pub async fn remove(&self, worker_id: &str) -> Option<Arc<StreamMux>> {
        let removed = self.sessions.lock().await.remove(worker_id);
        if let Some(ref mux) = removed {
            mux.shutdown();
        }
        removed
    }

    pub async fn clear(&self) {
        let mut map = self.sessions.lock().await;
        for (_, mux) in map.drain() {
            mux.shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_stream_mux_with_control_channel_async_closure_compiles_and_works() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let env = read_envelope(&mut sock).await.unwrap();
            write_envelope(&mut sock, &Envelope::job_accepted("j-ctl", "a1", 1))
                .await
                .unwrap();
            env.kind
        });

        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let mux = StreamMux::new(TransportStream::Lan(tcp));
        let reply = mux
            .with_control_channel(|mut ch| async move {
                ch.write(Envelope::job_started("j-ctl", 1)).await?;
                ch.read().await
            })
            .await
            .unwrap();

        assert_eq!(reply.kind, MessageKind::JobAccepted);
        assert_eq!(srv.await.unwrap(), MessageKind::JobStarted);
    }

    #[tokio::test]
    async fn test_stream_mux_routes_job_error_to_rpc_control_and_survives_stalled_tunnel() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            // 1. Respond to RPC_CONTROL with JobError
            let env1 = read_envelope(&mut sock).await.unwrap();
            assert_eq!(env1.kind, MessageKind::RpcControl);
            write_envelope(
                &mut sock,
                &Envelope::job_error("", "RPC_UNAVAILABLE", "ggml-rpc missing"),
            )
            .await
            .unwrap();

            // 2. Accept tunnel open, flood >256 chunks without consumer draining, then answer heartbeat
            let env2 = read_envelope(&mut sock).await.unwrap();
            assert_eq!(env2.kind, MessageKind::RpcTunnelOpen);
            let open_req: crate::protocol::RpcTunnelOpenRequestPayload =
                serde_json::from_value(env2.payload).unwrap();
            write_envelope(
                &mut sock,
                &Envelope::rpc_tunnel_open_response(open_req.tunnel_id.clone(), true, None),
            )
            .await
            .unwrap();

            let b64 = base64::engine::general_purpose::STANDARD.encode(b"xxxx");
            for _ in 0..270 {
                if write_envelope(
                    &mut sock,
                    &Envelope::rpc_tunnel_data(&open_req.tunnel_id, b64.clone()),
                )
                .await
                .is_err()
                {
                    break;
                }
            }

            while let Ok(env) = read_envelope(&mut sock).await {
                if env.kind == MessageKind::Heartbeat {
                    write_envelope(
                        &mut sock,
                        &Envelope::heartbeat(HeartbeatPayload {
                            uptime_ms: 99,
                            cpu_usage_percent: None,
                            memory_used_bytes: None,
                            memory_total_bytes: None,
                            temperature_celsius: None,
                            battery_percent: Some(77),
                            battery_charging: None,
                            thermal_status: None,
                        }),
                    )
                    .await
                    .unwrap();
                    break;
                }
            }
        });

        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let mux = StreamMux::new(TransportStream::Lan(tcp));

        // 1. JobError must immediately wake rpc_control
        let err = mux
            .rpc_control("start", 4, 50052, Duration::from_secs(2))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("RPC_UNAVAILABLE"));

        // 2. Open a tunnel and deliberately hold _rx without reading it (stalled consumer)
        let _rx = mux
            .open_tunnel_channel("stalled-t1".into(), 50052, Duration::from_secs(2))
            .await
            .unwrap();
        // Wait for the server to flood >256 frames and trigger stalled tunnel eviction
        let hb = mux
            .request_heartbeat(1, Duration::from_secs(3))
            .await
            .expect("Heartbeat must not wedge when a single tunnel consumer stalls");
        assert_eq!(hb.battery_percent, Some(77));

        mux.shutdown();
        let _ = srv.await;
    }
}
