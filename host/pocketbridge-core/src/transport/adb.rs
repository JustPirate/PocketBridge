use crate::error::PocketBridgeError;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Once;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::process::Command;
use tracing::{debug, info, warn};

pub const DEFAULT_PORT: u16 = 9876;

static INIT_PATH: Once = Once::new();

/// Ensure Android platform-tools is available on PATH if installed via ANDROID_HOME,
/// ANDROID_SDK_ROOT, or standard OS SDK locations.
pub fn ensure_adb_on_path() {
    INIT_PATH.call_once(|| {
        let current_path = std::env::var("PATH").unwrap_or_default();
        // If `adb` is already reachable on PATH, nothing to do.
        if current_path
            .split(':')
            .filter(|p| !p.is_empty())
            .any(|dir| PathBuf::from(dir).join("adb").is_file())
        {
            return;
        }

        let mut candidates: Vec<PathBuf> = Vec::new();
        for env_var in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
            if let Ok(sdk) = std::env::var(env_var) {
                if !sdk.trim().is_empty() {
                    candidates.push(PathBuf::from(sdk).join("platform-tools"));
                }
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            candidates.push(PathBuf::from(&home).join("Android/Sdk/platform-tools"));
            candidates.push(PathBuf::from(&home).join("Android/platform-tools"));
        }
        candidates.push(PathBuf::from("/opt/android-sdk/platform-tools"));
        candidates.push(PathBuf::from("/usr/lib/android-sdk/platform-tools"));

        for dir in candidates {
            if dir.join("adb").is_file() {
                let dir_str = dir.to_string_lossy();
                if !current_path.split(':').any(|p| p == dir_str.as_ref()) {
                    let new_path = if current_path.is_empty() {
                        dir_str.into_owned()
                    } else {
                        format!("{dir_str}:{current_path}")
                    };
                    std::env::set_var("PATH", new_path);
                }
                break;
            }
        }
    });
}

#[derive(Debug, Clone)]
pub struct AdbTransport {
    port: u16,
    device_serial: Option<String>,
}

impl Default for AdbTransport {
    fn default() -> Self {
        ensure_adb_on_path();
        Self {
            port: DEFAULT_PORT,
            device_serial: None,
        }
    }
}

impl AdbTransport {
    pub fn new(port: u16) -> Self {
        ensure_adb_on_path();
        Self {
            port,
            device_serial: None,
        }
    }

    pub fn with_device(port: u16, serial: impl Into<String>) -> Self {
        ensure_adb_on_path();
        Self {
            port,
            device_serial: Some(serial.into()),
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn device_serial(&self) -> Option<&str> {
        self.device_serial.as_deref()
    }

    pub fn set_device_serial(&mut self, serial: impl Into<String>) {
        self.device_serial = Some(serial.into());
    }

    /// Check if ADB is installed and return list of attached devices.
    pub async fn list_devices(&self) -> Result<Vec<String>, PocketBridgeError> {
        const MAX_ATTEMPTS: usize = 3;
        const RETRY_DELAY: Duration = Duration::from_millis(250);

        let mut last_stderr = String::new();
        for attempt in 1..=MAX_ATTEMPTS {
            let output = match Command::new("adb").args(["devices", "-l"]).output().await {
                Ok(o) => o,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    warn!("ADB binary not found on PATH; 0 devices discovered");
                    return Ok(Vec::new());
                }
                Err(e) => {
                    return Err(PocketBridgeError::AdbError(format!(
                        "Failed to execute adb: {e}"
                    )))
                }
            };

            if output.status.success() {
                let stdout = String::from_utf8_lossy(&output.stdout);
                return Ok(Self::parse_devices_output(&stdout));
            }

            last_stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            if Self::is_restricted_env_daemon_error(&last_stderr) {
                return Err(PocketBridgeError::AdbError(format!(
                    "adb daemon could not start in restricted environment: {last_stderr}"
                )));
            }

            if attempt < MAX_ATTEMPTS {
                let transient = Self::is_transient_daemon_error(&last_stderr);
                debug!(
                    attempt,
                    max_attempts = MAX_ATTEMPTS,
                    transient_daemon_race = transient,
                    stderr = %last_stderr,
                    "adb devices -l exited non-zero; retrying after {:?}",
                    RETRY_DELAY
                );
                tokio::time::sleep(RETRY_DELAY).await;
            }
        }

        Err(PocketBridgeError::AdbError(format!(
            "adb devices failed after {MAX_ATTEMPTS} attempts: {last_stderr}"
        )))
    }

    fn is_restricted_env_daemon_error(stderr: &str) -> bool {
        let lower = stderr.to_ascii_lowercase();
        lower.contains("operation not permitted")
            || lower.contains("permission denied")
            || lower.contains("cannot assign requested address")
            || lower.contains("read-only file system")
    }

    fn is_transient_daemon_error(stderr: &str) -> bool {
        let lower = stderr.to_ascii_lowercase();
        lower.contains("adb server didn't ack")
            || lower.contains("cannot connect to daemon")
            || lower.contains("address already in use")
            || lower.contains("daemon not running")
            || lower.contains("daemon still not running")
            || lower.contains("failed to start daemon")
    }

    /// Parse stdout lines from `adb devices -l` into a list of authorized device serials.
    pub fn parse_devices_output(stdout: &str) -> Vec<String> {
        let mut devices = Vec::new();
        for line in stdout.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty()
                || trimmed.starts_with('*')
                || trimmed.starts_with("List of devices")
                || trimmed.starts_with("error:")
                || trimmed.starts_with("adb:")
                || trimmed.starts_with("warning:")
            {
                continue;
            }
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            if parts.len() >= 2 && parts[1] == "device" && !parts[0].ends_with(':') {
                devices.push(parts[0].to_string());
            }
        }
        devices
    }

