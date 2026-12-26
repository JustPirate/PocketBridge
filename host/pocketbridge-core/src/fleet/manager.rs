use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::process::Command;
use tracing::{debug, error, info, warn};

use crate::auth::PairedDevicesStore;
use crate::error::PocketBridgeError;
use crate::profiler::DeviceProfile;
use crate::protocol::AgentRole;
use crate::transport::{
    LanTransport, SessionBroker, StreamMux, TransportKind, TransportPreference, UnifiedTransport,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NodeStatus {
    Online,
    Offline,
    Quarantined,
    Unhealthy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeIdentity {
    pub serial: String,
    pub is_quarantined: bool,
    pub quarantine_reason: Option<String>,
    pub status: NodeStatus,
}

impl NodeIdentity {
    pub fn new_online(serial: String) -> Self {
        Self {
            serial,
            is_quarantined: false,
            quarantine_reason: None,
            status: NodeStatus::Online,
        }
    }

    pub fn new_quarantined(serial: String, reason: String) -> Self {
        Self {
            serial,
            is_quarantined: true,
            quarantine_reason: Some(reason),
            status: NodeStatus::Quarantined,
        }
    }

    pub fn new_offline(serial: String) -> Self {
        Self {
            serial,
            is_quarantined: false,
            quarantine_reason: None,
            status: NodeStatus::Offline,
        }
    }

    pub fn new_unhealthy(serial: String, reason: Option<String>) -> Self {
        Self {
            serial,
            is_quarantined: false,
            quarantine_reason: reason,
            status: NodeStatus::Unhealthy,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkerNodeState {
    Connected,
    Busy,
    Disconnected,
    Failed,
    Quarantined,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerSession {
    pub session_id: String,
    pub forwarded_port: u16,
    pub connected_at_unix_ms: u64,
}

impl WorkerSession {
    pub fn new(forwarded_port: u16) -> Self {
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        Self {
            session_id: uuid::Uuid::new_v4().to_string(),
            forwarded_port,
            connected_at_unix_ms: now_ms,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkerKind {
    LocalCpu { cpu_cores: usize, cpu_model: String },
    RemoteAdb { adb_id: String, forwarded_port: u16 },
}

impl WorkerKind {
    pub fn is_local(&self) -> bool {
        matches!(self, WorkerKind::LocalCpu { .. })
    }

    pub fn is_remote(&self) -> bool {
        matches!(self, WorkerKind::RemoteAdb { .. })
    }

    pub fn forwarded_port(&self) -> Option<u16> {
        match self {
            WorkerKind::LocalCpu { .. } => None,
            WorkerKind::RemoteAdb { forwarded_port, .. } => Some(*forwarded_port),
        }
    }
}

pub const DEFAULT_HOST_SERIAL: &str = "HOST_LOCAL_CPU";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerNode {
    pub identity: NodeIdentity,
    pub serial: String,
    pub port: u16,
    pub kind: WorkerKind,
    pub state: WorkerNodeState,
    pub session: Option<WorkerSession>,
    pub profile: Option<DeviceProfile>,
    pub completed_chunks: u32,
    pub failed_chunks: u32,
    pub adb_id: Option<String>,
}

impl WorkerNode {
    pub fn new(serial: String, port: u16) -> Self {
        Self::with_identity(NodeIdentity::new_online(serial), port)
    }

    pub fn with_identity(identity: NodeIdentity, port: u16) -> Self {
        let serial = identity.serial.clone();
        let state = if identity.is_quarantined {
            WorkerNodeState::Quarantined
        } else if identity.status == NodeStatus::Offline {
            WorkerNodeState::Disconnected
        } else if identity.status == NodeStatus::Unhealthy {
            WorkerNodeState::Failed
        } else {
            WorkerNodeState::Connected
        };
        let session = if state == WorkerNodeState::Connected {
            Some(WorkerSession::new(port))
        } else {
            None
        };
        Self {
            identity,
            serial: serial.clone(),
            port,
            kind: WorkerKind::RemoteAdb {
                adb_id: serial,
                forwarded_port: port,
            },
            state,
            session,
            profile: None,
            completed_chunks: 0,
            failed_chunks: 0,
            adb_id: None,
        }
    }

    pub fn new_local(
        serial: Option<String>,
        cpu_cores: usize,
        cpu_model: String,
        profile: Option<DeviceProfile>,
    ) -> Self {
        let serial = serial.unwrap_or_else(|| DEFAULT_HOST_SERIAL.to_string());
        let identity = NodeIdentity::new_online(serial.clone());
        Self {
            identity,
            serial,
            port: 0,
            kind: WorkerKind::LocalCpu {
                cpu_cores,
                cpu_model,
            },
            state: WorkerNodeState::Connected,
            session: Some(WorkerSession::new(0)),
            profile,
            completed_chunks: 0,
            failed_chunks: 0,
            adb_id: None,
        }
    }

    pub fn is_local(&self) -> bool {
        self.kind.is_local()
    }

    pub fn is_remote(&self) -> bool {
        self.kind.is_remote()
    }

    pub fn cpu_cores(&self) -> usize {
        match &self.kind {
            WorkerKind::LocalCpu { cpu_cores, .. } => *cpu_cores,
            WorkerKind::RemoteAdb { .. } => self
                .profile
                .as_ref()
                .map(|p| p.cpu_cores as usize)
                .unwrap_or(1),
        }
    }
}

pub struct FleetManager {
    pub base_port: u16,
    pub nodes: Vec<WorkerNode>,
    adb_fallback: bool,
    pairing_code: Option<String>,
    paired_store_path: Option<std::path::PathBuf>,
    broker: Arc<SessionBroker>,
    node_transports: HashMap<String, TransportKind>,
}

impl Default for FleetManager {
    fn default() -> Self {
        Self::new(9876)
    }
}

impl FleetManager {
    pub fn new(base_port: u16) -> Self {
        Self {
            base_port,
            nodes: Vec::new(),
            adb_fallback: false,
            pairing_code: None,
            paired_store_path: None,
            broker: Arc::new(SessionBroker::new()),
            node_transports: HashMap::new(),
        }
    }

    pub fn with_adb_fallback(mut self, enabled: bool) -> Self {
        self.adb_fallback = enabled;
        self
    }

    pub fn with_paired_store_path(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.paired_store_path = Some(path.into());
        self
    }

    pub fn with_pairing_code(mut self, code: impl Into<String>) -> Self {
        self.pairing_code = Some(code.into());
        self
    }

    pub fn session_broker(&self) -> &Arc<SessionBroker> {
        &self.broker
    }

    pub fn node_transport_kind(&self, serial: &str) -> Option<TransportKind> {
        self.node_transports.get(serial).copied()
    }

    pub fn add_node(&mut self, serial: String, port: u16) {
        if let Some(existing) = self.nodes.iter_mut().find(|n| n.serial == serial) {
            existing.port = port;
            existing.session = Some(WorkerSession::new(port));
            existing.state = WorkerNodeState::Connected;
            existing.identity.status = NodeStatus::Online;
            existing.identity.is_quarantined = false;
            existing.identity.quarantine_reason = None;
        } else {
            let node = WorkerNode::new(serial, port);
            self.nodes.push(node);
        }
    }

    pub fn add_node_with_identity(&mut self, identity: NodeIdentity, port: u16) {
        let serial = identity.serial.clone();
        if let Some(existing) = self.nodes.iter_mut().find(|n| n.serial == serial) {
            existing.identity = identity.clone();
            existing.port = port;
            if identity.is_quarantined {
                existing.session = None;
                existing.state = WorkerNodeState::Quarantined;
            } else if identity.status == NodeStatus::Offline {
                existing.session = None;
                existing.state = WorkerNodeState::Disconnected;
            } else if identity.status == NodeStatus::Unhealthy {
                existing.session = None;
                existing.state = WorkerNodeState::Failed;
            } else {
                existing.session = Some(WorkerSession::new(port));
                existing.state = WorkerNodeState::Connected;
            }
        } else {
            let node = WorkerNode::with_identity(identity, port);
            self.nodes.push(node);
        }
    }

    /// Asynchronously registers or refreshes the host machine CPU as a local compute worker.
    /// Gathers host profile (CPU model, thread count, RAM) via `collect_host_profile()`.
    pub async fn register_local_node(
        &mut self,
        custom_serial: Option<&str>,
    ) -> Result<String, PocketBridgeError> {
        let serial = custom_serial.unwrap_or(DEFAULT_HOST_SERIAL).to_string();
        let profile = crate::profiler::collect_host_profile().await.ok();

        let (cores, model) = if let Some(ref p) = profile {
            (p.cpu_cores as usize, p.cpu_model.clone())
        } else {
            let cores = std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4);
            (cores, "Local Host CPU".to_string())
        };

        self.upsert_local_node(serial.clone(), cores, model, profile);
        info!("Registered local host CPU node '{serial}' with {cores} cores");
        Ok(serial)
    }

    /// Synchronous helper to register a local CPU node (ideal for unit tests).
    pub fn register_local_node_sync(
        &mut self,
        custom_serial: Option<&str>,
        cpu_cores: usize,
        cpu_model: String,
    ) -> String {
        let serial = custom_serial.unwrap_or(DEFAULT_HOST_SERIAL).to_string();
        self.upsert_local_node(serial.clone(), cpu_cores, cpu_model, None);
        serial
    }

    /// Convenience helper to register local host CPU with detected cores.
    pub fn add_local_node(&mut self, serial: &str) -> String {
        let cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        self.register_local_node_sync(Some(serial), cores, "Local Host CPU".to_string())
    }

    /// Internal upsert ensuring idempotency: updates existing node without duplicating.
    fn upsert_local_node(
        &mut self,
        serial: String,
        cpu_cores: usize,
        cpu_model: String,
        profile: Option<DeviceProfile>,
    ) {
        if let Some(existing) = self.nodes.iter_mut().find(|n| n.serial == serial) {
            existing.kind = WorkerKind::LocalCpu {
                cpu_cores,
                cpu_model,
            };
            existing.port = 0;
            existing.state = WorkerNodeState::Connected;
            existing.identity.status = NodeStatus::Online;
            existing.identity.is_quarantined = false;
            existing.identity.quarantine_reason = None;
            existing.session = Some(WorkerSession::new(0));
            existing.profile = profile;
        } else {
            let node = WorkerNode::new_local(Some(serial), cpu_cores, cpu_model, profile);
            self.nodes.push(node);
        }
    }

    pub fn active_nodes(&self) -> Vec<&WorkerNode> {
        self.nodes
            .iter()
            .filter(|n| {
                !n.identity.is_quarantined
                    && n.identity.status == NodeStatus::Online
                    && (n.state == WorkerNodeState::Connected || n.state == WorkerNodeState::Busy)
            })
            .collect()
    }

    /// Returns only active remote ADB worker nodes.
    pub fn active_remote_nodes(&self) -> Vec<&WorkerNode> {
        self.active_nodes()
            .into_iter()
            .filter(|n| n.is_remote())
            .collect()
    }

    /// Returns only active local CPU worker nodes.
    pub fn active_local_nodes(&self) -> Vec<&WorkerNode> {
        self.active_nodes()
            .into_iter()
            .filter(|n| n.is_local())
            .collect()
    }

    /// Checks if at least one active local CPU worker is registered.
    pub fn has_local_node(&self) -> bool {
        self.active_nodes().iter().any(|n| n.is_local())
    }

    /// Retrieves the primary local CPU node if active.
    pub fn local_node(&self) -> Option<&WorkerNode> {
        self.active_nodes().into_iter().find(|n| n.is_local())
    }

    pub fn quarantined_nodes(&self) -> Vec<&WorkerNode> {
        self.nodes
            .iter()
            .filter(|n| n.identity.is_quarantined || n.identity.status == NodeStatus::Quarantined)
            .collect()
    }

    pub fn offline_nodes(&self) -> Vec<&WorkerNode> {
        self.nodes
            .iter()
            .filter(|n| n.identity.status == NodeStatus::Offline)
            .collect()
    }

    pub fn get_node(&self, serial: &str) -> Option<&WorkerNode> {
        self.nodes.iter().find(|n| n.serial == serial)
    }

    pub fn get_node_mut(&mut self, serial: &str) -> Option<&mut WorkerNode> {
        self.nodes.iter_mut().find(|n| n.serial == serial)
    }

    pub fn quarantine_node(&mut self, serial: &str, reason: &str) {
        if let Some(node) = self.nodes.iter_mut().find(|n| n.serial == serial) {
            node.identity.is_quarantined = true;
            node.identity.quarantine_reason = Some(reason.to_string());
            node.identity.status = NodeStatus::Quarantined;
            node.state = WorkerNodeState::Quarantined;
            node.session = None;
        } else {
            let identity = NodeIdentity::new_quarantined(serial.to_string(), reason.to_string());
            let node = WorkerNode::with_identity(identity, 0);
            self.nodes.push(node);
        }
    }

    pub fn mark_state(&mut self, serial: &str, state: WorkerNodeState) {
        if let Some(node) = self.nodes.iter_mut().find(|n| n.serial == serial) {
            node.state = state;
            match state {
                WorkerNodeState::Connected | WorkerNodeState::Busy => {
                    node.identity.status = NodeStatus::Online;
                }
                WorkerNodeState::Disconnected => {
                    node.identity.status = NodeStatus::Offline;
                }
                WorkerNodeState::Failed => {
                    node.identity.status = NodeStatus::Unhealthy;
                }
                WorkerNodeState::Quarantined => {
                    node.identity.status = NodeStatus::Quarantined;
                    node.identity.is_quarantined = true;
                }
            }
        }
    }

    pub fn record_success(&mut self, serial: &str) {
        if let Some(node) = self.nodes.iter_mut().find(|n| n.serial == serial) {
            node.completed_chunks += 1;
            node.state = WorkerNodeState::Connected;
            node.identity.status = NodeStatus::Online;
        }
    }

    pub fn record_failure(&mut self, serial: &str) {
        if let Some(node) = self.nodes.iter_mut().find(|n| n.serial == serial) {
            node.failed_chunks += 1;
            node.state = WorkerNodeState::Failed;
            node.identity.status = NodeStatus::Unhealthy;
        }
    }

    /// Invalidate residual session for a node (setting session to None) and mark as disconnected.
    pub fn invalidate_session(&mut self, serial: &str) -> Option<WorkerSession> {
        if let Some(node) = self.nodes.iter_mut().find(|n| n.serial == serial) {
            let old_session = node.session.take();
            node.state = WorkerNodeState::Disconnected;
            node.identity.status = NodeStatus::Offline;
            old_session
        } else {
            None
        }
    }

    /// Reconnection session transition: invalidates residual session handle, updates port,
    /// and establishes a fresh session. Returns (old_session_if_any, new_session).
    pub fn apply_reconnect_session(
        &mut self,
        serial: &str,
        new_port: u16,
    ) -> (Option<WorkerSession>, WorkerSession) {
        let fresh_session = WorkerSession::new(new_port);
        let old_session = if let Some(node) = self.nodes.iter_mut().find(|n| n.serial == serial) {
            let prev = node.session.take();
            node.port = new_port;
            node.session = Some(fresh_session.clone());
            node.state = WorkerNodeState::Connected;
            node.identity.status = NodeStatus::Online;
            node.identity.is_quarantined = false;
            node.identity.quarantine_reason = None;
            prev
        } else {
            let identity = NodeIdentity::new_online(serial.to_string());
            let mut node = WorkerNode::with_identity(identity, new_port);
            node.session = Some(fresh_session.clone());
            self.nodes.push(node);
            None
        };
        (old_session, fresh_session)
    }

    /// Dynamically allocate a free, collision-free TCP port on 127.0.0.1.
    /// Checks:
    /// 1. Against all active worker ports in `self.nodes`.
    /// 2. Against extra excluded ports (e.g. active ADB forwards).
    /// 3. Binds to the candidate port via `std::net::TcpListener::bind(("127.0.0.1", port))`.
    pub fn allocate_free_port_excluding(
        &self,
        start_port: u16,
        extra_excluded: &HashSet<u16>,
    ) -> Result<u16, PocketBridgeError> {
        let mut active_allocated_ports: HashSet<u16> = self
            .nodes
            .iter()
            .filter(|n| {
                n.is_remote()
                    && n.port > 0
                    && n.state != WorkerNodeState::Disconnected
                    && n.state != WorkerNodeState::Quarantined
                    && !n.identity.is_quarantined
            })
            .map(|n| n.port)
            .collect();

        for n in &self.nodes {
            if n.is_remote() {
                if let Some(ref session) = n.session {
                    if session.forwarded_port > 0 {
                        active_allocated_ports.insert(session.forwarded_port);
                    }
                }
            }
        }

        active_allocated_ports.extend(extra_excluded.iter().copied());

        let max_port = start_port.saturating_add(2000);
        for candidate in start_port..max_port {
            if active_allocated_ports.contains(&candidate) {
                continue;
            }

            match std::net::TcpListener::bind(("127.0.0.1", candidate)) {
                Ok(listener) => {
                    drop(listener);
                    return Ok(candidate);
                }
                Err(_) => {
                    continue;
                }
            }
        }

        Err(PocketBridgeError::FleetError(format!(
            "Failed to allocate free collision-free port in range {start_port}..{max_port}"
        )))
    }

    /// Dynamically allocate a collision-free port starting from `start_port`.
    pub fn allocate_free_port(&self, start_port: u16) -> Result<u16, PocketBridgeError> {
        self.allocate_free_port_excluding(start_port, &HashSet::new())
    }

    /// Resolve immutable hardware serial for an ADB device.
    /// Queries `ro.serialno` first, then falls back to `ro.boot.serialno`.
    /// Returns error if unresolvable, empty, or unknown.
    pub async fn resolve_hardware_serial(adb_id: &str) -> Result<String, PocketBridgeError> {
        let out = Command::new("adb")
            .args(["-s", adb_id, "shell", "getprop", "ro.serialno"])
            .output()
            .await
            .map_err(|e| {
                PocketBridgeError::AdbError(format!("Failed to execute adb getprop: {e}"))
            })?;

        if out.status.success() {
            let serial = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !serial.is_empty() && serial != "unknown" {
                return Ok(serial);
            }
        }

        // Fallback to ro.boot.serialno
        let boot_out = Command::new("adb")
            .args(["-s", adb_id, "shell", "getprop", "ro.boot.serialno"])
            .output()
            .await
            .map_err(|e| {
                PocketBridgeError::AdbError(format!("Failed to execute adb getprop: {e}"))
            })?;

        if boot_out.status.success() {
            let serial = String::from_utf8_lossy(&boot_out.stdout).trim().to_string();
            if !serial.is_empty() && serial != "unknown" {
                return Ok(serial);
            }
        }

        Err(PocketBridgeError::AdbError(format!(
            "Unable to resolve immutable hardware serial for device '{adb_id}'"
        )))
    }

    /// Query active ADB forwards from `adb forward --list`.
    pub async fn query_active_adb_forwards() -> Result<Vec<(String, u16, u16)>, PocketBridgeError> {
        let out = match Command::new("adb")
            .args(["forward", "--list"])
            .output()
            .await
        {
            Ok(o) => o,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                warn!("ADB binary not found on PATH; 0 active forwards");
                return Ok(Vec::new());
            }
            Err(e) => {
                return Err(PocketBridgeError::AdbError(format!(
                    "Failed to execute adb forward --list: {e}"
                )));
            }
        };

        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            return Err(PocketBridgeError::AdbError(format!(
                "adb forward --list failed: {stderr}"
            )));
        }

        let stdout = String::from_utf8_lossy(&out.stdout);
        let mut forwards = Vec::new();
        for line in stdout.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 3 {
                let serial = parts[0].to_string();
                let local = parts[1]
                    .strip_prefix("tcp:")
                    .and_then(|p| p.parse::<u16>().ok());
                let remote = parts[2]
                    .strip_prefix("tcp:")
                    .and_then(|p| p.parse::<u16>().ok());
                if let (Some(l), Some(r)) = (local, remote) {
                    forwards.push((serial, l, r));
                }
            }
        }
        Ok(forwards)
    }

    /// Set up ADB port forwarding for a device.
    pub async fn setup_forward(
        target_id: &str,
        local_port: u16,
        remote_port: u16,
    ) -> Result<(), PocketBridgeError> {
        let output = Command::new("adb")
            .args([
                "-s",
                target_id,
                "forward",
                &format!("tcp:{local_port}"),
                &format!("tcp:{remote_port}"),
            ])
            .output()
            .await
            .map_err(|e| {
                PocketBridgeError::AdbError(format!("Failed to execute adb forward: {e}"))
            })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(PocketBridgeError::AdbError(format!(
                "adb forward failed for {target_id} ({local_port} -> {remote_port}): {stderr}"
            )));
        }
        Ok(())
    }

    /// Remove an ADB port forward for a device.
    pub async fn remove_forward(target_id: &str, port: u16) -> Result<(), PocketBridgeError> {
        let output = Command::new("adb")
            .args([
                "-s",
                target_id,
                "forward",
                "--remove",
                &format!("tcp:{port}"),
            ])
            .output()
            .await
            .map_err(|e| {
                PocketBridgeError::AdbError(format!("Failed to remove adb forward: {e}"))
            })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            debug!("adb forward --remove notice for {target_id}:{port}: {stderr}");
        }
        Ok(())
    }

    /// Reconnect a known or new worker node:
    /// Invalidates residual session, removes stale forward, allocates collision-free port,
    /// sets up forward, and establishes fresh WorkerSession.
    pub async fn reconnect_node(
        &mut self,
        serial: &str,
        remote_port: u16,
    ) -> Result<u16, PocketBridgeError> {
        let (old_port, target_id) =
            if let Some(node) = self.nodes.iter().find(|n| n.serial == serial) {
                if node.is_local() {
                    return Err(PocketBridgeError::FleetError(format!(
                        "Cannot reconnect local CPU worker '{serial}' via ADB forward"
                    )));
                }
                let p = node
                    .session
                    .as_ref()
                    .map(|s| s.forwarded_port)
                    .unwrap_or(node.port);
                let tid = node.adb_id.clone().unwrap_or_else(|| node.serial.clone());
                (p, tid)
            } else {
                return Err(PocketBridgeError::FleetError(format!(
                    "Node '{serial}' not found in fleet for reconnect"
                )));
            };

        // Remove stale port forward
        if old_port > 0 {
            let _ = Self::remove_forward(&target_id, old_port).await;
        }

        // Query active forwards to avoid collisions
        let active_forwards = Self::query_active_adb_forwards().await.unwrap_or_default();
        let excluded: HashSet<u16> = active_forwards.into_iter().map(|(_, l, _)| l).collect();

        // Allocate fresh collision-free port
        let new_port = self.allocate_free_port_excluding(self.base_port, &excluded)?;

        // Set up ADB forward
        Self::setup_forward(&target_id, new_port, remote_port).await?;

        // Apply clean reconnect session
        self.apply_reconnect_session(serial, new_port);

        info!("Reconnected node {serial} on fresh collision-free port {new_port}");
        Ok(new_port)
    }

    /// Tear down a specific worker node session:
    /// Invalidates session, marks state Disconnected, and removes ADB forward.
    pub async fn teardown_node_session(&mut self, serial: &str) -> Result<(), PocketBridgeError> {
        let (port_to_remove, target_id, is_remote) =
            if let Some(node) = self.nodes.iter_mut().find(|n| n.serial == serial) {
                let is_rem = node.is_remote();
                let port = node
                    .session
                    .as_ref()
                    .map(|s| s.forwarded_port)
                    .unwrap_or(node.port);
                let tid = node.adb_id.clone().unwrap_or_else(|| node.serial.clone());
                node.session = None;
                node.state = WorkerNodeState::Disconnected;
                node.identity.status = NodeStatus::Offline;
                (port, tid, is_rem)
            } else {
                return Err(PocketBridgeError::FleetError(format!(
                    "Node '{serial}' not found in fleet"
                )));
            };

        let transport_kind = self.node_transports.get(serial).copied();
        if is_remote {
            let _ = self.broker.remove(serial).await;
            if port_to_remove > 0 && matches!(transport_kind, None | Some(TransportKind::Adb)) {
                Self::remove_forward(&target_id, port_to_remove).await?;
            }
        }

        info!("Torn down session for worker {serial} (port {port_to_remove})");
        Ok(())
    }

    /// Clean teardown of all active node sessions and port forwards.
    pub async fn teardown_all_sessions(&mut self) -> Result<(), PocketBridgeError> {
        self.broker.clear().await;
        for node in &mut self.nodes {
            if node.is_remote() {
                let transport_kind = self.node_transports.get(&node.serial).copied();
                let port = node
                    .session
                    .as_ref()
                    .map(|s| s.forwarded_port)
                    .unwrap_or(node.port);
                let target_id = node.adb_id.clone().unwrap_or_else(|| node.serial.clone());
                node.session = None;
                node.state = WorkerNodeState::Disconnected;
                node.identity.status = NodeStatus::Offline;
                if port > 0 && matches!(transport_kind, None | Some(TransportKind::Adb)) {
                    let _ = Self::remove_forward(&target_id, port).await;
                }
            }
        }
        info!("All remote fleet node sessions torn down cleanly");
        Ok(())
    }

    /// Register an authenticated `StreamMux` worker discovered via AOA USB or LAN.
    async fn register_mux_worker(
        &mut self,
        worker_id: String,
        kind: TransportKind,
        agent_name: String,
        agent_version: String,
        mux: Arc<StreamMux>,
        port_hint: u16,
    ) {
        let mut profile = DeviceProfile {
            role: "worker".into(),
            hostname: None,
            os: "Android".into(),
            os_version: agent_version,
            architecture: "aarch64".into(),
            cpu_model: agent_name.clone(),
            cpu_cores: 8,
            ram_total_bytes: 0,
            ram_available_bytes: None,
            gpu: None,
            storage_total_bytes: None,
            storage_available_bytes: None,
            android_api_level: None,
            device_model: Some(agent_name),
            soc: None,
            battery_percent: None,
            battery_charging: None,
            thermal_status: None,
        };

        if let Ok(hb) = mux.request_heartbeat(0, Duration::from_secs(3)).await {
            if let Some(total) = hb.memory_total_bytes {
                profile.ram_total_bytes = total;
                if let Some(used) = hb.memory_used_bytes {
                    profile.ram_available_bytes = Some(total.saturating_sub(used));
                }
            }
            profile.battery_percent = hb.battery_percent;
            profile.battery_charging = hb.battery_charging;
            profile.thermal_status = hb.thermal_status;
        }

        self.broker.insert(worker_id.clone(), mux).await;
        self.node_transports.insert(worker_id.clone(), kind);

        let port = if port_hint > 0 {
            port_hint
        } else {
            self.base_port
        };
        if let Some(existing) = self.nodes.iter_mut().find(|n| n.serial == worker_id) {
            existing.port = port;
            existing.session = Some(WorkerSession::new(port));
            existing.state = WorkerNodeState::Connected;
            existing.identity.status = NodeStatus::Online;
            existing.identity.is_quarantined = false;
            existing.identity.quarantine_reason = None;
            existing.profile = Some(profile);
        } else {
            let mut node =
                WorkerNode::with_identity(NodeIdentity::new_online(worker_id.clone()), port);
            node.profile = Some(profile);
            self.nodes.push(node);
        }
    }

    /// Discover and authenticate Android workers without ADB:
    /// 1. Direct USB AOA 2.0 (`UnifiedTransport` AoaOnly)
    /// 2. Guided LAN mDNS `_pocketbridge._tcp.local.` + `paired_devices.json` endpoints
    ///
    /// If a worker is reachable via AOA or LAN and fails authentication (`AuthRequired` or
    /// `AuthenticationFailed`) and no other zero-ADB worker succeeds, the auth error is propagated
    /// so `discover_and_setup()` never silently falls back to ADB.
    pub async fn discover_and_setup_zero_adb(&mut self) -> Result<usize, PocketBridgeError> {
        let mut discovered = 0usize;
        let mut auth_error: Option<PocketBridgeError> = None;

        // 1. Try direct AOA USB if a candidate/accessory device is on the bus
        let mut aoa_transport =
            UnifiedTransport::new(self.base_port).with_preference(TransportPreference::AoaOnly);
        if let Some(ref code) = self.pairing_code {
            aoa_transport = aoa_transport.with_pairing_code(code);
        }
        if let Some(ref store_path) = self.paired_store_path {
            aoa_transport = aoa_transport.with_paired_store_path(store_path);
        }
        if aoa_transport.aoa().check_available() {
            match aoa_transport
                .connect_multiplexed(
                    "pocketbridge-fleet",
                    env!("CARGO_PKG_VERSION"),
                    AgentRole::Host,
                )
                .await
            {
                Ok((mux, auth_info, kind)) => {
                    let wid = auth_info.worker_id.clone();
                    self.register_mux_worker(
                        wid,
                        kind,
                        auth_info.worker_hello.agent_name,
                        auth_info.worker_hello.agent_version,
                        mux,
                        0,
                    )
                    .await;
                    discovered += 1;
                }
                Err(e @ PocketBridgeError::AuthRequired(_))
                | Err(e @ PocketBridgeError::AuthenticationFailed(_)) => {
                    warn!("AOA worker discovered but requires/failed auth: {e}");
                    if auth_error.is_none() {
                        auth_error = Some(e);
                    }
                }
                Err(e) => {
                    debug!("AOA worker probe skipped: {e}");
                }
            }
        }

        // 2. Discover LAN workers via mDNS (`224.0.0.251:5353`) + paired_devices.json hints
        let mut lan_candidates: Vec<(String, u16)> = Vec::new();
        if let Ok(mdns_devs) = LanTransport::discover(Duration::from_millis(500)).await {
            for dev in mdns_devs {
                lan_candidates.push((dev.host, dev.port));
            }
        }
        let store_res = match &self.paired_store_path {
            Some(path) => PairedDevicesStore::load(path),
            None => PairedDevicesStore::load_default(),
        };
        if let Ok(store) = store_res {
            for rec in store.list_workers() {
                if let Some(ref host) = rec.host_hint {
                    let port = rec.port_hint.unwrap_or(self.base_port);
                    if !lan_candidates.iter().any(|(h, p)| h == host && *p == port) {
                        lan_candidates.push((host.clone(), port));
                    }
                }
            }
        }

        for (host, port) in lan_candidates {
            let mut lan_transport = UnifiedTransport::new(port)
                .with_preference(TransportPreference::LanOnly)
                .with_lan_host(&host, port);
            if let Some(ref code) = self.pairing_code {
                lan_transport = lan_transport.with_pairing_code(code);
            }
            if let Some(ref store_path) = self.paired_store_path {
                lan_transport = lan_transport.with_paired_store_path(store_path);
            }
            match lan_transport
                .connect_multiplexed(
                    "pocketbridge-fleet",
                    env!("CARGO_PKG_VERSION"),
                    AgentRole::Host,
                )
                .await
            {
                Ok((mux, auth_info, kind)) => {
                    let wid = auth_info.worker_id.clone();
                    if self.node_transports.contains_key(&wid) {
                        // Already connected over AOA USB; skip duplicate LAN session
                        mux.shutdown();
                        continue;
                    }
                    self.register_mux_worker(
                        wid,
                        kind,
                        auth_info.worker_hello.agent_name,
                        auth_info.worker_hello.agent_version,
                        mux,
                        port,
                    )
                    .await;
                    discovered += 1;
                }
                Err(e @ PocketBridgeError::AuthRequired(_))
                | Err(e @ PocketBridgeError::AuthenticationFailed(_)) => {
                    warn!("LAN worker at {host}:{port} requires/failed auth: {e}");
                    if auth_error.is_none() {
                        auth_error = Some(e);
                    }
                }
                Err(e) => {
                    debug!("LAN candidate {host}:{port} unreachable: {e}");
                }
            }
        }

        if discovered == 0 {
            if let Some(err) = auth_error {
                return Err(err);
            }
        }

        Ok(discovered)
    }

    /// Discover workers via zero-ADB (`UnifiedTransport`: AOA USB + LAN) first,
    /// falling back to legacy ADB only if explicitly enabled (`adb_fallback == true` or
    /// `POCKETBRIDGE_ENABLE_ADB_FALLBACK=1`) and zero-ADB discovered 0 devices.
    pub async fn discover_and_setup(&mut self) -> Result<usize, PocketBridgeError> {
        let zero_adb_count = self.discover_and_setup_zero_adb().await?;
        if zero_adb_count > 0 {
            return Ok(zero_adb_count);
        }

        let env_adb = std::env::var("POCKETBRIDGE_ENABLE_ADB_FALLBACK").as_deref() == Ok("1");
        if !self.adb_fallback && !env_adb {
            return Ok(0);
        }

        self.discover_and_setup_adb().await
    }

    /// Legacy ADB device discovery and port-forwarding fallback.
    pub async fn discover_and_setup_adb(&mut self) -> Result<usize, PocketBridgeError> {
        let output = match Command::new("adb").arg("devices").arg("-l").output().await {
            Ok(o) => o,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                warn!("ADB binary not found on PATH; 0 worker devices discovered");
                return Ok(0);
            }
            Err(e) => {
                return Err(PocketBridgeError::AdbError(format!(
                    "Failed to execute adb devices: {e}"
                )));
            }
        };

        if !output.status.success() {
            return Err(PocketBridgeError::AdbError(
                "adb devices -l returned non-zero exit status".into(),
            ));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut discovered = 0;

        // Query active forwards from ADB to prevent forwarding conflicts
        let active_adb_forwards = Self::query_active_adb_forwards().await.unwrap_or_default();
        let mut active_forward_ports: HashSet<u16> = active_adb_forwards
            .iter()
            .map(|(_, local, _)| *local)
            .collect();

        for line in stdout.lines() {
            let line = line.trim();
            if line.is_empty()
                || line.starts_with("List of devices")
                || line.starts_with('*')
                || line.starts_with("error:")
                || line.starts_with("adb:")
                || line.starts_with("warning:")
            {
                continue;
            }

            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() < 2 || parts[0].ends_with(':') {
                continue;
            }

            let adb_id = parts[0];
            let device_state = parts[1];

            if device_state == "unauthorized" {
                warn!("Device {adb_id} is unauthorized. Quarantining node.");
                self.quarantine_node(
                    adb_id,
                    "Device is in unauthorized state: USB debugging authorization required on phone screen",
                );
                continue;
            }

            if device_state == "offline" {
                warn!("Device {adb_id} is offline. Marking node offline.");
                if let Some(node) = self.nodes.iter_mut().find(|n| n.serial == adb_id) {
                    node.identity.status = NodeStatus::Offline;
                    node.state = WorkerNodeState::Disconnected;
                    node.session = None;
                } else {
                    self.nodes.push(WorkerNode {
                        serial: adb_id.to_string(),
                        identity: NodeIdentity::new_offline(adb_id.to_string()),
                        port: 0,
                        kind: WorkerKind::RemoteAdb {
                            adb_id: adb_id.to_string(),
                            forwarded_port: 0,
                        },
                        state: WorkerNodeState::Disconnected,
                        session: None,
                        profile: None,
                        completed_chunks: 0,
                        failed_chunks: 0,
                        adb_id: Some(adb_id.to_string()),
                    });
                }
                continue;
            }

            if device_state == "device" {
                // Resolve immutable hardware serial
                let serial = match Self::resolve_hardware_serial(adb_id).await {
                    Ok(hw_serial) => hw_serial,
                    Err(e) => {
                        warn!("Failed to resolve immutable hardware serial for {adb_id}: {e}. Quarantining node.");
                        self.quarantine_node(
                            adb_id,
                            &format!("Failed to resolve immutable hardware serial: {e}"),
                        );
                        continue;
                    }
                };

                // Check if this known serial was previously registered (reconnection)
                let existing_index = self.nodes.iter().position(|n| n.serial == serial);
                if let Some(idx) = existing_index {
                    info!("Known serial {serial} reconnecting. Cleaning up residual session and stale forwards.");
                    let old_port = self.nodes[idx].port;
                    if old_port > 0 {
                        let _ = Self::remove_forward(adb_id, old_port).await;
                        active_forward_ports.remove(&old_port);
                    }
                    self.nodes[idx].session = None;

                    // Allocate fresh collision-free port
                    let new_port =
                        self.allocate_free_port_excluding(self.base_port, &active_forward_ports)?;
                    match Self::setup_forward(adb_id, new_port, 9876).await {
                        Ok(()) => {
                            active_forward_ports.insert(new_port);
                            let session = WorkerSession::new(new_port);
                            let node = &mut self.nodes[idx];
                            node.port = new_port;
                            node.session = Some(session);
                            node.state = WorkerNodeState::Connected;
                            node.identity.status = NodeStatus::Online;
                            node.identity.is_quarantined = false;
                            node.identity.quarantine_reason = None;
                            node.adb_id = Some(adb_id.to_string());
                            discovered += 1;
                            info!(
                                "Reconnected node {serial} on fresh collision-free port {new_port}"
                            );
                        }
                        Err(e) => {
                            error!(
                                "Failed to establish forward for reconnected node {serial}: {e}"
                            );
                            self.nodes[idx].state = WorkerNodeState::Failed;
                            self.nodes[idx].identity.status = NodeStatus::Unhealthy;
                        }
                    }
                } else {
                    // New device
                    let port =
                        self.allocate_free_port_excluding(self.base_port, &active_forward_ports)?;
                    match Self::setup_forward(adb_id, port, 9876).await {
                        Ok(()) => {
                            active_forward_ports.insert(port);
                            let session = WorkerSession::new(port);
                            let mut node = WorkerNode::with_identity(
                                NodeIdentity::new_online(serial.clone()),
                                port,
                            );
                            node.session = Some(session);
                            node.adb_id = Some(adb_id.to_string());
                            self.nodes.push(node);
                            discovered += 1;
                            info!("Discovered and configured new node {serial} on port {port}");
                        }
                        Err(e) => {
                            error!("Failed to forward port for new node {serial}: {e}");
                        }
                    }
                }
            }
        }

        Ok(discovered)
    }

    /// Legacy clean forwarding helper.
    pub async fn clean_forwarding(&self) {
        for node in &self.nodes {
            let port = node
                .session
                .as_ref()
                .map(|s| s.forwarded_port)
                .unwrap_or(node.port);
            let target_id = node.adb_id.as_deref().unwrap_or(&node.serial);
            if port > 0 {
                let _ = Self::remove_forward(target_id, port).await;
                debug!("Removed forward for {target_id} on port {port}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_local_node_registration_and_queries() {
        let mut fleet = FleetManager::new(9876);
        assert!(!fleet.has_local_node());
        assert_eq!(fleet.active_local_nodes().len(), 0);

        let serial = fleet.register_local_node_sync(None, 8, "Test CPU".to_string());
        assert_eq!(serial, DEFAULT_HOST_SERIAL);
        assert!(fleet.has_local_node());
        assert_eq!(fleet.active_local_nodes().len(), 1);

        let local = fleet.local_node().expect("local node exists");
        assert!(local.is_local());
        assert!(!local.is_remote());
        assert_eq!(local.port, 0);
        assert_eq!(local.cpu_cores(), 8);

        fleet.add_node("remote_phone".to_string(), 9876);
        assert_eq!(fleet.active_nodes().len(), 2);
        assert_eq!(fleet.active_remote_nodes().len(), 1);
        assert_eq!(fleet.active_local_nodes().len(), 1);
    }

    #[tokio::test]
    async fn test_local_node_teardown_isolation() {
        let mut fleet = FleetManager::new(9876);
        fleet.register_local_node_sync(None, 4, "Host CPU".to_string());
        fleet.add_node("phone_1".to_string(), 9876);

        // Teardown all sessions
        let res = fleet.teardown_all_sessions().await;
        assert!(res.is_ok());

        // Remote phone should be Disconnected and Offline
        let phone = fleet.get_node("phone_1").unwrap();
        assert_eq!(phone.state, WorkerNodeState::Disconnected);
        assert_eq!(phone.identity.status, NodeStatus::Offline);

        // Local node must remain Connected and Online
        let local = fleet.get_node(DEFAULT_HOST_SERIAL).unwrap();
        assert_eq!(local.state, WorkerNodeState::Connected);
        assert_eq!(local.identity.status, NodeStatus::Online);
        assert!(local.session.is_some());
    }

    #[tokio::test]
    async fn test_reconnect_local_node_rejected() {
        let mut fleet = FleetManager::new(9876);
        fleet.register_local_node_sync(None, 4, "Host CPU".to_string());

        let res = fleet.reconnect_node(DEFAULT_HOST_SERIAL, 9876).await;
        assert!(res.is_err());
        let err_str = res.unwrap_err().to_string();
        assert!(err_str.contains("Cannot reconnect local CPU worker"));
    }

    #[test]
    fn test_port_allocation_skips_local_node_port_zero() {
        let mut fleet = FleetManager::new(9876);
        fleet.register_local_node_sync(None, 4, "Host CPU".to_string());

        let port = fleet
            .allocate_free_port_excluding(9876, &HashSet::new())
            .expect("allocates port");
        assert!(port >= 9876);
    }

    #[tokio::test]
    async fn test_discover_and_setup_propagates_auth_error_without_adb_fallback() {
        use crate::auth::WorkerAuthState;
        use tokio::net::TcpListener;

        // Case 1: Worker requires pairing (no pairing code supplied) -> AuthRequired, never ADB fallback
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move {
            for _ in 0..2 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mut st = WorkerAuthState::new("w-fleet-auth").with_code("654321");
                let _ = st
                    .authenticate_stream(&mut sock, "MockPhone", "1.0.0")
                    .await;
            }
        });

        let temp = tempfile::tempdir().unwrap();
        let store_path = temp.path().join("paired_devices.json");
        let mut store = PairedDevicesStore::load(&store_path).unwrap();
        // Record a LAN hint for an unauthenticated/different worker_id so FleetManager probes 127.0.0.1:port
        store
            .upsert_worker(
                "other-worker",
                [1u8; 32],
                Some("127.0.0.1".into()),
                Some(port),
                Some("MockPhone".into()),
            )
            .unwrap();

        let mut fleet = FleetManager::new(port)
            .with_adb_fallback(true)
            .with_paired_store_path(&store_path);
        let err = fleet.discover_and_setup().await.unwrap_err();
        assert!(
            matches!(err, PocketBridgeError::AuthRequired(_)),
            "Expected AuthRequired (no silent ADB fallback), got: {err:?}"
        );

        // Case 2: Wrong pairing code supplied -> AuthenticationFailed, never ADB fallback
        let mut fleet_bad = FleetManager::new(port)
            .with_adb_fallback(true)
            .with_pairing_code("000000")
            .with_paired_store_path(&store_path);
        let err2 = fleet_bad.discover_and_setup().await.unwrap_err();
        assert!(
            matches!(err2, PocketBridgeError::AuthenticationFailed(_)),
            "Expected AuthenticationFailed (no silent ADB fallback), got: {err2:?}"
        );

        srv.abort();
    }
}
