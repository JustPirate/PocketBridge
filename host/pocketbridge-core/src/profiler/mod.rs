pub mod types;

use crate::error::PocketBridgeError;
use std::collections::HashMap;
use tokio::fs;
pub use types::DeviceProfile;

/// Collect host device profile from Arch Linux system files.
pub async fn collect_host_profile() -> Result<DeviceProfile, PocketBridgeError> {
    let cpu_info = fs::read_to_string("/proc/cpuinfo")
        .await
        .unwrap_or_default();
    let mem_info = fs::read_to_string("/proc/meminfo")
        .await
        .unwrap_or_default();
    let hostname = fs::read_to_string("/etc/hostname")
        .await
        .ok()
        .map(|s| s.trim().to_string());
    let kernel_version = fs::read_to_string("/proc/sys/kernel/osrelease")
        .await
        .unwrap_or_else(|_| "Linux".to_string())
        .trim()
        .to_string();

    let cpu_model = parse_cpu_model(&cpu_info);
    let cpu_cores = count_cpu_cores(&cpu_info);

    let ram_total = parse_meminfo_kb(&mem_info, "MemTotal").unwrap_or(0) * 1024;
    let ram_available = parse_meminfo_kb(&mem_info, "MemAvailable").map(|kb| kb * 1024);

    let gpu = detect_gpu().await;

    // Root filesystem storage stats via df
    let (storage_total, storage_available) = get_disk_stats("/").await;

    let os_name = detect_host_os_name().await;
    let (host_bat, host_charging) = detect_host_battery().await;
    let host_thermal = detect_host_temperature()
        .await
        .map(|deg| format!("{:.1} °C", deg));

    Ok(DeviceProfile {
        role: "host".into(),
        hostname,
        os: os_name,
        os_version: kernel_version,
        architecture: std::env::consts::ARCH.to_string(),
        cpu_model,
        cpu_cores,
        ram_total_bytes: ram_total,
        ram_available_bytes: ram_available,
        gpu,
        storage_total_bytes: storage_total,
        storage_available_bytes: storage_available,
        android_api_level: None,
        device_model: None,
        soc: None,
        battery_percent: host_bat,
        battery_charging: host_charging,
        thermal_status: host_thermal,
    })
}

/// Parse CPU model name from /proc/cpuinfo
pub fn parse_cpu_model(cpu_info: &str) -> String {
    cpu_info
        .lines()
        .find(|l| l.starts_with("model name"))
        .and_then(|l| l.split(':').nth(1))
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "Unknown CPU".to_string())
}

/// Count processors from /proc/cpuinfo
pub fn count_cpu_cores(cpu_info: &str) -> u32 {
    let count = cpu_info
        .lines()
        .filter(|l| l.starts_with("processor"))
        .count() as u32;
    if count == 0 {
        1
    } else {
        count
    }
}

/// Parse a field in KB from /proc/meminfo
pub fn parse_meminfo_kb(meminfo: &str, key: &str) -> Option<u64> {
    meminfo
        .lines()
        .find(|l| l.starts_with(key))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|v| v.parse().ok())
}

/// Detect GPU on Linux host
async fn detect_gpu() -> Option<String> {
    if let Ok(output) = tokio::process::Command::new("lspci").output().await {
        let stdout = String::from_utf8_lossy(&output.stdout);
        for line in stdout.lines() {
            if line.contains("VGA compatible controller") || line.contains("3D controller") {
                if let Some(pos) = line.find(':') {
                    if let Some(desc) = line[pos + 1..].split(':').nth(1) {
                        return Some(desc.trim().to_string());
                    }
                }
                return Some(line.trim().to_string());
            }
        }
    }
    None
}

/// Get disk stats in bytes using df
async fn get_disk_stats(path: &str) -> (Option<u64>, Option<u64>) {
    if let Ok(output) = tokio::process::Command::new("df")
        .args(["-B1", path])
        .output()
        .await
    {
        let stdout = String::from_utf8_lossy(&output.stdout);
        if let Some(line) = stdout.lines().nth(1) {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 4 {
                let total = parts[1].parse::<u64>().ok();
                let avail = parts[3].parse::<u64>().ok();
                return (total, avail);
            }
        }
    }
    (None, None)
}