    /// Resolve the authoritative target device serial.
    /// If an explicit serial is configured on this transport, verify that the device is
    /// present and authorized, returning an explicit error if missing/unauthorized.
    /// If no serial was configured:
    /// - If exactly 1 device is attached, unambiguously select it.
    /// - If 0 devices are attached, return an error.
    /// - If > 1 devices are attached:
    ///   - Use ANDROID_SERIAL if set and matching an attached device as secondary fallback.
    ///   - Otherwise, return an explicit error rejecting ambiguous target dispatch.
    pub async fn resolve_target_device(&self) -> Result<String, PocketBridgeError> {
        let devices = self.list_devices().await?;
        Self::select_target_device(
            &devices,
            self.device_serial.as_deref(),
            std::env::var("ANDROID_SERIAL").ok().as_deref(),
        )
    }

    /// Pure device selection logic given the attached devices, configured serial, and env serial.
    pub fn select_target_device(
        devices: &[String],
        target_serial: Option<&str>,
        env_serial: Option<&str>,
    ) -> Result<String, PocketBridgeError> {
        if let Some(target) = target_serial {
            if devices.iter().any(|d| d == target) {
                Ok(target.to_string())
            } else {
                Err(PocketBridgeError::AdbError(format!(
                    "Target ADB device '{target}' is disconnected, not found, or unauthorized. Attached devices: {:?}",
                    devices
                )))
            }
        } else if devices.is_empty() {
            Err(PocketBridgeError::AdbError(
                "No connected ADB devices found. Ensure USB debugging is enabled on your phone."
                    .into(),
            ))
        } else if devices.len() == 1 {
            Ok(devices[0].clone())
        } else {
            if let Some(env) = env_serial {
                if !env.is_empty() && devices.iter().any(|d| d == env) {
                    return Ok(env.to_string());
                }
            }
            Err(PocketBridgeError::AdbError(format!(
                "Ambiguous ADB target: multiple devices connected ({:?}). Please specify target device serial explicitly with --device or in AdbTransport.",
                devices
            )))
        }
    }

    /// Check if target authorized device is connected, returning its serial.
    pub async fn check_device(&self) -> Result<String, PocketBridgeError> {
        let dev = self.resolve_target_device().await?;
        info!("Found ADB device: {}", dev);
        Ok(dev)
    }

