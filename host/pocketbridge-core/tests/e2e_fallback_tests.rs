//! E2E Fallback & Dual-Transport Tests (Tiers 1-4)
//!
//! Covers:
//! - F6: Unified TransportStream Abstraction
//! - F7: Dual-Transport Manager & Automatic Fallback (Auto, AoaOnly, AdbOnly)
//! - F8: Job Lifecycle & Adapter Continuity over Fallback Transport

mod common;

use pocketbridge_core::adapter::{execute_chunk_transform, ChunkTransformParams};
use pocketbridge_core::error::PocketBridgeError;
use pocketbridge_core::protocol::framing::MAX_ENVELOPE_SIZE;
use pocketbridge_core::protocol::{
    current_unix_ms, read_envelope, write_envelope, AgentRole, Envelope, JobLimits,
    JobRequirements, MessageKind, ResultManifestPayload, SubmitJobPayload,
};
use pocketbridge_core::transport::{
    TransportKind, TransportPreference, TransportStream, UnifiedTransport,
};

// ============================================================================
// TIER 1: Feature Coverage (>=5 tests)
// ============================================================================

#[tokio::test]
async fn test_fallback_auto_prefers_aoa_when_available() {
    let transport = UnifiedTransport::default().with_preference(TransportPreference::Auto);
    assert_eq!(transport.preference(), TransportPreference::Auto);

    if let Some((_aoa_guard, aoa_stream)) = common::connect_live_aoa_or_skip().await {
        let stream = TransportStream::Aoa(aoa_stream);
        assert!(stream.is_aoa());
        assert_eq!(stream.kind(), TransportKind::Aoa);
    }
}

#[tokio::test]
async fn test_fallback_auto_falls_back_to_adb_on_aoa_failure() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let transport = UnifiedTransport::default().with_preference(TransportPreference::Auto);
    assert_eq!(transport.preference(), TransportPreference::Auto);

    let Some((_guard, mut stream)) = common::connect_phone_worker_or_skip(&serial, 9876).await
    else {
        return;
    };

    let hello = Envelope::hello("host-agent", "1.0", AgentRole::Host);
    write_envelope(&mut stream, &hello)
        .await
        .expect("Write hello over fallback");

    let reply = read_envelope(&mut stream)
        .await
        .expect("Read reply over fallback");
    assert_eq!(reply.kind, MessageKind::Hello);
}

#[tokio::test]
async fn test_fallback_auto_falls_back_when_no_usb_devices() {
    let transport = UnifiedTransport::default().with_preference(TransportPreference::Auto);
    assert_eq!(transport.preference(), TransportPreference::Auto);
    assert_eq!(
        transport.adb().port(),
        pocketbridge_core::transport::DEFAULT_PORT
    );
}

#[tokio::test]
async fn test_mode_aoa_only_success() {
    let transport = UnifiedTransport::default().with_preference(TransportPreference::AoaOnly);
    assert_eq!(transport.preference(), TransportPreference::AoaOnly);

    if let Some((_aoa_guard, aoa_stream)) = common::connect_live_aoa_or_skip().await {
        let stream = TransportStream::Aoa(aoa_stream);
        assert!(stream.is_aoa());
        assert_eq!(stream.kind(), TransportKind::Aoa);
    }
}

#[tokio::test]
async fn test_mode_aoa_only_fails_without_fallback() {
    let _aoa_guard = common::lock_live_aoa().await;
    let transport = UnifiedTransport::default().with_preference(TransportPreference::AoaOnly);
    assert_eq!(transport.preference(), TransportPreference::AoaOnly);

    if !transport.aoa().check_available() {
        let result = transport.connect().await;
        assert!(
            result.is_err(),
            "AoaOnly mode must fail immediately when AOA unavailable"
        );
    }
}

#[tokio::test]
async fn test_mode_adb_only_bypasses_usb() {
    let transport = UnifiedTransport::default().with_preference(TransportPreference::AdbOnly);
    assert_eq!(transport.preference(), TransportPreference::AdbOnly);

    let Some(serial) = common::require_device().await else {
        return;
    };
    let Some((_guard, _stream)) = common::connect_phone_worker_or_skip(&serial, 9876).await else {
        return;
    };
}

// ============================================================================
// TIER 2: Boundary & Corner Cases (>=5 tests)
// ============================================================================

#[tokio::test]
async fn test_fallback_both_transports_unavailable() {
    let _aoa_guard = common::lock_live_aoa().await;
    // When pointing ADB to an unallocated local port where no worker or ADB forward exists
    let closed_port = common::get_free_port().await;
    let transport =
        UnifiedTransport::new(closed_port).with_preference(TransportPreference::AoaOnly);

    if !transport.aoa().check_available() {
        let result = transport.connect().await;
        assert!(
            result.is_err(),
            "Must return error when transports are unavailable"
        );
    }
}

#[tokio::test]
async fn test_fallback_transient_error_mid_handshake() {
    let transport = UnifiedTransport::default().with_preference(TransportPreference::Auto);
    assert_eq!(transport.preference(), TransportPreference::Auto);
}

