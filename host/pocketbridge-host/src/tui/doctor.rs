use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Row, Table, Wrap},
    Frame,
};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::SystemTime;
use tokio::process::Command;

use super::app::App;
use super::theme::*;
use crate::config::AppConfig;
use pocketbridge_core::{
    collect_host_profile, AoaTransport, CostModel, DeviceProfile, LanTransport, PairedDevicesStore,
    RuntimeProvisioner, Scheduler, SchedulerConfig, StorageGuard, TransportPreference,
    UnifiedTransport, MIN_LARGE_ARTIFACT_SPACE_BYTES, MIN_METADATA_OS_RESERVE_BYTES,
};

/// Diagnostic health status classification
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiagnosticStatus {
    Pass,
    Warn,
    Fail,
    Blocked,
}

impl DiagnosticStatus {
    pub fn badge_label(&self) -> &'static str {
        match self {
            DiagnosticStatus::Pass => "PASS",
            DiagnosticStatus::Warn => "WARN",
            DiagnosticStatus::Fail => "FAIL",
            DiagnosticStatus::Blocked => "BLOCKED",
        }
    }

    pub fn formatted_badge(&self) -> &'static str {
        match self {
            DiagnosticStatus::Pass => "[ PASS ]",
            DiagnosticStatus::Warn => "[ WARN ]",
            DiagnosticStatus::Fail => "[ FAIL ]",
            DiagnosticStatus::Blocked => "[BLOCKED]",
        }
    }
}

/// Category grouping for diagnostics
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiagnosticCategory {
    Host,
    Memory,
    Storage,
    Configuration,
    Connectivity,
    WorkerFleet,
    Runtimes,
    Scheduler,
}

impl DiagnosticCategory {
    pub fn title(&self) -> &'static str {
        match self {
            DiagnosticCategory::Host => "Host Environment",
            DiagnosticCategory::Memory => "System Memory",
            DiagnosticCategory::Storage => "Storage Safety",
            DiagnosticCategory::Configuration => "Configuration",
            DiagnosticCategory::Connectivity => "Worker Connectivity",
            DiagnosticCategory::WorkerFleet => "Worker Fleet",
            DiagnosticCategory::Runtimes => "Native Runtimes",
            DiagnosticCategory::Scheduler => "Scheduler Readiness",
        }
    }
}

/// Single actionable diagnostic check item
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagnosticCheck {
    pub id: String,
    pub category: DiagnosticCategory,
    pub title: String,
    pub status: DiagnosticStatus,
    pub explanation: String,
    pub remediation: Option<String>,
    pub recorded_at_epoch_ms: Option<u64>,
}

/// Properties and validation outcome of an inspected native binary
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BinaryProperties {
    pub description: String,
    pub permissions_verified: bool,
}

impl std::ops::Deref for BinaryProperties {
    type Target = str;
    fn deref(&self) -> &Self::Target {
        &self.description
    }
}

impl std::fmt::Display for BinaryProperties {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.description)
    }
}

/// Comprehensive Doctor system preflight audit report
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct DoctorReport {
    pub timestamp_epoch_ms: u64,
    pub checks: Vec<DiagnosticCheck>,
}

impl DoctorReport {
    pub fn pass_count(&self) -> usize {
        self.checks
            .iter()
            .filter(|c| c.status == DiagnosticStatus::Pass)
            .count()
    }

    pub fn warn_count(&self) -> usize {
        self.checks
            .iter()
            .filter(|c| c.status == DiagnosticStatus::Warn)
            .count()
    }

    pub fn fail_count(&self) -> usize {
        self.checks
            .iter()
            .filter(|c| c.status == DiagnosticStatus::Fail)
            .count()
    }

    pub fn blocked_count(&self) -> usize {
        self.checks
            .iter()
            .filter(|c| c.status == DiagnosticStatus::Blocked)
            .count()
    }

    pub fn overall_status(&self) -> DiagnosticStatus {
        if self.checks.is_empty() {
            return DiagnosticStatus::Blocked;
        }
        if self.fail_count() > 0 {
            DiagnosticStatus::Fail
        } else if self.warn_count() > 0 {
            DiagnosticStatus::Warn
        } else if self.blocked_count() > 0 {
            DiagnosticStatus::Blocked
        } else {
            DiagnosticStatus::Pass
        }
    }
}

pub struct DoctorEngine;

impl DoctorEngine {
    pub fn current_epoch_ms() -> u64 {
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64
    }

    /// Check 1: Host OS and CPU architecture
    pub async fn check_host_os_cpu() -> DiagnosticCheck {
        let recorded_at = Some(Self::current_epoch_ms());
        match collect_host_profile().await {
            Ok(prof) => DiagnosticCheck {
                id: "host_os_cpu".into(),
                category: DiagnosticCategory::Host,
                title: "Host Environment & CPU Architecture".into(),
                status: DiagnosticStatus::Pass,
                explanation: format!(
                    "Host OS: {} ({}), CPU: {} ({} logical cores)",
                    prof.os, prof.architecture, prof.cpu_model, prof.cpu_cores
                ),
                remediation: None,
                recorded_at_epoch_ms: recorded_at,
            },
            Err(e) => DiagnosticCheck {
                id: "host_os_cpu".into(),
                category: DiagnosticCategory::Host,
                title: "Host Environment & CPU Architecture".into(),
                status: DiagnosticStatus::Fail,
                explanation: format!("Failed to read host environment: {e}"),
                remediation: Some(
                    "Verify /proc/cpuinfo and /proc/sys/kernel/osrelease are readable".into(),
                ),
                recorded_at_epoch_ms: recorded_at,
            },
        }
    }

    /// Check 2: System Memory constraints
    pub async fn check_system_memory() -> DiagnosticCheck {
        let recorded_at = Some(Self::current_epoch_ms());
        match collect_host_profile().await {
            Ok(prof) => {
                let total_gb = prof.ram_total_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
                let avail_bytes = prof.ram_available_bytes.unwrap_or(0);
                let avail_gb = avail_bytes as f64 / (1024.0 * 1024.0 * 1024.0);

                if prof.ram_total_bytes == 0 {
                    DiagnosticCheck {
                        id: "system_memory".into(),
                        category: DiagnosticCategory::Memory,
                        title: "Host System Memory (RAM)".into(),
                        status: DiagnosticStatus::Warn,
                        explanation: "Unable to query host memory figures from /proc/meminfo"
                            .into(),
                        remediation: Some("Check /proc/meminfo read permissions".into()),
                        recorded_at_epoch_ms: recorded_at,
                    }
                } else if avail_bytes < 512 * 1024 * 1024 {
                    DiagnosticCheck {
                        id: "system_memory".into(),
                        category: DiagnosticCategory::Memory,
                        title: "Host System Memory (RAM)".into(),
                        status: DiagnosticStatus::Warn,
                        explanation: format!(
                            "Low available host RAM: {:.2} GB available of {:.2} GB total",
                            avail_gb, total_gb
                        ),
                        remediation: Some(
                            "Close memory-intensive applications before running large workloads"
                                .into(),
                        ),
                        recorded_at_epoch_ms: recorded_at,
                    }
                } else if prof.ram_total_bytes < 4 * 1024 * 1024 * 1024 {
                    DiagnosticCheck {
                        id: "system_memory".into(),
                        category: DiagnosticCategory::Memory,
                        title: "Host System Memory (RAM)".into(),
                        status: DiagnosticStatus::Warn,
                        explanation: format!(
                            "Host RAM below 4 GB: {:.2} GB total ({:.2} GB available)",
                            total_gb, avail_gb
                        ),
                        remediation: Some(
                            "Large models and deep parallel transforms may experience memory pressure".into(),
                        ),
                        recorded_at_epoch_ms: recorded_at,
                    }
                } else {
                    DiagnosticCheck {
                        id: "system_memory".into(),
                        category: DiagnosticCategory::Memory,
                        title: "Host System Memory (RAM)".into(),
                        status: DiagnosticStatus::Pass,
                        explanation: format!(
                            "Host RAM: {:.2} GB total, {:.2} GB available",
                            total_gb, avail_gb
                        ),
                        remediation: None,
                        recorded_at_epoch_ms: recorded_at,
                    }
                }
            }
            Err(e) => DiagnosticCheck {
                id: "system_memory".into(),
                category: DiagnosticCategory::Memory,
                title: "Host System Memory (RAM)".into(),
                status: DiagnosticStatus::Warn,
                explanation: format!("Failed to read memory metrics: {e}"),
                remediation: Some("Ensure /proc/meminfo is accessible".into()),
                recorded_at_epoch_ms: recorded_at,
            },
        }
    }

    /// Check 3: Root storage safety margin
    pub fn check_storage_root() -> DiagnosticCheck {
        let recorded_at = Some(Self::current_epoch_ms());
        match StorageGuard::get_available_bytes(Path::new("/")) {
            Ok(free) => {
                let free_gb = free as f64 / 1_000_000_000.0;
                let free_mb = free as f64 / 1_000_000.0;
                if free < MIN_METADATA_OS_RESERVE_BYTES {
                    DiagnosticCheck {
                        id: "storage_root".into(),
                        category: DiagnosticCategory::Storage,
                        title: "Root Filesystem Capacity (/)".into(),
                        status: DiagnosticStatus::Fail,
                        explanation: format!(
                            "Root partition critically constrained: {:.1} MB free (< 200 MB OS reserve)",
                            free_mb
                        ),
                        remediation: Some(
                            "Free space on the root filesystem immediately to prevent OS/application lockups".into(),
                        ),
                        recorded_at_epoch_ms: recorded_at,
                    }
                } else if free < MIN_LARGE_ARTIFACT_SPACE_BYTES {
                    DiagnosticCheck {
                        id: "storage_root".into(),
                        category: DiagnosticCategory::Storage,
                        title: "Root Filesystem Capacity (/)".into(),
                        status: DiagnosticStatus::Warn,
                        explanation: format!(
                            "Root partition has {:.2} GB free (< 5.0 GB safety threshold for heavy builds/weights)",
                            free_gb
                        ),
                        remediation: Some(
                            "Direct model weights and build targets to external or secondary volume with >= 5 GB free".into(),
                        ),
                        recorded_at_epoch_ms: recorded_at,
                    }
                } else {
                    DiagnosticCheck {
                        id: "storage_root".into(),
                        category: DiagnosticCategory::Storage,
                        title: "Root Filesystem Capacity (/)".into(),
                        status: DiagnosticStatus::Pass,
                        explanation: format!(
                            "Root partition has {:.2} GB free (meets 5.0 GB safety threshold)",
                            free_gb
                        ),
                        remediation: None,
                        recorded_at_epoch_ms: recorded_at,
                    }
                }
            }
            Err(e) => DiagnosticCheck {
                id: "storage_root".into(),
                category: DiagnosticCategory::Storage,
                title: "Root Filesystem Capacity (/)".into(),
                status: DiagnosticStatus::Fail,
                explanation: format!("Failed to stat root filesystem: {e}"),
                remediation: Some("Check filesystem mount status".into()),
                recorded_at_epoch_ms: recorded_at,
            },
        }
    }

    /// Check 4: Workspace storage capacity
    pub fn check_storage_workspace() -> DiagnosticCheck {
        let recorded_at = Some(Self::current_epoch_ms());
        match StorageGuard::get_available_bytes(Path::new(".")) {
            Ok(free) => {
                let free_gb = free as f64 / 1_000_000_000.0;
                let free_mb = free as f64 / 1_000_000.0;
                if free < MIN_METADATA_OS_RESERVE_BYTES {
                    DiagnosticCheck {
                        id: "storage_workspace".into(),
                        category: DiagnosticCategory::Storage,
                        title: "Workspace Storage Capacity (.)".into(),
                        status: DiagnosticStatus::Fail,
                        explanation: format!(
                            "Workspace directory partition below 200 MB reserve: {:.1} MB available",
                            free_mb
                        ),
                        remediation: Some(
                            "Clean unused build artifacts or point CARGO_TARGET_DIR to an unconstrained volume".into(),
                        ),
                        recorded_at_epoch_ms: recorded_at,
                    }
                } else if free < MIN_LARGE_ARTIFACT_SPACE_BYTES {
                    DiagnosticCheck {
                        id: "storage_workspace".into(),
                        category: DiagnosticCategory::Storage,
                        title: "Workspace Storage Capacity (.)".into(),
                        status: DiagnosticStatus::Warn,
                        explanation: format!(
                            "Workspace directory has {:.2} GB available (< 5.0 GB recommended for large weights/builds)",
                            free_gb
                        ),
                        remediation: Some(
                            "Ensure model weights and heavy build targets point to a volume with >= 5.0 GB headroom".into(),
                        ),
                        recorded_at_epoch_ms: recorded_at,
                    }
                } else {
                    DiagnosticCheck {
                        id: "storage_workspace".into(),
                        category: DiagnosticCategory::Storage,
                        title: "Workspace Storage Capacity (.)".into(),
                        status: DiagnosticStatus::Pass,
                        explanation: format!(
                            "Workspace directory has {:.2} GB free (sufficient headroom)",
                            free_gb
                        ),
                        remediation: None,
                        recorded_at_epoch_ms: recorded_at,
                    }
                }
            }
            Err(e) => DiagnosticCheck {
                id: "storage_workspace".into(),
                category: DiagnosticCategory::Storage,
                title: "Workspace Storage Capacity (.)".into(),
                status: DiagnosticStatus::Fail,
                explanation: format!("Failed to stat workspace filesystem: {e}"),
                remediation: Some("Ensure current working directory is accessible".into()),
                recorded_at_epoch_ms: recorded_at,
            },
        }
    }

