pub mod reporter;
pub mod types;

use crate::error::PocketBridgeError;
use crate::protocol::{
    current_unix_ms, drain_raw_stream_digest, read_envelope, write_envelope,
    write_raw_stream_digest, BenchmarkEchoReplyPayload, Envelope, MessageKind,
};
pub use reporter::{
    format_bytes, format_comparison_table, format_summary_table, save_benchmark_report,
};
use std::time::Instant;
use tokio::io::{AsyncRead, AsyncWrite};
use tracing::{debug, info};
pub use types::{
    calculate_stats, BenchmarkConfig, BenchmarkReport, BenchmarkStats, PayloadSizeResult,
    SampleResult, TestType,
};

/// Run a single benchmark echo round-trip over an active stream (TCP, AOA, or UnixSocket).
pub async fn run_single_echo<S>(
    stream: &mut S,
    sequence: u32,
    binary_size: usize,
    priority: Option<u8>,
) -> Result<SampleResult, PocketBridgeError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let t_start = Instant::now();
    let sent_at_ms = current_unix_ms();

    let mut env = Envelope::benchmark_echo(sequence, binary_size, sent_at_ms);
    if let Some(p) = priority {
        env = env.with_priority(p);
    }

    let (mut reader, mut writer) = tokio::io::split(stream);

    // 1. Send Envelope
    write_envelope(&mut writer, &env).await?;

    // 2. Concurrently write payload and read reply + echoed stream while verifying SHA-256
    let write_task = async {
        if binary_size > 0 {
            let digest = write_raw_stream_digest(&mut writer, binary_size).await?;
            Ok::<Option<String>, PocketBridgeError>(Some(digest))
        } else {
            Ok(None)
        }
    };

    let read_task = async {
        let reply_env = read_envelope(&mut reader).await?;
        if reply_env.kind != MessageKind::BenchmarkEchoReply {
            return Err(PocketBridgeError::UnexpectedMessage {
                expected: "BENCHMARK_ECHO_REPLY".into(),
                got: format!("{:?}", reply_env.kind),
            });
        }
        let echoed_digest = if binary_size > 0 {
            let digest = drain_raw_stream_digest(&mut reader, binary_size).await?;
            Some(digest)
        } else {
            None
        };
        Ok::<(Envelope, Option<String>), PocketBridgeError>((reply_env, echoed_digest))
    };

    let (sent_sha, (reply_env, echoed_sha)) = tokio::try_join!(write_task, read_task)?;

    // Verify SHA-256 parity
    if let (Some(sent), Some(echoed)) = (&sent_sha, &echoed_sha) {
        if sent != echoed {
            return Err(PocketBridgeError::BenchmarkError(format!(
                "Bit corruption detected in {binary_size}B payload! Sent sha256: {sent}, Echoed sha256: {echoed}"
            )));
        }
    }

    let round_trip_ms = t_start.elapsed().as_secs_f64() * 1000.0;

    let reply_payload: BenchmarkEchoReplyPayload =
        serde_json::from_value(reply_env.payload).map_err(PocketBridgeError::Json)?;

    let worker_processing_ms = reply_payload
        .worker_replied_at_unix_ms
        .saturating_sub(reply_payload.worker_received_at_unix_ms)
        as f64;

    debug!(
        "Echo seq={} size={}B rtt={:.2}ms worker={:.2}ms (sha256={})",
        sequence,
        binary_size,
        round_trip_ms,
        worker_processing_ms,
        sent_sha.as_deref().unwrap_or("none")
    );

    Ok(SampleResult {
        sequence,
        round_trip_ms,
        worker_processing_ms,
        payload_size_bytes: binary_size,
        sha256_digest: sent_sha,
    })
}

/// Run a complete benchmark suite according to the provided configuration.
pub async fn run_benchmark_suite<S, F>(
    stream: &mut S,
    config: &BenchmarkConfig,
    mut progress: F,
) -> Result<BenchmarkReport, PocketBridgeError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    F: FnMut(usize, usize, &str),
{
    let mut results = Vec::new();
    let mut total_tests = 0;
    if config.include_latency_pings {
        total_tests += config.latency_ping_sizes.len() * config.runs_per_size as usize;
    }
    total_tests += config.payload_sizes.len() * config.runs_per_size as usize;

    let mut completed = 0;

    // 1. Latency Pings (small payloads: 64B, 1KB)
    if config.include_latency_pings {
        for &size in &config.latency_ping_sizes {
            let label = format!("Latency Ping ({})", format_bytes(size));
            progress(completed, total_tests, &label);

            let mut samples = Vec::new();
            for seq in 1..=config.runs_per_size {
                let sample = run_single_echo(stream, seq, size, config.priority).await?;
                samples.push(sample);
                completed += 1;
                progress(completed, total_tests, &label);
            }

            let stats = calculate_stats(&samples, size, false);
            let sha256_digest = samples.first().and_then(|s| s.sha256_digest.clone());
            results.push(PayloadSizeResult {
                payload_size_bytes: size,
                test_type: TestType::LatencyPing,
                runs: config.runs_per_size,
                stats,
                samples,
                sha256_digest,
            });
        }
    }

    // 2. Throughput Tests (large payloads: 1MB, 10MB, 100MB)
    for &size in &config.payload_sizes {
        let label = format!("Throughput Echo ({})", format_bytes(size));
        progress(completed, total_tests, &label);

        let mut samples = Vec::new();
        for seq in 1..=config.runs_per_size {
            let sample = run_single_echo(stream, seq, size, config.priority).await?;
            samples.push(sample);
            completed += 1;
            progress(completed, total_tests, &label);
        }

        let stats = calculate_stats(&samples, size, true);
        let sha256_digest = samples.first().and_then(|s| s.sha256_digest.clone());
        results.push(PayloadSizeResult {
            payload_size_bytes: size,
            test_type: TestType::ThroughputEcho,
            runs: config.runs_per_size,
            stats,
            samples,
            sha256_digest,
        });
    }

    let report = BenchmarkReport {
        timestamp: chrono::Local::now().to_rfc3339(),
        transport: None,
        host_profile: None,
        worker_profile: None,
        results,
    };

    info!("Completed benchmark suite of {} test runs", completed);
    Ok(report)
}
