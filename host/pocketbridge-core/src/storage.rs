use std::ffi::CString;
use std::mem::MaybeUninit;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::error::PocketBridgeError;

/// Storage preflight assessment for destination filesystem
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoragePreflight {
    pub destination: PathBuf,
    pub existing_ancestor: PathBuf,
    pub available_bytes: u64,
    pub requested_bytes: u64,
    pub safety_margin_bytes: u64,
    pub is_constrained: bool,
}

/// Small write threshold: writes <= 50 MB (configs, manifests, metadata, logs)
pub const SMALL_WRITE_THRESHOLD_BYTES: u64 = 50 * 1024 * 1024;
/// Minimum OS reserve for small metadata/config writes (200 MB)
pub const MIN_METADATA_OS_RESERVE_BYTES: u64 = 200 * 1024 * 1024;
/// Large model / heavy build threshold (500 MB)
pub const LARGE_MODEL_THRESHOLD_BYTES: u64 = 500 * 1024 * 1024;
/// Minimum required free space for large models / heavy builds (5.0 GB)
pub const MIN_LARGE_ARTIFACT_SPACE_BYTES: u64 = 5 * 1024 * 1024 * 1024;

/// Destination filesystem validator
pub struct StorageGuard;

impl StorageGuard {
    /// Walk up path hierarchy until an existing directory is found.
    pub fn find_existing_ancestor(path: &Path) -> PathBuf {
        let mut curr = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .unwrap_or_else(|_| PathBuf::from("."))
                .join(path)
        };

        while !curr.exists() {
            if let Some(parent) = curr.parent() {
                curr = parent.to_path_buf();
            } else {
                return PathBuf::from("/");
            }
        }
        curr
    }

    /// Query available free space (in bytes) on the filesystem backing `path`.
    pub fn get_available_bytes(path: &Path) -> Result<u64, PocketBridgeError> {
        let ancestor = Self::find_existing_ancestor(path);
        let c_path = CString::new(ancestor.as_os_str().as_bytes()).map_err(|e| {
            PocketBridgeError::StorageError(format!("Invalid path for statvfs: {e}"))
        })?;

        let mut stat = MaybeUninit::<libc::statvfs>::uninit();
        let ret = unsafe { libc::statvfs(c_path.as_ptr(), stat.as_mut_ptr()) };
        if ret != 0 {
            return Err(PocketBridgeError::StorageError(format!(
                "Failed to query filesystem stats for {}: {}",
                ancestor.display(),
                std::io::Error::last_os_error()
            )));
        }
        let stat = unsafe { stat.assume_init() };
        let avail_bytes = stat.f_bavail.saturating_mul(stat.f_frsize);
        Ok(avail_bytes)
    }

    /// Evaluates write safety with explicitly provided available bytes (for testing & core logic).
    pub fn validate_write_destination_with_available(
        target_path: &Path,
        estimated_bytes: u64,
        min_reserve_mb: u64,
        available_bytes: u64,
    ) -> Result<StoragePreflight, PocketBridgeError> {
        let ancestor = Self::find_existing_ancestor(target_path);
        let is_constrained = available_bytes < MIN_LARGE_ARTIFACT_SPACE_BYTES;

        // Case A: Small metadata / config / log writes (<= 50 MB)
        if estimated_bytes <= SMALL_WRITE_THRESHOLD_BYTES {
            let required_reserve =
                MIN_METADATA_OS_RESERVE_BYTES.max(min_reserve_mb.saturating_mul(1024 * 1024));
            if available_bytes < estimated_bytes.saturating_add(required_reserve) {
                let avail_mb = available_bytes / (1024 * 1024);
                let req_mb = estimated_bytes / (1024 * 1024);
                let res_mb = required_reserve / (1024 * 1024);
                return Err(PocketBridgeError::StorageError(format!(
                    "Destination partition '{}' is dangerously full ({} MB available). Cannot safely write small configuration/metadata ({} MB requested, {} MB safety reserve required).",
                    ancestor.display(), avail_mb, req_mb, res_mb
                )));
            }

            return Ok(StoragePreflight {
                destination: target_path.to_path_buf(),
                existing_ancestor: ancestor,
                available_bytes,
                requested_bytes: estimated_bytes,
                safety_margin_bytes: required_reserve,
                is_constrained,
            });
        }

        // Case B: Large writes (> 50 MB)
        let safety_margin_bytes =
            (min_reserve_mb.saturating_mul(1024 * 1024)).max(500 * 1024 * 1024); // at least 500 MB reserve
        let needed_total = estimated_bytes.saturating_add(safety_margin_bytes);

        if available_bytes < needed_total {
            let avail_mb = available_bytes / (1024 * 1024);
            let req_mb = estimated_bytes / (1024 * 1024);
            let res_mb = safety_margin_bytes / (1024 * 1024);
            let total_mb = needed_total / (1024 * 1024);
            return Err(PocketBridgeError::StorageError(format!(
                "Insufficient storage on destination '{}': {} MB available, but operation requires {} MB ({} MB write + {} MB safety reserve).\n\
                 Actionable Guidance: Large models and artifacts must target partitions with sufficient capacity (e.g. a mounted external drive or high-capacity volume).",
                ancestor.display(), avail_mb, total_mb, req_mb, res_mb
            )));
        }

        // Case C: Large models / heavy builds (>= 500 MB) on constrained partitions (< 5.0 GB available)
        if estimated_bytes >= LARGE_MODEL_THRESHOLD_BYTES && is_constrained {
            let avail_gb = available_bytes as f64 / 1e9;
            let req_gb = estimated_bytes as f64 / 1e9;
            return Err(PocketBridgeError::StorageError(format!(
                "Large artifact write ({:.2} GB) rejected on constrained partition '{}' ({:.2} GB available).\n\
                 PocketBridge storage policy strictly forbids heavy writes (> 500 MB) to root or shared partitions with < 5.0 GB free space.\n\
                 Actionable Guidance: Direct large model downloads and build artifacts to high-capacity storage with >= 5.0 GB free space.",
                req_gb, ancestor.display(), avail_gb
            )));
        }

        Ok(StoragePreflight {
            destination: target_path.to_path_buf(),
            existing_ancestor: ancestor,
            available_bytes,
            requested_bytes: estimated_bytes,
            safety_margin_bytes,
            is_constrained,
        })
    }

    /// Check the destination filesystem before large writes, enforcing safety margins.
    pub fn validate_write_destination(
        target_path: &Path,
        estimated_bytes: u64,
        min_reserve_mb: u64,
    ) -> Result<StoragePreflight, PocketBridgeError> {
        let available = Self::get_available_bytes(target_path)?;
        Self::validate_write_destination_with_available(
            target_path,
            estimated_bytes,
            min_reserve_mb,
            available,
        )
    }
}
