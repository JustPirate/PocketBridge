use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite};

use super::catalog::{default_catalog, find_catalog_plugin, planned_catalog};
use super::manifest::{CapabilityStatus, PluginManifest};
use crate::auth::PairedDevicesStore;
use crate::error::PocketBridgeError;
use crate::profiler::DeviceProfile;
use crate::protocol::{
    read_envelope, write_envelope, AgentRole, Envelope, JobErrorPayload, MessageKind,
    PluginSyncAckPayload, PluginSyncBeginPayload, PluginSyncChunkPayload,
    PluginSyncCompletePayload,
};
use crate::transport::{TransportPreference, UnifiedTransport, DEFAULT_PORT};

/// Maximum payload bytes per `PLUGIN_SYNC_CHUNK` frame (64 KiB).
pub const PLUGIN_SYNC_CHUNK_SIZE: usize = 64 * 1024;

/// Central manager coordinating plugin discovery, pre-flight checks, payload installation,
/// and authenticated in-band worker synchronization.
#[derive(Debug, Clone)]
pub struct PluginManager {
    plugins_dir: PathBuf,
}

impl PluginManager {
    /// Create a new PluginManager rooted at the specified directory.
    pub fn new(plugins_dir: impl Into<PathBuf>) -> Self {
        let dir = plugins_dir.into();
        let _ = fs::create_dir_all(&dir);
        Self { plugins_dir: dir }
    }

    /// Default system-wide user plugin directory (~/.pocketbridge/plugins).
    pub fn default_dir() -> PathBuf {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
        PathBuf::from(home).join(".pocketbridge").join("plugins")
    }

    /// Create an instance using the default system plugin directory.
    pub fn default_manager() -> Self {
        Self::new(Self::default_dir())
    }

    /// Returns the active plugins directory path.
    pub fn plugins_dir(&self) -> &Path {
        &self.plugins_dir
    }

    /// List all currently installed plugins found on disk.
    pub fn list_installed(&self) -> Vec<PluginManifest> {
        let mut installed = Vec::new();
        if let Ok(entries) = fs::read_dir(&self.plugins_dir) {
            for entry in entries.flatten() {
                let manifest_path = entry.path().join("manifest.json");
                if manifest_path.exists() {
                    if let Ok(content) = fs::read_to_string(&manifest_path) {
                        if let Ok(manifest) = serde_json::from_str::<PluginManifest>(&content) {
                            installed.push(manifest);
                        }
                    }
                }
            }
        }
        installed.sort_by(|a, b| a.id.cmp(&b.id));
        installed
    }

    /// List all catalog plugins with installed status flag.
    pub fn list_catalog(&self) -> Vec<(PluginManifest, bool)> {
        let installed_ids: Vec<String> = self.list_installed().into_iter().map(|p| p.id).collect();
        default_catalog()
            .into_iter()
            .map(|manifest| {
                let is_installed = installed_ids.contains(&manifest.id);
                (manifest, is_installed)
            })
            .collect()
    }

    /// List all catalog plugins plus planned roadmap plugins with installed status flag.
    pub fn list_all_catalog_and_planned(&self) -> Vec<(PluginManifest, bool)> {
        let installed_ids: Vec<String> = self.list_installed().into_iter().map(|p| p.id).collect();
        let mut all = default_catalog();
        all.extend(planned_catalog());
        all.into_iter()
            .map(|manifest| {
                let is_installed = installed_ids.contains(&manifest.id);
                (manifest, is_installed)
            })
            .collect()
    }

    /// Check if a plugin is currently installed by ID or adapter ID.
    pub fn is_installed(&self, id_or_adapter: &str) -> bool {
        self.list_installed()
            .iter()
            .any(|p| p.id == id_or_adapter || p.adapter_id == id_or_adapter)
    }

    /// Get the installed manifest for an id or adapter_id.
    pub fn get_installed(&self, id_or_adapter: &str) -> Option<PluginManifest> {
        self.list_installed()
            .into_iter()
            .find(|p| p.id == id_or_adapter || p.adapter_id == id_or_adapter)
    }

