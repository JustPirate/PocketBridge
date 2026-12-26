#![allow(dead_code)]
use pocketbridge_core::{
    HeartbeatPayload, HelloPayload, PocketBridgeError, StreamMux, TransportKind,
    TransportPreference, UnifiedTransport,
};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::fs;

/// Real Host metrics collected directly from Linux /proc filesystem
#[derive(Debug, Clone, Default)]
pub struct HostMetrics {
    pub hostname: String,
    pub os: String,
    pub kernel: String,
    pub cpu_model: String,
    pub cpu_cores: u32,
    pub cpu_usage_pct: f64,
    pub ram_total_bytes: u64,
    pub ram_used_bytes: u64,
    pub ram_available_bytes: u64,
    pub swap_total_bytes: u64,
    pub swap_used_bytes: u64,
    pub load_1m: f64,
    pub load_5m: f64,
    pub load_15m: f64,
    pub battery_percent: Option<u8>,
    pub battery_charging: Option<bool>,
    pub temperature_celsius: Option<f64>,
    pub last_updated: Option<chrono::DateTime<chrono::Local>>,
}

/// Last raw CPU ticks from /proc/stat to compute differential usage
#[derive(Debug, Clone, Default)]
pub struct CpuSample {
    pub total: u64,
    pub idle: u64,
}

impl HostMetrics {
    /// Poll current Linux host metrics from /proc
    pub async fn poll(last_cpu: &mut Option<CpuSample>) -> Self {
        let meminfo = fs::read_to_string("/proc/meminfo")
            .await
            .unwrap_or_default();
        let loadavg = fs::read_to_string("/proc/loadavg")
            .await
            .unwrap_or_default();
        let stat = fs::read_to_string("/proc/stat").await.unwrap_or_default();

        let ram_total = parse_meminfo_kb(&meminfo, "MemTotal").unwrap_or(0) * 1024;
        let ram_avail = parse_meminfo_kb(&meminfo, "MemAvailable").unwrap_or(0) * 1024;
        let ram_used = ram_total.saturating_sub(ram_avail);

        let swap_total = parse_meminfo_kb(&meminfo, "SwapTotal").unwrap_or(0) * 1024;
        let swap_free = parse_meminfo_kb(&meminfo, "SwapFree").unwrap_or(0) * 1024;
        let swap_used = swap_total.saturating_sub(swap_free);

        let (l1, l5, l15) = parse_loadavg(&loadavg);
        let cpu_usage = calculate_cpu_usage(&stat, last_cpu);

        let cpu_model = fs::read_to_string("/proc/cpuinfo")
            .await
            .ok()
            .and_then(|info| {
                info.lines()
                    .find(|l| l.starts_with("model name"))
                    .and_then(|l| l.split(':').nth(1))
                    .map(|s| s.trim().to_string())
            })
            .unwrap_or_else(|| "x86_64 CPU".to_string());

        let cpu_cores = fs::read_to_string("/proc/cpuinfo")
            .await
            .ok()
            .map(|info| info.lines().filter(|l| l.starts_with("processor")).count() as u32)
            .unwrap_or(1);

        let hostname = fs::read_to_string("/etc/hostname")
            .await
            .ok()
            .map(|s| s.trim().to_string())
            .or_else(|| std::env::var("HOSTNAME").ok())
            .unwrap_or_else(|| "localhost".to_string());

        let kernel = fs::read_to_string("/proc/sys/kernel/osrelease")
            .await
            .unwrap_or_else(|_| "Linux".into())
            .trim()
            .to_string();

        let os = detect_host_os_name().await;
        let (battery_percent, battery_charging) = detect_host_battery().await;
        let temperature_celsius = detect_host_temperature().await;

        Self {
            hostname,
            os,
            kernel,
            cpu_model,
            cpu_cores,
            cpu_usage_pct: cpu_usage,
            ram_total_bytes: ram_total,
            ram_used_bytes: ram_used,
            ram_available_bytes: ram_avail,
            swap_total_bytes: swap_total,
            swap_used_bytes: swap_used,
            load_1m: l1,
            load_5m: l5,
            load_15m: l15,
            battery_percent,
            battery_charging,
            temperature_celsius,
            last_updated: Some(chrono::Local::now()),
        }
    }
}

pub async fn detect_host_os_name() -> String {
    if let Ok(content) = fs::read_to_string("/etc/os-release").await {
        for line in content.lines() {
            if let Some(val) = line.strip_prefix("PRETTY_NAME=") {
                return val.trim_matches('"').to_string();
            }
        }
        for line in content.lines() {
            if let Some(val) = line.strip_prefix("NAME=") {
                return val.trim_matches('"').to_string();
            }
        }
    }
    match std::env::consts::OS {
        "linux" => "Linux".to_string(),
        "macos" => "macOS".to_string(),
        "windows" => "Windows".to_string(),
        other => other.to_string(),
    }
}

