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
            .connect_timeout(Duration::from_secs(10))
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
        let managed = self.bin_dir().join("llama-cli");
        if is_executable_file(&managed) && llama_cli_supports_rpc(&managed) {
            return Some(managed);
        }

        if let Ok(path_env) = std::env::var("PATH") {
            for dir in path_env.split(':').filter(|s| !s.is_empty()) {
                let candidate = PathBuf::from(dir).join("llama-cli");
                if is_executable_file(&candidate) && llama_cli_supports_rpc(&candidate) {
                    return Some(candidate);
                }
            }
        }

        if let Some(root) = find_workspace_root() {
            for rel in [
                "third_party/llama.cpp/build-host/bin/llama-cli",
                "build-host/bin/llama-cli",
            ] {
                let candidate = root.join(rel);
                if is_executable_file(&candidate) && llama_cli_supports_rpc(&candidate) {
                    return Some(candidate);
                }
            }
        }

        for sys_dir in ["/usr/bin", "/usr/local/bin"] {
            let candidate = PathBuf::from(sys_dir).join("llama-cli");
            if is_executable_file(&candidate) && llama_cli_supports_rpc(&candidate) {
                return Some(candidate);
            }
        }

        None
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
    /// checksum (via `expected_sha256` or fetched `SHA256SUMS`), and extract its files into `dest_dir`.
    /// Never extracts or runs unverified binaries when no valid SHA-256 checksum can be resolved.
    pub async fn download_and_extract_tar_gz(
        &self,
        url: &str,
        expected_sha256: Option<&str>,
        estimated_bytes: u64,
        dest_dir: &Path,
    ) -> Result<Vec<PathBuf>, PocketBridgeError> {
        let resolved_sha256 = match expected_sha256 {
            Some(s) => {
                let trimmed = s.trim();
                if !is_valid_sha256_hex(trimmed) {
                    return Err(PocketBridgeError::StorageError(format!(
                        "Invalid expected SHA-256 digest for {url}: '{trimmed}'"
                    )));
                }
                trimmed.to_string()
            }
            None => self.resolve_sha256_from_sums(url).await?,
        };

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

        if let Err(e) = Self::verify_sha256(&archive_path, &resolved_sha256) {
            let _ = std::fs::remove_file(&archive_path);
            return Err(e);
        }

        let extracted = Self::extract_tar_gz(&archive_path, dest_dir);
        let _ = std::fs::remove_file(&archive_path);
        extracted
    }

    async fn resolve_sha256_from_sums(
        &self,
        archive_url: &str,
    ) -> Result<String, PocketBridgeError> {
        let filename = extract_archive_filename(archive_url).ok_or_else(|| {
            PocketBridgeError::StorageError(format!(
                "Cannot determine archive filename for SHA-256 verification from URL: {archive_url}"
            ))
        })?;

        let mut candidates: Vec<String> = Vec::new();
        if let Ok(sums_override) = std::env::var("POCKETBRIDGE_SHA256SUMS_URL") {
            let trimmed = sums_override.trim();
            if !trimmed.is_empty() {
                candidates.push(trimmed.to_string());
            }
        }
        if let Some(parent_sums) = derive_parent_sha256sums_url(archive_url) {
            if !candidates.contains(&parent_sums) {
                candidates.push(parent_sums);
            }
        }
        let default_sums = format!("{DEFAULT_RELEASE_BASE_URL}/SHA256SUMS");
        if !candidates.contains(&default_sums) {
            candidates.push(default_sums);
        }

        let mut errors: Vec<String> = Vec::new();
        for sums_url in &candidates {
            match self.http.get(sums_url).send().await {
                Ok(resp) if resp.status().is_success() => match resp.text().await {
                    Ok(body) => {
                        if let Some(digest) = parse_sha256sums_for_filename(&body, &filename) {
                            return Ok(digest);
                        }
                        errors.push(format!("{sums_url}: missing entry for '{filename}'"));
                    }
                    Err(e) => errors.push(format!("{sums_url}: failed reading body ({e})")),
                },
                Ok(resp) => errors.push(format!("{sums_url}: HTTP {}", resp.status())),
                Err(e) => errors.push(format!("{sums_url}: {e}")),
            }
        }

        Err(PocketBridgeError::StorageError(format!(
            "Refusing to extract unverified archive '{filename}' from {archive_url}: no valid SHA-256 checksum provided or found in SHA256SUMS ({})",
            errors.join("; ")
        )))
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
            let entry_type = entry.header().entry_type();
            if entry_type.is_dir() {
                continue;
            }
            if entry_type.is_hard_link() {
                return Err(PocketBridgeError::StorageError(format!(
                    "Unsupported hard link entry in archive: {}",
                    entry_path.display()
                )));
            }
            if !entry_type.is_file() && !entry_type.is_symlink() {
                return Err(PocketBridgeError::StorageError(format!(
                    "Unsupported special file entry in archive: {}",
                    entry_path.display()
                )));
            }
            let Some(file_name) = entry_path.file_name() else {
                continue;
            };
            let out_path = dest_dir.join(file_name);
            if entry_type.is_symlink() {
                let link_name = entry.link_name()?.ok_or_else(|| {
                    PocketBridgeError::StorageError(format!(
                        "Symlink entry missing link target in archive: {}",
                        entry_path.display()
                    ))
                })?;
                let link_str = link_name.to_string_lossy();
                if link_str.is_empty()
                    || link_name.is_absolute()
                    || link_str.starts_with('/')
                    || link_str.starts_with('\\')
                    || link_str.contains("..")
                    || link_str.contains('/')
                    || link_str.contains('\\')
                    || link_name.components().any(|c| {
                        matches!(
                            c,
                            std::path::Component::ParentDir
                                | std::path::Component::RootDir
                                | std::path::Component::Prefix(_)
                        )
                    })
                {
                    return Err(PocketBridgeError::StorageError(format!(
                        "Unsafe symlink target '{}' for archive entry '{}'",
                        link_str,
                        entry_path.display()
                    )));
                }
                if out_path.symlink_metadata().is_ok() {
                    let _ = std::fs::remove_file(&out_path);
                }
                entry.unpack(&out_path)?;
                extracted.push(out_path);
                continue;
            }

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
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                std::env::var("POCKETBRIDGE_LLAMA_ARCHIVE_SHA256")
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            });

        self.download_and_extract_tar_gz(
            &url,
            sha_override.as_deref(),
            120 * 1024 * 1024,
            &self.bin_dir(),
        )
        .await?;

        self.resolve_llama_cli().ok_or_else(|| {
            PocketBridgeError::StorageError(format!(
                "Downloaded archive from {url} did not contain an RPC-capable llama-cli"
            ))
        })
    }

    /// Ensure `ffmpeg` is available via `PATH` or `bin_dir()`, or download only if an explicit
    /// `POCKETBRIDGE_FFMPEG_ARCHIVE_URL` (with checksum) or verified `SHA256SUMS` entry exists.
    pub async fn provision_ffmpeg(
        &self,
        expected_sha256: Option<&str>,
    ) -> Result<PathBuf, PocketBridgeError> {
        if let Some(existing) = self.resolve_ffmpeg() {
            debug!("ffmpeg already available at {}", existing.display());
            return Ok(existing);
        }

        let custom_url = std::env::var("POCKETBRIDGE_FFMPEG_ARCHIVE_URL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let sha_override = expected_sha256
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| {
                std::env::var("POCKETBRIDGE_FFMPEG_ARCHIVE_SHA256")
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            });

        let (url, verified_sha) = if let Some(u) = custom_url {
            let sha = match sha_override {
                Some(s) => s,
                None => self.resolve_sha256_from_sums(&u).await.map_err(|e| {
                    PocketBridgeError::StorageError(format!(
                        "Cannot download ffmpeg from {u} without POCKETBRIDGE_FFMPEG_ARCHIVE_SHA256 or a verified SHA256SUMS entry ({e}). Install ffmpeg via your system package manager (e.g. `sudo apt install ffmpeg`, `sudo pacman -S ffmpeg`, or `sudo dnf install ffmpeg`)."
                    ))
                })?,
            };
            (u, sha)
        } else {
            let default_url = Self::default_ffmpeg_archive_url();
            let sha = match sha_override {
                Some(s) => s,
                None => self.resolve_sha256_from_sums(&default_url).await.map_err(|_| {
                    PocketBridgeError::StorageError(
                        "ffmpeg was not found on PATH or in ~/.pocketbridge/bin/, and no verified ffmpeg release archive is published in SHA256SUMS. Install ffmpeg using your system package manager (e.g. `sudo apt install ffmpeg`, `sudo pacman -S ffmpeg`, `sudo dnf install ffmpeg`) or set POCKETBRIDGE_FFMPEG_ARCHIVE_URL and POCKETBRIDGE_FFMPEG_ARCHIVE_SHA256.".to_string(),
                    )
                })?,
            };
            (default_url, sha)
        };

        self.download_and_extract_tar_gz(
            &url,
            Some(&verified_sha),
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

pub fn llama_cli_supports_rpc(path: &Path) -> bool {
    let mut cmd = std::process::Command::new(path);
    cmd.arg("--help");
    if let Some(bin_dir) = path.parent() {
        let existing = std::env::var("LD_LIBRARY_PATH").unwrap_or_default();
        let ld_path = if existing.is_empty() {
            bin_dir.display().to_string()
        } else {
            format!("{}:{}", bin_dir.display(), existing)
        };
        cmd.env("LD_LIBRARY_PATH", ld_path);
    }
    match cmd.output() {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            stdout.contains("--rpc") || stderr.contains("--rpc")
        }
        Err(_) => false,
    }
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit())
}