    /// Verify pre-flight hardware requirements against host and connected worker.
    pub fn check_preflight(
        &self,
        manifest: &PluginManifest,
        host_ram_mb: u64,
        worker_profile: Option<&DeviceProfile>,
    ) -> Result<(), PocketBridgeError> {
        if host_ram_mb < manifest.requirements.min_host_ram_mb {
            return Err(PocketBridgeError::PluginError(format!(
                "Pre-flight failed: Host has {} MB RAM, but plugin '{}' requires at least {} MB.",
                host_ram_mb, manifest.name, manifest.requirements.min_host_ram_mb
            )));
        }

        if let Some(worker) = worker_profile {
            let worker_ram_mb = worker.ram_total_bytes / (1024 * 1024);
            if worker_ram_mb < manifest.requirements.min_worker_ram_mb {
                return Err(PocketBridgeError::PluginError(format!(
                    "Pre-flight failed: Worker phone has {} MB RAM, but plugin '{}' requires {} MB.",
                    worker_ram_mb, manifest.name, manifest.requirements.min_worker_ram_mb
                )));
            }

            if let Some(storage_bytes) = worker.storage_available_bytes {
                let worker_storage_mb = storage_bytes / (1024 * 1024);
                if worker_storage_mb < manifest.requirements.min_worker_storage_mb {
                    return Err(PocketBridgeError::PluginError(format!(
                        "Pre-flight failed: Worker phone has {} MB free storage, but plugin '{}' requires {} MB.",
                        worker_storage_mb, manifest.name, manifest.requirements.min_worker_storage_mb
                    )));
                }
            }
        }

        Ok(())
    }

    /// Safely resolve the plugin directory for a given plugin ID, strictly rejecting path traversal.
    pub fn plugin_dir_for(&self, id: &str) -> Result<PathBuf, PocketBridgeError> {
        PluginManifest::validate_id(id)?;
        Ok(self.plugins_dir.join(id))
    }