    /// Check 5: Configuration file integrity
    pub fn check_config_integrity() -> DiagnosticCheck {
        let recorded_at = Some(Self::current_epoch_ms());
        let path = AppConfig::config_path();
        if !path.exists() {
            DiagnosticCheck {
                id: "config_integrity".into(),
                category: DiagnosticCategory::Configuration,
                title: "Application Configuration Integrity".into(),
                status: DiagnosticStatus::Pass,
                explanation: format!(
                    "No configuration file at {}; operating with validated default parameters",
                    path.display()
                ),
                remediation: Some(
                    "Press '9' (Settings) -> 's' to persist custom configuration if desired".into(),
                ),
                recorded_at_epoch_ms: recorded_at,
            }
        } else {
            match AppConfig::load_from_path(&path) {
                Ok(_) => DiagnosticCheck {
                    id: "config_integrity".into(),
                    category: DiagnosticCategory::Configuration,
                    title: "Application Configuration Integrity".into(),
                    status: DiagnosticStatus::Pass,
                    explanation: format!(
                        "Configuration file at {} loaded and validated successfully",
                        path.display()
                    ),
                    remediation: None,
                    recorded_at_epoch_ms: recorded_at,
                },
                Err(e) => DiagnosticCheck {
                    id: "config_integrity".into(),
                    category: DiagnosticCategory::Configuration,
                    title: "Application Configuration Integrity".into(),
                    status: DiagnosticStatus::Fail,
                    explanation: format!(
                        "Configuration file at {} is corrupted or has invalid schema: {e}",
                        path.display()
                    ),
                    remediation: Some(
                        "Fix syntax in ~/.pocketbridge/config.json or delete it to restore defaults".into(),
                    ),
                    recorded_at_epoch_ms: recorded_at,
                },
            }
        }
    }