fn extract_archive_filename(url: &str) -> Option<String> {
    let clean = url.split(['?', '#']).next().unwrap_or(url);
    let name = clean.rsplit('/').next()?.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

fn derive_parent_sha256sums_url(url: &str) -> Option<String> {
    let clean = url.split(['?', '#']).next().unwrap_or(url);
    let idx = clean.rfind('/')?;
    if idx == 0 {
        return None;
    }
    Some(format!("{}/SHA256SUMS", &clean[..idx]))
}

pub fn parse_sha256sums_for_filename(contents: &str, target_filename: &str) -> Option<String> {
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let digest = parts.next()?.trim();
        let rest = parts.next()?.trim();
        if !is_valid_sha256_hex(digest) {
            continue;
        }
        let entry_name = rest.trim_start_matches('*').trim();
        let stripped = entry_name.strip_prefix("./").unwrap_or(entry_name);
        if entry_name == target_filename
            || stripped == target_filename
            || Path::new(stripped).file_name().and_then(|n| n.to_str()) == Some(target_filename)
        {
            return Some(digest.to_ascii_lowercase());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn make_test_tar_gz(binary_name: &str, body: &[u8]) -> Vec<u8> {
        let mut tar_buf = Vec::new();
        {
            let enc = flate2::write::GzEncoder::new(&mut tar_buf, flate2::Compression::default());
            let mut builder = tar::Builder::new(enc);
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, format!("bin/{binary_name}"), body)
                .unwrap();
            let enc = builder.into_inner().unwrap();
            enc.finish().unwrap();
        }
        tar_buf
    }

    async fn spawn_http_mock(
        routes: Vec<(String, u16, Vec<u8>)>,
    ) -> (String, tokio::sync::oneshot::Sender<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    res = listener.accept() => {
                        let Ok((mut sock, _)) = res else { break };
                        let routes_clone = routes.clone();
                        tokio::spawn(async move {
                            let mut buf = [0u8; 4096];
                            let n = sock.read(&mut buf).await.unwrap_or(0);
                            if n == 0 {
                                return;
                            }
                            let req = String::from_utf8_lossy(&buf[..n]);
                            let path = req
                                .lines()
                                .next()
                                .and_then(|l| l.split_whitespace().nth(1))
                                .unwrap_or("/");
                            let (status, body) = routes_clone
                                .iter()
                                .find(|(p, _, _)| p == path)
                                .map(|(_, s, b)| (*s, b.clone()))
                                .unwrap_or((404, b"not found".to_vec()));
                            let header = format!(
                                "HTTP/1.1 {status} {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                if status == 200 { "OK" } else { "Not Found" },
                                body.len()
                            );
                            let _ = sock.write_all(header.as_bytes()).await;
                            let _ = sock.write_all(&body).await;
                            let _ = sock.shutdown().await;
                        });
                    }
                }
            }
        });

        (format!("http://{addr}"), stop_tx)
    }

    #[tokio::test]
    async fn test_download_rejects_unverified_archive_without_sha256sums() {
        let temp = tempfile::tempdir().unwrap();
        let prov = RuntimeProvisioner::with_base_dir(temp.path());
        let tar_bytes = make_test_tar_gz("llama-cli", b"#!/bin/sh\necho '--rpc'\n");

        let (base_url, stop) =
            spawn_http_mock(vec![("/llama-rpc.tar.gz".into(), 200, tar_bytes)]).await;

        let err = prov
            .download_and_extract_tar_gz(
                &format!("{base_url}/llama-rpc.tar.gz"),
                None,
                1024,
                &prov.bin_dir(),
            )
            .await
            .unwrap_err();
        let _ = stop.send(());

        assert!(
            matches!(err, PocketBridgeError::StorageError(_)),
            "Expected StorageError when SHA256SUMS is missing, got: {err:?}"
        );
        assert!(
            !prov.bin_dir().join("llama-cli").exists(),
            "Unverified archive must never be extracted"
        );
    }

    #[tokio::test]
    async fn test_download_verifies_via_sha256sums_and_rejects_mismatch() {
        let temp = tempfile::tempdir().unwrap();
        let prov = RuntimeProvisioner::with_base_dir(temp.path());
        let tar_bytes = make_test_tar_gz("llama-cli", b"#!/bin/sh\necho '--rpc'\n");
        let digest = format!("{:x}", Sha256::digest(&tar_bytes));
        let sums = format!("{digest}  llama-rpc.tar.gz\n");

        let (base_url, stop) = spawn_http_mock(vec![
            ("/llama-rpc.tar.gz".into(), 200, tar_bytes.clone()),
            ("/SHA256SUMS".into(), 200, sums.into_bytes()),
        ])
        .await;

        let extracted = prov
            .download_and_extract_tar_gz(
                &format!("{base_url}/llama-rpc.tar.gz"),
                None,
                1024,
                &prov.bin_dir(),
            )
            .await
            .unwrap();
        let _ = stop.send(());
        assert_eq!(extracted.len(), 1);
        assert!(prov.bin_dir().join("llama-cli").is_file());

        // Mismatched SHA256SUMS entry must fail and not extract
        let temp_bad = tempfile::tempdir().unwrap();
        let prov_bad = RuntimeProvisioner::with_base_dir(temp_bad.path());
        let bad_sums = format!("{}  llama-rpc.tar.gz\n", "a".repeat(64));
        let (bad_url, stop_bad) = spawn_http_mock(vec![
            ("/llama-rpc.tar.gz".into(), 200, tar_bytes),
            ("/SHA256SUMS".into(), 200, bad_sums.into_bytes()),
        ])
        .await;

        let err = prov_bad
            .download_and_extract_tar_gz(
                &format!("{bad_url}/llama-rpc.tar.gz"),
                None,
                1024,
                &prov_bad.bin_dir(),
            )
            .await
            .unwrap_err();
        let _ = stop_bad.send(());
        assert!(err.to_string().contains("SHA-256 verification failed"));
        assert!(!prov_bad.bin_dir().join("llama-cli").exists());
    }

    #[test]
    fn test_llama_cli_supports_rpc_rejects_non_rpc_binary() {
        let temp = tempfile::tempdir().unwrap();
        let non_rpc = temp.path().join("llama-cli-no-rpc");
        let with_rpc = temp.path().join("llama-cli-rpc");

        std::fs::write(&non_rpc, "#!/bin/sh\necho 'usage: llama-cli -m model'\n").unwrap();
        std::fs::write(
            &with_rpc,
            "#!/bin/sh\necho 'usage: llama-cli --rpc host:port'\n",
        )
        .unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&non_rpc, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::set_permissions(&with_rpc, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        assert!(!llama_cli_supports_rpc(&non_rpc));
        assert!(llama_cli_supports_rpc(&with_rpc));
    }

    #[test]
    fn test_extract_tar_gz_allows_same_dir_symlink_and_rejects_hardlink_and_traversal_symlink() {
        let temp = tempfile::tempdir().unwrap();

        // 1. Legitimate same-directory symlink: libllama.so -> libllama.so.0
        let good_archive = temp.path().join("good_symlink.tar.gz");
        {
            let f = std::fs::File::create(&good_archive).unwrap();
            let enc = flate2::write::GzEncoder::new(f, flate2::Compression::default());
            let mut builder = tar::Builder::new(enc);

            let so_body = b"ELF_FAKE";
            let mut file_hdr = tar::Header::new_gnu();
            file_hdr.set_size(so_body.len() as u64);
            file_hdr.set_mode(0o755);
            file_hdr.set_cksum();
            builder
                .append_data(&mut file_hdr, "bin/libllama.so.0", &so_body[..])
                .unwrap();

            let mut sym_hdr = tar::Header::new_gnu();
            sym_hdr.set_entry_type(tar::EntryType::Symlink);
            sym_hdr.set_size(0);
            sym_hdr.set_mode(0o777);
            sym_hdr.set_link_name("libllama.so.0").unwrap();
            sym_hdr.set_cksum();
            builder
                .append_data(&mut sym_hdr, "bin/libllama.so", &[][..])
                .unwrap();

            builder.into_inner().unwrap().finish().unwrap();
        }
        let good_dest = temp.path().join("good_dest");
        let extracted = RuntimeProvisioner::extract_tar_gz(&good_archive, &good_dest).unwrap();
        assert_eq!(extracted.len(), 2);
        assert!(good_dest
            .join("libllama.so")
            .symlink_metadata()
            .unwrap()
            .file_type()
            .is_symlink());

        // 2. Hardlink rejected
        let hard_archive = temp.path().join("hardlink.tar.gz");
        {
            let f = std::fs::File::create(&hard_archive).unwrap();
            let enc = flate2::write::GzEncoder::new(f, flate2::Compression::default());
            let mut builder = tar::Builder::new(enc);
            let mut hdr = tar::Header::new_gnu();
            hdr.set_entry_type(tar::EntryType::Link);
            hdr.set_size(0);
            hdr.set_link_name("libllama.so.0").unwrap();
            hdr.set_cksum();
            builder.append_data(&mut hdr, "bin/hard", &[][..]).unwrap();
            builder.into_inner().unwrap().finish().unwrap();
        }
        assert!(
            RuntimeProvisioner::extract_tar_gz(&hard_archive, &temp.path().join("h_dest")).is_err()
        );

        // 3. Relative path symlink with slash or .. rejected
        for bad_target in ["../evil", "sub/evil", "sub\\evil"] {
            let bad_archive = temp.path().join("bad_sym.tar.gz");
            {
                let f = std::fs::File::create(&bad_archive).unwrap();
                let enc = flate2::write::GzEncoder::new(f, flate2::Compression::default());
                let mut builder = tar::Builder::new(enc);
                let mut hdr = tar::Header::new_gnu();
                hdr.set_entry_type(tar::EntryType::Symlink);
                hdr.set_size(0);
                hdr.set_link_name(bad_target).unwrap();
                hdr.set_cksum();
                builder.append_data(&mut hdr, "bin/bad", &[][..]).unwrap();
                builder.into_inner().unwrap().finish().unwrap();
            }
            assert!(
                RuntimeProvisioner::extract_tar_gz(&bad_archive, &temp.path().join("b_dest"))
                    .is_err(),
                "Expected rejection for symlink target '{bad_target}'"
            );
        }
    }
}
