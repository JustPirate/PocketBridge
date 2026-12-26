//! Adversarial Stress & Empirical Challenge Test Suite for Milestone 1
//!
//! Written by Challenger 2 to stress-test:
//! 1. CLI argument parsing, passing, and execution (default and non-default) for FleetRunOptions
//! 2. High chunk volume stealing (50 and 100 chunks) by LocalCpu (standalone and 3-node fleet)
//! 3. Bounded cancellation latency (<= 500 ms) while tasks are active in `tokio::task::spawn_blocking`
//! 4. Zero thread pool and zero memory leak verification under repeated cancellation cycles
//! 5. Idempotent late commit rejection and queue integrity preservation

use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use pocketbridge_core::fleet::DEFAULT_HOST_SERIAL;
use pocketbridge_core::{
    execute_chunk_transform, ChunkTransformParams, FleetCoordinator, FleetManager, FleetWorkQueue,
    WorkChunk, ADAPTER_ID,
};
use tokio::sync::Mutex;

mod common;

const PRNG_MULTIPLIER: u64 = 0x9E3779B97F4A7C15;

/// Helper to read thread count and VmRSS (in kB) from Linux /proc/self/status
fn get_proc_status() -> (usize, usize) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let mut threads = 1;
    let mut rss_kb = 0;
    for line in status.lines() {
        if line.starts_with("Threads:") {
            if let Some(val) = line.split_whitespace().nth(1) {
                threads = val.parse().unwrap_or(1);
            }
        } else if line.starts_with("VmRSS:") {
            if let Some(val) = line.split_whitespace().nth(1) {
                rss_kb = val.parse().unwrap_or(0);
            }
        }
    }
    (threads, rss_kb)
}

// ============================================================================
// 1. CLI ARGUMENT PARSING & EXECUTION EMPIRICAL VERIFICATION
// ============================================================================

#[test]
fn test_cli_parsing_default_and_non_default_parameters() {
    let binary_path = std::env::current_dir()
        .unwrap()
        .join("../target/debug/pocketbridge");

    // Ensure target binary exists
    if !binary_path.exists() {
        let build = Command::new("cargo")
            .args(["build", "-p", "pocketbridge-host"])
            .current_dir(std::env::current_dir().unwrap())
            .status()
            .expect("cargo build failed");
        assert!(build.success());
    }

    // A. Verify CLI help output lists all FleetRunOptions
    let help_out = Command::new(&binary_path)
        .args(["fleet", "--help"])
        .output()
        .expect("fleet --help failed");
    assert!(help_out.status.success());
    let help_str = String::from_utf8_lossy(&help_out.stdout);
    assert!(help_str.contains("--adapter"));
    assert!(help_str.contains("--records"));
    assert!(help_str.contains("--chunks"));
    assert!(help_str.contains("--rounds"));
    assert!(help_str.contains("--seed"));
    assert!(help_str.contains("--base-port"));
    assert!(help_str.contains("--cancel-after-ms"));
    assert!(help_str.contains("--include-host"));

    // B. Verify execution with --include-host and default parameters (chunk_transform)
    let def_out = Command::new(&binary_path)
        .args([
            "fleet",
            "--include-host",
            "--records",
            "1000",
            "--chunks",
            "4",
        ])
        .output()
        .expect("default fleet execution failed");
    assert!(
        def_out.status.success(),
        "Stderr: {}",
        String::from_utf8_lossy(&def_out.stderr)
    );
    let stdout = String::from_utf8_lossy(&def_out.stdout);
    assert!(stdout.contains("Integrity Verification: MATCH (Bit-for-bit identical to host) ✅"));
    assert!(stdout.contains("HOST_LOCAL_CPU"));

    // C. Verify execution with non-default image_batch adapter
    let img_out = Command::new(&binary_path)
        .args([
            "fleet",
            "--include-host",
            "--adapter",
            "image_batch",
            "--records",
            "12",
            "--chunks",
            "3",
            "--base-port",
            "9890",
        ])
        .output()
        .expect("image_batch fleet execution failed");
    assert!(img_out.status.success());
    let img_str = String::from_utf8_lossy(&img_out.stdout);
    assert!(img_str.contains("image_batch.v1"));
    assert!(img_str.contains("Total Items Processed: 12"));

    // D. Verify execution with non-default data_analytics adapter
    let da_out = Command::new(&binary_path)
        .args([
            "fleet",
            "--include-host",
            "--adapter",
            "data_analytics",
            "--records",
            "2000",
            "--chunks",
            "4",
            "--seed",
            "987654321",
        ])
        .output()
        .expect("data_analytics fleet execution failed");
    assert!(da_out.status.success());
    let da_str = String::from_utf8_lossy(&da_out.stdout);
    assert!(da_str.contains("data_analytics.v1"));
    assert!(da_str.contains("Total Items Processed: 2000"));

    // E. Verify programmed cancellation via --cancel-after-ms
    let cancel_out = Command::new(&binary_path)
        .args([
            "fleet",
            "--include-host",
            "--adapter",
            "image_batch",
            "--records",
            "100",
            "--chunks",
            "50",
            "--cancel-after-ms",
            "10",
        ])
        .output()
        .expect("cancel fleet execution failed");
    assert!(cancel_out.status.success());
    let cancel_str = String::from_utf8_lossy(&cancel_out.stdout);
    assert!(cancel_str.contains("Fleet Execution Cancelled"));
    assert!(cancel_str.contains("Terminal State:        CANCELLED"));

    // F. Negative Test: missing --include-host when phone daemon is offline or absent bails cleanly
    let fail_out = Command::new(&binary_path)
        .args(["fleet"])
        .output()
        .expect("fleet without include-host failed");
    assert!(!fail_out.status.success());
    let fail_err = String::from_utf8_lossy(&fail_out.stderr);
    assert!(
        fail_err.contains("No authenticated worker devices discovered over AOA USB or LAN")
            || fail_err.contains("No online ADB worker devices discovered")
            || fail_err.contains("all active workers failed or disconnected")
            || fail_err.contains("Fleet error"),
        "Unexpected fleet CLI failure stderr: {fail_err}"
    );

    // G. Negative Test: unknown adapter name bails cleanly
    let bad_adapter = Command::new(&binary_path)
        .args([
            "fleet",
            "--include-host",
            "--adapter",
            "nonexistent_adapter",
        ])
        .output()
        .expect("fleet with bad adapter failed");
    assert!(!bad_adapter.status.success());
    let bad_err = String::from_utf8_lossy(&bad_adapter.stderr);
    assert!(bad_err.contains("Unknown workload adapter"));
}