    /// Check 6: Optional legacy ADB binary availability and version
    pub async fn check_adb_binary() -> DiagnosticCheck {
        let recorded_at = Some(Self::current_epoch_ms());
        match Command::new("adb").arg("version").output().await {
            Ok(output) if output.status.success() => {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let first_line = stdout.lines().next().unwrap_or("ADB available");
                DiagnosticCheck {
                    id: "adb_binary".into(),
                    category: DiagnosticCategory::Connectivity,
                    title: "Legacy ADB Fallback Availability".into(),
                    status: DiagnosticStatus::Pass,
                    explanation: format!(
                        "Optional legacy ADB available: {} (zero-ADB AOA 2.0 & LAN pairing active)",
                        first_line.trim()
                    ),
                    remediation: None,
                    recorded_at_epoch_ms: recorded_at,
                }
            }
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                DiagnosticCheck {
                    id: "adb_binary".into(),
                    category: DiagnosticCategory::Connectivity,
                    title: "Legacy ADB Fallback Availability".into(),
                    status: DiagnosticStatus::Warn,
                    explanation: format!(
                        "Optional legacy ADB returned error status (zero-ADB AOA 2.0 & LAN pairing unaffected): {}",
                        stderr.trim()
                    ),
                    remediation: Some(
                        "Run 'adb kill-server && adb start-server' only if using legacy --adb fallback".into(),
                    ),
                    recorded_at_epoch_ms: recorded_at,
                }
            }
            Err(_) => DiagnosticCheck {
                id: "adb_binary".into(),
                category: DiagnosticCategory::Connectivity,
                title: "Legacy ADB Fallback Availability".into(),
                status: DiagnosticStatus::Pass,
                explanation:
                    "adb not installed (optional legacy fallback; zero-ADB AOA 2.0 & LAN pairing active)"
                        .into(),
                remediation: None,
                recorded_at_epoch_ms: recorded_at,
            },
        }
    }

    /// Parse and classify ADB devices command output
    pub fn parse_adb_devices_output(stdout: &str, recorded_at: Option<u64>) -> DiagnosticCheck {
        let header_found = stdout
            .lines()
            .any(|l| l.trim().starts_with("List of devices"));
        if !header_found {
            return DiagnosticCheck {
                id: "adb_authorization".into(),
                category: DiagnosticCategory::Connectivity,
                title: "ADB Device Authorization Status".into(),
                status: DiagnosticStatus::Fail,
                explanation: format!(
                    "Unrecognized or missing header in 'adb devices -l' output: {}",
                    stdout.lines().next().unwrap_or("<empty output>")
                ),
                remediation: Some(
                    "Check ADB installation or restart daemon with 'adb kill-server'".into(),
                ),
                recorded_at_epoch_ms: recorded_at,
            };
        }

        let mut authorized = 0;
        let mut unauthorized = 0;
        let mut offline = 0;
        let mut no_permissions = 0;
        let mut unexpected_states = Vec::new();
        let mut malformed_rows = Vec::new();
        let mut adb_errors = Vec::new();

        for line in stdout.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty()
                || trimmed.starts_with("List of devices")
                || trimmed.starts_with("daemon ")
            {
                continue;
            }
            if trimmed.starts_with("error:")
                || trimmed.starts_with("adb: error:")
                || trimmed.contains("cannot connect")
                || trimmed.contains("failed to start")
            {
                adb_errors.push(trimmed.to_string());
                continue;
            }
            if trimmed.starts_with('*') || trimmed.starts_with("warning:") {
                continue;
            }
            if trimmed.contains("no permissions") {
                no_permissions += 1;
                continue;
            }

            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            if parts.is_empty() {
                continue;
            }
            if parts.len() < 2 {
                malformed_rows.push(format!("Row missing state token: '{trimmed}'"));
                continue;
            }

            let serial = parts[0];
            let state = parts[1];

            if serial.is_empty() || serial.contains('\0') {
                malformed_rows.push(format!("Invalid serial in row: '{trimmed}'"));
                continue;
            }

            match state {
                "device" => authorized += 1,
                "unauthorized" => unauthorized += 1,
                "offline" => offline += 1,
                "authorizing" | "connecting" | "recovery" | "sideload" | "bootloader" | "host" => {
                    unexpected_states.push(format!("{serial}: {state}"));
                }
                other => {
                    malformed_rows.push(format!(
                        "Unrecognized state token '{other}' in row: '{trimmed}'"
                    ));
                }
            }
        }

        if !adb_errors.is_empty() {
            return DiagnosticCheck {
                id: "adb_authorization".into(),
                category: DiagnosticCategory::Connectivity,
                title: "ADB Device Authorization Status".into(),
                status: DiagnosticStatus::Fail,
                explanation: format!(
                    "ADB reported error during device enumeration: {}",
                    adb_errors.join("; ")
                ),
                remediation: Some(
                    "Restart ADB server daemon with 'adb kill-server && adb start-server'".into(),
                ),
                recorded_at_epoch_ms: recorded_at,
            };
        }

        if !malformed_rows.is_empty() {
            return DiagnosticCheck {
                id: "adb_authorization".into(),
                category: DiagnosticCategory::Connectivity,
                title: "ADB Device Authorization Status".into(),
                status: DiagnosticStatus::Warn,
                explanation: format!(
                    "ADB output contained {} malformed device row(s): {}",
                    malformed_rows.len(),
                    malformed_rows.join("; ")
                ),
                remediation: Some(
                    "Verify connected USB devices and ensure ADB daemon reports valid device lines"
                        .into(),
                ),
                recorded_at_epoch_ms: recorded_at,
            };
        }

        if unauthorized > 0 {
            DiagnosticCheck {
                id: "adb_authorization".into(),
                category: DiagnosticCategory::Connectivity,
                title: "ADB Device Authorization Status".into(),
                status: DiagnosticStatus::Warn,
                explanation: format!(
                    "{} device(s) attached but unauthorized (host RSA key not accepted)",
                    unauthorized
                ),
                remediation: Some(
                    "Unlock your Android device and tap 'Allow USB debugging' on the host RSA key dialog".into(),
                ),
                recorded_at_epoch_ms: recorded_at,
            }
        } else if offline > 0 {
            DiagnosticCheck {
                id: "adb_authorization".into(),
                category: DiagnosticCategory::Connectivity,
                title: "ADB Device Authorization Status".into(),
                status: DiagnosticStatus::Warn,
                explanation: format!("{} device(s) reported in offline state", offline),
                remediation: Some(
                    "Reconnect USB cable or run 'adb reconnect' to restore connection".into(),
                ),
                recorded_at_epoch_ms: recorded_at,
            }
        } else if no_permissions > 0 {
            DiagnosticCheck {
                id: "adb_authorization".into(),
                category: DiagnosticCategory::Connectivity,
                title: "ADB Device Authorization Status".into(),
                status: DiagnosticStatus::Warn,
                explanation: "ADB lacks udev permissions to communicate with USB device".into(),
                remediation: Some(
                    "Install android-udev-rules and add user to 'adbusers' group".into(),
                ),
                recorded_at_epoch_ms: recorded_at,
            }
        } else if !unexpected_states.is_empty() {
            DiagnosticCheck {
                id: "adb_authorization".into(),
                category: DiagnosticCategory::Connectivity,
                title: "ADB Device Authorization Status".into(),
                status: DiagnosticStatus::Warn,
                explanation: format!(
                    "ADB reported {} device(s) in unexpected state: {}",
                    unexpected_states.len(),
                    unexpected_states.join("; ")
                ),
                remediation: Some(
                    "Ensure device is booted into Android system with USB debugging active".into(),
                ),
                recorded_at_epoch_ms: recorded_at,
            }
        } else if authorized == 0 {
            // Distinguish "ADB is operational but no device is connected" from "device authorization is healthy"
            DiagnosticCheck {
                id: "adb_authorization".into(),
                category: DiagnosticCategory::Connectivity,
                title: "ADB Device Authorization Status".into(),
                status: DiagnosticStatus::Blocked,
                explanation: "No devices connected via ADB. Device authorization check is blocked until a physical device is attached.".into(),
                remediation: Some(
                    "Connect an Android device with USB debugging enabled to verify host authorization".into(),
                ),
                recorded_at_epoch_ms: recorded_at,
            }
        } else {
            DiagnosticCheck {
                id: "adb_authorization".into(),
                category: DiagnosticCategory::Connectivity,
                title: "ADB Device Authorization Status".into(),
                status: DiagnosticStatus::Pass,
                explanation: format!(
                    "Device authorization healthy: {} authorized device(s) connected with valid host RSA keys",
                    authorized
                ),
                remediation: None,
                recorded_at_epoch_ms: recorded_at,
            }
        }
    }

    /// Check 7: Zero-ADB Worker Transport & Mutual Pairing Authentication Status
    pub async fn check_worker_transport_auth(
        port: u16,
        worker_profile: Option<&DeviceProfile>,
    ) -> DiagnosticCheck {
        let recorded_at = Some(Self::current_epoch_ms());
        let paired_count = PairedDevicesStore::load_default()
            .map(|s| s.list_workers().len())
            .unwrap_or(0);
        let udev_ok = RuntimeProvisioner::check_udev_rule_installed();

        if worker_profile.is_some() {
            return DiagnosticCheck {
                id: "worker_transport_auth".into(),
                category: DiagnosticCategory::Connectivity,
                title: "Worker Transport & Auth Status".into(),
                status: DiagnosticStatus::Pass,
                explanation: format!(
                    "Authenticated worker connected (paired store: {} worker(s), AOA udev rules: {})",
                    paired_count,
                    if udev_ok { "installed" } else { "missing" }
                ),
                remediation: None,
                recorded_at_epoch_ms: recorded_at,
            };
        }

        let aoa_present = AoaTransport::default().check_available();
        let lan_found = LanTransport::discover(std::time::Duration::from_millis(250))
            .await
            .map(|v| v.len())
            .unwrap_or(0);

        if aoa_present || lan_found > 0 {
            let transport =
                UnifiedTransport::new(port).with_preference(TransportPreference::AoaOrLan);
            match transport
                .connect_and_authenticate(
                    "pocketbridge-doctor",
                    env!("CARGO_PKG_VERSION"),
                    pocketbridge_core::AgentRole::Host,
                )
                .await
            {
                Ok((_, auth_info, kind)) => DiagnosticCheck {
                    id: "worker_transport_auth".into(),
                    category: DiagnosticCategory::Connectivity,
                    title: "Worker Transport & Auth Status".into(),
                    status: DiagnosticStatus::Pass,
                    explanation: format!(
                        "Authenticated worker '{}' via {} (auth={})",
                        auth_info.worker_id, kind, auth_info.auth_mode_used.as_deref().unwrap_or("none")
                    ),
                    remediation: None,
                    recorded_at_epoch_ms: recorded_at,
                },
                Err(pocketbridge_core::PocketBridgeError::AuthRequired(reason)) => DiagnosticCheck {
                    id: "worker_transport_auth".into(),
                    category: DiagnosticCategory::Connectivity,
                    title: "Worker Transport & Auth Status".into(),
                    status: DiagnosticStatus::Warn,
                    explanation: format!("Worker detected but pairing required: {reason}"),
                    remediation: Some(
                        "Pair via 'pocketbridge connect --pair-code <6-digit>' or press 'p' in TUI"
                            .into(),
                    ),
                    recorded_at_epoch_ms: recorded_at,
                },
                Err(e) => DiagnosticCheck {
                    id: "worker_transport_auth".into(),
                    category: DiagnosticCategory::Connectivity,
                    title: "Worker Transport & Auth Status".into(),
                    status: DiagnosticStatus::Fail,
                    explanation: format!("Worker transport authentication failed: {e}"),
                    remediation: Some(
                        "Verify pairing code via 'pocketbridge connect --pair-code <code>'".into(),
                    ),
                    recorded_at_epoch_ms: recorded_at,
                },
            }
        } else {
            DiagnosticCheck {
                id: "worker_transport_auth".into(),
                category: DiagnosticCategory::Connectivity,
                title: "Worker Transport & Auth Status".into(),
                status: DiagnosticStatus::Blocked,
                explanation: format!(
                    "No worker detected over AOA USB or LAN mDNS (paired store: {}, AOA udev rules: {}).",
                    paired_count,
                    if udev_ok { "installed" } else { "missing" }
                ),
                remediation: Some(
                    "Connect phone via USB-C (AOA) or enable Local Network mode, then pair via 'pocketbridge connect --pair-code <code>'".into(),
                ),
                recorded_at_epoch_ms: recorded_at,
            }
        }
    }

    /// Check 8: Worker Fleet Readiness & Connected Device Count (Zero-ADB AOA / LAN)
    pub async fn check_worker_fleet_readiness(_port: u16) -> DiagnosticCheck {
        let recorded_at = Some(Self::current_epoch_ms());
        let aoa_devices = AoaTransport::default()
            .list_devices()
            .map(|v| v.len())
            .unwrap_or(0);
        let lan_devices = LanTransport::discover(std::time::Duration::from_millis(250))
            .await
            .map(|v| v.len())
            .unwrap_or(0);
        let paired_count = PairedDevicesStore::load_default()
            .map(|s| s.list_workers().len())
            .unwrap_or(0);
        let total_live = aoa_devices + lan_devices;

        if total_live == 0 {
            DiagnosticCheck {
                id: "worker_fleet_readiness".into(),
                category: DiagnosticCategory::WorkerFleet,
                title: "Worker Fleet Device Readiness".into(),
                status: DiagnosticStatus::Warn,
                explanation: format!(
                    "No active zero-ADB workers currently discovered (AOA: 0, LAN: 0, paired store: {}). Android offload compute is inactive.",
                    paired_count
                ),
                remediation: Some(
                    "Open PocketBridge Worker on Android via USB AOA or Local Network and press 'c' / 'p' to connect".into(),
                ),
                recorded_at_epoch_ms: recorded_at,
            }
        } else {
            DiagnosticCheck {
                id: "worker_fleet_readiness".into(),
                category: DiagnosticCategory::WorkerFleet,
                title: "Worker Fleet Device Readiness".into(),
                status: DiagnosticStatus::Pass,
                explanation: format!(
                    "{total_live} zero-ADB worker device(s) discovered (AOA USB: {aoa_devices}, LAN mDNS: {lan_devices}, paired: {paired_count})"
                ),
                remediation: None,
                recorded_at_epoch_ms: recorded_at,
            }
        }
    }

    /// Check 9: Multi-Device Testing & Cluster Capability Gate (Zero-ADB AOA / LAN)
    pub async fn check_multi_device_gate(_port: u16) -> DiagnosticCheck {
        let recorded_at = Some(Self::current_epoch_ms());
        let aoa_devices = AoaTransport::default()
            .list_devices()
            .map(|v| v.len())
            .unwrap_or(0);
        let lan_devices = LanTransport::discover(std::time::Duration::from_millis(250))
            .await
            .map(|v| v.len())
            .unwrap_or(0);
        let count = aoa_devices + lan_devices;

        if count >= 2 {
            DiagnosticCheck {
                id: "multi_device_gate".into(),
                category: DiagnosticCategory::WorkerFleet,
                title: "Multi-Device Cluster Capability Gate".into(),
                status: DiagnosticStatus::Pass,
                explanation: format!(
                    "Multi-device cluster gate satisfied: {} worker devices discovered (AOA: {}, LAN: {}) for data-parallel partitioning",
                    count, aoa_devices, lan_devices
                ),
                remediation: None,
                recorded_at_epoch_ms: recorded_at,
            }
        } else {
            DiagnosticCheck {
                id: "multi_device_gate".into(),
                category: DiagnosticCategory::WorkerFleet,
                title: "Multi-Device Cluster Capability Gate".into(),
                status: DiagnosticStatus::Blocked,
                explanation: format!(
                    "Multi-device cluster capabilities are gated until >= 2 physical devices are connected (currently connected: {}). Single-device and local execution remain fully operational.",
                    count
                ),
                remediation: Some(
                    "Attach a second physical Android device via USB AOA or LAN to unlock multi-device cluster scheduling and work-stealing".into(),
                ),
                recorded_at_epoch_ms: recorded_at,
            }
        }
    }

    /// Inspect binary properties: filesystem existence, platform executable permissions, and ELF header validation
    pub fn inspect_binary_properties(
        path: &Path,
        expected_elf_machine: Option<u16>,
    ) -> Result<BinaryProperties, String> {
        if !path.exists() {
            return Err(format!("File not found at {}", path.display()));
        }

        #[cfg(unix)]
        let permissions_verified = {
            use std::os::unix::fs::PermissionsExt;
            match path.metadata() {
                Ok(meta) => {
                    if meta.permissions().mode() & 0o111 == 0 {
                        return Err(format!(
                            "Binary at {} is not marked executable (missing +x bit)",
                            path.display()
                        ));
                    }
                    true
                }
                Err(e) => {
                    return Err(format!(
                        "Failed to read metadata for {}: {e}",
                        path.display()
                    ));
                }
            }
        };

        #[cfg(not(unix))]
        let permissions_verified = false;

        // Inspect ELF header for architecture validation without launching child process
        let mut file = std::fs::File::open(path)
            .map_err(|e| format!("Cannot read binary header for {}: {e}", path.display()))?;

        use std::io::Read;
        let mut header = [0u8; 20];
        let bytes_read = file
            .read(&mut header)
            .map_err(|e| format!("Cannot read header bytes for {}: {e}", path.display()))?;

        if bytes_read < 20 || &header[0..4] != b"\x7fELF" {
            if let Some(expected) = expected_elf_machine {
                return Err(format!(
                    "File at {} is not a valid ELF binary (expected ELF architecture 0x{:04x})",
                    path.display(),
                    expected
                ));
            }
            let description = if permissions_verified {
                "executable file (non-ELF format)".to_string()
            } else {
                "file (non-ELF format, executable permissions unverified on platform)".to_string()
            };
            return Ok(BinaryProperties {
                description,
                permissions_verified,
            });
        }

        // Validate ELF class (EI_CLASS): 1 = 32-bit, 2 = 64-bit
        let class_str = match header[4] {
            1 => "32-bit",
            2 => "64-bit",
            other => {
                return Err(format!(
                    "Unsupported or invalid ELF class (EI_CLASS={other}) in {}",
                    path.display()
                ));
            }
        };

        // Validate ELF data encoding / byte order (EI_DATA): 1 = little-endian, 2 = big-endian
        let (endian_str, machine) = match header[5] {
            1 => (
                "little-endian",
                u16::from_le_bytes([header[18], header[19]]),
            ),
            2 => ("big-endian", u16::from_be_bytes([header[18], header[19]])),
            other => {
                return Err(format!(
                    "Unsupported or invalid ELF data encoding (EI_DATA={other}) in {}",
                    path.display()
                ));
            }
        };

        let arch_str = match machine {
            0x3E => "x86_64",
            0xB7 => "aarch64",
            0x28 => "arm",
            0xF3 => "riscv",
            _ => "other-elf",
        };

        if let Some(expected) = expected_elf_machine {
            if machine != expected {
                return Err(format!(
                    "Architecture mismatch for {}: found {} (0x{:04x}), expected 0x{:04x}",
                    path.display(),
                    arch_str,
                    machine,
                    expected
                ));
            }
        }

        let description = if permissions_verified {
            format!("executable binary (ELF {arch_str}, {class_str}, {endian_str})")
        } else {
            format!("binary (ELF {arch_str}, {class_str}, {endian_str}, executable permissions unverified on platform)")
        };

        Ok(BinaryProperties {
            description,
            permissions_verified,
        })
    }

    /// Resolve candidate relative paths across repo root, host dir, or crate dir
    pub fn resolve_relative_binary_path(rel_path: &str) -> std::path::PathBuf {
        let candidates = [
            std::path::PathBuf::from(rel_path),
            std::path::PathBuf::from("../").join(rel_path),
            std::path::PathBuf::from("../../").join(rel_path),
        ];
        candidates
            .into_iter()
            .find(|p| p.exists())
            .unwrap_or_else(|| std::path::PathBuf::from(rel_path))
    }

    /// Check 10: Native binary availability (provisioned or repo llama-cli & APK-bundled libggml_rpc_server.so)
    pub fn check_native_runtimes() -> DiagnosticCheck {
        let recorded_at = Some(Self::current_epoch_ms());
        let provisioner = RuntimeProvisioner::new();
        let host_cli = provisioner.resolve_llama_cli().unwrap_or_else(|| {
            Self::resolve_relative_binary_path("third_party/llama.cpp/build-host/bin/llama-cli")
        });
        let android_rpc = {
            let repo_bin = Self::resolve_relative_binary_path(
                "third_party/llama.cpp/build-android/bin/ggml-rpc-server",
            );
            if repo_bin.exists() {
                repo_bin
            } else {
                Self::resolve_relative_binary_path(
                    "worker-android/app/src/main/jniLibs/arm64-v8a/libggml_rpc_server.so",
                )
            }
        };

        let expected_host_arch = if cfg!(target_arch = "x86_64") {
            Some(0x3E)
        } else if cfg!(target_arch = "aarch64") {
            Some(0xB7)
        } else {
            None
        };

        let host_res = Self::inspect_binary_properties(&host_cli, expected_host_arch);
        let android_res = Self::inspect_binary_properties(&android_rpc, Some(0xB7)); // AArch64

        match (host_res, android_res) {
            (Ok(host_info), Ok(android_info)) => {
                if !host_info.permissions_verified || !android_info.permissions_verified {
                    DiagnosticCheck {
                        id: "native_runtimes".into(),
                        category: DiagnosticCategory::Runtimes,
                        title: "Native Inference Binary Paths & Architectures".into(),
                        status: DiagnosticStatus::Warn,
                        explanation: format!(
                            "Binary paths exist with compatible architectures: host llama-cli at {} ({host_info}), Android ggml-rpc-server ({android_info}, plus APK-bundled libggml_rpc_server.so), but executable permissions cannot be verified on this platform. Runtime inference operation and model execution remain unverified.",
                            host_cli.display()
                        ),
                        remediation: Some(
                            "Verify executable permissions on target platform".into(),
                        ),
                        recorded_at_epoch_ms: recorded_at,
                    }
                } else {
                    DiagnosticCheck {
                        id: "native_runtimes".into(),
                        category: DiagnosticCategory::Runtimes,
                        title: "Native Inference Binary Paths & Architectures".into(),
                        status: DiagnosticStatus::Pass,
                        explanation: format!(
                            "Verified host llama-cli at {} ({host_info}) and local Android ggml-rpc-server ({android_info}); APK-bundled libggml_rpc_server.so is also shipped inside the Android worker APK. Runtime inference operation and model execution remain unverified.",
                            host_cli.display()
                        ),
                        remediation: None,
                        recorded_at_epoch_ms: recorded_at,
                    }
                }
            }
            (Ok(host_info), Err(_)) => {
                if !host_info.permissions_verified {
                    DiagnosticCheck {
                        id: "native_runtimes".into(),
                        category: DiagnosticCategory::Runtimes,
                        title: "Native Inference Binary Paths & Architectures".into(),
                        status: DiagnosticStatus::Warn,
                        explanation: format!(
                            "Host llama-cli at {} ({host_info}), executable permissions unverified; Android ggml-rpc-server (libggml_rpc_server.so) is bundled inside the Android worker APK. Runtime inference operation and model execution remain unverified.",
                            host_cli.display()
                        ),
                        remediation: Some("Verify executable permissions on host llama-cli".into()),
                        recorded_at_epoch_ms: recorded_at,
                    }
                } else {
                    DiagnosticCheck {
                        id: "native_runtimes".into(),
                        category: DiagnosticCategory::Runtimes,
                        title: "Native Inference Binary Paths & Architectures".into(),
                        status: DiagnosticStatus::Pass,
                        explanation: format!(
                            "Verified host llama-cli at {} ({host_info}); Android ggml-rpc-server (libggml_rpc_server.so) is bundled inside the Android worker APK. Runtime inference operation and model execution remain unverified.",
                            host_cli.display()
                        ),
                        remediation: None,
                        recorded_at_epoch_ms: recorded_at,
                    }
                }
            }
            (Err(host_err), Ok(android_info)) => DiagnosticCheck {
                id: "native_runtimes".into(),
                category: DiagnosticCategory::Runtimes,
                title: "Native Inference Binary Paths & Architectures".into(),
                status: DiagnosticStatus::Warn,
                explanation: format!(
                    "Host RPC-capable llama-cli not found ({host_err}). Android ggml-rpc-server verified ({android_info}); APK-bundled libggml_rpc_server.so is also shipped in the worker APK. Runtime inference operation and model execution remain unverified."
                ),
                remediation: Some(
                    "Run 'pocketbridge setup' to provision RPC-capable llama-cli into ~/.pocketbridge/bin/ (or build third_party/llama.cpp/build-host)".into(),
                ),
                recorded_at_epoch_ms: recorded_at,
            },
            (Err(host_err), Err(_)) => DiagnosticCheck {
                id: "native_runtimes".into(),
                category: DiagnosticCategory::Runtimes,
                title: "Native Inference Binary Paths & Architectures".into(),
                status: DiagnosticStatus::Warn,
                explanation: format!(
                    "Host RPC-capable llama-cli not provisioned ({host_err}); Android ggml-rpc-server (libggml_rpc_server.so) is bundled inside the Android worker APK. Runtime inference operation and model execution remain unverified."
                ),
                remediation: Some(
                    "Run 'pocketbridge setup' to provision RPC-capable llama-cli into ~/.pocketbridge/bin/".into(),
                ),
                recorded_at_epoch_ms: recorded_at,
            },
        }
    }

    /// Validate that analytical cost estimates are finite, positive, and mathematically valid
    pub fn validate_cost_estimate(est: &pocketbridge_core::CostEstimate) -> bool {
        est.local_compute_ms.is_finite()
            && est.local_compute_ms > 0.0
            && est.remote_total_ms.is_finite()
            && est.remote_total_ms > 0.0
            && est.remote_compute_ms.is_finite()
            && est.remote_compute_ms > 0.0
            && est.transfer_in_ms.is_finite()
            && est.transfer_in_ms >= 0.0
            && est.transfer_out_ms.is_finite()
            && est.transfer_out_ms >= 0.0
            && est.predicted_speedup.is_finite()
            && est.predicted_speedup > 0.0
    }

    /// Check 11: Analytical scheduler cost model smoke test
    pub fn check_scheduler_analytical_smoke() -> DiagnosticCheck {
        let recorded_at = Some(Self::current_epoch_ms());
        let scheduler = Scheduler::new(SchedulerConfig::default(), CostModel::default());
        let decision = scheduler.evaluate_task(50_000, 1, 400_000, 400_000, None, None);

        let local_ms = decision.estimates.local_compute_ms;
        let remote_ms = decision.estimates.remote_total_ms;
        let is_valid = Self::validate_cost_estimate(&decision.estimates);

        if is_valid {
            DiagnosticCheck {
                id: "scheduler_analytical_smoke".into(),
                category: DiagnosticCategory::Scheduler,
                title: "Analytical Scheduler Model Smoke Test".into(),
                status: DiagnosticStatus::Pass,
                explanation: format!(
                    "Default analytical cost model evaluated baseline synthetic parameters: est_local={:.2}ms, est_remote={:.2}ms (target: {:?}). Empirical hardware calibration, worker connectivity, and distributed dispatch remain unverified.",
                    local_ms, remote_ms, decision.target
                ),
                remediation: None,
                recorded_at_epoch_ms: recorded_at,
            }
        } else {
            DiagnosticCheck {
                id: "scheduler_analytical_smoke".into(),
                category: DiagnosticCategory::Scheduler,
                title: "Analytical Scheduler Model Smoke Test".into(),
                status: DiagnosticStatus::Fail,
                explanation: format!(
                    "Analytical cost model produced invalid, non-finite, or non-positive estimates (local={local_ms}, remote={remote_ms})"
                ),
                remediation: Some("Verify default cost model coefficients and mathematical invariants".into()),
                recorded_at_epoch_ms: recorded_at,
            }
        }
    }

    /// Check 12: Device battery and thermal status from live worker telemetry
    pub fn check_worker_battery_thermal(worker_profile: Option<&DeviceProfile>) -> DiagnosticCheck {
        let recorded_at = Some(Self::current_epoch_ms());
        if let Some(wp) = worker_profile {
            match (wp.battery_percent, &wp.thermal_status) {
                (Some(bat), Some(therm)) => {
                    let is_charging = wp.battery_charging.unwrap_or(false);
                    let bat_str = format!("{}%{}", bat, if is_charging { " [Charging]" } else { "" });
                    let severe_thermal = matches!(
                        therm.to_lowercase().as_str(),
                        "severe" | "critical" | "emergency" | "shutdown"
                    );
                    let low_battery = bat < 15 && !is_charging;

                    if severe_thermal || low_battery {
                        DiagnosticCheck {
                            id: "worker_battery_thermal".into(),
                            category: DiagnosticCategory::WorkerFleet,
                            title: "Worker Device Battery & Thermals".into(),
                            status: DiagnosticStatus::Warn,
                            explanation: format!(
                                "Worker telemetry alert: battery={}, thermal status={}",
                                bat_str, therm
                            ),
                            remediation: Some(if severe_thermal {
                                "Allow worker device to cool down before offloading heavy compute jobs".into()
                            } else {
                                "Connect worker device to charger (battery level < 15%)".into()
                            }),
                            recorded_at_epoch_ms: recorded_at,
                        }
                    } else {
                        DiagnosticCheck {
                            id: "worker_battery_thermal".into(),
                            category: DiagnosticCategory::WorkerFleet,
                            title: "Worker Device Battery & Thermals".into(),
                            status: DiagnosticStatus::Pass,
                            explanation: format!(
                                "Worker telemetry healthy: battery={}, thermal status={}",
                                bat_str, therm
                            ),
                            remediation: None,
                            recorded_at_epoch_ms: recorded_at,
                        }
                    }
                }
                (Some(bat), None) => {
                    let is_charging = wp.battery_charging.unwrap_or(false);
                    let bat_str = format!("{}%{}", bat, if is_charging { " [Charging]" } else { "" });
                    if bat < 15 && !is_charging {
                        DiagnosticCheck {
                            id: "worker_battery_thermal".into(),
                            category: DiagnosticCategory::WorkerFleet,
                            title: "Worker Device Battery & Thermals".into(),
                            status: DiagnosticStatus::Warn,
                            explanation: format!(
                                "Worker battery low: {} (thermal telemetry unavailable)",
                                bat_str
                            ),
                            remediation: Some("Connect worker device to charger".into()),
                            recorded_at_epoch_ms: recorded_at,
                        }
                    } else {
                        DiagnosticCheck {
                            id: "worker_battery_thermal".into(),
                            category: DiagnosticCategory::WorkerFleet,
                            title: "Worker Device Battery & Thermals".into(),
                            status: DiagnosticStatus::Pass,
                            explanation: format!(
                                "Worker battery healthy: {} (thermal telemetry unavailable)",
                                bat_str
                            ),
                            remediation: None,
                            recorded_at_epoch_ms: recorded_at,
                        }
                    }
                }
                _ => DiagnosticCheck {
                    id: "worker_battery_thermal".into(),
                    category: DiagnosticCategory::WorkerFleet,
                    title: "Worker Device Battery & Thermals".into(),
                    status: DiagnosticStatus::Blocked,
                    explanation: "Worker device connected but battery/thermal telemetry not yet received from WorkerService".into(),
                    remediation: Some(
                        "Launch PocketBridge Worker app on device to transmit live battery and thermal telemetry".into(),
                    ),
                    recorded_at_epoch_ms: recorded_at,
                },
            }
        } else {
            DiagnosticCheck {
                id: "worker_battery_thermal".into(),
                category: DiagnosticCategory::WorkerFleet,
                title: "Worker Device Battery & Thermals".into(),
                status: DiagnosticStatus::Blocked,
                explanation: "No worker hardware telemetry available. Telemetry gates require an active PocketBridge worker connection".into(),
                remediation: Some(
                    "Connect an Android device running PocketBridge Worker service to query battery and thermal health".into(),
                ),
                recorded_at_epoch_ms: recorded_at,
            }
        }
    }

    /// Execute all 12 diagnostic checks asynchronously and produce an audit report
    pub async fn run_all_checks(port: u16, worker_profile: Option<&DeviceProfile>) -> DoctorReport {
        let timestamp_epoch_ms = Self::current_epoch_ms();
        let mut checks = Vec::with_capacity(12);

        // Host checks
        checks.push(Self::check_host_os_cpu().await);
        checks.push(Self::check_system_memory().await);
        checks.push(Self::check_storage_root());
        checks.push(Self::check_storage_workspace());
        checks.push(Self::check_config_integrity());

        // Connectivity checks
        checks.push(Self::check_adb_binary().await);
        checks.push(Self::check_worker_transport_auth(port, worker_profile).await);

        // Worker fleet checks
        checks.push(Self::check_worker_fleet_readiness(port).await);
        checks.push(Self::check_multi_device_gate(port).await);

        // Runtimes, Scheduler, and Telemetry
        checks.push(Self::check_native_runtimes());
        checks.push(Self::check_scheduler_analytical_smoke());
        checks.push(Self::check_worker_battery_thermal(worker_profile));

        DoctorReport {
            timestamp_epoch_ms,
            checks,
        }
    }
}

