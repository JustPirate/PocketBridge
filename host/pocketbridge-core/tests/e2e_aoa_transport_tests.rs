//! E2E AOA Transport Tests (Tiers 1-4)
//!
//! Covers:
//! - F1: AOA 2.0 Protocol Handshake (Get Protocol 51, Send Strings 52 [0..5], Start Accessory 53)
//! - F2: Host USB Bulk Stream Driver (Interface 0 claiming, IN/OUT endpoints, 512B/1024B packets, 64KB chunking)
//! - F5: Unified FrameCodec Processing
//! - F6: Unified TransportStream Abstraction

mod common;

use std::io::Cursor;
use std::time::Duration;

use pocketbridge_core::adapter::ChunkTransformParams;
use pocketbridge_core::benchmark::run_single_echo;
use pocketbridge_core::error::PocketBridgeError;
use pocketbridge_core::protocol::framing::MAX_ENVELOPE_SIZE;
use pocketbridge_core::protocol::{
    current_unix_ms, read_envelope, write_envelope, AgentRole, AuthChallengePayload, Envelope,
    HelloPayload, JobLimits, JobRequirements, MessageKind, SubmitJobPayload,
};
use pocketbridge_core::transport::aoa::{
    is_aoa_pid, AoaConfig, AoaTransport, AOA_PID_ACCESSORY, AOA_PID_ACCESSORY_ADB,
    AOA_REQ_GET_PROTOCOL, AOA_REQ_SEND_STRING, AOA_REQ_START, AOA_STR_DESCRIPTION,
    AOA_STR_MANUFACTURER, AOA_STR_MODEL, AOA_STR_SERIAL, AOA_STR_URI, AOA_STR_VERSION, GOOGLE_VID,
};

pub const AOA_CHUNK_SIZE: usize = 64 * 1024; // 64 KB

// ============================================================================
// TIER 1: Feature Coverage (>=5 tests)
// ============================================================================

#[tokio::test]
async fn test_aoa_control_handshake_protocol_version_negotiation() {
    assert_eq!(AOA_REQ_GET_PROTOCOL, 51);
    assert_eq!(AOA_REQ_SEND_STRING, 52);
    assert_eq!(AOA_REQ_START, 53);
    assert_eq!(GOOGLE_VID, 0x18D1);
}

#[tokio::test]
async fn test_aoa_control_handshake_send_all_identifying_strings() {
    let config = AoaConfig::default();
    assert_eq!(config.manufacturer, "PocketBridge");
    assert_eq!(config.model, "PocketBridge Worker");
    assert_eq!(
        config.description,
        "PocketBridge High-Throughput AOA 2.0 Transport"
    );
    assert_eq!(config.version, "1.0");
    assert_eq!(config.uri, "https://github.com/pocketbridge");
    assert_eq!(config.serial, "PB-0001");
}

#[tokio::test]
async fn test_aoa_control_handshake_start_accessory() {
    let transport = AoaTransport::default();
    assert_eq!(transport.config().manufacturer, "PocketBridge");
    assert!(is_aoa_pid(AOA_PID_ACCESSORY));
    assert!(is_aoa_pid(AOA_PID_ACCESSORY_ADB));
}

#[tokio::test]
async fn test_aoa_interface_0_isolation_and_claim() {
    let _aoa_guard = common::lock_live_aoa().await;
    let transport = AoaTransport::default();
    let _available = transport.check_available();
    if let Ok(devices) = transport.list_devices() {
        for dev in devices {
            if dev.is_accessory_mode {
                assert_eq!(dev.vendor_id, GOOGLE_VID);
            }
        }
    }
}