// ============================================================================
// 2. HIGH CHUNK VOLUME STEALING BY LOCAL CPU (50 & 100 CHUNKS)
// ============================================================================

#[tokio::test]
async fn test_adversarial_high_chunk_volume_local_cpu_standalone_50_chunks() {
    let mut fleet = FleetManager::new(9876);
    fleet.add_local_node(DEFAULT_HOST_SERIAL);

    let records: u32 = 50_000;
    let chunks_count: usize = 50;
    let rounds: u32 = 10;
    let seed: u64 = 0xDEAD_BEEF_CAFE_BABE;

    let chunk_size = (records as usize).div_ceil(chunks_count);
    let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));

    {
        let mut q = queue.lock().await;
        for i in 0..chunks_count {
            let offset = (i * chunk_size) as u64;
            let this_chunk_records = if i == chunks_count - 1 {
                records as usize - (i * chunk_size)
            } else {
                chunk_size
            } as u32;

            let params = serde_json::to_value(ChunkTransformParams {
                record_count: this_chunk_records,
                rounds,
                seed: seed.wrapping_add(offset.wrapping_mul(PRNG_MULTIPLIER)),
            })
            .unwrap();

            q.push_chunk(WorkChunk::new(
                i as u32,
                ADAPTER_ID,
                params,
                this_chunk_records as u64,
            ));
        }
    }

    let summary = FleetCoordinator::execute_distributed_with_host(
        &mut fleet,
        Arc::clone(&queue),
        true,
        |_completed, _total, _msg| {},
    )
    .await
    .expect("50 chunks standalone LocalCpu execution failed");

    assert_eq!(summary.total_chunks, 50);
    assert_eq!(summary.total_records, 50_000);
    assert_eq!(
        summary
            .worker_chunk_counts
            .get(DEFAULT_HOST_SERIAL)
            .copied()
            .unwrap_or(0),
        50,
        "HOST_LOCAL_CPU must complete 100% of the 50 chunks"
    );

    // Verify bit-for-bit SHA-256 match
    let reference = execute_chunk_transform(&ChunkTransformParams {
        record_count: records,
        rounds,
        seed,
    });
    assert_eq!(summary.combined_sha256, reference.output_sha256);
}

