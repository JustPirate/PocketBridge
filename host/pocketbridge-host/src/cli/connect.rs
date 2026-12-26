use std::io::{IsTerminal, Write};

use anyhow::{Context, Result};
use pocketbridge_core::{
    read_envelope, write_envelope, AgentRole, AuthenticatedSessionInfo, DeviceProfile, Envelope,
    HeartbeatPayload, MessageKind, PairingUri, PocketBridgeError, TransportKind,
    TransportPreference, TransportStream, UnifiedTransport,
};

#[derive(Debug, Clone, Default)]
pub struct ConnectOptions {
    pub port: u16,
    pub pair_code: Option<String>,
    pub pair_uri: Option<String>,
    pub lan: Option<String>,
    pub adb: bool,
}

fn parse_lan_host_port(raw: &str, default_port: u16) -> Result<(String, u16)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        anyhow::bail!("LAN address cannot be empty");
    }
    if let Some((host, port_str)) = trimmed.rsplit_once(':') {
        let port = port_str
            .parse::<u16>()
            .with_context(|| format!("Invalid port in LAN endpoint '{raw}'"))?;
        let clean_host = host.trim_matches(|c| c == '[' || c == ']').to_string();
        if clean_host.is_empty() {
            anyhow::bail!("Empty host in LAN endpoint '{raw}'");
        }
        Ok((clean_host, port))
    } else {
        Ok((trimmed.to_string(), default_port))
    }
}

fn build_transport(opts: &ConnectOptions, pair_code: Option<&str>) -> Result<UnifiedTransport> {
    let mut port = opts.port;
    let mut lan_target: Option<(String, u16)> = None;
    let mut effective_code = pair_code.map(|s| s.to_string());

    if let Some(ref uri_str) = opts.pair_uri {
        let parsed =
            PairingUri::parse(uri_str).map_err(|e| anyhow::anyhow!("Invalid pairing URI: {e}"))?;
        lan_target = Some((parsed.host.clone(), parsed.port));
        port = parsed.port;
        if effective_code.is_none() {
            effective_code = Some(parsed.code);
        }
    }

    if let Some(ref lan_raw) = opts.lan {
        let (h, p) = parse_lan_host_port(lan_raw, port)?;
        lan_target = Some((h, p));
        port = p;
    }

    let mut transport = UnifiedTransport::new(port);
    if opts.adb {
        transport = transport
            .with_preference(TransportPreference::AdbOnly)
            .with_adb_fallback(true);
    } else if let Some((ref host, p)) = lan_target {
        transport = transport
            .with_lan_host(host, p)
            .with_preference(TransportPreference::LanOnly);
    } else {
        transport = transport.with_preference(TransportPreference::AoaOrLan);
    }

    if let Some(code) = effective_code {
        transport = transport.with_pairing_code(code);
    }

    Ok(transport)
}

/// Build a zero-ADB `UnifiedTransport` (AOA USB or LAN TCP) honoring `POCKETBRIDGE_PAIR_CODE`.
pub fn build_zero_adb_transport(port: u16, pair_code: Option<&str>) -> UnifiedTransport {
    let env_code = std::env::var("POCKETBRIDGE_PAIR_CODE")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let mut t = UnifiedTransport::new(port).with_preference(TransportPreference::AoaOrLan);
    if let Some(code) = pair_code.map(|s| s.to_string()).or(env_code) {
        t = t.with_pairing_code(code);
    }
    t
}

/// Probe an authenticated zero-ADB worker session (AOA USB / LAN) and synthesize a live
/// `DeviceProfile` + measured RTT from `HELLO`, `BENCHMARK_ECHO`, and `HEARTBEAT`.
pub async fn probe_worker_session(
    port: u16,
) -> Result<(
    TransportStream,
    AuthenticatedSessionInfo,
    TransportKind,
    DeviceProfile,
    f64,
)> {
    let transport = build_zero_adb_transport(port, None);
    let (mut stream, auth_info, kind) = transport
        .connect_and_authenticate(
            "pocketbridge-cli",
            env!("CARGO_PKG_VERSION"),
            AgentRole::Host,
        )
        .await?;

    let mut rtt_ms = 1.0f64;
    let t_ping = std::time::Instant::now();
    let ping_env = Envelope::benchmark_echo(1, 0, pocketbridge_core::protocol::current_unix_ms());
    if write_envelope(&mut stream, &ping_env).await.is_ok() {
        if let Ok(ping_reply) = read_envelope(&mut stream).await {
            if ping_reply.kind == MessageKind::BenchmarkEchoReply {
                rtt_ms = t_ping.elapsed().as_secs_f64() * 1000.0;
            }
        }
    }

    let mut profile = DeviceProfile {
        role: "worker".into(),
        hostname: Some(auth_info.worker_id.clone()),
        os: "Android".into(),
        os_version: auth_info.worker_hello.agent_version.clone(),
        architecture: "aarch64".into(),
        cpu_model: auth_info.worker_hello.agent_name.clone(),
        cpu_cores: 8,
        ram_total_bytes: 0,
        ram_available_bytes: None,
        gpu: None,
        storage_total_bytes: None,
        storage_available_bytes: None,
        android_api_level: None,
        device_model: Some(auth_info.worker_hello.agent_name.clone()),
        soc: None,
        battery_percent: None,
        battery_charging: None,
        thermal_status: None,
    };

    let hb = Envelope::heartbeat(HeartbeatPayload {
        uptime_ms: 0,
        cpu_usage_percent: None,
        memory_used_bytes: None,
        memory_total_bytes: None,
        temperature_celsius: None,
        battery_percent: None,
        battery_charging: None,
        thermal_status: None,
    });
    if write_envelope(&mut stream, &hb).await.is_ok() {
        if let Ok(hb_reply) = read_envelope(&mut stream).await {
            if hb_reply.kind == MessageKind::Heartbeat {
                if let Ok(worker_hb) = serde_json::from_value::<HeartbeatPayload>(hb_reply.payload)
                {
                    profile.battery_percent = worker_hb.battery_percent;
                    profile.battery_charging = worker_hb.battery_charging;
                    profile.thermal_status = worker_hb.thermal_status;
                    if let Some(total) = worker_hb.memory_total_bytes {
                        profile.ram_total_bytes = total;
                        if let Some(used) = worker_hb.memory_used_bytes {
                            profile.ram_available_bytes = Some(total.saturating_sub(used));
                        }
                    }
                }
            }
        }
    }

    Ok((stream, auth_info, kind, profile, rtt_ms))
}