    /// Run `adb -s <serial> forward tcp:<port> tcp:<port>`
    pub async fn setup_forwarding(&self) -> Result<(), PocketBridgeError> {
        let serial = self.resolve_target_device().await?;
        debug!(
            "Configuring ADB port forwarding on port {} for device {}",
            self.port, serial
        );
        let output = Command::new("adb")
            .args([
                "-s",
                &serial,
                "forward",
                &format!("tcp:{}", self.port),
                &format!("tcp:{}", self.port),
            ])
            .output()
            .await
            .map_err(|e| {
                PocketBridgeError::AdbError(format!("Failed to execute adb forward: {e}"))
            })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(PocketBridgeError::AdbError(format!(
                "adb forward failed for device {serial}: {stderr}"
            )));
        }
        info!(
            "ADB forwarding established: 127.0.0.1:{} -> device[{}]:{}",
            self.port, serial, self.port
        );
        Ok(())
    }

    /// Remove ADB port forwarding for target device.
    pub async fn remove_forwarding(&self) -> Result<(), PocketBridgeError> {
        let mut cmd = Command::new("adb");
        if let Ok(serial) = self.resolve_target_device().await {
            cmd.args(["-s", &serial]);
        }
        cmd.args(["forward", "--remove", &format!("tcp:{}", self.port)]);

        let output = cmd.output().await.map_err(|e| {
            PocketBridgeError::AdbError(format!("Failed to remove adb forward: {e}"))
        })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            warn!("adb forward --remove warning: {stderr}");
        }
        Ok(())
    }

    /// Connect to the forwarded TCP port on localhost.
    pub async fn connect_tcp(&self) -> Result<TcpStream, PocketBridgeError> {
        let addr = format!("127.0.0.1:{}", self.port);
        debug!("Connecting to worker at {}", addr);
        TcpStream::connect(&addr).await.map_err(|e| {
            PocketBridgeError::ConnectionFailed(format!(
                "Failed to connect to worker at {addr}: {e}. Is the worker service running?"
            ))
        })
    }

    /// Query device properties via `adb -s <serial> shell getprop` as supplementary profiler info.
    pub async fn query_getprop(&self) -> Result<HashMap<String, String>, PocketBridgeError> {
        let serial = self.resolve_target_device().await?;
        let output = Command::new("adb")
            .args(["-s", &serial, "shell", "getprop"])
            .output()
            .await
            .map_err(|e| {
                PocketBridgeError::AdbError(format!("adb -s {serial} shell getprop failed: {e}"))
            })?;

        let mut props = HashMap::new();
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            for line in stdout.lines() {
                // Format: [key]: [value]
                if let Some((k_part, v_part)) = line.split_once("]: [") {
                    if let Some(key) = k_part.strip_prefix('[') {
                        let val = v_part.strip_suffix(']').unwrap_or(v_part);
                        props.insert(key.to_string(), val.to_string());
                    }
                }
            }
        }
        Ok(props)
    }

    /// Query total RAM in bytes from /proc/meminfo over ADB
    pub async fn query_mem_total_bytes(&self) -> Option<u64> {
        let serial = self.resolve_target_device().await.ok()?;
        let output = Command::new("adb")
            .args(["-s", &serial, "shell", "cat /proc/meminfo"])
            .output()
            .await
            .ok()?;
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            for line in stdout.lines() {
                if line.starts_with("MemTotal:") {
                    let parts: Vec<&str> = line.split_whitespace().collect();
                    if parts.len() >= 2 {
                        if let Ok(kb) = parts[1].parse::<u64>() {
                            return Some(kb * 1024);
                        }
                    }
                }
            }
        }
        None
    }

    /// Query available storage in bytes from df /data over ADB
    pub async fn query_storage_available_bytes(&self) -> Option<u64> {
        let serial = self.resolve_target_device().await.ok()?;
        let output = Command::new("adb")
            .args(["-s", &serial, "shell", "df -k /data"])
            .output()
            .await
            .ok()?;
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            for line in stdout.lines().skip(1) {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 4 {
                    if let Ok(kb) = parts[3].parse::<u64>() {
                        return Some(kb * 1024);
                    }
                }
            }
        }
        None
    }

    /// Query detailed memory info from /proc/meminfo over ADB
    pub async fn query_meminfo(&self) -> Result<DeviceMemoryInfo, PocketBridgeError> {
        let serial = self.resolve_target_device().await?;
        let output = Command::new("adb")
            .args(["-s", &serial, "shell", "cat /proc/meminfo"])
            .output()
            .await
            .map_err(|e| {
                PocketBridgeError::AdbError(format!(
                    "Failed to query /proc/meminfo for device {serial}: {e}"
                ))
            })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(PocketBridgeError::AdbError(format!(
                "cat /proc/meminfo failed for device {serial}: {stderr}"
            )));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut total = 0u64;
        let mut avail = 0u64;
        let mut swap_total = 0u64;
        let mut swap_free = 0u64;

        for line in stdout.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 {
                if parts[0] == "MemTotal:" {
                    total = parts[1].parse::<u64>().unwrap_or(0) * 1024;
                } else if parts[0] == "MemAvailable:" {
                    avail = parts[1].parse::<u64>().unwrap_or(0) * 1024;
                } else if parts[0] == "SwapTotal:" {
                    swap_total = parts[1].parse::<u64>().unwrap_or(0) * 1024;
                } else if parts[0] == "SwapFree:" {
                    swap_free = parts[1].parse::<u64>().unwrap_or(0) * 1024;
                }
            }
        }

        Ok(DeviceMemoryInfo {
            total_bytes: total,
            available_bytes: avail,
            swap_total_bytes: swap_total,
            swap_free_bytes: swap_free,
        })
    }

    /// Query battery level, battery temperature (in Celsius), and charging state from dumpsys battery over ADB
    pub async fn query_battery(&self) -> Result<(u32, f32, bool), PocketBridgeError> {
        let serial = self.resolve_target_device().await?;
        let output = Command::new("adb")
            .args(["-s", &serial, "shell", "dumpsys battery"])
            .output()
            .await
            .map_err(|e| {
                PocketBridgeError::AdbError(format!(
                    "Failed to query dumpsys battery for device {serial}: {e}"
                ))
            })?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(PocketBridgeError::AdbError(format!(
                "dumpsys battery failed for device {serial}: {stderr}"
            )));
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut level = 100u32;
        let mut temp_c = 25.0f32;
        let mut charging = false;

        for line in stdout.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("level:") {
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                if parts.len() >= 2 {
                    level = parts[1].parse().unwrap_or(100);
                }
            } else if trimmed.starts_with("temperature:") {
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                if parts.len() >= 2 {
                    let raw_temp: f32 = parts[1].parse().unwrap_or(250.0);
                    temp_c = raw_temp / 10.0;
                }
            } else if trimmed.starts_with("status:") {
                // Status 2 is BATTERY_STATUS_CHARGING, status 5 is BATTERY_STATUS_FULL
                let parts: Vec<&str> = trimmed.split_whitespace().collect();
                if parts.len() >= 2 {
                    let s: u32 = parts[1].parse().unwrap_or(0);
                    charging = s == 2 || s == 5;
                }
            }
        }

        Ok((level, temp_c, charging))
    }
}