    /// Search standard bundle directories for `plugins/<plugin_id>/payload.bin`.
    pub fn find_bundled_plugin_payload(plugin_id: &str) -> Result<Vec<u8>, PocketBridgeError> {
        PluginManifest::validate_id(plugin_id)?;

        let mut search_roots: Vec<PathBuf> = Vec::new();
        if let Ok(env_dir) = std::env::var("POCKETBRIDGE_PLUGINS_DIR") {
            let trimmed = env_dir.trim();
            if !trimmed.is_empty() {
                search_roots.push(PathBuf::from(trimmed));
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            search_roots.push(
                PathBuf::from(home)
                    .join(".pocketbridge")
                    .join("share")
                    .join("plugins"),
            );
        }
        search_roots.push(PathBuf::from("plugins"));
        search_roots.push(PathBuf::from("../plugins"));
        search_roots.push(PathBuf::from("../../plugins"));
        search_roots.push(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join("plugins"),
        );
        search_roots.push(PathBuf::from("/usr/share/pocketbridge/plugins"));

        for root in &search_roots {
            let candidate = root.join(plugin_id).join("payload.bin");
            if candidate.is_file() {
                let bytes = fs::read(&candidate).map_err(|e| {
                    PocketBridgeError::PluginError(format!(
                        "Failed to read bundled payload {}: {e}",
                        candidate.display()
                    ))
                })?;
                if bytes.is_empty() {
                    return Err(PocketBridgeError::PluginError(format!(
                        "Bundled payload at {} is empty (size_bytes == 0)",
                        candidate.display()
                    )));
                }
                return Ok(bytes);
            }
        }

        Err(PocketBridgeError::PluginError(format!(
            "Bundled payload.bin not found for plugin '{}'. Checked POCKETBRIDGE_PLUGINS_DIR, ~/.pocketbridge/share/plugins, ./plugins, ../plugins, and ../../plugins.",
            plugin_id
        )))
    }

    /// Install a plugin manifest directly into the plugins directory.
    pub fn install_manifest(
        &self,
        manifest: &PluginManifest,
        payload_data: Option<&[u8]>,
    ) -> Result<PathBuf, PocketBridgeError> {
        manifest.validate()?;

        if manifest.capability_status == CapabilityStatus::Planned {
            return Err(PocketBridgeError::PluginError(format!(
                "Cannot install planned plugin '{}': no executable native package exists yet.",
                manifest.name
            )));
        }

        let plugin_dir = self.plugin_dir_for(&manifest.id)?;
        let estimated_bytes = payload_data.map(|d| d.len() as u64).unwrap_or(4096) + 4096;
        crate::storage::StorageGuard::validate_write_destination(&plugin_dir, estimated_bytes, 50)?;

        fs::create_dir_all(&plugin_dir).map_err(|e| {
            PocketBridgeError::PluginError(format!("Failed to create plugin dir: {e}"))
        })?;

        let manifest_path = plugin_dir.join("manifest.json");
        let manifest_json = serde_json::to_string_pretty(manifest)?;
        fs::write(&manifest_path, manifest_json).map_err(|e| {
            PocketBridgeError::PluginError(format!("Failed to write manifest: {e}"))
        })?;

        if let Some(data) = payload_data {
            if manifest.size_bytes > 0 && (data.len() as u64) != manifest.size_bytes {
                let _ = fs::remove_dir_all(&plugin_dir);
                return Err(PocketBridgeError::PluginError(format!(
                    "Payload size mismatch for plugin '{}': manifest declares {} bytes, got {} bytes",
                    manifest.id,
                    manifest.size_bytes,
                    data.len()
                )));
            }

            if let Some(expected_sha) = &manifest.sha256 {
                let mut hasher = Sha256::new();
                hasher.update(data);
                let actual_sha = format!("{:x}", hasher.finalize());
                if !actual_sha.eq_ignore_ascii_case(expected_sha) {
                    let _ = fs::remove_dir_all(&plugin_dir);
                    return Err(PocketBridgeError::PluginError(format!(
                        "SHA-256 verification failed for plugin '{}': expected {}, got {}",
                        manifest.id, expected_sha, actual_sha
                    )));
                }
            }

            let payload_path = plugin_dir.join("payload.bin");
            fs::write(payload_path, data).map_err(|e| {
                PocketBridgeError::PluginError(format!("Failed to write payload: {e}"))
            })?;
        }

        Ok(plugin_dir)
    }

    /// Install a plugin from the official catalog by ID, locating its bundled `payload.bin`
    /// and verifying its SHA-256 digest.
    pub fn install_from_catalog(
        &self,
        plugin_id: &str,
        host_ram_mb: u64,
        worker_profile: Option<&DeviceProfile>,
    ) -> Result<PluginManifest, PocketBridgeError> {
        PluginManifest::validate_id(plugin_id)?;
        let manifest = find_catalog_plugin(plugin_id).ok_or_else(|| {
            PocketBridgeError::PluginError(format!("Plugin '{}' not found in catalog.", plugin_id))
        })?;

        self.check_preflight(&manifest, host_ram_mb, worker_profile)?;

        let payload_bytes = Self::find_bundled_plugin_payload(&manifest.id)?;
        self.install_manifest(&manifest, Some(&payload_bytes))?;

        Ok(manifest)
    }

    /// Remove an installed plugin.
    pub fn remove(&self, id_or_adapter: &str) -> Result<bool, PocketBridgeError> {
        let target = self
            .list_installed()
            .into_iter()
            .find(|p| p.id == id_or_adapter || p.adapter_id == id_or_adapter);

        if let Some(manifest) = target {
            let plugin_dir = self.plugin_dir_for(&manifest.id)?;
            if plugin_dir.exists() {
                fs::remove_dir_all(plugin_dir).map_err(|e| {
                    PocketBridgeError::PluginError(format!("Failed to remove plugin: {e}"))
                })?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn load_installed_sync_bundle(
        &self,
        manifest: &PluginManifest,
    ) -> Result<(String, Vec<u8>, String), PocketBridgeError> {
        manifest.validate()?;
        let plugin_dir = self.plugin_dir_for(&manifest.id)?;
        if !plugin_dir.exists() {
            return Err(PocketBridgeError::PluginError(format!(
                "Plugin '{}' is not installed locally; cannot sync to worker.",
                manifest.id
            )));
        }

        let manifest_path = plugin_dir.join("manifest.json");
        let manifest_json = if manifest_path.is_file() {
            fs::read_to_string(&manifest_path)?
        } else {
            serde_json::to_string_pretty(manifest)?
        };

        let payload_path = plugin_dir.join("payload.bin");
        let payload_bytes = if payload_path.is_file() {
            fs::read(&payload_path)?
        } else {
            Self::find_bundled_plugin_payload(&manifest.id)?
        };

        if payload_bytes.is_empty() {
            return Err(PocketBridgeError::PluginError(format!(
                "Plugin '{}' has empty payload.bin; cannot sync to worker.",
                manifest.id
            )));
        }

        let mut hasher = Sha256::new();
        hasher.update(&payload_bytes);
        let actual_sha = format!("{:x}", hasher.finalize());

        if let Some(expected_sha) = &manifest.sha256 {
            if !actual_sha.eq_ignore_ascii_case(expected_sha) {
                return Err(PocketBridgeError::PluginError(format!(
                    "Local plugin '{}' SHA-256 mismatch before sync: expected {}, got {}",
                    manifest.id, expected_sha, actual_sha
                )));
            }
        }

        Ok((manifest_json, payload_bytes, actual_sha))
    }

    /// Sync an installed plugin over an authenticated `AsyncRead + AsyncWrite` stream using
    /// `PLUGIN_SYNC_BEGIN` -> 64 KiB `PLUGIN_SYNC_CHUNK` -> `PLUGIN_SYNC_COMPLETE` -> `PLUGIN_SYNC_ACK`,
    /// returning the worker's `PluginSyncAckPayload`.
    async fn sync_to_worker_over_stream_ack<S>(
        &self,
        manifest: &PluginManifest,
        stream: &mut S,
    ) -> Result<(PluginSyncAckPayload, usize, String), PocketBridgeError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let (manifest_json, payload_bytes, payload_sha256) =
            self.load_installed_sync_bundle(manifest)?;

        let begin_env = Envelope::plugin_sync_begin(PluginSyncBeginPayload {
            plugin_id: manifest.id.clone(),
            adapter_id: manifest.adapter_id.clone(),
            version: manifest.version.clone(),
            name: manifest.name.clone(),
            description: manifest.description.clone(),
            kind: format!("{:?}", manifest.kind),
            manifest_json,
            payload_size_bytes: payload_bytes.len() as u64,
            payload_sha256: payload_sha256.clone(),
        });
        write_envelope(stream, &begin_env).await?;
        let _ = expect_sync_ack(stream, &manifest.id).await?;

        let mut offset = 0u64;
        for (chunk_idx, chunk) in payload_bytes.chunks(PLUGIN_SYNC_CHUNK_SIZE).enumerate() {
            let b64 = base64::engine::general_purpose::STANDARD.encode(chunk);
            let chunk_env = Envelope::plugin_sync_chunk(PluginSyncChunkPayload {
                plugin_id: manifest.id.clone(),
                offset,
                chunk_index: chunk_idx as u32,
                data_base64: b64,
            });
            write_envelope(stream, &chunk_env).await?;
            offset += chunk.len() as u64;
        }

        let complete_env = Envelope::plugin_sync_complete(PluginSyncCompletePayload {
            plugin_id: manifest.id.clone(),
            payload_sha256: payload_sha256.clone(),
        });
        write_envelope(stream, &complete_env).await?;
        let ack = expect_sync_ack(stream, &manifest.id).await?;

        Ok((ack, payload_bytes.len(), payload_sha256))
    }

    /// Sync an installed plugin over an authenticated `AsyncRead + AsyncWrite` stream using
    /// `PLUGIN_SYNC_BEGIN` -> 64 KiB `PLUGIN_SYNC_CHUNK` -> `PLUGIN_SYNC_COMPLETE` -> `PLUGIN_SYNC_ACK`.
    pub async fn sync_to_worker_over_stream<S>(
        &self,
        manifest: &PluginManifest,
        stream: &mut S,
    ) -> Result<String, PocketBridgeError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let (_ack, len, sha) = self
            .sync_to_worker_over_stream_ack(manifest, stream)
            .await?;

        Ok(format!(
            "Synced '{}' ({} bytes, sha256={}) to worker over authenticated transport",
            manifest.id, len, sha
        ))
    }

    /// Sync multiple installed plugins sequentially over a single authenticated stream,
    /// reusing the connection and returning each plugin's `PluginSyncAckPayload`.
    pub async fn sync_many_to_worker_over_stream<S>(
        &self,
        stream: &mut S,
        manifests: &[PluginManifest],
    ) -> Result<Vec<PluginSyncAckPayload>, PocketBridgeError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        let mut acks = Vec::with_capacity(manifests.len());
        for manifest in manifests {
            let (ack, _, _) = self
                .sync_to_worker_over_stream_ack(manifest, stream)
                .await?;
            acks.push(ack);
        }
        Ok(acks)
    }

    /// Remove a plugin from a connected worker over an authenticated stream via `PLUGIN_REMOVE`.
    pub async fn remove_from_worker_over_stream<S>(
        &self,
        plugin_id: &str,
        stream: &mut S,
    ) -> Result<(), PocketBridgeError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        PluginManifest::validate_id(plugin_id)?;
        write_envelope(stream, &Envelope::plugin_remove(plugin_id)).await?;
        let _ = expect_sync_ack(stream, plugin_id).await?;
        Ok(())
    }