pub async fn detect_host_battery() -> (Option<u8>, Option<bool>) {
    if let Ok(mut entries) = fs::read_dir("/sys/class/power_supply").await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("BAT") {
                let cap_path = entry.path().join("capacity");
                let status_path = entry.path().join("status");
                let cap = fs::read_to_string(cap_path)
                    .await
                    .ok()
                    .and_then(|s| s.trim().parse::<u8>().ok());
                let charging = fs::read_to_string(status_path)
                    .await
                    .ok()
                    .map(|s| s.trim().eq_ignore_ascii_case("Charging"));
                if cap.is_some() {
                    return (cap, charging);
                }
            }
        }
    }
    (None, None)
}

pub async fn detect_host_temperature() -> Option<f64> {
    for zone in [
        "/sys/class/thermal/thermal_zone0/temp",
        "/sys/class/thermal/thermal_zone1/temp",
    ] {
        if let Ok(s) = fs::read_to_string(zone).await {
            if let Ok(milli) = s.trim().parse::<f64>() {
                if milli > 0.0 {
                    return Some(milli / 1000.0);
                }
            }
        }
    }
    None
}

fn parse_meminfo_kb(meminfo: &str, key: &str) -> Option<u64> {
    meminfo
        .lines()
        .find(|l| l.starts_with(key))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
}

fn parse_loadavg(loadavg: &str) -> (f64, f64, f64) {
    let mut parts = loadavg.split_whitespace();
    let l1 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let l5 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let l15 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    (l1, l5, l15)
}

fn calculate_cpu_usage(stat: &str, last_sample: &mut Option<CpuSample>) -> f64 {
    if let Some(line) = stat.lines().find(|l| l.starts_with("cpu ")) {
        let parts: Vec<u64> = line
            .split_whitespace()
            .skip(1)
            .filter_map(|s| s.parse().ok())
            .collect();
        if parts.len() >= 4 {
            let user = parts[0];
            let nice = parts[1];
            let system = parts[2];
            let idle = parts[3];
            let iowait = parts.get(4).copied().unwrap_or(0);
            let irq = parts.get(5).copied().unwrap_or(0);
            let softirq = parts.get(6).copied().unwrap_or(0);
            let steal = parts.get(7).copied().unwrap_or(0);

            let current_idle = idle + iowait;
            let current_total = user + nice + system + current_idle + irq + softirq + steal;

            if let Some(last) = last_sample {
                let total_diff = current_total.saturating_sub(last.total);
                let idle_diff = current_idle.saturating_sub(last.idle);

                last.total = current_total;
                last.idle = current_idle;

                if total_diff > 0 {
                    let active_diff = total_diff.saturating_sub(idle_diff);
                    return ((active_diff as f64 / total_diff as f64) * 100.0).clamp(0.0, 100.0);
                }
            } else {
                *last_sample = Some(CpuSample {
                    total: current_total,
                    idle: current_idle,
                });
            }
        }
    }
    0.0
}

/// Transport & Worker link telemetry collected over authenticated zero-ADB UnifiedTransport
#[derive(Clone)]
pub struct TransportTelemetry {
    pub is_connected: bool,
    pub is_connecting: bool,
    pub adb_device: Option<String>,
    pub transport_kind: Option<TransportKind>,
    pub worker_id: Option<String>,
    pub auth_mode: Option<String>,
    pub auth_required: bool,
    pub port: u16,
    pub rtt_ms: Option<f64>,
    pub measured_throughput_mbps: Option<f64>,
    pub throughput_sample_bytes: Option<usize>,
    pub last_heartbeat: Option<HeartbeatPayload>,
    pub last_heartbeat_time: Option<Instant>,
    pub hello: Option<HelloPayload>,
    pub last_error: Option<String>,
    pub mux: Option<Arc<StreamMux>>,
    pub mux_slot: Arc<tokio::sync::Mutex<Option<Arc<StreamMux>>>>,
}

impl std::fmt::Debug for TransportTelemetry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TransportTelemetry")
            .field("is_connected", &self.is_connected)
            .field("is_connecting", &self.is_connecting)
            .field("adb_device", &self.adb_device)
            .field("transport_kind", &self.transport_kind)
            .field("worker_id", &self.worker_id)
            .field("auth_mode", &self.auth_mode)
            .field("auth_required", &self.auth_required)
            .field("port", &self.port)
            .field("rtt_ms", &self.rtt_ms)
            .finish_non_exhaustive()
    }
}