#[tokio::test]
async fn test_adversarial_high_chunk_volume_local_cpu_standalone_100_chunks() {
    let mut fleet = FleetManager::new(9876);
    fleet.add_local_node(DEFAULT_HOST_SERIAL);

    let records: u32 = 100_000;
    let chunks_count: usize = 100;
    let rounds: u32 = 10;
    let seed: u64 = 0x1234_5678_9ABC_DEF0;

    let chunk_size = (records as usize).div_ceil(chunks_count);
    let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));

    {
        let mut q = queue.lock().await;
        for i in 0..chunks_count {
            let offset = (i * chunk_size) as u64;
            let this_chunk_records = if i == chunks_count - 1 {
                records as usize - (i * chunk_size)
            } else {
                chunk_size
            } as u32;

            let params = serde_json::to_value(ChunkTransformParams {
                record_count: this_chunk_records,
                rounds,
                seed: seed.wrapping_add(offset.wrapping_mul(PRNG_MULTIPLIER)),
            })
            .unwrap();

            q.push_chunk(WorkChunk::new(
                i as u32,
                ADAPTER_ID,
                params,
                this_chunk_records as u64,
            ));
        }
    }

    let summary = FleetCoordinator::execute_distributed_with_host(
        &mut fleet,
        Arc::clone(&queue),
        true,
        |_completed, _total, _msg| {},
    )
    .await
    .expect("100 chunks standalone LocalCpu execution failed");

    assert_eq!(summary.total_chunks, 100);
    assert_eq!(summary.total_records, 100_000);
    assert_eq!(
        summary
            .worker_chunk_counts
            .get(DEFAULT_HOST_SERIAL)
            .copied()
            .unwrap_or(0),
        100,
        "HOST_LOCAL_CPU must complete 100% of the 100 chunks"
    );

    // Verify bit-for-bit SHA-256 match
    let reference = execute_chunk_transform(&ChunkTransformParams {
        record_count: records,
        rounds,
        seed,
    });
    assert_eq!(summary.combined_sha256, reference.output_sha256);
}

#[tokio::test]
async fn test_adversarial_high_chunk_volume_three_node_fleet_100_chunks() {
    let Some(devices) = common::require_device_fleet(2).await else {
        return;
    };
    let (guard1, _stream1) = match common::connect_phone_worker_or_skip(&devices[0], 9876).await {
        Some(g) => g,
        None => return,
    };
    let (guard2, _stream2) = match common::connect_phone_worker_or_skip(&devices[1], 9876).await {
        Some(g) => g,
        None => return,
    };

    let mut fleet = FleetManager::new(9876);
    fleet.add_node("phone_s25_ultra".to_string(), guard1.local_port);
    fleet.add_node("phone_s20_fe".to_string(), guard2.local_port);
    fleet.add_local_node(DEFAULT_HOST_SERIAL);

    let records: u32 = 100_000;
    let chunks_count: usize = 100;
    let rounds: u32 = 10;
    let seed: u64 = 0xAA55_CC33_1188_4422;

    let chunk_size = (records as usize).div_ceil(chunks_count);
    let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));

    {
        let mut q = queue.lock().await;
        for i in 0..chunks_count {
            let offset = (i * chunk_size) as u64;
            let this_chunk_records = if i == chunks_count - 1 {
                records as usize - (i * chunk_size)
            } else {
                chunk_size
            } as u32;

            let params = serde_json::to_value(ChunkTransformParams {
                record_count: this_chunk_records,
                rounds,
                seed: seed.wrapping_add(offset.wrapping_mul(PRNG_MULTIPLIER)),
            })
            .unwrap();

            q.push_chunk(WorkChunk::new(
                i as u32,
                ADAPTER_ID,
                params,
                this_chunk_records as u64,
            ));
        }
    }

    let summary = FleetCoordinator::execute_distributed_with_host(
        &mut fleet,
        Arc::clone(&queue),
        true,
        |_completed, _total, _msg| {},
    )
    .await
    .expect("100 chunks three-node fleet execution failed");

    assert_eq!(summary.total_chunks, 100);
    assert_eq!(summary.total_records, 100_000);

    // Verify all 3 nodes actively participated
    let host_chunks = summary
        .worker_chunk_counts
        .get(DEFAULT_HOST_SERIAL)
        .copied()
        .unwrap_or(0);
    let s25_chunks = summary
        .worker_chunk_counts
        .get("phone_s25_ultra")
        .copied()
        .unwrap_or(0);
    let s20_chunks = summary
        .worker_chunk_counts
        .get("phone_s20_fe")
        .copied()
        .unwrap_or(0);

    assert!(host_chunks > 0, "HOST_LOCAL_CPU completed 0 chunks!");
    assert!(s25_chunks > 0, "phone_s25_ultra completed 0 chunks!");
    assert!(s20_chunks > 0, "phone_s20_fe completed 0 chunks!");
    assert_eq!(host_chunks + s25_chunks + s20_chunks, 100);

    // Verify bit-for-bit SHA-256 match
    let reference = execute_chunk_transform(&ChunkTransformParams {
        record_count: records,
        rounds,
        seed,
    });
    assert_eq!(summary.combined_sha256, reference.output_sha256);
}