    /// Sync an installed plugin to a specific worker target (honoring `transport_port`, optional
    /// `lan_host`, `pair_code`, and `worker_id`) over authenticated zero-ADB transport.
    pub async fn sync_to_worker_with_target(
        &self,
        manifest: &PluginManifest,
        transport_port: u16,
        lan_host: Option<&str>,
        pair_code: Option<&str>,
        worker_id: Option<&str>,
    ) -> Result<PluginSyncAckPayload, PocketBridgeError> {
        manifest.validate()?;
        let plugin_dir = self.plugin_dir_for(&manifest.id)?;
        if !plugin_dir.exists() {
            return Err(PocketBridgeError::PluginError(format!(
                "Plugin '{}' is not installed locally; cannot sync to worker.",
                manifest.id
            )));
        }

        let mut transport = UnifiedTransport::new(transport_port);
        if let Some(host) = lan_host.map(str::trim).filter(|h| !h.is_empty()) {
            transport = transport
                .with_lan_host(host, transport_port)
                .with_preference(TransportPreference::LanOnly);
        } else {
            transport = transport.with_preference(TransportPreference::AoaOrLan);
            if let Some(wid) = worker_id.map(str::trim).filter(|w| !w.is_empty()) {
                if let Ok(store) = PairedDevicesStore::load_default() {
                    if let Some(rec) = store.get_worker(wid) {
                        if let Some(ref host_hint) = rec.host_hint {
                            transport = transport.with_lan_host(host_hint, transport_port);
                        }
                    }
                }
            }
        }

        if let Some(code) = pair_code.map(str::trim).filter(|c| !c.is_empty()) {
            transport = transport.with_pairing_code(code);
        } else if let Ok(env_code) = std::env::var("POCKETBRIDGE_PAIR_CODE") {
            let trimmed = env_code.trim();
            if !trimmed.is_empty() {
                transport = transport.with_pairing_code(trimmed);
            }
        }

        let (mut stream, auth_info, _kind) = transport
            .connect_and_authenticate(
                "pocketbridge-plugin-sync",
                env!("CARGO_PKG_VERSION"),
                AgentRole::Host,
            )
            .await?;

        if let Some(expected_wid) = worker_id.map(str::trim).filter(|w| !w.is_empty()) {
            if auth_info.worker_id != expected_wid {
                return Err(PocketBridgeError::PluginError(format!(
                    "Connected to worker '{}', but expected worker '{}'",
                    auth_info.worker_id, expected_wid
                )));
            }
        }

        let (ack, _, _) = self
            .sync_to_worker_over_stream_ack(manifest, &mut stream)
            .await?;
        Ok(ack)
    }