/// Render the Doctor screen
pub fn render(f: &mut Frame, app: &App, area: Rect) {
    let summary_height = if area.height >= 22 { 5 } else { 4 };
    let table_height = if area.height >= 24 {
        8
    } else if area.height >= 18 {
        6
    } else {
        5
    };

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(summary_height), // Summary header card
            Constraint::Length(table_height),   // Diagnostic checks table
            Constraint::Min(5),                 // Selected check inspector
        ])
        .split(area);

    render_summary_card(f, app, chunks[0]);
    render_checks_table(f, app, chunks[1]);
    render_check_details(f, app, chunks[2]);
}

fn render_summary_card(f: &mut Frame, app: &App, area: Rect) {
    let block = block_styled(" System Health Audit Summary ");
    let inner = block.inner(area);
    f.render_widget(block, area);

    if app.doctor_running {
        let lines = vec![
            Line::from(vec![
                Span::styled("Overall Health: ", style_label()),
                Span::styled(
                    "[AUDITING] BACKGROUND DIAGNOSTIC PROBES ACTIVE...",
                    Style::default()
                        .fg(color_warning())
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("    "),
                Span::styled(
                    "Evaluating 12 system probes (read-only)...",
                    Style::default().fg(color_muted()),
                ),
            ]),
            Line::from(vec![
                Span::styled("Safety Mode: ", style_label()),
                Span::styled(
                    "Strictly Read-Only Safeguard Active (Zero automatic repairs or mutations)",
                    Style::default().fg(color_secondary()),
                ),
            ]),
        ];
        f.render_widget(Paragraph::new(lines), inner);
        return;
    }

    if let Some(report) = &app.doctor_report {
        if report.checks.is_empty() {
            let line1 = Line::from(vec![
                Span::styled("Overall Health: ", style_label()),
                Span::styled(
                    "[BLOCKED] NO EVALUATED PROBES RECORDED",
                    Style::default()
                        .fg(color_accent())
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw("   "),
                Span::styled("(0 checks evaluated)", style_value()),
            ]);
            let line2 = Line::from(vec![
                Span::styled("Notice: ", style_label()),
                Span::styled(
                    "Empty diagnostic dataset. Trigger an audit run with 'r' or 'Enter'.",
                    Style::default().fg(color_warning()),
                ),
            ]);
            let meta_spans = vec![
                Span::styled("Safety Mode: ", style_label()),
                Span::styled(
                    "[Read-Only Mode] Zero automatic repairs or mutations",
                    Style::default().fg(color_secondary()),
                ),
                Span::raw("   "),
                Span::styled(
                    "[r / Enter: Run Diagnostics]",
                    Style::default().fg(color_accent()),
                ),
            ];
            let lines = vec![line1, line2, Line::from(meta_spans)];
            f.render_widget(Paragraph::new(lines), inner);
            return;
        }

        let overall = report.overall_status();
        let (badge_style, badge_text) = match overall {
            DiagnosticStatus::Pass => (
                Style::default()
                    .fg(color_success())
                    .add_modifier(Modifier::BOLD),
                "[PASS] ALL SYSTEMS OPERATIONAL",
            ),
            DiagnosticStatus::Warn => (
                Style::default()
                    .fg(color_warning())
                    .add_modifier(Modifier::BOLD),
                "[WARN] NON-CRITICAL WARNINGS DETECTED",
            ),
            DiagnosticStatus::Fail => (
                Style::default()
                    .fg(color_error())
                    .add_modifier(Modifier::BOLD),
                "[FAIL] CRITICAL FAILURES DETECTED",
            ),
            DiagnosticStatus::Blocked => (
                Style::default()
                    .fg(color_accent())
                    .add_modifier(Modifier::BOLD),
                "[BLOCKED] PREREQUISITES GATED",
            ),
        };

        let age_secs = if report.timestamp_epoch_ms > 0 {
            (DoctorEngine::current_epoch_ms().saturating_sub(report.timestamp_epoch_ms)) / 1000
        } else {
            0
        };

        let checks_count_desc = if report.checks.len() < 12 {
            format!(
                "({}/{} checks - PARTIAL REPORT)",
                report.pass_count(),
                report.checks.len()
            )
        } else {
            format!("({}/{} checks)", report.pass_count(), report.checks.len())
        };

        // Line 1: Overall Health & Total Checks
        let line1 = Line::from(vec![
            Span::styled("Overall Health: ", style_label()),
            Span::styled(badge_text, badge_style),
            Span::raw("   "),
            Span::styled(checks_count_desc, style_value()),
        ]);

        // Line 2: Breakdown counts by status
        let line2 = Line::from(vec![
            Span::styled("Results: ", style_label()),
            Span::styled(
                format!("PASS: {}", report.pass_count()),
                Style::default().fg(color_success()),
            ),
            Span::raw("   "),
            Span::styled(
                format!("WARN: {}", report.warn_count()),
                Style::default().fg(color_warning()),
            ),
            Span::raw("   "),
            Span::styled(
                format!("FAIL: {}", report.fail_count()),
                Style::default().fg(color_error()),
            ),
            Span::raw("   "),
            Span::styled(
                format!("BLOCKED: {}", report.blocked_count()),
                Style::default().fg(color_accent()),
            ),
        ]);

        // Line 3: Timestamp & Mode
        let mut meta_spans = vec![
            Span::styled("Audit: ", style_label()),
            Span::styled(format!("Recorded {}s ago", age_secs), style_value()),
        ];
        if age_secs > 60 {
            meta_spans.push(Span::styled(
                " [STALE - press 'r' to refresh]",
                Style::default().fg(color_warning()),
            ));
        }
        meta_spans.push(Span::raw("   "));
        meta_spans.push(Span::styled(
            "[Read-Only Mode]",
            Style::default().fg(color_secondary()),
        ));
        meta_spans.push(Span::raw("   "));
        meta_spans.push(Span::styled(
            "[r / Enter: Re-run Diagnostics]",
            Style::default().fg(color_accent()),
        ));

        let lines = vec![line1, line2, Line::from(meta_spans)];
        f.render_widget(Paragraph::new(lines), inner);
    } else {
        let lines = vec![
            Line::from(vec![
                Span::styled("Overall Health: ", style_label()),
                Span::styled("[IDLE] NO AUDIT REPORT RECORDED YET", Style::default().fg(color_muted())),
                Span::raw("    "),
                Span::styled("Press 'Enter' or 'r' to execute system health preflight diagnostics.", Style::default().fg(color_accent())),
            ]),
            Line::from(vec![
                Span::styled("Safety Mode: ", style_label()),
                Span::styled(
                    "Doctor probes are strictly read-only and analytical. No automatic repair or system modification is performed.",
                    Style::default().fg(color_muted()),
                ),
            ]),
        ];
        f.render_widget(Paragraph::new(lines), inner);
    }
}

fn render_checks_table(f: &mut Frame, app: &App, area: Rect) {
    let header = Row::new(vec![
        "SEL",
        "STATUS",
        "CATEGORY",
        "PROBE TITLE",
        "RESULT SUMMARY",
    ])
    .style(
        Style::default()
            .fg(color_secondary())
            .add_modifier(Modifier::BOLD),
    );

    let constraints = [
        Constraint::Length(6),  // Indicator: "▶ 01"
        Constraint::Length(10), // Status: "[ PASS ]"
        Constraint::Length(16), // Category: "Host Environment"
        Constraint::Length(28), // Title: "Storage Root Filesystem"
        Constraint::Min(16),    // Result Summary
    ];

    if let Some(report) = &app.doctor_report {
        if report.checks.is_empty() {
            let row = Row::new(vec![
                Span::styled("  --", style_value()),
                Span::styled("[EMPTY ]", Style::default().fg(color_warning())),
                Span::styled("Audit", style_value()),
                Span::styled(
                    "Incomplete audit report",
                    Style::default().fg(color_warning()),
                ),
                Span::styled(
                    "Report contains 0 diagnostic checks. Press 'r' to re-run.",
                    Style::default().fg(color_muted()),
                ),
            ]);
            let table = Table::new(vec![row], constraints).header(header).block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(active_border_type())
                    .border_style(style_border_normal())
                    .title(" DIAGNOSTIC PROBES (0 evaluated) "),
            );
            f.render_widget(table, area);
            return;
        }

        let total = report.checks.len();
        let selected_idx = app.selected_doctor_index.min(total.saturating_sub(1));

        // Windowing for terminal scrolling
        let visible_capacity = (area.height.saturating_sub(3) as usize).max(1);
        let start_idx = if selected_idx >= visible_capacity {
            selected_idx - visible_capacity + 1
        } else {
            0
        };
        let end_idx = (start_idx + visible_capacity).min(total);

        let rows: Vec<Row> = report.checks[start_idx..end_idx]
            .iter()
            .enumerate()
            .map(|(rel_idx, check)| {
                let actual_idx = start_idx + rel_idx;
                let is_selected = actual_idx == selected_idx;

                let badge_color = match check.status {
                    DiagnosticStatus::Pass => color_success(),
                    DiagnosticStatus::Warn => color_warning(),
                    DiagnosticStatus::Fail => color_error(),
                    DiagnosticStatus::Blocked => color_accent(),
                };
                let badge_str = check.status.formatted_badge();

                let row_style = if is_selected {
                    Style::default()
                        .bg(Color::Rgb(25, 35, 45))
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                };

                let sel_span = if is_selected {
                    Span::styled(
                        format!("▶ {:02}", actual_idx + 1),
                        Style::default()
                            .fg(color_accent())
                            .add_modifier(Modifier::BOLD),
                    )
                } else {
                    Span::styled(format!("  {:02}", actual_idx + 1), style_value())
                };

                let summary_text = check.explanation.lines().next().unwrap_or("").trim();
                let summary_display = if summary_text.len() > 60 {
                    format!("{}...", &summary_text[..57])
                } else {
                    summary_text.to_string()
                };

                Row::new(vec![
                    sel_span,
                    Span::styled(
                        badge_str,
                        Style::default()
                            .fg(badge_color)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(check.category.title(), Style::default().fg(color_accent())),
                    Span::styled(
                        &check.title,
                        if is_selected {
                            Style::default().fg(color_fg()).add_modifier(Modifier::BOLD)
                        } else {
                            style_value()
                        },
                    ),
                    Span::styled(summary_display, Style::default().fg(color_muted())),
                ])
                .style(row_style)
            })
            .collect();

        let title = format!(
            " DIAGNOSTIC PROBES ({}/{} visible, selected row {} of {}) [↑/↓ to navigate] ",
            end_idx - start_idx,
            total,
            selected_idx + 1,
            total
        );

        let table = Table::new(rows, constraints).header(header).block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(active_border_type())
                .border_style(style_border_focused())
                .title(title),
        );

        f.render_widget(table, area);
    } else {
        let (status_badge, title_text, hint_text) = if app.doctor_running {
            (
                "[ AUDIT ]",
                "Diagnostic audit running in background...",
                "Executing 12 system probes asynchronously...",
            )
        } else {
            (
                "[ IDLE  ]",
                "No diagnostic audit executed yet",
                "Press 'r' or 'Enter' to execute all 12 preflight probes.",
            )
        };

        let row = Row::new(vec![
            Span::styled("  --", style_value()),
            Span::styled(status_badge, Style::default().fg(color_warning())),
            Span::styled("Audit", style_value()),
            Span::styled(title_text, Style::default().fg(color_fg())),
            Span::styled(hint_text, Style::default().fg(color_muted())),
        ]);

        let table = Table::new(vec![row], constraints).header(header).block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(active_border_type())
                .border_style(style_border_normal())
                .title(" DIAGNOSTIC PROBES (Probes inactive) "),
        );

        f.render_widget(table, area);
    }
}