/// Physical memory characteristics read from /proc/meminfo on device
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DeviceMemoryInfo {
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub swap_total_bytes: u64,
    pub swap_free_bytes: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_adb_transport_serial_configuration() {
        let mut transport = AdbTransport::new(9876);
        assert_eq!(transport.port(), 9876);
        assert_eq!(transport.device_serial(), None);

        transport.set_device_serial("DEVICE_SERIAL_XYZ");
        assert_eq!(transport.device_serial(), Some("DEVICE_SERIAL_XYZ"));

        let explicit = AdbTransport::with_device(9877, "DEVICE_ABC");
        assert_eq!(explicit.port(), 9877);
        assert_eq!(explicit.device_serial(), Some("DEVICE_ABC"));
    }

    #[test]
    fn test_parse_devices_output_standard() {
        let stdout = "List of devices attached\n\
                      PHONE_SERIAL_123       device usb:1-1 product:dm3q model:SM_S928B device:dm3q transport_id:1\n\
                      * daemon not running; starting now at tcp:5037\n\
                      * daemon started successfully\n";
        let parsed = AdbTransport::parse_devices_output(stdout);
        assert_eq!(parsed, vec!["PHONE_SERIAL_123"]);
    }

    #[test]
    fn test_parse_devices_output_empty_and_offline() {
        let stdout = "List of devices attached\n\
                      EMULATOR_PORT_5554     offline\n\
                      UNAUTH_DEVICE          unauthorized\n";
        let parsed = AdbTransport::parse_devices_output(stdout);
        assert!(parsed.is_empty());
    }

    #[test]
    fn test_select_target_device_zero_devices() {
        let devs: Vec<String> = vec![];
        let res = AdbTransport::select_target_device(&devs, None, None);
        assert!(res.is_err());
        assert!(res
            .unwrap_err()
            .to_string()
            .contains("No connected ADB devices found"));
    }

    #[test]
    fn test_select_target_device_single() {
        let devs = vec!["PHONE_123".to_string()];
        let res = AdbTransport::select_target_device(&devs, None, None);
        assert_eq!(res.unwrap(), "PHONE_123");
    }

    #[test]
    fn test_select_target_device_ambiguous_two() {
        let devs = vec!["DEV_A".to_string(), "DEV_B".to_string()];
        let res = AdbTransport::select_target_device(&devs, None, None);
        assert!(res.is_err());
        assert!(res
            .unwrap_err()
            .to_string()
            .contains("Ambiguous ADB target"));
    }

    #[test]
    fn test_select_target_device_env_serial_fallback() {
        let devs = vec!["DEV_A".to_string(), "DEV_B".to_string()];
        let res = AdbTransport::select_target_device(&devs, None, Some("DEV_B"));
        assert_eq!(res.unwrap(), "DEV_B");
    }

    #[test]
    fn test_select_target_device_explicit_target_matches() {
        let devs = vec!["DEV_A".to_string(), "DEV_B".to_string()];
        let res = AdbTransport::select_target_device(&devs, Some("DEV_B"), None);
        assert_eq!(res.unwrap(), "DEV_B");
    }

    #[test]
    fn test_select_target_device_explicit_target_missing() {
        let devs = vec!["DEV_A".to_string()];
        let res = AdbTransport::select_target_device(&devs, Some("UNKNOWN_DEV"), None);
        assert!(res.is_err());
        assert!(res
            .unwrap_err()
            .to_string()
            .contains("Target ADB device 'UNKNOWN_DEV' is disconnected"));
    }

    #[tokio::test]
    async fn test_real_adb_list_devices_truthful_offline() {
        let transport = AdbTransport::default();
        let devices = transport.list_devices().await;
        assert!(
            devices.is_ok(),
            "list_devices should succeed or return empty list when adb is not running: {:?}",
            devices.as_ref().err()
        );
        if devices.unwrap().is_empty() {
            let res = transport.resolve_target_device().await;
            assert!(res.is_err());
            assert!(res
                .unwrap_err()
                .to_string()
                .contains("No connected ADB devices found"));
        }
    }

    #[test]
    fn test_adb_daemon_error_classification() {
        let race_stderr = "* daemon not running; starting now at tcp:5037\n\
            ADB server didn't ACK\n\
            could not install *smartsocket* listener: Address already in use\n\
            * failed to start daemon\n\
            adb: failed to check server version: cannot connect to daemon";
        assert!(!AdbTransport::is_restricted_env_daemon_error(race_stderr));
        assert!(AdbTransport::is_transient_daemon_error(race_stderr));

        let restricted_stderr = "* daemon not running; starting now at tcp:5037\n\
            ADB server didn't ACK\n\
            could not install *smartsocket* listener: Operation not permitted\n\
            * failed to start daemon";
        assert!(AdbTransport::is_restricted_env_daemon_error(
            restricted_stderr
        ));
    }

    #[tokio::test]
    async fn test_real_adb_hardware_telemetry_offline_truthful() {
        let transport = AdbTransport::with_device(9876, "NON_EXISTENT_DEVICE_12345");
        assert_eq!(transport.query_mem_total_bytes().await, None);
        assert_eq!(transport.query_storage_available_bytes().await, None);
        assert!(transport.query_meminfo().await.is_err());
        assert!(transport.query_battery().await.is_err());
    }
}