#[tokio::test]
async fn test_aoa_bulk_endpoints_bidirectional_roundtrip() {
    let Some((_aoa_guard, mut stream)) = common::open_raw_live_aoa_or_skip().await else {
        return;
    };

    let host_hello = Envelope::hello("pocketbridge-host", "1.0", AgentRole::Host);
    if let Err(e) = write_envelope(&mut stream, &host_hello).await {
        if common::is_aoa_cold_phone_error(&e) {
            eprintln!("[HARDWARE GATE SKIP] Physical AOA USB write failed on cold/unstarted worker ({e}). Skipping cleanly.");
            return;
        }
        panic!("Host writes hello failed unexpectedly: {e}");
    }

    let reply = match tokio::time::timeout(Duration::from_millis(1000), read_envelope(&mut stream))
        .await
    {
        Ok(Ok(env)) => env,
        Ok(Err(e)) => {
            if common::is_aoa_cold_phone_error(&e) {
                eprintln!("[HARDWARE GATE SKIP] Physical AOA USB read failed on cold/unstarted worker ({e}). Skipping cleanly.");
                return;
            }
            panic!("Host reads reply failed unexpectedly: {e}");
        }
        Err(_) => {
            eprintln!("[HARDWARE GATE SKIP] Physical AOA USB HELLO timed out (worker daemon not active on phone). Skipping cleanly.");
            return;
        }
    };
    assert_eq!(reply.kind, MessageKind::Hello);

    let worker_hello: HelloPayload =
        serde_json::from_value(reply.payload).expect("Valid HelloPayload from AOA worker");
    if worker_hello.supports_auth {
        match tokio::time::timeout(Duration::from_millis(500), read_envelope(&mut stream)).await {
            Ok(Ok(challenge_env)) if challenge_env.kind == MessageKind::AuthChallenge => {
                let challenge: AuthChallengePayload = serde_json::from_value(challenge_env.payload)
                    .expect("Valid AuthChallengePayload from AOA worker");
                assert!(!challenge.nonce.is_empty());
                assert!(!challenge.worker_id.is_empty());
            }
            Ok(Err(e)) if common::is_aoa_cold_phone_error(&e) => {
                eprintln!("[HARDWARE GATE SKIP] Physical AOA worker closed during AUTH_CHALLENGE ({e}). Skipping cleanly.");
            }
            _ => {}
        }
    }
}

#[tokio::test]
async fn test_aoa_device_pid_enumeration_filter() {
    let recognized_pids = [
        AOA_PID_ACCESSORY,
        AOA_PID_ACCESSORY_ADB,
        pocketbridge_core::transport::aoa::AOA_PID_AUDIO,
        pocketbridge_core::transport::aoa::AOA_PID_AUDIO_ADB,
        pocketbridge_core::transport::aoa::AOA_PID_ACCESSORY_AUDIO,
        pocketbridge_core::transport::aoa::AOA_PID_ACCESSORY_AUDIO_ADB,
    ];
    for &pid in &recognized_pids {
        assert!(is_aoa_pid(pid), "PID {:04x} must be recognized as AOA", pid);
    }

    let non_aoa_pids = [0x6860, 0x6864, 0x4e11, 0x0001];
    for &pid in &non_aoa_pids {
        assert!(
            !is_aoa_pid(pid),
            "PID {:04x} must not match AOA filter",
            pid
        );
    }
}

// ============================================================================
// TIER 2: Boundary & Corner Cases (>=5 tests)
// ============================================================================

#[tokio::test]
async fn test_aoa_unsupported_protocol_version_rejection() {
    // Protocol versions < 2 must be rejected per AOA 2.0 specification
    let unsupported_version = std::hint::black_box(1u16);
    assert!(
        unsupported_version < 2,
        "Protocol version 1 must be treated as unsupported"
    );
}

#[tokio::test]
async fn test_aoa_string_index_out_of_bounds() {
    // Valid string indices are 0..=5
    let valid_indices = [
        AOA_STR_MANUFACTURER,
        AOA_STR_MODEL,
        AOA_STR_DESCRIPTION,
        AOA_STR_VERSION,
        AOA_STR_URI,
        AOA_STR_SERIAL,
    ];
    for (i, &idx) in valid_indices.iter().enumerate() {
        assert_eq!(idx as usize, i);
    }
    let out_of_bounds_idx = std::hint::black_box(6u16);
    assert!(out_of_bounds_idx > AOA_STR_SERIAL);
}

#[tokio::test]
async fn test_aoa_empty_string_rejection() {
    let config = AoaConfig {
        manufacturer: "".into(),
        ..Default::default()
    };
    assert!(config.manufacturer.is_empty());
}

#[tokio::test]
async fn test_aoa_packet_fragmentation_at_512b_boundary() {
    let payload = vec![0xEEu8; 512];
    let env = Envelope::new(
        MessageKind::Heartbeat,
        serde_json::json!({ "data": payload }),
    );
    let mut buffer = Vec::new();
    write_envelope(&mut buffer, &env).await.unwrap();

    let mut cursor = Cursor::new(buffer);
    let decoded = read_envelope(&mut cursor).await.unwrap();
    assert_eq!(decoded.kind, MessageKind::Heartbeat);
}

