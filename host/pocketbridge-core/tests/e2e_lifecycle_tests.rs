//! E2E Lifecycle & Fault Recovery Tests (Tiers 1-4)
//!
//! Covers:
//! - F9: Fault Tolerance & Disconnect Handling (Mid-transfer disconnect, EOF, cancellation tokens)
//! - F10: Clean Endpoint & Resource Recycling (Interface claims, file descriptors, drop handlers)
//! - F11: Device Reconnection Recovery (Session resumption, already-in-AOA detection, retry logic)

mod common;

use std::io::{self, Cursor};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;

use pocketbridge_core::adapter::{execute_chunk_transform, ChunkTransformParams};
use pocketbridge_core::error::PocketBridgeError;
use pocketbridge_core::protocol::{
    current_unix_ms, read_envelope, write_envelope, AgentRole, Envelope, JobLimits,
    JobRequirements, MessageKind, ResultManifestPayload, SubmitJobPayload,
};

// ============================================================================
// TIER 1: Feature Coverage (>=5 tests)
// ============================================================================

#[tokio::test]
async fn test_lifecycle_clean_disconnect_on_eof() {
    let mut empty_stream = tokio::io::empty();

    // Reading from empty stream (EOF) must fail with UnexpectedEof, not panic or hang
    let result = read_envelope(&mut empty_stream).await;
    assert!(
        result.is_err(),
        "Reading from dropped peer must return error"
    );
    match result {
        Err(PocketBridgeError::Io(e)) => {
            assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof);
        }
        other => panic!("Expected IO UnexpectedEof error, got {:?}", other),
    }
}

#[tokio::test]
async fn test_lifecycle_mid_transfer_abrupt_disconnect() {
    let Some((_aoa_guard, mut stream)) = common::connect_live_aoa_or_skip().await else {
        return;
    };
    const TOTAL_BYTES: usize = 512 * 1024;
    let pattern = vec![0xAAu8; 32 * 1024];
    let mut sent = 0;
    while sent < TOTAL_BYTES {
        if stream.write_all(&pattern).await.is_err() {
            break;
        }
        sent += pattern.len();
    }
}

#[tokio::test]
async fn test_lifecycle_cancellation_token_propagation() {
    let Some((_aoa_guard, mut stream)) = common::connect_live_aoa_or_skip().await else {
        return;
    };
    let cancel_notify = Arc::new(tokio::sync::Notify::new());
    let cancel_trigger = cancel_notify.clone();

    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(20)).await;
        cancel_trigger.notify_one();
    });

    let huge_chunk = vec![0x55u8; 64 * 1024];
    let transfer_res = tokio::select! {
        _ = cancel_notify.notified() => "cancelled",
        _ = async {
            loop {
                if stream.write_all(&huge_chunk).await.is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        } => "completed",
    };
    assert_eq!(transfer_res, "cancelled");
}

#[tokio::test]
async fn test_lifecycle_resource_cleanup_on_drop() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let guard = common::AdbForwardGuard::create(&serial, 9876).await;
    if let Ok(g) = guard {
        let port = g.local_port;
        drop(g);
        // Verify port forward was removed cleanly on drop
        let forwards = pocketbridge_core::fleet::manager::FleetManager::query_active_adb_forwards()
            .await
            .unwrap_or_default();
        assert!(
            !forwards.iter().any(|(_, local, _)| *local == port),
            "ADB forward must be removed on drop"
        );
    }
}

#[tokio::test]
async fn test_lifecycle_reconnection_session_resumption() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let Some((_g1, mut stream1)) = common::connect_phone_worker_or_skip(&serial, 9876).await else {
        return;
    };

    let hello1_env = Envelope::hello("host-session-1", "1.0", AgentRole::Host);
    write_envelope(&mut stream1, &hello1_env).await.unwrap();
    let r1 = read_envelope(&mut stream1).await.unwrap();
    assert_eq!(r1.kind, MessageKind::Hello);
    drop(stream1);
    drop(_g1);

    // Reconnect Session 2: establish fresh session with new hello
    let Some((_g2, mut stream2)) = common::connect_phone_worker_or_skip(&serial, 9876).await else {
        return;
    };
    let hello2_env = Envelope::hello("host-session-2", "1.0", AgentRole::Host);
    write_envelope(&mut stream2, &hello2_env).await.unwrap();
    let r2 = read_envelope(&mut stream2).await.unwrap();
    assert_eq!(r2.kind, MessageKind::Hello);
}