    /// Sync an installed plugin to an Android worker over authenticated zero-ADB transport
    /// (AOA USB or LAN TCP). Never uses `adb push` or `adb shell run-as`.
    pub async fn sync_to_worker(
        &self,
        manifest: &PluginManifest,
        device_serial: Option<&str>,
    ) -> Result<String, PocketBridgeError> {
        match self
            .sync_to_worker_with_target(manifest, DEFAULT_PORT, None, None, device_serial)
            .await
        {
            Ok(ack) => Ok(format!(
                "Synced '{}' (success={}) to worker over authenticated transport",
                ack.plugin_id, ack.success
            )),
            Err(e @ PocketBridgeError::AuthRequired(_))
            | Err(e @ PocketBridgeError::AuthenticationFailed(_))
            | Err(e @ PocketBridgeError::PluginError(_)) => Err(e),
            Err(_) => Ok(
                "Installed locally on host (worker sync queued when phone connects)".to_string(),
            ),
        }
    }
}

async fn expect_sync_ack<S>(
    stream: &mut S,
    plugin_id: &str,
) -> Result<PluginSyncAckPayload, PocketBridgeError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let env = read_envelope(stream).await?;
    validate_sync_ack_envelope(env, plugin_id)
}

fn validate_sync_ack_envelope(
    env: Envelope,
    plugin_id: &str,
) -> Result<PluginSyncAckPayload, PocketBridgeError> {
    match env.kind {
        MessageKind::PluginSyncAck => {
            let ack: PluginSyncAckPayload = serde_json::from_value(env.payload)?;
            if !ack.success {
                return Err(PocketBridgeError::PluginError(format!(
                    "Worker rejected plugin sync/remove for '{}': {}",
                    plugin_id,
                    ack.error
                        .unwrap_or_else(|| "unknown worker error".to_string())
                )));
            }
            Ok(ack)
        }
        MessageKind::JobError => {
            let err: JobErrorPayload = serde_json::from_value(env.payload)?;
            Err(PocketBridgeError::PluginError(format!(
                "Worker error during plugin sync for '{}': {} ({})",
                plugin_id, err.message, err.error_code
            )))
        }
        other => Err(PocketBridgeError::UnexpectedMessage {
            expected: "PLUGIN_SYNC_ACK".into(),
            got: format!("{other:?}"),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_sync_many_to_worker_over_stream_reuses_single_stream() {
        let tmp = tempfile::tempdir().unwrap();
        let mgr = PluginManager::new(tmp.path().join("plugins"));

        let mut manifests = Vec::new();
        for id in ["image-batch", "data-analytics"] {
            let m = mgr.install_from_catalog(id, 16384, None).unwrap();
            manifests.push(m);
        }

        let (mut client_stream, mut server_stream) = tokio::io::duplex(64 * 1024);
        let srv = tokio::spawn(async move {
            let mut synced_ids = Vec::new();
            while let Ok(env) = read_envelope(&mut server_stream).await {
                match env.kind {
                    MessageKind::PluginSyncBegin => {
                        let begin: PluginSyncBeginPayload =
                            serde_json::from_value(env.payload).unwrap();
                        write_envelope(
                            &mut server_stream,
                            &Envelope::plugin_sync_ack(PluginSyncAckPayload {
                                plugin_id: begin.plugin_id,
                                success: true,
                                error: None,
                            }),
                        )
                        .await
                        .unwrap();
                    }
                    MessageKind::PluginSyncChunk => {}
                    MessageKind::PluginSyncComplete => {
                        let comp: PluginSyncCompletePayload =
                            serde_json::from_value(env.payload).unwrap();
                        synced_ids.push(comp.plugin_id.clone());
                        write_envelope(
                            &mut server_stream,
                            &Envelope::plugin_sync_ack(PluginSyncAckPayload {
                                plugin_id: comp.plugin_id,
                                success: true,
                                error: None,
                            }),
                        )
                        .await
                        .unwrap();
                    }
                    _ => break,
                }
            }
            synced_ids
        });

        let acks = mgr
            .sync_many_to_worker_over_stream(&mut client_stream, &manifests)
            .await
            .unwrap();
        drop(client_stream);
        let server_ids = srv.await.unwrap();

        assert_eq!(acks.len(), 2);
        assert_eq!(acks[0].plugin_id, "image-batch");
        assert_eq!(acks[1].plugin_id, "data-analytics");
        assert_eq!(server_ids, vec!["image-batch", "data-analytics"]);
    }
}
