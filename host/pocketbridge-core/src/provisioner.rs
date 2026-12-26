use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tar::Archive;
use tracing::{debug, info};

use crate::error::PocketBridgeError;
use crate::storage::StorageGuard;

pub const DEFAULT_RELEASE_BASE_URL: &str =
    "https://github.com/JustPirate/PocketBridge/releases/latest/download";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProvisionReport {
    pub base_dir: PathBuf,
    pub llama_cli: Option<PathBuf>,
    pub ggml_rpc_server: Option<PathBuf>,
    pub ffmpeg: Option<PathBuf>,
    pub plugins_extracted: Vec<String>,
    pub config_path: PathBuf,
    pub udev_rule_installed: bool,
}

/// First-run auto-provisioner resolving and installing PocketBridge runtime binaries,
/// default configuration, and bundled plugin assets under `~/.pocketbridge/`.
#[derive(Debug, Clone)]
pub struct RuntimeProvisioner {
    base_dir: PathBuf,
    http: reqwest::Client,
}

impl Default for RuntimeProvisioner {
    fn default() -> Self {
        Self::new()
    }
}

impl RuntimeProvisioner {
    pub fn default_base_dir() -> PathBuf {
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .unwrap_or_else(|_| ".".into());
        PathBuf::from(home).join(".pocketbridge")
    }

    pub fn new() -> Self {
        Self::with_base_dir(Self::default_base_dir())
    }

    pub fn with_base_dir(base_dir: impl Into<PathBuf>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(300))
            .user_agent(concat!("PocketBridge/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            base_dir: base_dir.into(),
            http,
        }
    }

    pub fn base_dir(&self) -> &Path {
        &self.base_dir
    }

    pub fn bin_dir(&self) -> PathBuf {
        self.base_dir.join("bin")
    }

    pub fn plugins_dir(&self) -> PathBuf {
        self.base_dir.join("plugins")
    }

    pub fn config_path(&self) -> PathBuf {
        self.base_dir.join("config.json")
    }

    /// Resolve a binary following PocketBridge precedence:
    /// 1. `~/.pocketbridge/bin/<name>`
    /// 2. `PATH`
    /// 3. Repo `third_party/llama.cpp/build-host/bin/<name>` or `build-host/bin/<name>`
    /// 4. Standard system locations (`/usr/bin`, `/usr/local/bin`)
    pub fn resolve_binary(&self, name: &str) -> Option<PathBuf> {
        let managed = self.bin_dir().join(name);
        if is_executable_file(&managed) {
            return Some(managed);
        }

        if let Ok(path_env) = std::env::var("PATH") {
            for dir in path_env.split(':').filter(|s| !s.is_empty()) {
                let candidate = PathBuf::from(dir).join(name);
                if is_executable_file(&candidate) {
                    return Some(candidate);
                }
            }
        }

        if let Some(root) = find_workspace_root() {
            for rel in [
                format!("third_party/llama.cpp/build-host/bin/{name}"),
                format!("build-host/bin/{name}"),
            ] {
                let candidate = root.join(rel);
                if is_executable_file(&candidate) {
                    return Some(candidate);
                }
            }
        }

        for sys_dir in ["/usr/bin", "/usr/local/bin"] {
            let candidate = PathBuf::from(sys_dir).join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }

        None
    }

    pub fn resolve_llama_cli(&self) -> Option<PathBuf> {
        self.resolve_binary("llama-cli")
    }

    pub fn resolve_ggml_rpc_server(&self) -> Option<PathBuf> {
        self.resolve_binary("ggml-rpc-server")
    }

    pub fn resolve_ffmpeg(&self) -> Option<PathBuf> {
        self.resolve_binary("ffmpeg")
    }

    pub fn check_udev_rule_installed() -> bool {
        [
            "/etc/udev/rules.d/99-pocketbridge-aoa.rules",
            "/lib/udev/rules.d/99-pocketbridge-aoa.rules",
            "/usr/lib/udev/rules.d/99-pocketbridge-aoa.rules",
        ]
        .iter()
        .any(|p| Path::new(p).exists())
    }

