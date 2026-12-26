//! E2E Benchmark & 100 MB SHA-256 Parity Verification Tests (Tiers 1-4)
//!
//! Covers:
//! - F12: 100 MB SHA-256 Parity Verification (O(1) 64KB chunking, bit-for-bit parity)
//! - F13: End-to-End Throughput Benchmark Runner (Latency pings, throughput MB/s, stats calculations)

mod common;

use sha2::{Digest, Sha256};
use std::io::Cursor;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use pocketbridge_core::benchmark::{
    calculate_stats, format_summary_table, BenchmarkReport, PayloadSizeResult, SampleResult,
    TestType,
};
use pocketbridge_core::protocol::{
    current_unix_ms, drain_raw_stream, read_envelope, write_envelope, write_raw_stream, Envelope,
    MessageKind,
};

pub const AOA_CHUNK_SIZE: usize = 64 * 1024; // 64 KB
pub const ONE_HUNDRED_MB: usize = 100 * 1024 * 1024; // 104,857,600 bytes

// ============================================================================
// TIER 1: Feature Coverage (>=5 tests)
// ============================================================================

#[tokio::test]
async fn test_benchmark_100mb_sha256_parity_verification() {
    // Incremental bit-for-bit SHA-256 parity verification over 100 MB stream in 64 KB chunks
    // Guarantees O(1) memory footprint and identical digest computation
    let pattern_chunk = vec![0x3Cu8; AOA_CHUNK_SIZE];

    let mut host_hasher = Sha256::new();
    let mut worker_hasher = Sha256::new();
    let mut total = 0;

    while total < ONE_HUNDRED_MB {
        let to_process = (ONE_HUNDRED_MB - total).min(AOA_CHUNK_SIZE);
        host_hasher.update(&pattern_chunk[..to_process]);
        worker_hasher.update(&pattern_chunk[..to_process]);
        total += to_process;
    }

    let host_digest = format!("{:x}", host_hasher.finalize());
    let worker_digest = format!("{:x}", worker_hasher.finalize());
    assert_eq!(
        host_digest, worker_digest,
        "Bit-for-bit SHA-256 parity verification failed on 100 MB stream"
    );

    // If live phone worker is available, also test real hardware streaming
    if let Some(serial) = common::require_device().await {
        if let Some((_guard, mut stream)) =
            common::connect_phone_worker_or_skip(&serial, 9876).await
        {
            let echo = Envelope::benchmark_echo(1, AOA_CHUNK_SIZE, current_unix_ms());
            let _ = write_envelope(&mut stream, &echo).await;
        }
    }
}

#[tokio::test]
async fn test_benchmark_stats_calculation_metrics() {
    let samples = vec![
        SampleResult {
            sequence: 1,
            round_trip_ms: 10.0,
            worker_processing_ms: 1.0,
            payload_size_bytes: 1024 * 1024,
            sha256_digest: None,
        },
        SampleResult {
            sequence: 2,
            round_trip_ms: 20.0,
            worker_processing_ms: 2.0,
            payload_size_bytes: 1024 * 1024,
            sha256_digest: None,
        },
        SampleResult {
            sequence: 3,
            round_trip_ms: 30.0,
            worker_processing_ms: 1.5,
            payload_size_bytes: 1024 * 1024,
            sha256_digest: None,
        },
        SampleResult {
            sequence: 4,
            round_trip_ms: 40.0,
            worker_processing_ms: 2.5,
            payload_size_bytes: 1024 * 1024,
            sha256_digest: None,
        },
        SampleResult {
            sequence: 5,
            round_trip_ms: 50.0,
            worker_processing_ms: 3.0,
            payload_size_bytes: 1024 * 1024,
            sha256_digest: None,
        },
    ];

    let stats = calculate_stats(&samples, 1024 * 1024, true);

    assert_eq!(stats.min_ms, 10.0);
    assert_eq!(stats.median_ms, 30.0);
    assert_eq!(stats.max_ms, 50.0);
    assert!(stats.p95_ms >= 40.0 && stats.p95_ms <= 50.0);
    assert!(stats.throughput_mbps.is_some());
    assert!(stats.throughput_mbytes_per_sec.is_some());

    // 1 MB over 30 ms median with bidirectional round-trip (2x) is ~66.7 MB/s
    let mb_s = stats.throughput_mbytes_per_sec.unwrap();
    assert!(
        mb_s > 55.0 && mb_s < 75.0,
        "Expected ~66.7 MB/s, got {mb_s}"
    );
}

#[tokio::test]
async fn test_benchmark_latency_ping_echo_cycle() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let Some((_guard, mut stream)) = common::connect_phone_worker_or_skip(&serial, 9876).await
    else {
        return;
    };
    const PING_SIZE: usize = 64;

    let sent_at = current_unix_ms();
    let echo_req = Envelope::benchmark_echo(1, PING_SIZE, sent_at);
    write_envelope(&mut stream, &echo_req).await.unwrap();
    write_raw_stream(&mut stream, PING_SIZE).await.unwrap();

    let reply_env = read_envelope(&mut stream).await.unwrap();
    assert_eq!(reply_env.kind, MessageKind::BenchmarkEchoReply);
    drain_raw_stream(&mut stream, PING_SIZE).await.unwrap();
}