// ============================================================================
// 3. SUDDEN JOB CANCELLATION LATENCY UNDER ACTIVE spawn_blocking
// ============================================================================

#[tokio::test]
async fn test_adversarial_sudden_cancellation_latency_under_active_spawn_blocking() {
    let mut fleet = FleetManager::new(9876);
    fleet.add_local_node(DEFAULT_HOST_SERIAL);

    // 50 chunks with heavy mathematical computation (50,000 records, 500 rounds per chunk)
    // Standalone each chunk takes ~30-60 ms in spawn_blocking
    let records_per_chunk: u32 = 50_000;
    let chunks_count: usize = 50;
    let rounds: u32 = 500;
    let seed: u64 = 0x9988_7766_5544_3322;

    let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));

    {
        let mut q = queue.lock().await;
        for i in 0..chunks_count {
            let params = serde_json::to_value(ChunkTransformParams {
                record_count: records_per_chunk,
                rounds,
                seed: seed.wrapping_add(i as u64),
            })
            .unwrap();

            q.push_chunk(WorkChunk::new(
                i as u32,
                ADAPTER_ID,
                params,
                records_per_chunk as u64,
            ));
        }
    }

    let cancel_queue = Arc::clone(&queue);
    let cancel_signal_time = Arc::new(Mutex::new(None));
    let cancel_signal_time_clone = Arc::clone(&cancel_signal_time);

    // Spawns canceller task that fires after 25ms, while tasks are guaranteed running in spawn_blocking
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(25)).await;
        let mut q = cancel_queue.lock().await;
        let now = Instant::now();
        *cancel_signal_time_clone.lock().await = Some(now);
        q.cancel_job("Adversarial sudden abort during active spawn_blocking");
    });

    let res = FleetCoordinator::execute_distributed_with_host(
        &mut fleet,
        Arc::clone(&queue),
        true,
        |_completed, _total, _msg| {},
    )
    .await;

    let completion_instant = Instant::now();
    assert!(res.is_err(), "Execution must fail with JobCancelled error");
    let err_str = res.err().unwrap().to_string();
    assert!(
        err_str.contains("JobCancelled"),
        "Error must be JobCancelled: {}",
        err_str
    );

    let cancel_instant = cancel_signal_time
        .lock()
        .await
        .expect("Canceller never triggered");
    let cancellation_latency = completion_instant.duration_since(cancel_instant);

    println!(
        "[LATENCY BENCHMARK] Sudden Cancellation Latency under active spawn_blocking: {:.2} ms (Target: <= 500 ms)",
        cancellation_latency.as_secs_f64() * 1000.0
    );

    // HARD CONTRACT: Cancellation must complete within bounded deadline (<= 500 ms)
    assert!(
        cancellation_latency <= Duration::from_millis(500),
        "Cancellation latency exceeded 500 ms bound: {:.2} ms",
        cancellation_latency.as_secs_f64() * 1000.0
    );

    // Verify queue invariants after cancellation
    let q = queue.lock().await;
    assert!(q.is_cancelled());
    assert_eq!(
        q.pending_count(),
        0,
        "Pending queue must be completely cleared"
    );
    assert_eq!(
        q.in_flight_count(),
        0,
        "All in-flight leases must be cancelled"
    );
}

// ============================================================================
// 4. ZERO THREAD POOL AND MEMORY LEAK TORTURE TEST
// ============================================================================