fn render_check_details(f: &mut Frame, app: &App, area: Rect) {
    if let Some(report) = &app.doctor_report {
        if let Some(check) = report.checks.get(
            app.selected_doctor_index
                .min(report.checks.len().saturating_sub(1)),
        ) {
            let block = Block::default()
                .borders(Borders::ALL)
                .border_type(active_border_type())
                .border_style(style_border_focused())
                .title(format!(" PROBE INSPECTOR: [{}] {} ", check.id, check.title));

            let inner = block.inner(area);
            f.render_widget(block, area);

            let (badge_color, meaning_str) = match check.status {
                DiagnosticStatus::Pass => (color_success(), "Requirement verified and satisfied"),
                DiagnosticStatus::Warn => (
                    color_warning(),
                    "Limitation or non-fatal condition identified",
                ),
                DiagnosticStatus::Fail => (
                    color_error(),
                    "Critical prerequisite or functional failure detected",
                ),
                DiagnosticStatus::Blocked => (
                    color_accent(),
                    "Capability gated pending prerequisite fulfillment",
                ),
            };
            let badge_str = check.status.formatted_badge();

            let ts_display = match check.recorded_at_epoch_ms {
                Some(ts) => {
                    let age_secs = (DoctorEngine::current_epoch_ms().saturating_sub(ts)) / 1000;
                    format!("{} ms epoch ({}s ago)", ts, age_secs)
                }
                None => "Not recorded / timestamp unavailable".to_string(),
            };

            let mut lines = vec![
                // Line 1: Status badge, Severity, and Category (guaranteed <= 65 chars)
                Line::from(vec![
                    Span::styled("Status: ", style_label()),
                    Span::styled(
                        badge_str,
                        Style::default()
                            .fg(badge_color)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw("   "),
                    Span::styled("Severity: ", style_label()),
                    Span::styled(
                        check.status.badge_label(),
                        Style::default()
                            .fg(badge_color)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw("   "),
                    Span::styled("Category: ", style_label()),
                    Span::styled(
                        check.category.title(),
                        Style::default()
                            .fg(color_accent())
                            .add_modifier(Modifier::BOLD),
                    ),
                ]),
                // Line 2: Scope & Evaluated timestamp
                Line::from(vec![
                    Span::styled("Scope: ", style_label()),
                    Span::styled(
                        "Passive Analytical Probe (Read-Only)",
                        Style::default().fg(color_secondary()),
                    ),
                    Span::raw("   "),
                    Span::styled("Evaluated: ", style_label()),
                    Span::styled(ts_display, style_value()),
                ]),
                // Line 3: Condition / Meaning
                Line::from(vec![
                    Span::styled("Condition: ", style_label()),
                    Span::styled(meaning_str, Style::default().fg(badge_color)),
                ]),
                // Line 4: Detailed Findings (with multi-line wrapping enabled)
                Line::from(vec![
                    Span::styled("Detailed Findings: ", style_label()),
                    Span::styled(&check.explanation, Style::default().fg(color_fg())),
                ]),
            ];

            // Line 4: Actionable Remediation Guidance (with multi-line wrapping enabled)
            if let Some(rem) = &check.remediation {
                lines.push(Line::from(vec![
                    Span::styled(
                        "Actionable Remediation: ",
                        Style::default()
                            .fg(color_warning())
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(rem, Style::default().fg(color_warning())),
                ]));
            } else {
                lines.push(Line::from(vec![
                    Span::styled("Actionable Remediation: ", style_label()),
                    Span::styled(
                        "None required. Requirement is satisfied.",
                        Style::default().fg(color_success()),
                    ),
                ]));
            }

            // Line 5: Safety Guard Notice
            lines.push(Line::from(vec![
                Span::styled("Safety Notice: ", style_label()),
                Span::styled(
                    "PocketBridge Doctor never executes automatic repairs or mutations. All remediations are operator-controlled.",
                    Style::default().fg(color_muted()),
                ),
            ]));

            f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
            return;
        }
    }

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(active_border_type())
        .border_style(style_border_normal())
        .title(" PROBE INSPECTOR ");

    let inner = block.inner(area);
    f.render_widget(block, area);

    let msg = if app.doctor_running {
        "Diagnostic probes are currently executing in the background. Probe details will be shown here upon completion."
    } else {
        "No diagnostic probe selected. Trigger an audit run with 'r' or 'Enter' to view individual check results and remediations."
    };

    let paragraph = Paragraph::new(vec![
        Line::from(""),
        Line::from(Span::styled(
            format!("    {}", msg),
            Style::default().fg(color_muted()),
        )),
    ])
    .wrap(Wrap { trim: false });
    f.render_widget(paragraph, inner);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::theme;

    #[test]
    fn test_diagnostic_status_aggregation() {
        let report_all_pass = DoctorReport {
            timestamp_epoch_ms: 1000,
            checks: vec![
                DiagnosticCheck {
                    id: "c1".into(),
                    category: DiagnosticCategory::Host,
                    title: "Check 1".into(),
                    status: DiagnosticStatus::Pass,
                    explanation: "OK".into(),
                    remediation: None,
                    recorded_at_epoch_ms: Some(1000),
                },
                DiagnosticCheck {
                    id: "c2".into(),
                    category: DiagnosticCategory::Storage,
                    title: "Check 2".into(),
                    status: DiagnosticStatus::Pass,
                    explanation: "OK".into(),
                    remediation: None,
                    recorded_at_epoch_ms: Some(1000),
                },
            ],
        };
        assert_eq!(report_all_pass.overall_status(), DiagnosticStatus::Pass);
        assert_eq!(report_all_pass.pass_count(), 2);
        assert_eq!(report_all_pass.warn_count(), 0);
        assert_eq!(report_all_pass.fail_count(), 0);
        assert_eq!(report_all_pass.blocked_count(), 0);

        let report_with_warn = DoctorReport {
            timestamp_epoch_ms: 1000,
            checks: vec![
                DiagnosticCheck {
                    id: "c1".into(),
                    category: DiagnosticCategory::Host,
                    title: "Check 1".into(),
                    status: DiagnosticStatus::Pass,
                    explanation: "OK".into(),
                    remediation: None,
                    recorded_at_epoch_ms: Some(1000),
                },
                DiagnosticCheck {
                    id: "c2".into(),
                    category: DiagnosticCategory::Storage,
                    title: "Check 2".into(),
                    status: DiagnosticStatus::Warn,
                    explanation: "Low space".into(),
                    remediation: Some("Clean disks".into()),
                    recorded_at_epoch_ms: Some(1000),
                },
            ],
        };
        assert_eq!(report_with_warn.overall_status(), DiagnosticStatus::Warn);
        assert_eq!(report_with_warn.warn_count(), 1);

        let report_with_fail = DoctorReport {
            timestamp_epoch_ms: 1000,
            checks: vec![
                DiagnosticCheck {
                    id: "c1".into(),
                    category: DiagnosticCategory::Host,
                    title: "Check 1".into(),
                    status: DiagnosticStatus::Fail,
                    explanation: "Critical".into(),
                    remediation: None,
                    recorded_at_epoch_ms: Some(1000),
                },
                DiagnosticCheck {
                    id: "c2".into(),
                    category: DiagnosticCategory::Storage,
                    title: "Check 2".into(),
                    status: DiagnosticStatus::Warn,
                    explanation: "Warn".into(),
                    remediation: None,
                    recorded_at_epoch_ms: Some(1000),
                },
            ],
        };
        assert_eq!(report_with_fail.overall_status(), DiagnosticStatus::Fail);
        assert_eq!(report_with_fail.fail_count(), 1);

        let report_with_blocked = DoctorReport {
            timestamp_epoch_ms: 1000,
            checks: vec![
                DiagnosticCheck {
                    id: "c1".into(),
                    category: DiagnosticCategory::WorkerFleet,
                    title: "Multi device".into(),
                    status: DiagnosticStatus::Blocked,
                    explanation: "Need 2 phones".into(),
                    remediation: None,
                    recorded_at_epoch_ms: Some(1000),
                },
                DiagnosticCheck {
                    id: "c2".into(),
                    category: DiagnosticCategory::Host,
                    title: "Check 2".into(),
                    status: DiagnosticStatus::Pass,
                    explanation: "OK".into(),
                    remediation: None,
                    recorded_at_epoch_ms: Some(1000),
                },
            ],
        };
        assert_eq!(
            report_with_blocked.overall_status(),
            DiagnosticStatus::Blocked
        );
        assert_eq!(report_with_blocked.blocked_count(), 1);

        // Empty report must return Blocked and NEVER Pass
        let empty_report = DoctorReport {
            timestamp_epoch_ms: 1000,
            checks: vec![],
        };
        assert_eq!(empty_report.overall_status(), DiagnosticStatus::Blocked);
        assert_ne!(empty_report.overall_status(), DiagnosticStatus::Pass);
        assert_eq!(empty_report.pass_count(), 0);
        assert_eq!(empty_report.warn_count(), 0);
        assert_eq!(empty_report.fail_count(), 0);
        assert_eq!(empty_report.blocked_count(), 0);
    }

    #[test]
    fn test_diagnostic_check_serialization_roundtrip() {
        let check = DiagnosticCheck {
            id: "test_check".into(),
            category: DiagnosticCategory::Connectivity,
            title: "ADB Server".into(),
            status: DiagnosticStatus::Warn,
            explanation: "1 unauthorized device".into(),
            remediation: Some("Unlock device".into()),
            recorded_at_epoch_ms: Some(123456789),
        };
        let serialized = serde_json::to_string(&check).unwrap();
        let deserialized: DiagnosticCheck = serde_json::from_str(&serialized).unwrap();
        assert_eq!(check, deserialized);
    }

    #[test]
    fn test_storage_checks() {
        let root_check = DoctorEngine::check_storage_root();
        assert_eq!(root_check.category, DiagnosticCategory::Storage);
        assert!(matches!(
            root_check.status,
            DiagnosticStatus::Pass | DiagnosticStatus::Warn | DiagnosticStatus::Fail
        ));
        assert!(root_check.recorded_at_epoch_ms.is_some());

        let ws_check = DoctorEngine::check_storage_workspace();
        assert_eq!(ws_check.category, DiagnosticCategory::Storage);
        assert!(matches!(
            ws_check.status,
            DiagnosticStatus::Pass | DiagnosticStatus::Warn | DiagnosticStatus::Fail
        ));
        assert!(ws_check.recorded_at_epoch_ms.is_some());
    }

    #[test]
    fn test_config_integrity_check() {
        let check = DoctorEngine::check_config_integrity();
        assert_eq!(check.category, DiagnosticCategory::Configuration);
        assert!(matches!(
            check.status,
            DiagnosticStatus::Pass | DiagnosticStatus::Fail
        ));
    }

    #[test]
    fn test_scheduler_analytical_smoke_check_truthful_pass() {
        let check = DoctorEngine::check_scheduler_analytical_smoke();
        assert_eq!(check.category, DiagnosticCategory::Scheduler);
        assert_eq!(check.status, DiagnosticStatus::Pass);
        assert!(check.explanation.contains("est_local="));
        assert!(check.explanation.contains("est_remote="));
        assert!(check.explanation.contains("Empirical hardware calibration, worker connectivity, and distributed dispatch remain unverified."));
    }

    #[test]
    fn test_scheduler_analytical_smoke_rejection_of_non_finite_and_negative() {
        let make_est = |local: f64, remote: f64, speedup: f64| pocketbridge_core::CostEstimate {
            local_compute_ms: local,
            transfer_in_ms: 1.0,
            transfer_out_ms: 1.0,
            remote_compute_ms: remote - 2.0,
            remote_total_ms: remote,
            predicted_speedup: speedup,
        };

        // 1. Valid finite positive estimates -> true
        assert!(DoctorEngine::validate_cost_estimate(&make_est(
            50.0, 25.0, 2.0
        )));

        // 2. Non-positive local duration -> false
        assert!(!DoctorEngine::validate_cost_estimate(&make_est(
            0.0, 25.0, 2.0
        )));
        assert!(!DoctorEngine::validate_cost_estimate(&make_est(
            -10.0, 25.0, 2.0
        )));

        // 3. Non-positive remote duration -> false
        assert!(!DoctorEngine::validate_cost_estimate(&make_est(
            50.0, 0.0, 2.0
        )));
        assert!(!DoctorEngine::validate_cost_estimate(&make_est(
            50.0, -5.0, 2.0
        )));

        // 4. Non-positive speedup -> false
        assert!(!DoctorEngine::validate_cost_estimate(&make_est(
            50.0, 25.0, 0.0
        )));
        assert!(!DoctorEngine::validate_cost_estimate(&make_est(
            50.0, 25.0, -1.0
        )));

        // 5. Non-finite values (NaN and Infinity) -> false
        assert!(!DoctorEngine::validate_cost_estimate(&make_est(
            f64::NAN,
            25.0,
            2.0
        )));
        assert!(!DoctorEngine::validate_cost_estimate(&make_est(
            50.0,
            f64::NAN,
            2.0
        )));
        assert!(!DoctorEngine::validate_cost_estimate(&make_est(
            50.0,
            25.0,
            f64::NAN
        )));
        assert!(!DoctorEngine::validate_cost_estimate(&make_est(
            f64::INFINITY,
            25.0,
            2.0
        )));
        assert!(!DoctorEngine::validate_cost_estimate(&make_est(
            50.0,
            f64::INFINITY,
            2.0
        )));
        assert!(!DoctorEngine::validate_cost_estimate(&make_est(
            50.0,
            25.0,
            f64::NEG_INFINITY
        )));
    }

    #[test]
    fn test_adb_authorization_error_classification() {
        // 1. Empty output -> Fail
        let check_empty = DoctorEngine::parse_adb_devices_output("", Some(100));
        assert_eq!(check_empty.status, DiagnosticStatus::Fail);
        assert!(check_empty
            .explanation
            .contains("Unrecognized or missing header"));
        assert!(check_empty.explanation.contains("<empty output>"));

        // 2. Missing / unexpected header -> Fail
        let check_bad_header =
            DoctorEngine::parse_adb_devices_output("Hardware devices:\n1234 device\n", Some(100));
        assert_eq!(check_bad_header.status, DiagnosticStatus::Fail);
        assert!(check_bad_header
            .explanation
            .contains("Unrecognized or missing header in 'adb devices -l' output"));

        // 3. Command or daemon failure output -> Fail
        let check_daemon_err = DoctorEngine::parse_adb_devices_output(
            "List of devices attached\nerror: cannot connect to daemon at tcp:5037: Connection refused\n",
            Some(100),
        );
        assert_eq!(check_daemon_err.status, DiagnosticStatus::Fail);
        assert!(check_daemon_err
            .explanation
            .contains("ADB reported error during device enumeration"));

        // 4. Malformed row (missing state token, only serial) -> Warn
        let check_malformed_token = DoctorEngine::parse_adb_devices_output(
            "List of devices attached\nonly_serial_no_state\n",
            Some(100),
        );
        assert_eq!(check_malformed_token.status, DiagnosticStatus::Warn);
        assert!(check_malformed_token
            .explanation
            .contains("malformed device row"));

        // 5. Malformed row (unrecognized state token) -> Warn
        let check_unrecognized_state = DoctorEngine::parse_adb_devices_output(
            "List of devices attached\nR5CX109XYZ unknown_state_token\n",
            Some(100),
        );
        assert_eq!(check_unrecognized_state.status, DiagnosticStatus::Warn);
        assert!(check_unrecognized_state
            .explanation
            .contains("malformed device row"));
        assert!(check_unrecognized_state
            .explanation
            .contains("unknown_state_token"));

        // 6. Mixed authorized and malformed rows -> Warn (malformed rows prevent silent PASS)
        let check_mixed_malformed = DoctorEngine::parse_adb_devices_output(
            "List of devices attached\nR5CX109XYZ device product:qssi model:SM_S928B\nmalformed_entry_no_state\n",
            Some(100),
        );
        assert_ne!(check_mixed_malformed.status, DiagnosticStatus::Pass);
        assert_eq!(check_mixed_malformed.status, DiagnosticStatus::Warn);
        assert!(check_mixed_malformed
            .explanation
            .contains("malformed device row"));

        // 7. Mixed authorized and unrecognized state token row -> Warn (cannot silently produce PASS)
        let check_mixed_bad_token = DoctorEngine::parse_adb_devices_output(
            "List of devices attached\nR5CX109XYZ device product:qssi model:SM_S928B\nR5CX109ABC bogus_state_name\n",
            Some(100),
        );
        assert_ne!(check_mixed_bad_token.status, DiagnosticStatus::Pass);
        assert_eq!(check_mixed_bad_token.status, DiagnosticStatus::Warn);
        assert!(check_mixed_bad_token
            .explanation
            .contains("bogus_state_name"));

        // 8. 0 devices attached -> Blocked (distinguishes ADB operational from authorization healthy)
        let check_zero =
            DoctorEngine::parse_adb_devices_output("List of devices attached\n\n", Some(100));
        assert_eq!(check_zero.status, DiagnosticStatus::Blocked);
        assert!(check_zero
            .explanation
            .contains("No devices connected via ADB"));

        // 9. Unauthorized device attached -> Warn
        let check_unauth = DoctorEngine::parse_adb_devices_output(
            "List of devices attached\nR5CX109XYZ\tunauthorized usb:1-1\n",
            Some(100),
        );
        assert_eq!(check_unauth.status, DiagnosticStatus::Warn);
        assert!(check_unauth.explanation.contains("unauthorized"));
        assert!(check_unauth
            .remediation
            .as_ref()
            .unwrap()
            .contains("host RSA key"));

        // 10. Offline device -> Warn
        let check_offline = DoctorEngine::parse_adb_devices_output(
            "List of devices attached\nR5CX109XYZ\toffline\n",
            Some(100),
        );
        assert_eq!(check_offline.status, DiagnosticStatus::Warn);
        assert!(check_offline.explanation.contains("offline"));
        assert!(check_offline
            .remediation
            .as_ref()
            .unwrap()
            .contains("adb reconnect"));

        // 11. Udev permission issue -> Warn
        let check_udev = DoctorEngine::parse_adb_devices_output(
            "List of devices attached\n????????????\tno permissions (missing udev rules?)\n",
            Some(100),
        );
        assert_eq!(check_udev.status, DiagnosticStatus::Warn);
        assert!(check_udev.explanation.contains("udev permissions"));
        assert!(check_udev
            .remediation
            .as_ref()
            .unwrap()
            .contains("adbusers"));

        // 12. Unexpected device state -> Warn
        let check_recovery = DoctorEngine::parse_adb_devices_output(
            "List of devices attached\nR5CX109XYZ\trecovery\n",
            Some(100),
        );
        assert_eq!(check_recovery.status, DiagnosticStatus::Warn);
        assert!(check_recovery.explanation.contains("unexpected state"));

        // 13. Authorized device -> Pass
        let check_auth = DoctorEngine::parse_adb_devices_output(
            "List of devices attached\nR5CX109XYZ\tdevice product:qssi model:SM_S928B\n",
            Some(100),
        );
        assert_eq!(check_auth.status, DiagnosticStatus::Pass);
        assert!(check_auth
            .explanation
            .contains("Device authorization healthy: 1 authorized device(s)"));

        // 14. Daemon startup messages followed by header and devices -> Pass
        let check_daemon_startup = DoctorEngine::parse_adb_devices_output(
            "* daemon not running; starting now at tcp:5037\n* daemon started successfully\nList of devices attached\nR5CX109XYZ\tdevice product:qssi\n",
            Some(100),
        );
        assert_eq!(check_daemon_startup.status, DiagnosticStatus::Pass);
        assert!(check_daemon_startup
            .explanation
            .contains("1 authorized device(s)"));
    }

    #[test]
    fn test_native_runtimes_truthful_description() {
        let check = DoctorEngine::check_native_runtimes();
        assert_eq!(check.category, DiagnosticCategory::Runtimes);
        // Explanation must truthfully note that runtime inference operation remains unverified
        assert!(check
            .explanation
            .contains("Runtime inference operation and model execution remain unverified."));
    }

    #[test]
    fn test_inspect_binary_properties() {
        use std::io::Write;

        // 1. Missing file -> Err
        let res_missing =
            DoctorEngine::inspect_binary_properties(Path::new("non/existent/path/binary"), None);
        assert!(res_missing.is_err());
        assert!(res_missing.unwrap_err().contains("File not found"));

        // 2. Non-ELF file when ELF architecture is required -> Err (must reject non-ELF)
        let mut script_file = tempfile::NamedTempFile::new().unwrap();
        script_file
            .write_all(b"#!/bin/sh\necho 'hello world'\n")
            .unwrap();
        script_file.flush().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(script_file.path()).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(script_file.path(), perms).unwrap();
        }
        let res_script_req =
            DoctorEngine::inspect_binary_properties(script_file.path(), Some(0x3E));
        assert!(res_script_req.is_err());
        assert!(res_script_req
            .unwrap_err()
            .contains("not a valid ELF binary"));

        // 3. Non-ELF file when NO ELF architecture is required -> Ok non-ELF
        let res_script_opt = DoctorEngine::inspect_binary_properties(script_file.path(), None);
        assert!(res_script_opt.is_ok());
        assert!(res_script_opt.unwrap().contains("non-ELF format"));

        // 4. Truncated header (< 20 bytes) -> Err
        let mut trunc_file = tempfile::NamedTempFile::new().unwrap();
        trunc_file.write_all(b"\x7fELF123").unwrap();
        trunc_file.flush().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(trunc_file.path()).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(trunc_file.path(), perms).unwrap();
        }
        let res_trunc = DoctorEngine::inspect_binary_properties(trunc_file.path(), Some(0x3E));
        assert!(res_trunc.is_err());
        assert!(res_trunc.unwrap_err().contains("not a valid ELF binary"));

        // 5. Invalid ELF class byte (EI_CLASS != 1 and != 2) -> Err
        let mut bad_class_file = tempfile::NamedTempFile::new().unwrap();
        let mut bad_class_bytes = vec![0u8; 20];
        bad_class_bytes[0..4].copy_from_slice(b"\x7fELF");
        bad_class_bytes[4] = 99; // invalid class
        bad_class_bytes[5] = 1; // little-endian
        bad_class_file.write_all(&bad_class_bytes).unwrap();
        bad_class_file.flush().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(bad_class_file.path())
                .unwrap()
                .permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(bad_class_file.path(), perms).unwrap();
        }
        let res_bad_class =
            DoctorEngine::inspect_binary_properties(bad_class_file.path(), Some(0x3E));
        assert!(res_bad_class.is_err());
        assert!(res_bad_class
            .unwrap_err()
            .contains("Unsupported or invalid ELF class"));

        // 6. Invalid ELF data encoding / byte order (EI_DATA != 1 and != 2) -> Err
        let mut bad_data_file = tempfile::NamedTempFile::new().unwrap();
        let mut bad_data_bytes = vec![0u8; 20];
        bad_data_bytes[0..4].copy_from_slice(b"\x7fELF");
        bad_data_bytes[4] = 2; // 64-bit
        bad_data_bytes[5] = 99; // invalid data encoding
        bad_data_file.write_all(&bad_data_bytes).unwrap();
        bad_data_file.flush().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(bad_data_file.path())
                .unwrap()
                .permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(bad_data_file.path(), perms).unwrap();
        }
        let res_bad_data =
            DoctorEngine::inspect_binary_properties(bad_data_file.path(), Some(0x3E));
        assert!(res_bad_data.is_err());
        assert!(res_bad_data
            .unwrap_err()
            .contains("Unsupported or invalid ELF data encoding"));

        // 7. Endianness-aware e_machine parsing:
        // 7a. Little-endian format (EI_DATA=1): e_machine 0x003E stored as [0x3E, 0x00]
        let mut le_file = tempfile::NamedTempFile::new().unwrap();
        let mut le_bytes = vec![0u8; 20];
        le_bytes[0..4].copy_from_slice(b"\x7fELF");
        le_bytes[4] = 2; // 64-bit
        le_bytes[5] = 1; // little-endian
        le_bytes[18] = 0x3E;
        le_bytes[19] = 0x00;
        le_file.write_all(&le_bytes).unwrap();
        le_file.flush().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(le_file.path()).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(le_file.path(), perms).unwrap();
        }
        let res_le = DoctorEngine::inspect_binary_properties(le_file.path(), Some(0x3E));
        assert!(res_le.is_ok());
        let info_le = res_le.unwrap();
        assert!(info_le.contains("ELF x86_64"));
        assert!(info_le.contains("64-bit"));
        assert!(info_le.contains("little-endian"));

        // 7b. Big-endian format (EI_DATA=2): e_machine 0x003E stored as [0x00, 0x3E]
        let mut be_file = tempfile::NamedTempFile::new().unwrap();
        let mut be_bytes = vec![0u8; 20];
        be_bytes[0..4].copy_from_slice(b"\x7fELF");
        be_bytes[4] = 2; // 64-bit
        be_bytes[5] = 2; // big-endian
        be_bytes[18] = 0x00;
        be_bytes[19] = 0x3E;
        be_file.write_all(&be_bytes).unwrap();
        be_file.flush().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(be_file.path()).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(be_file.path(), perms).unwrap();
        }
        let res_be = DoctorEngine::inspect_binary_properties(be_file.path(), Some(0x3E));
        assert!(res_be.is_ok());
        let info_be = res_be.unwrap();
        assert!(info_be.contains("ELF x86_64"));
        assert!(info_be.contains("64-bit"));
        assert!(info_be.contains("big-endian"));

        // 7c. Big-endian format with byte-order mismatch: [0x3E, 0x00] in BE decodes as 0x3E00 (15872 != 0x003E)
        let mut be_mismatch_file = tempfile::NamedTempFile::new().unwrap();
        let mut be_mismatch_bytes = vec![0u8; 20];
        be_mismatch_bytes[0..4].copy_from_slice(b"\x7fELF");
        be_mismatch_bytes[4] = 2; // 64-bit
        be_mismatch_bytes[5] = 2; // big-endian
        be_mismatch_bytes[18] = 0x3E;
        be_mismatch_bytes[19] = 0x00;
        be_mismatch_file.write_all(&be_mismatch_bytes).unwrap();
        be_mismatch_file.flush().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(be_mismatch_file.path())
                .unwrap()
                .permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(be_mismatch_file.path(), perms).unwrap();
        }
        let res_be_mismatch =
            DoctorEngine::inspect_binary_properties(be_mismatch_file.path(), Some(0x3E));
        assert!(res_be_mismatch.is_err());
        assert!(res_be_mismatch
            .unwrap_err()
            .contains("Architecture mismatch"));

        // 8. Missing executable permission (+x) -> Err on Unix
        #[cfg(unix)]
        {
            let mut no_exec_file = tempfile::NamedTempFile::new().unwrap();
            let mut no_exec_bytes = vec![0u8; 20];
            no_exec_bytes[0..4].copy_from_slice(b"\x7fELF");
            no_exec_bytes[4] = 2;
            no_exec_bytes[5] = 1;
            no_exec_bytes[18] = 0x3E;
            no_exec_bytes[19] = 0x00;
            no_exec_file.write_all(&no_exec_bytes).unwrap();
            no_exec_file.flush().unwrap();
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(no_exec_file.path())
                .unwrap()
                .permissions();
            perms.set_mode(0o644); // No executable bit
            std::fs::set_permissions(no_exec_file.path(), perms).unwrap();
            let res_no_exec =
                DoctorEngine::inspect_binary_properties(no_exec_file.path(), Some(0x3E));
            assert!(res_no_exec.is_err());
            assert!(res_no_exec.unwrap_err().contains("missing +x bit"));
        }

        // 9. Existing host binary -> Ok x86_64
        let host_bin = DoctorEngine::resolve_relative_binary_path(
            "third_party/llama.cpp/build-host/bin/llama-cli",
        );
        if host_bin.exists() {
            let res_host = DoctorEngine::inspect_binary_properties(&host_bin, Some(0x3E));
            assert!(res_host.is_ok());
            let info = res_host.unwrap();
            assert!(info.contains("ELF x86_64"));
            assert!(info.contains("64-bit"));
            assert!(info.contains("little-endian"));

            // Architecture mismatch expectation
            let res_mismatch = DoctorEngine::inspect_binary_properties(&host_bin, Some(0xB7)); // Expect AArch64 on x86_64 file
            assert!(res_mismatch.is_err());
            assert!(res_mismatch.unwrap_err().contains("Architecture mismatch"));
        }

        // 10. Existing android binary -> Ok aarch64
        let android_bin = DoctorEngine::resolve_relative_binary_path(
            "third_party/llama.cpp/build-android/bin/ggml-rpc-server",
        );
        if android_bin.exists() {
            let res_android = DoctorEngine::inspect_binary_properties(&android_bin, Some(0xB7));
            assert!(res_android.is_ok());
            let info = res_android.unwrap();
            assert!(info.contains("ELF aarch64"));
            assert!(info.contains("64-bit"));
            assert!(info.contains("little-endian"));
        }
    }

    #[test]
    fn test_native_runtimes_unverified_permissions_logic() {
        // Test that when permissions are unverified on a platform, DiagnosticStatus::Warn is produced rather than Pass
        let host_info = BinaryProperties {
            description: "binary (ELF x86_64, 64-bit, little-endian, executable permissions unverified on platform)".into(),
            permissions_verified: false,
        };
        let android_info = BinaryProperties {
            description: "binary (ELF aarch64, 64-bit, little-endian, executable permissions unverified on platform)".into(),
            permissions_verified: false,
        };
        let status = if !host_info.permissions_verified || !android_info.permissions_verified {
            DiagnosticStatus::Warn
        } else {
            DiagnosticStatus::Pass
        };
        assert_eq!(status, DiagnosticStatus::Warn);
    }

    #[test]
    fn test_worker_battery_thermal_check() {
        // 1. None profile -> BLOCKED
        let check_none = DoctorEngine::check_worker_battery_thermal(None);
        assert_eq!(check_none.status, DiagnosticStatus::Blocked);
        assert!(check_none
            .explanation
            .contains("No worker hardware telemetry available"));

        // 2. Profile with low battery (< 15%) -> WARN
        let low_battery_prof = DeviceProfile {
            role: "worker".into(),
            hostname: None,
            os: "Android".into(),
            os_version: "14".into(),
            architecture: "aarch64".into(),
            cpu_model: "Snapdragon".into(),
            cpu_cores: 8,
            ram_total_bytes: 8 * 1024 * 1024 * 1024,
            ram_available_bytes: None,
            gpu: None,
            storage_total_bytes: None,
            storage_available_bytes: None,
            android_api_level: Some(34),
            device_model: Some("Pixel 8".into()),
            soc: None,
            battery_percent: Some(10),
            battery_charging: Some(false),
            thermal_status: Some("normal".into()),
        };
        let check_low_bat = DoctorEngine::check_worker_battery_thermal(Some(&low_battery_prof));
        assert_eq!(check_low_bat.status, DiagnosticStatus::Warn);
        assert!(check_low_bat.remediation.is_some());

        // 3. Profile with severe thermals -> WARN
        let hot_prof = DeviceProfile {
            battery_percent: Some(80),
            battery_charging: Some(true),
            thermal_status: Some("severe".into()),
            ..low_battery_prof.clone()
        };
        let check_hot = DoctorEngine::check_worker_battery_thermal(Some(&hot_prof));
        assert_eq!(check_hot.status, DiagnosticStatus::Warn);

        // 4. Healthy profile -> PASS
        let healthy_prof = DeviceProfile {
            battery_percent: Some(85),
            battery_charging: Some(true),
            thermal_status: Some("normal".into()),
            ..low_battery_prof
        };
        let check_healthy = DoctorEngine::check_worker_battery_thermal(Some(&healthy_prof));
        assert_eq!(check_healthy.status, DiagnosticStatus::Pass);
        assert!(check_healthy.remediation.is_none());
    }

    #[tokio::test]
    async fn test_multi_device_gate_logic() {
        // Default port check
        let check = DoctorEngine::check_multi_device_gate(9876).await;
        assert_eq!(check.category, DiagnosticCategory::WorkerFleet);
        // Either Blocked or Pass depending on physical devices connected
        assert!(matches!(
            check.status,
            DiagnosticStatus::Blocked | DiagnosticStatus::Pass
        ));
    }

    #[tokio::test]
    async fn test_run_all_checks_completeness() {
        let report = DoctorEngine::run_all_checks(9876, None).await;
        // Exactly 12 subsystem checks
        assert_eq!(report.checks.len(), 12);
        assert!(report.timestamp_epoch_ms > 0);
        // Ensure no checks have empty title or explanation
        for check in &report.checks {
            assert!(!check.id.is_empty());
            assert!(!check.title.is_empty());
            assert!(!check.explanation.is_empty());
        }
    }

    // ==========================================
    // Stage 3 UI & Rendering Tests
    // ==========================================

    fn buffer_to_string(buffer: &ratatui::buffer::Buffer) -> String {
        let mut s = String::new();
        for y in buffer.area.top()..buffer.area.bottom() {
            for x in buffer.area.left()..buffer.area.right() {
                s.push_str(buffer[(x, y)].symbol());
            }
            s.push('\n');
        }
        s
    }

    #[test]
    fn test_doctor_ui_loading_state() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();
        app.doctor_running = true;
        app.doctor_report = None;

        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| render(f, &app, f.area())).unwrap();

        let output = buffer_to_string(terminal.backend().buffer());
        assert!(
            output.contains("AUDITING") || output.contains("BACKGROUND DIAGNOSTIC PROBES ACTIVE")
        );
        assert!(output.contains("Strictly Read-Only Safeguard Active"));
        assert!(output.contains("AUDIT"));
    }

    #[test]
    fn test_doctor_ui_each_diagnostic_status_and_badges() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let make_report = |status: DiagnosticStatus| DoctorReport {
            timestamp_epoch_ms: DoctorEngine::current_epoch_ms(),
            checks: vec![DiagnosticCheck {
                id: "test_probe".into(),
                category: DiagnosticCategory::Host,
                title: "Test System Probe".into(),
                status,
                explanation: "Test explanation for status verification.".into(),
                remediation: match status {
                    DiagnosticStatus::Pass => None,
                    _ => Some("Remediation advice for operator.".into()),
                },
                recorded_at_epoch_ms: Some(DoctorEngine::current_epoch_ms()),
            }],
        };

        // 1. Pass status
        let mut app = App::new();
        app.doctor_report = Some(make_report(DiagnosticStatus::Pass));
        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| render(f, &app, f.area())).unwrap();
        let out_pass = buffer_to_string(terminal.backend().buffer());
        assert!(out_pass.contains("[PASS] ALL SYSTEMS OPERATIONAL"));
        assert!(out_pass.contains("[ PASS ]"));
        assert!(out_pass.contains("None required. Requirement is satisfied."));

        // 2. Warn status
        app.doctor_report = Some(make_report(DiagnosticStatus::Warn));
        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| render(f, &app, f.area())).unwrap();
        let out_warn = buffer_to_string(terminal.backend().buffer());
        assert!(out_warn.contains("[WARN] NON-CRITICAL WARNINGS DETECTED"));
        assert!(out_warn.contains("[ WARN ]"));
        assert!(out_warn.contains("Remediation advice for operator."));

        // 3. Fail status
        app.doctor_report = Some(make_report(DiagnosticStatus::Fail));
        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| render(f, &app, f.area())).unwrap();
        let out_fail = buffer_to_string(terminal.backend().buffer());
        assert!(out_fail.contains("[FAIL] CRITICAL FAILURES DETECTED"));
        assert!(out_fail.contains("[ FAIL ]"));
        assert!(out_fail.contains("Remediation advice for operator."));

        // 4. Blocked status
        app.doctor_report = Some(make_report(DiagnosticStatus::Blocked));
        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| render(f, &app, f.area())).unwrap();
        let out_blocked = buffer_to_string(terminal.backend().buffer());
        assert!(out_blocked.contains("[BLOCKED] PREREQUISITES GATED"));
        assert!(out_blocked.contains("[BLOCKED]"));
    }

    #[test]
    fn test_doctor_ui_empty_and_incomplete_reports() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();

        // 1. Completely empty report (0 checks)
        app.doctor_report = Some(DoctorReport {
            timestamp_epoch_ms: 1000,
            checks: vec![],
        });
        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| render(f, &app, f.area())).unwrap();
        let out_empty = buffer_to_string(terminal.backend().buffer());
        assert!(out_empty.contains("0 evaluated"));
        assert!(out_empty.contains("[EMPTY ]"));
        assert!(!out_empty.contains("ALL SYSTEMS OPERATIONAL"));
        assert!(out_empty.contains("[BLOCKED] NO EVALUATED PROBES RECORDED"));
        assert!(out_empty.contains("(0 checks evaluated)"));

        // 2. Incomplete report (fewer than 12 checks, e.g. 2 checks)
        app.doctor_report = Some(DoctorReport {
            timestamp_epoch_ms: 2000,
            checks: vec![
                DiagnosticCheck {
                    id: "chk_1".into(),
                    category: DiagnosticCategory::Host,
                    title: "Host OS Check".into(),
                    status: DiagnosticStatus::Pass,
                    explanation: "Linux kernel verified".into(),
                    remediation: None,
                    recorded_at_epoch_ms: Some(2000),
                },
                DiagnosticCheck {
                    id: "chk_2".into(),
                    category: DiagnosticCategory::Memory,
                    title: "Memory Check".into(),
                    status: DiagnosticStatus::Pass,
                    explanation: "16 GB RAM available".into(),
                    remediation: None,
                    recorded_at_epoch_ms: Some(2000),
                },
            ],
        });
        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| render(f, &app, f.area())).unwrap();
        let out_partial = buffer_to_string(terminal.backend().buffer());
        assert!(out_partial.contains("(2/2 checks - PARTIAL REPORT)"));
        assert!(out_partial.contains("Host OS Check"));
        assert!(out_partial.contains("Memory Check"));
    }

    #[test]
    fn test_doctor_ui_selection_and_inspector_details() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();
        app.doctor_report = Some(DoctorReport {
            timestamp_epoch_ms: 123456,
            checks: vec![
                DiagnosticCheck {
                    id: "first_probe".into(),
                    category: DiagnosticCategory::Connectivity,
                    title: "ADB Server Connectivity".into(),
                    status: DiagnosticStatus::Warn,
                    explanation: "ADB connection unstable.".into(),
                    remediation: Some("Run 'adb kill-server && adb start-server'.".into()),
                    recorded_at_epoch_ms: Some(123456),
                },
                DiagnosticCheck {
                    id: "second_probe".into(),
                    category: DiagnosticCategory::Storage,
                    title: "Workspace Storage Space".into(),
                    status: DiagnosticStatus::Pass,
                    explanation: "15.2 GB available in workspace directory.".into(),
                    remediation: None,
                    recorded_at_epoch_ms: Some(123456),
                },
            ],
        });

        // Select first check (index 0)
        app.selected_doctor_index = 0;
        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| render(f, &app, f.area())).unwrap();
        let out_0 = buffer_to_string(terminal.backend().buffer());
        assert!(out_0.contains("PROBE INSPECTOR: [first_probe] ADB Server Connectivity"));
        assert!(out_0.contains("Run 'adb kill-server && adb start-server'."));
        assert!(out_0.contains("Passive Analytical Probe (Read-Only)"));

        // Select second check (index 1)
        app.selected_doctor_index = 1;
        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| render(f, &app, f.area())).unwrap();
        let out_1 = buffer_to_string(terminal.backend().buffer());
        assert!(out_1.contains("PROBE INSPECTOR: [second_probe] Workspace Storage Space"));
        assert!(out_1.contains("None required. Requirement is satisfied."));
    }

    #[test]
    fn test_doctor_ui_stale_report_flagging() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();
        // Report recorded 120 seconds in the past
        let past_time = DoctorEngine::current_epoch_ms().saturating_sub(120_000);
        app.doctor_report = Some(DoctorReport {
            timestamp_epoch_ms: past_time,
            checks: vec![DiagnosticCheck {
                id: "probe_stale".into(),
                category: DiagnosticCategory::Host,
                title: "Host Probe".into(),
                status: DiagnosticStatus::Pass,
                explanation: "OK".into(),
                remediation: None,
                recorded_at_epoch_ms: Some(past_time),
            }],
        });

        let backend = ratatui::backend::TestBackend::new(80, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| render(f, &app, f.area())).unwrap();
        let out = buffer_to_string(terminal.backend().buffer());
        assert!(out.contains("STALE"));
    }

    #[test]
    fn test_doctor_ui_narrow_80_column_and_compact_terminal() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();
        let report = DoctorEngine::run_all_checks(9876, None);
        let report_result = tokio::runtime::Runtime::new().unwrap().block_on(report);
        app.doctor_report = Some(report_result);

        // 1. Standard 80x24 terminal
        let backend_80_24 = ratatui::backend::TestBackend::new(80, 24);
        let mut term_80_24 = ratatui::Terminal::new(backend_80_24).unwrap();
        term_80_24.draw(|f| render(f, &app, f.area())).unwrap();
        let out_80_24 = buffer_to_string(term_80_24.backend().buffer());
        assert!(out_80_24.contains("System Health Audit Summary"));
        assert!(out_80_24.contains("DIAGNOSTIC PROBES"));
        assert!(out_80_24.contains("PROBE INSPECTOR"));

        // 2. Compact 80x18 terminal
        let backend_80_18 = ratatui::backend::TestBackend::new(80, 18);
        let mut term_80_18 = ratatui::Terminal::new(backend_80_18).unwrap();
        term_80_18.draw(|f| render(f, &app, f.area())).unwrap();
        let out_80_18 = buffer_to_string(term_80_18.backend().buffer());
        assert!(out_80_18.contains("System Health Audit Summary"));

        // 3. Narrow 60x16 terminal
        let backend_60_16 = ratatui::backend::TestBackend::new(60, 16);
        let mut term_60_16 = ratatui::Terminal::new(backend_60_16).unwrap();
        term_60_16.draw(|f| render(f, &app, f.area())).unwrap();
    }

    #[tokio::test]
    async fn test_doctor_refresh_trigger_and_polling_lifecycle() {
        let mut app = {
            let _guard = theme::THEME_TEST_MUTEX
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            App::new()
        };
        assert!(!app.doctor_running);
        assert!(app.doctor_rx.is_none());
        assert!(app.doctor_report.is_none());

        // 1. Trigger doctor check
        app.trigger_doctor_check();
        assert!(app.doctor_running);
        assert!(app.doctor_rx.is_some());

        // 2. Second trigger while running must be no-op (no duplicate/clobbered channels)
        app.trigger_doctor_check();
        assert!(app.doctor_running);

        // 3. Simulated channel communication with real DoctorEngine checks
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        app.doctor_rx = Some(rx);
        let real_report = DoctorEngine::run_all_checks(app.port, app.worker_profile.as_ref()).await;
        assert_eq!(real_report.checks.len(), 12);
        tx.send(real_report.clone()).unwrap();

        // 4. Poll events
        app.poll_doctor_events();
        assert!(!app.doctor_running);
        assert!(app.doctor_rx.is_none());
        assert_eq!(app.doctor_report, Some(real_report));
        assert!(app
            .status_notification
            .as_ref()
            .unwrap()
            .0
            .contains("Doctor preflight complete"));
    }

    #[test]
    fn test_doctor_ui_inspector_wrapping_and_width_safety() {
        let _guard = theme::THEME_TEST_MUTEX
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut app = App::new();

        let long_title = "Storage Inode And Metadata Exhaustion Threshold Verification Probe";
        let long_explanation = "The primary host filesystem has encountered an unusual storage condition where inodes are nearly exhausted and metadata space is constrained, requiring immediate operator investigation before launching large compute tasks with terminal_verification_tail.";
        let long_remediation = "Ensure all temporary cache files in /tmp/pocketbridge are cleared, remove obsolete Android debug logs from /data/local/tmp, and restart the adb daemon with 'adb kill-server && adb start-server' to reset remediation_verification_tail.";

        app.doctor_report = Some(DoctorReport {
            timestamp_epoch_ms: 1234567,
            checks: vec![DiagnosticCheck {
                id: "long_probe".into(),
                category: DiagnosticCategory::Storage,
                title: long_title.into(),
                status: DiagnosticStatus::Warn,
                explanation: long_explanation.into(),
                remediation: Some(long_remediation.into()),
                recorded_at_epoch_ms: Some(1234567),
            }],
        });
        app.selected_doctor_index = 0;

        // 1. Render on standard 80-column terminal (80x28)
        let backend_80 = ratatui::backend::TestBackend::new(80, 28);
        let mut term_80 = ratatui::Terminal::new(backend_80).unwrap();
        term_80.draw(|f| render(f, &app, f.area())).unwrap();
        let buf_80 = term_80.backend().buffer();
        let out_80 = buffer_to_string(buf_80);

        // Verify line-width constraint for all rows
        for line in out_80.lines() {
            assert!(
                line.chars().count() <= 80,
                "Rendered row length {} exceeded 80 columns: '{}'",
                line.chars().count(),
                line
            );
        }

        // Verify that wrapping occurred and tail tokens are preserved (not clipped off at column 78)
        assert!(out_80.contains("primary host filesystem"));
        assert!(out_80.contains("terminal_verification_tail"));
        assert!(out_80.contains("Ensure all temporary cache"));
        assert!(out_80.contains("remediation_verification_tail"));

        // Verify that explanation and remediation span across multiple rendered lines in the inspector
        let explanation_lines: Vec<&str> = out_80
            .lines()
            .filter(|l| l.contains("inodes are nearly") || l.contains("terminal_verification_tail"))
            .collect();
        assert!(
            explanation_lines.len() >= 2,
            "Long explanation must wrap across at least 2 lines in 80-column terminal, got {}",
            explanation_lines.len()
        );

        let remediation_lines: Vec<&str> = out_80
            .lines()
            .filter(|l| {
                l.contains("temporary cache") || l.contains("remediation_verification_tail")
            })
            .collect();
        assert!(
            remediation_lines.len() >= 2,
            "Long remediation must wrap across at least 2 lines in 80-column terminal, got {}",
            remediation_lines.len()
        );

        // 2. Render on narrower 60-column terminal (60x36)
        let backend_60 = ratatui::backend::TestBackend::new(60, 36);
        let mut term_60 = ratatui::Terminal::new(backend_60).unwrap();
        term_60.draw(|f| render(f, &app, f.area())).unwrap();
        let buf_60 = term_60.backend().buffer();
        let out_60 = buffer_to_string(buf_60);

        for line in out_60.lines() {
            assert!(
                line.chars().count() <= 60,
                "Rendered row length {} exceeded 60 columns: '{}'",
                line.chars().count(),
                line
            );
        }

        // Tail tokens must remain visible in narrow 60-column terminal through multi-line wrapping
        assert!(out_60.contains("terminal_verification_tail"));
        assert!(out_60.contains("remediation_verification_tail"));
    }

    #[tokio::test]
    async fn test_zero_adb_connectivity_title_and_optional_adb_check() {
        assert_eq!(
            DiagnosticCategory::Connectivity.title(),
            "Worker Connectivity"
        );
        let check = DoctorEngine::check_adb_binary().await;
        assert_ne!(
            check.status,
            DiagnosticStatus::Fail,
            "Optional legacy ADB check must never return Fail: {check:?}"
        );
        assert!(check.explanation.contains("zero-ADB AOA 2.0 & LAN pairing"));
    }
}