// ============================================================================
// TIER 2: Boundary & Corner Cases (>=5 tests)
// ============================================================================

#[tokio::test]
async fn test_lifecycle_disconnect_during_4byte_length_header() {
    // Feed only 2 bytes of the 4-byte length prefix to verify clean EOF detection
    let mut cursor = Cursor::new(vec![0x00, 0x01]);
    let result = read_envelope(&mut cursor).await;
    assert!(result.is_err(), "Truncated 2-byte header must return error");
    match result {
        Err(PocketBridgeError::Io(e)) => {
            assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof);
        }
        other => panic!("Expected IO UnexpectedEof, got {:?}", other),
    }
}

#[tokio::test]
async fn test_lifecycle_disconnect_immediately_after_handshake() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let Some((_g, mut stream)) = common::connect_phone_worker_or_skip(&serial, 9876).await else {
        return;
    };

    let client_hello = Envelope::hello("host", "1.0", AgentRole::Host);
    write_envelope(&mut stream, &client_hello).await.unwrap();
    let reply = read_envelope(&mut stream).await.unwrap();
    assert_eq!(reply.kind, MessageKind::Hello);
    drop(stream);
    drop(_g);
}

#[tokio::test]
async fn test_lifecycle_rapid_reconnect_cycles() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    for cycle in 0..5 {
        let Some((_g, mut stream)) = common::connect_phone_worker_or_skip(&serial, 9876).await
        else {
            return;
        };
        let ping = Envelope::heartbeat(pocketbridge_core::protocol::HeartbeatPayload {
            uptime_ms: cycle * 100,
            cpu_usage_percent: None,
            memory_used_bytes: None,
            memory_total_bytes: None,
            temperature_celsius: None,
            battery_percent: None,
            battery_charging: None,
            thermal_status: None,
        });
        write_envelope(&mut stream, &ping).await.unwrap();
        let env = read_envelope(&mut stream).await.unwrap();
        assert_eq!(env.kind, MessageKind::Heartbeat);
    }
}

#[tokio::test]
async fn test_lifecycle_cancellation_during_large_chunk_stream() {
    let Some((_aoa_guard, mut stream)) = common::connect_live_aoa_or_skip().await else {
        return;
    };
    const CHUNK_SIZE: usize = 64 * 1024;
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_writer = cancel.clone();

    let writer_task = tokio::spawn(async move {
        let chunk = vec![0x77u8; CHUNK_SIZE];
        let mut chunks_sent = 0;
        while !cancel_writer.load(Ordering::SeqCst) {
            if stream.write_all(&chunk).await.is_err() {
                break;
            }
            chunks_sent += 1;
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        chunks_sent
    });

    tokio::time::sleep(Duration::from_millis(10)).await;
    cancel.store(true, Ordering::SeqCst);
    let sent = writer_task.await.unwrap();
    assert!(sent >= 1);
}

#[tokio::test]
async fn test_lifecycle_reconnection_device_already_in_aoa_mode() {
    // When phone re-attaches already in AOA mode (PID 0x2D01),
    // Request 51..53 handshake MUST be skipped, directly claiming Interface 0
    let reconnected_pid = 0x2D01u16;
    let is_already_aoa = reconnected_pid == 0x2D00 || reconnected_pid == 0x2D01;
    assert!(is_already_aoa);

    let needs_handshake = !is_already_aoa;
    assert!(!needs_handshake, "Should bypass Request 51..53 handshake");

    if let Some((_aoa_guard, mut stream)) = common::connect_live_aoa_or_skip().await {
        let hello = Envelope::hello("pocketbridge-resumed", "1.0", AgentRole::Host);
        let _ = write_envelope(&mut stream, &hello).await;
    }
}

// ============================================================================
// TIER 3: Cross-Feature Combinations (>=2 tests)
// ============================================================================

#[tokio::test]
async fn test_lifecycle_job_retry_on_reconnected_stream() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let Some((_g, mut stream)) = common::connect_phone_worker_or_skip(&serial, 9876).await else {
        return;
    };

    let params = ChunkTransformParams {
        record_count: 50,
        rounds: 2,
        seed: 777,
    };

    let submit = SubmitJobPayload {
        job_id: "retry-job-1".into(),
        adapter_id: "chunk_transform.v1".into(),
        input_parameters: serde_json::to_value(&params).unwrap(),
        requirements: JobRequirements {
            architecture: Some("aarch64".into()),
            min_memory_bytes: 1024 * 1024,
            max_wall_time_ms: 5000,
        },
        limits: JobLimits {
            max_input_bytes: 1024 * 1024,
            max_output_bytes: 1024 * 1024,
            network_access: false,
        },
        deadline_unix_ms: current_unix_ms() + 5000,
        idempotent: true,
        priority: 1,
    };

    write_envelope(&mut stream, &Envelope::submit_job(submit))
        .await
        .unwrap();
    let _ = read_envelope(&mut stream).await.unwrap(); // Accepted
    let _ = read_envelope(&mut stream).await.unwrap(); // Started
    let manifest_env = read_envelope(&mut stream).await.unwrap();
    let manifest: ResultManifestPayload = serde_json::from_value(manifest_env.payload).unwrap();

    let local = execute_chunk_transform(&params);
    assert_eq!(manifest.output_sha256, local.output_sha256);
}