impl TransportTelemetry {
    pub fn new(port: u16) -> Self {
        Self {
            is_connected: false,
            is_connecting: false,
            adb_device: None,
            transport_kind: None,
            worker_id: None,
            auth_mode: None,
            auth_required: false,
            port,
            rtt_ms: None,
            measured_throughput_mbps: None,
            throughput_sample_bytes: None,
            last_heartbeat: None,
            last_heartbeat_time: None,
            hello: None,
            last_error: None,
            mux: None,
            mux_slot: Arc::new(tokio::sync::Mutex::new(None)),
        }
    }

    pub async fn clear_mux(&mut self) {
        if let Some(m) = self.mux.take() {
            m.shutdown();
        }
        if let Some(m) = self.mux_slot.lock().await.take() {
            m.shutdown();
        }
    }

    pub async fn set_mux(&mut self, mux: Arc<StreamMux>) {
        self.mux = Some(Arc::clone(&mux));
        *self.mux_slot.lock().await = Some(mux);
    }

    /// Checks if telemetry data has become stale (> 5 seconds since last heartbeat)
    pub fn is_stale(&self) -> bool {
        match self.last_heartbeat_time {
            Some(t) => t.elapsed().as_secs() > 5,
            None => true,
        }
    }

    /// Formatted age string for last heartbeat
    pub fn age_string(&self) -> String {
        match self.last_heartbeat_time {
            Some(t) => {
                let s = t.elapsed().as_secs();
                if s == 0 {
                    "<1s ago".to_string()
                } else if s > 5 {
                    format!("Stale ({}s ago)", s)
                } else {
                    format!("{}s ago", s)
                }
            }
            None => "No samples".to_string(),
        }
    }

    /// Query one heartbeat ping over the shared multiplexed `StreamMux` (or establish a
    /// zero-ADB authenticated `StreamMux` session via `UnifiedTransport`), avoiding AOA
    /// Interface 0 contention.
    pub async fn query_heartbeat(&mut self) -> Result<HeartbeatPayload, String> {
        let mux = if let Some(ref existing) = self.mux {
            let slot_alive = self.mux_slot.lock().await.is_some();
            if existing.is_alive() && slot_alive {
                Arc::clone(existing)
            } else {
                self.mux = None;
                *self.mux_slot.lock().await = None;
                self.establish_mux().await?
            }
        } else {
            self.establish_mux().await?
        };

        let t_start = Instant::now();
        match mux.request_heartbeat(0, Duration::from_millis(1500)).await {
            Ok(worker_hb) => {
                self.rtt_ms = Some(t_start.elapsed().as_secs_f64() * 1000.0);
                self.last_heartbeat = Some(worker_hb.clone());
                self.last_heartbeat_time = Some(Instant::now());
                self.is_connected = true;
                self.auth_required = false;
                self.last_error = None;
                Ok(worker_hb)
            }
            Err(e) => {
                if !mux.is_alive() {
                    self.mux = None;
                    *self.mux_slot.lock().await = None;
                    self.is_connected = false;
                }
                let msg = e.to_string();
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    async fn establish_mux(&mut self) -> Result<Arc<StreamMux>, String> {
        let mut transport =
            UnifiedTransport::new(self.port).with_preference(TransportPreference::AoaOrLan);
        if let Ok(code) = std::env::var("POCKETBRIDGE_PAIR_CODE") {
            if !code.trim().is_empty() {
                transport = transport.with_pairing_code(code);
            }
        }

        match transport
            .connect_multiplexed(
                "pocketbridge-tui",
                env!("CARGO_PKG_VERSION"),
                pocketbridge_core::AgentRole::Host,
            )
            .await
        {
            Ok((mux, auth_info, kind)) => {
                self.transport_kind = Some(kind);
                self.worker_id = Some(auth_info.worker_id.clone());
                self.adb_device = Some(auth_info.worker_id.clone());
                self.auth_mode = auth_info.auth_mode_used.clone();
                self.hello = Some(auth_info.worker_hello);
                self.auth_required = false;
                self.set_mux(Arc::clone(&mux)).await;
                Ok(mux)
            }
            Err(PocketBridgeError::AuthRequired(msg)) => {
                self.auth_required = true;
                self.is_connected = false;
                self.last_error = Some(msg.clone());
                Err(format!("AUTH_REQUIRED: {msg}"))
            }
            Err(e) => {
                let msg = e.to_string();
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_host_metrics_default_does_not_fabricate_power_or_thermals() {
        let metrics = HostMetrics::default();
        assert_eq!(metrics.battery_percent, None);
        assert_eq!(metrics.battery_charging, None);
        assert_eq!(metrics.temperature_celsius, None);
    }

    #[tokio::test]
    async fn test_detect_host_os_name_valid() {
        let os = detect_host_os_name().await;
        assert!(!os.is_empty());
        assert_ne!(os, "Unknown");
    }
}