    /// Compute SHA-256 hex digest of a file.
    pub fn sha256_file(path: &Path) -> Result<String, PocketBridgeError> {
        let mut file = std::fs::File::open(path)?;
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = std::io::Read::read(&mut file, &mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        Ok(format!("{:x}", hasher.finalize()))
    }

    pub fn verify_sha256(path: &Path, expected_hex: &str) -> Result<(), PocketBridgeError> {
        let actual = Self::sha256_file(path)?;
        if !actual.eq_ignore_ascii_case(expected_hex.trim()) {
            return Err(PocketBridgeError::StorageError(format!(
                "SHA-256 verification failed for {}: expected {}, got {}",
                path.display(),
                expected_hex,
                actual
            )));
        }
        Ok(())
    }

    /// Ensure default `~/.pocketbridge/config.json` exists.
    pub fn ensure_default_config(&self) -> Result<PathBuf, PocketBridgeError> {
        let cfg_path = self.config_path();
        if cfg_path.exists() {
            return Ok(cfg_path);
        }
        StorageGuard::validate_write_destination(&cfg_path, 4096, 50)?;
        if let Some(parent) = cfg_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let default_cfg = serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "transport_preference": "auto",
            "default_port": 9876,
            "rpc_port": 50052,
            "gateway_port": 11434,
            "require_auth": true
        });
        std::fs::write(&cfg_path, serde_json::to_string_pretty(&default_cfg)?)?;
        Ok(cfg_path)
    }

    /// Download a `.tar.gz` (or `.tgz`) archive after checking `StorageGuard`, verify its SHA-256
    /// checksum if provided, and extract its files into `dest_dir`.
    pub async fn download_and_extract_tar_gz(
        &self,
        url: &str,
        expected_sha256: Option<&str>,
        estimated_bytes: u64,
        dest_dir: &Path,
    ) -> Result<Vec<PathBuf>, PocketBridgeError> {
        StorageGuard::validate_write_destination(dest_dir, estimated_bytes, 100)?;
        std::fs::create_dir_all(dest_dir)?;

        let tmp_dir = self.base_dir.join("tmp");
        std::fs::create_dir_all(&tmp_dir)?;
        let archive_path = tmp_dir.join(format!("download-{}.tar.gz", uuid::Uuid::new_v4()));

        info!("Downloading runtime archive from {url}...");
        let resp =
            self.http.get(url).send().await.map_err(|e| {
                PocketBridgeError::ConnectionFailed(format!("Download failed: {e}"))
            })?;

        if !resp.status().is_success() {
            return Err(PocketBridgeError::ConnectionFailed(format!(
                "Download from {url} returned HTTP {}",
                resp.status()
            )));
        }

        let bytes = resp.bytes().await.map_err(|e| {
            PocketBridgeError::ConnectionFailed(format!("Download read failed: {e}"))
        })?;

        StorageGuard::validate_write_destination(
            dest_dir,
            (bytes.len() as u64).saturating_mul(2),
            100,
        )?;

        {
            let mut file = std::fs::File::create(&archive_path)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }

        if let Some(expected) = expected_sha256 {
            if let Err(e) = Self::verify_sha256(&archive_path, expected) {
                let _ = std::fs::remove_file(&archive_path);
                return Err(e);
            }
        }

        let extracted = Self::extract_tar_gz(&archive_path, dest_dir);
        let _ = std::fs::remove_file(&archive_path);
        extracted
    }

    /// Extract a local `.tar.gz` archive safely into `dest_dir`, stripping any leading bin/ folder
    /// or preserving executable bits on extracted files.
    pub fn extract_tar_gz(
        archive_path: &Path,
        dest_dir: &Path,
    ) -> Result<Vec<PathBuf>, PocketBridgeError> {
        std::fs::create_dir_all(dest_dir)?;
        let file = std::fs::File::open(archive_path)?;
        let decoder = GzDecoder::new(file);
        let mut archive = Archive::new(decoder);
        let mut extracted = Vec::new();

        for entry_res in archive.entries()? {
            let mut entry = entry_res?;
            let entry_path = entry.path()?.into_owned();
            // Reject path traversal
            if entry_path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                return Err(PocketBridgeError::StorageError(format!(
                    "Unsafe path traversal entry in archive: {}",
                    entry_path.display()
                )));
            }
            if entry.header().entry_type().is_dir() {
                continue;
            }
            let Some(file_name) = entry_path.file_name() else {
                continue;
            };
            let out_path = dest_dir.join(file_name);
            entry.unpack(&out_path)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = entry.header().mode().unwrap_or(0o755);
                let _ = std::fs::set_permissions(
                    &out_path,
                    std::fs::Permissions::from_mode(mode | 0o755),
                );
            }
            extracted.push(out_path);
        }

        Ok(extracted)
    }

    pub fn default_llama_archive_url() -> String {
        if let Ok(override_url) = std::env::var("POCKETBRIDGE_LLAMA_ARCHIVE_URL") {
            if !override_url.trim().is_empty() {
                return override_url;
            }
        }
        let arch = std::env::consts::ARCH;
        format!("{DEFAULT_RELEASE_BASE_URL}/llama-rpc-linux-{arch}.tar.gz")
    }

    pub fn default_ffmpeg_archive_url() -> String {
        if let Ok(override_url) = std::env::var("POCKETBRIDGE_FFMPEG_ARCHIVE_URL") {
            if !override_url.trim().is_empty() {
                return override_url;
            }
        }
        let arch = std::env::consts::ARCH;
        format!("{DEFAULT_RELEASE_BASE_URL}/ffmpeg-static-linux-{arch}.tar.gz")
    }

    /// Ensure RPC-enabled `llama-cli` is available, downloading checksummed archive if missing.
    pub async fn provision_llama_runtime(
        &self,
        expected_sha256: Option<&str>,
    ) -> Result<PathBuf, PocketBridgeError> {
        if let Some(existing) = self.resolve_llama_cli() {
            debug!("llama-cli already available at {}", existing.display());
            return Ok(existing);
        }

        let url = Self::default_llama_archive_url();
        let sha_override = expected_sha256
            .map(|s| s.to_string())
            .or_else(|| std::env::var("POCKETBRIDGE_LLAMA_ARCHIVE_SHA256").ok());

        self.download_and_extract_tar_gz(
            &url,
            sha_override.as_deref(),
            120 * 1024 * 1024,
            &self.bin_dir(),
        )
        .await?;

        self.resolve_llama_cli().ok_or_else(|| {
            PocketBridgeError::StorageError(format!(
                "Downloaded archive from {url} did not contain llama-cli"
            ))
        })
    }

    /// Ensure `ffmpeg` is available, downloading checksummed archive if missing.
    pub async fn provision_ffmpeg(
        &self,
        expected_sha256: Option<&str>,
    ) -> Result<PathBuf, PocketBridgeError> {
        if let Some(existing) = self.resolve_ffmpeg() {
            debug!("ffmpeg already available at {}", existing.display());
            return Ok(existing);
        }

        let url = Self::default_ffmpeg_archive_url();
        let sha_override = expected_sha256
            .map(|s| s.to_string())
            .or_else(|| std::env::var("POCKETBRIDGE_FFMPEG_ARCHIVE_SHA256").ok());

        self.download_and_extract_tar_gz(
            &url,
            sha_override.as_deref(),
            80 * 1024 * 1024,
            &self.bin_dir(),
        )
        .await?;

        self.resolve_ffmpeg().ok_or_else(|| {
            PocketBridgeError::StorageError(format!(
                "Downloaded archive from {url} did not contain ffmpeg"
            ))
        })
    }

    /// Locate bundled `plugins/` directory and copy valid plugin directories into `~/.pocketbridge/plugins/`.
    pub fn extract_bundled_plugins(
        &self,
        source_plugins_dir: Option<&Path>,
    ) -> Result<Vec<String>, PocketBridgeError> {
        let src_dir = match source_plugins_dir {
            Some(p) if p.is_dir() => p.to_path_buf(),
            Some(p) => {
                return Err(PocketBridgeError::PluginError(format!(
                    "Bundled plugins directory does not exist: {}",
                    p.display()
                )));
            }
            None => match find_bundled_plugins_dir(&self.base_dir) {
                Some(p) => p,
                None => return Ok(Vec::new()),
            },
        };

        let dest_root = self.plugins_dir();
        StorageGuard::validate_write_destination(&dest_root, 10 * 1024 * 1024, 50)?;
        std::fs::create_dir_all(&dest_root)?;

        let mut extracted = Vec::new();
        for entry in std::fs::read_dir(&src_dir)? {
            let entry = entry?;
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let manifest_src = path.join("manifest.json");
            if !manifest_src.is_file() {
                continue;
            }
            let Some(plugin_id) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let dest_plugin_dir = dest_root.join(plugin_id);
            std::fs::create_dir_all(&dest_plugin_dir)?;
            std::fs::copy(&manifest_src, dest_plugin_dir.join("manifest.json"))?;

            let payload_src = path.join("payload.bin");
            if payload_src.is_file() {
                std::fs::copy(&payload_src, dest_plugin_dir.join("payload.bin"))?;
            }
            extracted.push(plugin_id.to_string());
        }
        extracted.sort();
        Ok(extracted)
    }

    /// Inspect current host provisioning status without performing network downloads.
    pub fn inspect(&self) -> Result<ProvisionReport, PocketBridgeError> {
        let config_path = self.ensure_default_config()?;
        let plugins_extracted = self.extract_bundled_plugins(None).unwrap_or_default();
        Ok(ProvisionReport {
            base_dir: self.base_dir.clone(),
            llama_cli: self.resolve_llama_cli(),
            ggml_rpc_server: self.resolve_ggml_rpc_server(),
            ffmpeg: self.resolve_ffmpeg(),
            plugins_extracted,
            config_path,
            udev_rule_installed: Self::check_udev_rule_installed(),
        })
    }
}

fn is_executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path) {
            return (meta.permissions().mode() & 0o111) != 0;
        }
    }
    true
}

fn find_workspace_root() -> Option<PathBuf> {
    let mut curr = std::env::current_dir().ok()?;
    for _ in 0..6 {
        if curr.join("third_party/llama.cpp").exists() {
            return Some(curr);
        }
        curr = curr.parent()?.to_path_buf();
    }
    None
}

fn find_bundled_plugins_dir(base_dir: &Path) -> Option<PathBuf> {
    if let Ok(env_dir) = std::env::var("POCKETBRIDGE_PLUGINS_DIR") {
        let p = PathBuf::from(env_dir);
        if p.is_dir() {
            return Some(p);
        }
    }
    let candidates = [
        base_dir.join("share/plugins"),
        PathBuf::from("plugins"),
        PathBuf::from("../plugins"),
        PathBuf::from("../../plugins"),
        PathBuf::from("/usr/share/pocketbridge/plugins"),
    ];
    candidates.into_iter().find(|p| p.is_dir())
}
