use anyhow::{Context, Result};
use pocketbridge_core::{collect_host_profile, DeviceProfile};

pub async fn run(port: u16) -> Result<()> {
    println!("PocketBridge Device Profiler");
    println!("==========================================================================");

    // 1. Host Profile
    let host = collect_host_profile()
        .await
        .context("Failed to collect host profile")?;
    println!("\n[Host Profile - {}]", host.os);
    print_profile(&host);

    // 2. Worker Profile via authenticated zero-ADB UnifiedTransport (AOA USB / LAN)
    println!("\n[Worker Profile - Android Device via UnifiedTransport]");
    match crate::cli::connect::probe_worker_session(port).await {
        Ok((_, auth_info, kind, worker, rtt_ms)) => {
            println!(
                "Authenticated worker '{}' via {} (RTT: {:.2} ms, auth: {})",
                auth_info.worker_id,
                kind,
                rtt_ms,
                auth_info.auth_mode_used.as_deref().unwrap_or("none")
            );
            print_profile(&worker);
        }
        Err(e) => {
            println!("No authenticated worker device currently reachable via AOA/LAN: {e}");
        }
    }

    Ok(())
}

fn print_profile(profile: &DeviceProfile) {
    println!("  Role:             {}", profile.role);
    if let Some(h) = &profile.hostname {
        println!("  Hostname:         {}", h);
    }
    println!(
        "  OS:               {} ({})",
        profile.os, profile.os_version
    );
    println!("  Architecture:     {}", profile.architecture);
    println!("  CPU Model:        {}", profile.cpu_model);
    println!("  CPU Cores:        {}", profile.cpu_cores);
    if profile.ram_total_bytes > 0 {
        println!(
            "  RAM Total:        {}",
            DeviceProfile::format_ram(profile.ram_total_bytes)
        );
    }
    if let Some(avail) = profile.ram_available_bytes {
        println!("  RAM Available:    {}", DeviceProfile::format_ram(avail));
    }
    if let Some(gpu) = &profile.gpu {
        println!("  GPU:              {}", gpu);
    }
    if let Some(dev) = &profile.device_model {
        println!("  Device Model:     {}", dev);
    }
    if let Some(soc) = &profile.soc {
        println!("  SoC:              {}", soc);
    }
    if let Some(api) = profile.android_api_level {
        println!("  Android API:      {}", api);
    }
    if let Some(bat) = profile.battery_percent {
        println!(
            "  Battery:          {}% (charging: {:?})",
            bat, profile.battery_charging
        );
    }
    if let Some(therm) = &profile.thermal_status {
        println!("  Thermal Status:   {}", therm);
    }
}