/// Build a worker DeviceProfile from ADB getprop properties as fallback/initial discovery
pub fn build_worker_profile_from_props(props: &HashMap<String, String>) -> DeviceProfile {
    let manufacturer = props
        .get("ro.product.manufacturer")
        .cloned()
        .unwrap_or_default();
    let model = props.get("ro.product.model").cloned().unwrap_or_default();
    let device_model = if !manufacturer.is_empty() && !model.is_empty() {
        Some(format!("{manufacturer} {model}"))
    } else if !model.is_empty() {
        Some(model)
    } else {
        None
    };

    let android_version = props
        .get("ro.build.version.release")
        .cloned()
        .unwrap_or_else(|| "Unknown".to_string());
    let api_level = props
        .get("ro.build.version.sdk")
        .and_then(|v| v.parse::<u32>().ok());

    let soc = props
        .get("ro.soc.model")
        .or_else(|| props.get("ro.board.platform"))
        .cloned();

    let arch = props
        .get("ro.product.cpu.abi")
        .cloned()
        .unwrap_or_else(|| "aarch64".to_string());

    let cpu_cores = props
        .get("PB_CPU_CORES")
        .or_else(|| props.get("ro.cpu.cores"))
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(0);

    DeviceProfile {
        role: "worker".into(),
        hostname: props.get("net.hostname").cloned(),
        os: "Android".into(),
        os_version: format!("Android {}", android_version),
        architecture: arch,
        cpu_model: soc.clone().unwrap_or_else(|| "ARM64".into()),
        cpu_cores,
        ram_total_bytes: props
            .get("PB_MEM_TOTAL_BYTES")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0),
        ram_available_bytes: props
            .get("PB_MEM_AVAIL_BYTES")
            .and_then(|v| v.parse::<u64>().ok()),
        gpu: None,
        storage_total_bytes: None,
        storage_available_bytes: props
            .get("PB_STORAGE_AVAIL_BYTES")
            .and_then(|v| v.parse::<u64>().ok()),
        android_api_level: api_level,
        device_model,
        soc,
        battery_percent: None,
        battery_charging: None,
        thermal_status: None,
    }
}

async fn detect_host_os_name() -> String {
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

async fn detect_host_battery() -> (Option<u8>, Option<bool>) {
    if let Ok(mut entries) = tokio::fs::read_dir("/sys/class/power_supply").await {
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

async fn detect_host_temperature() -> Option<f64> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn test_worker_profile_from_empty_props_does_not_fabricate() {
        let props = HashMap::new();
        let profile = build_worker_profile_from_props(&props);
        assert_eq!(profile.ram_total_bytes, 0);
        assert_eq!(DeviceProfile::format_ram(profile.ram_total_bytes), "N/A");
        assert_eq!(profile.storage_available_bytes, None);
        assert_eq!(profile.cpu_cores, 0);
        assert_eq!(profile.device_model, None);
        assert_eq!(profile.soc, None);
        assert_eq!(profile.battery_percent, None);
    }

    #[test]
    fn test_worker_profile_respects_measured_hardware_props() {
        let mut props = HashMap::new();
        props.insert("ro.product.manufacturer".to_string(), "Google".to_string());
        props.insert("ro.product.model".to_string(), "Pixel 8".to_string());
        props.insert(
            "PB_MEM_TOTAL_BYTES".to_string(),
            (8 * 1024 * 1024 * 1024u64).to_string(),
        );
        props.insert(
            "PB_STORAGE_AVAIL_BYTES".to_string(),
            (64 * 1024 * 1024 * 1024u64).to_string(),
        );
        props.insert("PB_CPU_CORES".to_string(), "8".to_string());

        let profile = build_worker_profile_from_props(&props);
        assert_eq!(profile.device_model.as_deref(), Some("Google Pixel 8"));
        assert_eq!(profile.ram_total_bytes, 8 * 1024 * 1024 * 1024);
        assert_eq!(
            DeviceProfile::format_ram(profile.ram_total_bytes),
            "8.00 GB"
        );
        assert_eq!(
            profile.storage_available_bytes,
            Some(64 * 1024 * 1024 * 1024)
        );
        assert_eq!(profile.cpu_cores, 8);
    }

    #[tokio::test]
    async fn test_detect_host_os_name_non_empty() {
        let os = detect_host_os_name().await;
        assert!(!os.is_empty());
    }
}