#[tokio::test]
async fn test_adversarial_zero_thread_and_memory_leak_under_repeated_cancellations() {
    // Measure baseline threads and memory
    let (baseline_threads, baseline_rss_kb) = get_proc_status();
    println!(
        "[LEAK BENCHMARK] Initial Baseline: Threads = {}, VmRSS = {} kB",
        baseline_threads, baseline_rss_kb
    );

    // Run 10 rapid cancellation cycles under active spawn_blocking
    for cycle in 1..=10 {
        let mut fleet = FleetManager::new(9876);
        fleet.add_local_node(DEFAULT_HOST_SERIAL);

        let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));
        {
            let mut q = queue.lock().await;
            for i in 0..20 {
                let params = serde_json::to_value(ChunkTransformParams {
                    record_count: 50_000,
                    rounds: 200,
                    seed: 0x1111_2222_3333_4444 + i as u64,
                })
                .unwrap();
                q.push_chunk(WorkChunk::new(i as u32, ADAPTER_ID, params, 50_000));
            }
        }

        let cancel_q = Arc::clone(&queue);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(15)).await;
            let mut q = cancel_q.lock().await;
            q.cancel_job(&format!("Torture cancel cycle {}", cycle));
        });

        let _ = FleetCoordinator::execute_distributed_with_host(
            &mut fleet,
            Arc::clone(&queue),
            true,
            |_c, _t, _m| {},
        )
        .await;

        let (cur_threads, cur_rss) = get_proc_status();
        println!(
            "  [Cycle {:>2}/10] Threads = {:>2}, VmRSS = {:>6} kB",
            cycle, cur_threads, cur_rss
        );
    }

    // Allow background threads in thread pool to idle/settle
    tokio::time::sleep(Duration::from_millis(250)).await;

    let (final_threads, final_rss_kb) = get_proc_status();
    println!(
        "[LEAK BENCHMARK] Final State: Threads = {}, VmRSS = {} kB",
        final_threads, final_rss_kb
    );

    // Thread pool verification:
    // Tokio blocking threads may pool up to max_blocking_threads, but must NOT spawn a new unbounded thread pool per cancellation.
    // Specifically, running 10 cycles must not create dozens of orphan thread pools.
    assert!(
        final_threads < baseline_threads + 32,
        "Excessive thread creation detected! Baseline: {}, Final: {}",
        baseline_threads,
        final_threads
    );

    // Memory leak verification:
    // Memory growth must remain reasonable and not grow by 100MB+ for 10 small cycles.
    let rss_diff_mb = (final_rss_kb as f64 - baseline_rss_kb as f64) / 1024.0;
    println!(
        "[LEAK BENCHMARK] Total RSS growth over 10 cancellation cycles: {:.2} MB",
        rss_diff_mb
    );
    assert!(
        rss_diff_mb < 50.0,
        "Memory leak detected: RSS grew by {:.2} MB over 10 cycles",
        rss_diff_mb
    );
}

// ============================================================================
// 5. LATE COMMIT REJECTION IMMUTABILITY AFTER CANCELLATION
// ============================================================================

#[tokio::test]
async fn test_late_commit_after_cancellation_rejected_without_state_corruption() {
    let mut queue = FleetWorkQueue::new();
    let params = serde_json::to_value(ChunkTransformParams {
        record_count: 1000,
        rounds: 10,
        seed: 42,
    })
    .unwrap();

    queue.push_chunk(WorkChunk::new(0, ADAPTER_ID, params, 1000));

    let (chunk, attempt_id) = queue
        .steal_next("HOST_LOCAL_CPU")
        .expect("Failed to steal chunk");
    assert_eq!(chunk.chunk_id, 0);
    assert_eq!(attempt_id, 1);
    assert_eq!(queue.in_flight_count(), 1);

    // Sudden cancellation
    queue.cancel_job("Operator cancelled");
    assert!(queue.is_cancelled());
    assert_eq!(queue.in_flight_count(), 0);

    // Now background thread finishes late and tries to commit
    let late_hash = {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(b"cancelled_job_late_payload"))
    };
    let late_result = pocketbridge_core::ChunkResult::new(
        "",
        0,
        attempt_id,
        "HOST_LOCAL_CPU".to_string(),
        late_hash,
        15.0,
        1000,
    );
    let commit_res = queue.commit_chunk(0, attempt_id, late_result);

    assert!(
        commit_res.is_err(),
        "Late commit on cancelled job must be rejected"
    );
    assert!(matches!(
        commit_res.err().unwrap(),
        pocketbridge_core::CommitError::Cancelled(0)
    ));
    assert_eq!(
        queue.completed_count(),
        0,
        "No chunks can be committed after cancellation"
    );
}