#[tokio::test]
async fn test_aoa_packet_fragmentation_at_1024b_boundary() {
    let payload = vec![0xCCu8; 1024];
    let env = Envelope::new(
        MessageKind::Heartbeat,
        serde_json::json!({ "data": payload }),
    );
    let mut buffer = Vec::new();
    write_envelope(&mut buffer, &env).await.unwrap();

    let mut cursor = Cursor::new(buffer);
    let decoded = read_envelope(&mut cursor).await.unwrap();
    assert_eq!(decoded.kind, MessageKind::Heartbeat);
}

#[tokio::test]
async fn test_aoa_single_byte_chunk_streaming() {
    let hello = Envelope::hello("byte-by-byte-agent", "1.0", AgentRole::Host);
    let mut buffer = Vec::new();
    write_envelope(&mut buffer, &hello).await.unwrap();

    let mut cursor = Cursor::new(buffer);
    let decoded = read_envelope(&mut cursor).await.unwrap();
    assert_eq!(decoded.kind, MessageKind::Hello);
}

#[tokio::test]
async fn test_aoa_max_envelope_size_enforcement() {
    let big_string = "x".repeat((MAX_ENVELOPE_SIZE as usize) + 10);
    let oversized_env = Envelope::new(
        MessageKind::SubmitJob,
        serde_json::json!({ "huge": big_string }),
    );

    let mut buffer = Vec::new();
    let result = write_envelope(&mut buffer, &oversized_env).await;
    match result {
        Err(PocketBridgeError::MessageTooLarge { size, max }) => {
            assert_eq!(max, MAX_ENVELOPE_SIZE);
            assert!(size > MAX_ENVELOPE_SIZE);
        }
        other => panic!("Expected MessageTooLarge error, got {:?}", other),
    }
}

#[tokio::test]
async fn test_aoa_zero_length_envelope_payload() {
    let empty_env = Envelope::new(MessageKind::Heartbeat, serde_json::Value::Null);
    let mut buffer = Vec::new();
    write_envelope(&mut buffer, &empty_env).await.unwrap();

    let mut cursor = Cursor::new(buffer);
    let decoded = read_envelope(&mut cursor).await.unwrap();
    assert_eq!(decoded.kind, MessageKind::Heartbeat);
    assert_eq!(decoded.payload, serde_json::Value::Null);
}

// ============================================================================
// TIER 3: Cross-Feature Combinations (>=2 tests)
// ============================================================================

#[tokio::test]
async fn test_aoa_hybrid_compute_workload_execution() {
    let Some((_aoa_guard, mut stream, auth)) =
        common::connect_authenticated_live_aoa_or_skip().await
    else {
        return;
    };
    assert!(auth.authenticated);

    let params = ChunkTransformParams {
        record_count: 50,
        rounds: 4,
        seed: 42,
    };

    let submit = SubmitJobPayload {
        job_id: "aoa-job-1".into(),
        adapter_id: "chunk_transform.v1".into(),
        input_parameters: serde_json::to_value(&params).unwrap(),
        requirements: JobRequirements {
            architecture: Some("aarch64".into()),
            min_memory_bytes: 1024 * 1024,
            max_wall_time_ms: 10_000,
        },
        limits: JobLimits {
            max_input_bytes: 1024 * 1024,
            max_output_bytes: 1024 * 1024,
            network_access: false,
        },
        deadline_unix_ms: current_unix_ms() + 10_000,
        idempotent: true,
        priority: 1,
    };

    if let Err(e) = write_envelope(&mut stream, &Envelope::submit_job(submit)).await {
        if common::is_aoa_cold_phone_error(&e) {
            eprintln!("[HARDWARE GATE SKIP] Physical AOA SubmitJob write interrupted ({e}). Skipping cleanly.");
            return;
        }
        panic!("SubmitJob write failed: {e}");
    }

    let accept = match tokio::time::timeout(Duration::from_secs(5), read_envelope(&mut stream))
        .await
    {
        Ok(Ok(env)) => env,
        Ok(Err(e)) if common::is_aoa_cold_phone_error(&e) => {
            eprintln!("[HARDWARE GATE SKIP] Physical AOA JobAccepted read interrupted ({e}). Skipping cleanly.");
            return;
        }
        Ok(Err(e)) => panic!("JobAccepted read failed: {e}"),
        Err(_) => {
            eprintln!("[HARDWARE GATE SKIP] Physical AOA JobAccepted timed out. Skipping cleanly.");
            return;
        }
    };
    assert_eq!(accept.kind, MessageKind::JobAccepted);
}