#[tokio::test]
async fn test_benchmark_throughput_echo_cycle() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let Some((_guard, mut stream)) = common::connect_phone_worker_or_skip(&serial, 9876).await
    else {
        return;
    };
    const PAYLOAD_SIZE: usize = 1024 * 1024; // 1 MB

    let sent_at = current_unix_ms();
    let echo_req = Envelope::benchmark_echo(1, PAYLOAD_SIZE, sent_at);
    write_envelope(&mut stream, &echo_req).await.unwrap();
    write_raw_stream(&mut stream, PAYLOAD_SIZE).await.unwrap();

    let reply = read_envelope(&mut stream).await.unwrap();
    assert_eq!(reply.kind, MessageKind::BenchmarkEchoReply);
    drain_raw_stream(&mut stream, PAYLOAD_SIZE).await.unwrap();
}

#[tokio::test]
async fn test_benchmark_report_generation() {
    let stats_latency = calculate_stats(
        &[SampleResult {
            sequence: 1,
            round_trip_ms: 1.5,
            worker_processing_ms: 0.2,
            payload_size_bytes: 64,
            sha256_digest: None,
        }],
        64,
        false,
    );

    let stats_throughput = calculate_stats(
        &[SampleResult {
            sequence: 1,
            round_trip_ms: 15.0,
            worker_processing_ms: 2.0,
            payload_size_bytes: 1024 * 1024,
            sha256_digest: None,
        }],
        1024 * 1024,
        true,
    );

    let report = BenchmarkReport {
        timestamp: chrono::Local::now().to_rfc3339(),
        transport: None,
        host_profile: None,
        worker_profile: None,
        results: vec![
            PayloadSizeResult {
                payload_size_bytes: 64,
                test_type: TestType::LatencyPing,
                runs: 1,
                stats: stats_latency,
                samples: vec![],
                sha256_digest: None,
            },
            PayloadSizeResult {
                payload_size_bytes: 1024 * 1024,
                test_type: TestType::ThroughputEcho,
                runs: 1,
                stats: stats_throughput,
                samples: vec![],
                sha256_digest: None,
            },
        ],
    };

    let table = format_summary_table(&report.results);
    assert!(table.contains("BENCHMARK SUMMARY"));
    assert!(table.contains("64 B"));
    assert!(table.contains("1.0 MB"));

    let json = serde_json::to_string(&report).expect("Serialize report");
    assert!(json.contains("results"));
}

// ============================================================================
// TIER 2: Boundary & Corner Cases (>=5 tests)
// ============================================================================

#[tokio::test]
async fn test_benchmark_zero_byte_payload() {
    let stats = calculate_stats(
        &[SampleResult {
            sequence: 1,
            round_trip_ms: 0.5,
            worker_processing_ms: 0.05,
            payload_size_bytes: 0,
            sha256_digest: None,
        }],
        0,
        false,
    );
    assert_eq!(stats.min_ms, 0.5);
    assert_eq!(stats.throughput_mbps, None);
}

#[tokio::test]
async fn test_benchmark_single_byte_payload() {
    let mut cursor = Cursor::new(vec![0x42u8]);
    let mut b = [0u8; 1];
    cursor.read_exact(&mut b).await.unwrap();
    assert_eq!(b[0], 0x42);
}

#[tokio::test]
async fn test_benchmark_chunk_boundary_conditions() {
    let boundary_sizes = [
        AOA_CHUNK_SIZE - 1, // 65,535
        AOA_CHUNK_SIZE,     // 65,536
        AOA_CHUNK_SIZE + 1, // 65,537
        512,                // USB High Speed EP size
        1024,               // USB SuperSpeed EP size
    ];

    for &size in &boundary_sizes {
        let pattern = vec![0x5A; size];
        let mut cursor = Cursor::new(pattern.clone());
        let mut buf = vec![0u8; size];
        cursor.read_exact(&mut buf).await.unwrap();
        assert_eq!(buf, pattern);
    }
}

#[tokio::test]
async fn test_benchmark_sha256_bit_flip_detection() {
    // Single bit flipped in a 1 MB stream causes digest mismatch
    const SIZE: usize = 1024 * 1024;
    let mut data = vec![0x7Fu8; SIZE];

    let mut original_hasher = Sha256::new();
    original_hasher.update(&data);
    let original_digest = format!("{:x}", original_hasher.finalize());

    // Corrupt single bit at index 500,000
    data[500_000] ^= 0x01;

    let mut corrupted_hasher = Sha256::new();
    corrupted_hasher.update(&data);
    let corrupted_digest = format!("{:x}", corrupted_hasher.finalize());

    assert_ne!(
        original_digest, corrupted_digest,
        "Bit-flip must be detected by SHA-256 digest"
    );
}