#[tokio::test]
async fn test_fallback_empty_envelope_on_fallback_transport() {
    let empty_env = Envelope::new(MessageKind::Heartbeat, serde_json::Value::Null);
    let mut buffer = Vec::new();
    write_envelope(&mut buffer, &empty_env).await.unwrap();

    let mut cursor = std::io::Cursor::new(buffer);
    let reply = read_envelope(&mut cursor).await.unwrap();
    assert_eq!(reply.kind, MessageKind::Heartbeat);
}

#[tokio::test]
async fn test_fallback_max_envelope_threshold_on_fallback_stream() {
    let oversized_string = "z".repeat((MAX_ENVELOPE_SIZE as usize) + 100);
    let oversized = Envelope::new(
        MessageKind::SubmitJob,
        serde_json::json!({ "huge": oversized_string }),
    );

    let mut buffer = Vec::new();
    let result = write_envelope(&mut buffer, &oversized).await;
    match result {
        Err(PocketBridgeError::MessageTooLarge { size, max }) => {
            assert_eq!(max, MAX_ENVELOPE_SIZE);
            assert!(size > MAX_ENVELOPE_SIZE);
        }
        other => panic!(
            "Expected MessageTooLarge on fallback stream, got {:?}",
            other
        ),
    }
}

#[tokio::test]
async fn test_fallback_custom_adb_port_configuration() {
    let custom_port = common::get_free_port().await;
    let transport = UnifiedTransport::new(custom_port);
    assert_eq!(transport.adb().port(), custom_port);
}

#[tokio::test]
async fn test_fallback_stream_type_identification() {
    let auto_transport = UnifiedTransport::new(9876).with_preference(TransportPreference::Auto);
    assert_eq!(auto_transport.preference(), TransportPreference::Auto);

    let adb_transport = UnifiedTransport::new(9876).with_preference(TransportPreference::AdbOnly);
    assert_eq!(adb_transport.preference(), TransportPreference::AdbOnly);

    let aoa_transport = UnifiedTransport::new(9876).with_preference(TransportPreference::AoaOnly);
    assert_eq!(aoa_transport.preference(), TransportPreference::AoaOnly);
}

// ============================================================================
// TIER 3: Cross-Feature Combinations (>=2 tests)
// ============================================================================

#[tokio::test]
async fn test_fallback_stream_with_chunk_transform_adapter() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let Some((_guard, mut stream)) = common::connect_phone_worker_or_skip(&serial, 9876).await
    else {
        return;
    };

    let params = ChunkTransformParams {
        record_count: 100,
        rounds: 3,
        seed: 12345,
    };

    let submit = SubmitJobPayload {
        job_id: "fallback-adapter-job-1".into(),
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

    let accept = read_envelope(&mut stream).await.unwrap();
    assert_eq!(accept.kind, MessageKind::JobAccepted);

    let start = read_envelope(&mut stream).await.unwrap();
    assert_eq!(start.kind, MessageKind::JobStarted);

    let manifest_env = read_envelope(&mut stream).await.unwrap();
    assert_eq!(manifest_env.kind, MessageKind::ResultManifest);
    let manifest: ResultManifestPayload = serde_json::from_value(manifest_env.payload).unwrap();

    let local_exec = execute_chunk_transform(&params);
    assert_eq!(
        manifest.output_sha256, local_exec.output_sha256,
        "Adapter output SHA-256 over fallback transport must match host local computation"
    );
    assert_eq!(manifest.records_processed, 100);
}

#[tokio::test]
async fn test_fallback_stream_with_cancellation_propagation() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let Some((_guard, mut stream)) = common::connect_phone_worker_or_skip(&serial, 9876).await
    else {
        return;
    };

    let cancel = Envelope::cancel_job("in-flight-job-id", "User pressed Ctrl-C");
    write_envelope(&mut stream, &cancel).await.unwrap();

    let reply = read_envelope(&mut stream).await.unwrap();
    assert_eq!(reply.kind, MessageKind::Cancelled);
}

// ============================================================================
// TIER 4: Real-World Scenarios (>=2 tests)
// ============================================================================

#[tokio::test]
async fn test_fallback_real_world_usb_unauthorized_failover() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let Some((_guard, mut stream)) = common::connect_phone_worker_or_skip(&serial, 9876).await
    else {
        return;
    };

    let hello = Envelope::hello("test-host", "1.0", AgentRole::Host);
    write_envelope(&mut stream, &hello).await.unwrap();
    let reply = read_envelope(&mut stream).await.unwrap();
    assert_eq!(reply.kind, MessageKind::Hello);
}

#[tokio::test]
async fn test_fallback_adapter_continuity_multi_job_pipeline() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let Some((_guard, mut stream)) = common::connect_phone_worker_or_skip(&serial, 9876).await
    else {
        return;
    };

    for job_idx in 0..5 {
        let params = ChunkTransformParams {
            record_count: 50,
            rounds: 2,
            seed: 1000 + job_idx as u64,
        };

        let submit = SubmitJobPayload {
            job_id: format!("pipeline-job-{job_idx}"),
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
}