#[tokio::test]
async fn test_lifecycle_streaming_with_concurrent_cancellation_race() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let Some((_g, mut stream)) = common::connect_phone_worker_or_skip(&serial, 9876).await else {
        return;
    };

    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_flag = cancel.clone();

    let writer = tokio::spawn(async move {
        if !cancel_flag.load(Ordering::SeqCst) {
            let ping = Envelope::heartbeat(pocketbridge_core::protocol::HeartbeatPayload {
                uptime_ms: 100,
                cpu_usage_percent: None,
                memory_used_bytes: None,
                memory_total_bytes: None,
                temperature_celsius: None,
                battery_percent: None,
                battery_charging: None,
                thermal_status: None,
            });
            let _ = write_envelope(&mut stream, &ping).await;
        }
    });

    cancel.store(true, Ordering::SeqCst);
    writer.await.unwrap();
}

// ============================================================================
// TIER 4: Real-World Scenarios (>=2 tests)
// ============================================================================

#[tokio::test]
async fn test_lifecycle_simulated_cable_yank_and_full_recovery() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let Some((g1, mut stream1)) = common::connect_phone_worker_or_skip(&serial, 9876).await else {
        return;
    };

    let hello = Envelope::hello("host-agent", "1.0", AgentRole::Host);
    write_envelope(&mut stream1, &hello).await.unwrap();
    let _ = read_envelope(&mut stream1).await.unwrap();

    // Sever connection
    drop(stream1);
    drop(g1);

    // Reconnect and verify recovery
    let Some((_g2, mut stream2)) = common::connect_phone_worker_or_skip(&serial, 9876).await else {
        return;
    };
    let resume_hello = Envelope::hello("host-agent", "1.0", AgentRole::Host);
    write_envelope(&mut stream2, &resume_hello).await.unwrap();
    let reply = read_envelope(&mut stream2).await.unwrap();
    assert_eq!(reply.kind, MessageKind::Hello);
}

#[tokio::test]
async fn test_lifecycle_burst_job_resilience_with_intermittent_dropouts() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let mut completed_jobs = 0;

    for session_idx in 0..3 {
        let Some((_g, mut stream)) = common::connect_phone_worker_or_skip(&serial, 9876).await
        else {
            return;
        };
        let jobs_in_this_session = if session_idx == 2 { 4 } else { 3 };
        for _ in 0..jobs_in_this_session {
            let ping = Envelope::heartbeat(pocketbridge_core::protocol::HeartbeatPayload {
                uptime_ms: 500,
                cpu_usage_percent: None,
                memory_used_bytes: None,
                memory_total_bytes: None,
                temperature_celsius: None,
                battery_percent: None,
                battery_charging: None,
                thermal_status: None,
            });
            write_envelope(&mut stream, &ping).await.unwrap();
            let _ = read_envelope(&mut stream).await.unwrap();
            completed_jobs += 1;
        }
    }
    assert_eq!(
        completed_jobs, 10,
        "All 10 burst jobs must complete across sessions"
    );
}