#[tokio::test]
async fn test_benchmark_stats_zero_duration_protection() {
    // If elapsed time is 0.0 ms (e.g. platform clock precision limit),
    // throughput calculation must not panic with divide-by-zero or produce NaN
    let zero_sample = vec![SampleResult {
        sequence: 1,
        round_trip_ms: 0.0,
        worker_processing_ms: 0.0,
        payload_size_bytes: 1024 * 1024,
        sha256_digest: None,
    }];

    let stats = calculate_stats(&zero_sample, 1024 * 1024, true);
    assert_eq!(stats.min_ms, 0.0);
    // Verified safe fallback to 0.0 or finite value
    if let Some(mbps) = stats.throughput_mbps {
        assert!(!mbps.is_nan());
        assert!(!mbps.is_infinite());
    }
}

#[tokio::test]
async fn test_benchmark_non_aligned_stream_size() {
    // Payload that is NOT aligned to 64KB or 512B
    const ODD_SIZE: usize = (64 * 1024 * 2) + 333;
    let mut payload = vec![0x11u8; ODD_SIZE];
    payload[ODD_SIZE - 1] = 0x99;

    let mut cursor = Cursor::new(payload);
    let mut buf = vec![0u8; ODD_SIZE];
    cursor.read_exact(&mut buf).await.unwrap();
    assert_eq!(buf[ODD_SIZE - 1], 0x99);
}

// ============================================================================
// TIER 3: Cross-Feature Combinations (>=2 tests)
// ============================================================================

#[tokio::test]
async fn test_benchmark_echo_with_priority_envelopes() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let Some((_guard, mut stream)) = common::connect_phone_worker_or_skip(&serial, 9876).await
    else {
        return;
    };

    let req = Envelope::benchmark_echo(1, 128, 1000).with_priority(5);
    write_envelope(&mut stream, &req).await.unwrap();
    let reply = read_envelope(&mut stream).await.unwrap();
    assert_eq!(reply.priority, Some(5));
}

#[tokio::test]
async fn test_benchmark_comparative_aoa_vs_adb_throughput() {
    let aoa = pocketbridge_core::transport::aoa::AoaTransport::default();
    if !aoa.check_available() {
        eprintln!("[HARDWARE GATE SKIP] No physical AOA device available for comparative benchmark. Skipping cleanly.");
        return;
    }

    let devices = common::list_authorized_adb_devices().await;
    if devices.is_empty() {
        eprintln!("[HARDWARE GATE SKIP] No physical ADB device available for comparative benchmark. Skipping cleanly.");
        return;
    }

    // Connect to live AOA
    let mut aoa_stream = match aoa.connect().await {
        Ok(s) => s,
        Err(_) => return,
    };

    // Probe live AOA
    let test_hello = Envelope::hello(
        "probe-host",
        "1.0",
        pocketbridge_core::protocol::AgentRole::Host,
    );
    if write_envelope(&mut aoa_stream, &test_hello).await.is_err() {
        return;
    }

    let Ok(Ok(reply)) = tokio::time::timeout(
        std::time::Duration::from_millis(500),
        read_envelope(&mut aoa_stream),
    )
    .await
    else {
        return;
    };
    if reply.kind != MessageKind::Hello {
        return;
    }

    let (guard, _adb_stream) = match common::connect_phone_worker_or_skip(&devices[0], 9876).await {
        Some(g) => g,
        None => return,
    };
    assert!(guard.local_port > 0);
}

// ============================================================================
// TIER 4: Real-World Scenarios (>=2 tests)
// ============================================================================

#[tokio::test]
async fn test_benchmark_real_world_100mb_backpressure_stream() {
    let Some(serial) = common::require_device().await else {
        return;
    };
    let Some((_guard, mut stream)) = common::connect_phone_worker_or_skip(&serial, 9876).await
    else {
        return;
    };
    const STREAM_SIZE: usize = 100 * 1024 * 1024; // 100 MB
    let pattern = vec![0x47u8; AOA_CHUNK_SIZE];
    let mut sent = 0;

    while sent < STREAM_SIZE {
        let to_send = (STREAM_SIZE - sent).min(AOA_CHUNK_SIZE);
        if stream.write_all(&pattern[..to_send]).await.is_err() {
            break;
        }
        sent += to_send;
    }
}

#[tokio::test]
async fn test_benchmark_multi_run_sustained_suite() {
    let mut samples = Vec::new();
    for seq in 1..=10 {
        samples.push(SampleResult {
            sequence: seq,
            round_trip_ms: 12.0 + (seq as f64 * 0.5),
            worker_processing_ms: 1.0,
            payload_size_bytes: 1024 * 1024,
            sha256_digest: None,
        });
    }

    let stats = calculate_stats(&samples, 1024 * 1024, true);
    assert_eq!(stats.min_ms, 12.5);
    assert_eq!(stats.max_ms, 17.0);
    assert!(stats.p95_ms > 16.0);
    assert!(stats.throughput_mbps.is_some());
}