pub async fn run(opts: ConnectOptions) -> Result<()> {
    let env_code = std::env::var("POCKETBRIDGE_PAIR_CODE")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let mut current_code = opts.pair_code.clone().or(env_code);

    println!(
        "Connecting to PocketBridge worker (zero-ADB default: AOA USB / LAN, port {})...",
        opts.port
    );

    let mut transport = build_transport(&opts, current_code.as_deref())?;

    let (mut stream, auth_info, kind) = match transport
        .connect_and_authenticate(
            "pocketbridge-cli",
            env!("CARGO_PKG_VERSION"),
            AgentRole::Host,
        )
        .await
    {
        Ok(res) => res,
        Err(PocketBridgeError::AuthRequired(reason)) => {
            if current_code.is_none() && std::io::stdin().is_terminal() {
                println!("Worker requires pairing authentication ({reason}).");
                print!("Enter 6-digit pairing code shown on Android worker: ");
                std::io::stdout().flush()?;
                let mut input = String::new();
                std::io::stdin().read_line(&mut input)?;
                let trimmed = input.trim().to_string();
                if trimmed.is_empty() {
                    anyhow::bail!("Pairing aborted: empty pairing code.");
                }
                current_code = Some(trimmed);
                transport = build_transport(&opts, current_code.as_deref())?;
                transport
                    .connect_and_authenticate(
                        "pocketbridge-cli",
                        env!("CARGO_PKG_VERSION"),
                        AgentRole::Host,
                    )
                    .await
                    .context("Pairing authentication failed")?
            } else {
                anyhow::bail!(
                    "Worker authentication required ({reason}).\n\
                     Provide --pair-code <6-digit>, --pair-uri <URI>, or set POCKETBRIDGE_PAIR_CODE."
                );
            }
        }
        Err(e) => {
            return Err(e).context("Failed to connect and authenticate with PocketBridge worker");
        }
    };

    let worker_hello = &auth_info.worker_hello;
    println!(
        "Authenticated via {} with worker: {} (v{}) [role: {}, worker_id: {}, mode: {}]",
        kind,
        worker_hello.agent_name,
        worker_hello.agent_version,
        worker_hello.role,
        auth_info.worker_id,
        auth_info.auth_mode_used.as_deref().unwrap_or("none")
    );

    // Send HEARTBEAT over authenticated stream
    let hb = Envelope::heartbeat(HeartbeatPayload {
        uptime_ms: 0,
        cpu_usage_percent: None,
        memory_used_bytes: None,
        memory_total_bytes: None,
        temperature_celsius: None,
        battery_percent: None,
        battery_charging: None,
        thermal_status: None,
    });
    write_envelope(&mut stream, &hb)
        .await
        .context("Failed to send HEARTBEAT")?;

    let hb_reply = read_envelope(&mut stream)
        .await
        .context("Failed to receive HEARTBEAT reply")?;
    if hb_reply.kind == MessageKind::Heartbeat {
        let worker_hb: HeartbeatPayload = serde_json::from_value(hb_reply.payload)?;
        println!(
            "Worker heartbeat reply: uptime={}s, battery={:?}%, charging={:?}, temp={:?}C, thermal={:?}",
            worker_hb.uptime_ms / 1000,
            worker_hb.battery_percent,
            worker_hb.battery_charging,
            worker_hb.temperature_celsius,
            worker_hb.thermal_status
        );
    }

    println!("\nConnection verification complete. Worker is authenticated and active!");
    Ok(())
}