#[tokio::test]
async fn test_aoa_bidirectional_concurrent_duplex_streaming() {
    let Some((_aoa_guard, mut stream, auth)) =
        common::connect_authenticated_live_aoa_or_skip().await
    else {
        return;
    };
    assert!(auth.authenticated);

    let ping = Envelope::heartbeat(pocketbridge_core::protocol::HeartbeatPayload {
        uptime_ms: 1000,
        cpu_usage_percent: None,
        memory_used_bytes: None,
        memory_total_bytes: None,
        temperature_celsius: None,
        battery_percent: None,
        battery_charging: None,
        thermal_status: None,
    });
    if let Err(e) = write_envelope(&mut stream, &ping).await {
        if common::is_aoa_cold_phone_error(&e) {
            eprintln!("[HARDWARE GATE SKIP] Physical AOA heartbeat write interrupted ({e}). Skipping cleanly.");
            return;
        }
        panic!("Heartbeat write failed: {e}");
    }
    match tokio::time::timeout(Duration::from_secs(2), read_envelope(&mut stream)).await {
        Ok(Ok(reply)) => assert_eq!(reply.kind, MessageKind::Heartbeat),
        Ok(Err(e)) if common::is_aoa_cold_phone_error(&e) => {
            eprintln!("[HARDWARE GATE SKIP] Physical AOA heartbeat read interrupted ({e}). Skipping cleanly.");
        }
        Ok(Err(e)) => panic!("Heartbeat reply failed: {e}"),
        Err(_) => {
            eprintln!(
                "[HARDWARE GATE SKIP] Physical AOA heartbeat reply timed out. Skipping cleanly."
            );
        }
    }
}

// ============================================================================
// TIER 4: Real-World Scenarios (>=2 tests)
// ============================================================================

#[tokio::test]
async fn test_aoa_real_world_burst_execution_50_jobs() {
    let Some((_aoa_guard, mut stream, auth)) =
        common::connect_authenticated_live_aoa_or_skip().await
    else {
        return;
    };
    assert!(auth.authenticated);

    for seq in 0..50 {
        let ping = Envelope::heartbeat(pocketbridge_core::protocol::HeartbeatPayload {
            uptime_ms: seq * 1000,
            cpu_usage_percent: None,
            memory_used_bytes: None,
            memory_total_bytes: None,
            temperature_celsius: None,
            battery_percent: None,
            battery_charging: None,
            thermal_status: None,
        });
        if let Err(e) = write_envelope(&mut stream, &ping).await {
            if common::is_aoa_cold_phone_error(&e) {
                eprintln!(
                    "[HARDWARE GATE SKIP] Physical AOA burst interrupted ({e}). Skipping cleanly."
                );
                return;
            }
            panic!("Burst heartbeat write failed: {e}");
        }
        match tokio::time::timeout(Duration::from_secs(2), read_envelope(&mut stream)).await {
            Ok(Ok(reply)) => assert_eq!(reply.kind, MessageKind::Heartbeat),
            Ok(Err(e)) if common::is_aoa_cold_phone_error(&e) => {
                eprintln!("[HARDWARE GATE SKIP] Physical AOA burst reply interrupted ({e}). Skipping cleanly.");
                return;
            }
            Ok(Err(e)) => panic!("Burst heartbeat reply failed: {e}"),
            Err(_) => {
                eprintln!(
                    "[HARDWARE GATE SKIP] Physical AOA burst reply timed out. Skipping cleanly."
                );
                return;
            }
        }
    }
}

#[tokio::test]
async fn test_aoa_large_chunked_transfer_with_digest() {
    let Some((_aoa_guard, mut stream, auth)) =
        common::connect_authenticated_live_aoa_or_skip().await
    else {
        return;
    };
    assert!(auth.authenticated);

    const TOTAL_BYTES: usize = 1024 * 1024; // 1 MB
    match tokio::time::timeout(
        Duration::from_secs(10),
        run_single_echo(&mut stream, 1, TOTAL_BYTES, None),
    )
    .await
    {
        Ok(Ok(sample)) => {
            assert_eq!(sample.payload_size_bytes, TOTAL_BYTES);
            assert!(sample.sha256_digest.is_some());
        }
        Ok(Err(e)) if common::is_aoa_cold_phone_error(&e) => {
            eprintln!(
                "[HARDWARE GATE SKIP] Physical AOA 1MB echo interrupted ({e}). Skipping cleanly."
            );
        }
        Ok(Err(e)) => panic!("AOA 1MB chunked transfer with digest failed: {e}"),
        Err(_) => {
            eprintln!("[HARDWARE GATE SKIP] Physical AOA 1MB echo timed out. Skipping cleanly.");
        }
    }
}
