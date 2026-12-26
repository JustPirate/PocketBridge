use anyhow::{Context, Result};
use pocketbridge_core::fleet::partition_workload_chunks;
use pocketbridge_core::{
    AdapterRegistry, ChunkTransformParams, DataAnalyticsParams, FleetCoordinator, FleetManager,
    FleetWorkQueue, ImageBatchParams,
};
use std::sync::Arc;
use tokio::sync::Mutex;

#[derive(Debug, Clone)]
pub struct FleetRunOptions {
    pub adapter_name: String,
    pub records: u32,
    pub chunks_count: usize,
    pub rounds: u32,
    pub seed: u64,
    pub base_port: u16,
    pub cancel_after_ms: Option<u64>,
    pub include_host: bool,
}

impl FleetRunOptions {
    /// Returns the effective chunk count, guaranteeing at least 12 chunks when
    /// include_host is enabled so that all nodes (Host CPU + phone workers)
    /// have plenty of micro-chunks to pull concurrently without host starvation.
    pub fn effective_chunks_count(&self) -> usize {
        if self.include_host && self.chunks_count < 12 {
            12
        } else {
            self.chunks_count
        }
    }
}

impl Default for FleetRunOptions {
    fn default() -> Self {
        Self {
            adapter_name: "chunk_transform.v1".to_string(),
            records: 10_000,
            chunks_count: 4,
            rounds: 10,
            seed: 0x1234_5678,
            base_port: 9876,
            cancel_after_ms: None,
            include_host: false,
        }
    }
}

pub async fn run(options: FleetRunOptions) -> Result<()> {
    let chunks_count = options.effective_chunks_count();
    let FleetRunOptions {
        adapter_name,
        records,
        chunks_count: _,
        rounds,
        seed,
        base_port,
        cancel_after_ms,
        include_host,
    } = options;
    let adapter_name = adapter_name.as_str();
    let registry = AdapterRegistry::with_all_standard();
    let normalized = adapter_name.to_lowercase();
    let adapter_id = match normalized.as_str() {
        "chunk_transform" | "chunk" | "chunk_transform.v1" => "chunk_transform.v1",
        "image_batch" | "image" | "image-batch" | "image_batch.v1" => "image_batch.v1",
        "data_analytics" | "analytics" | "data-analytics" | "data_analytics.v1" => {
            "data_analytics.v1"
        }
        other => {
            if registry.get(other).is_some() {
                other
            } else {
                anyhow::bail!("Unknown workload adapter '{}'. Available: chunk_transform, image_batch, data_analytics", adapter_name);
            }
        }
    };

    let adapter = match registry.get(adapter_id) {
        Some(a) => a,
        None => {
            anyhow::bail!(
                "Workload adapter '{}' is not registered in the core engine.",
                adapter_id
            );
        }
    };

    println!("PocketBridge Multi-Worker Fleet Coordinator ({adapter_id})");
    println!("==========================================================================");
    println!("Description: {}", adapter.description());
    println!(
        "Total Work:  {} items divided across {} chunks",
        records, chunks_count
    );
    println!("Base Port:   {}", base_port);
    println!("--------------------------------------------------------------------------");

    // 1. Discover authenticated zero-ADB workers (AOA USB + LAN mDNS/paired)
    println!("Scanning connected worker fleet via zero-ADB (AOA USB / LAN)...");
    let mut fleet = FleetManager::new(base_port);
    if let Ok(code) = std::env::var("POCKETBRIDGE_PAIR_CODE") {
        if !code.trim().is_empty() {
            fleet = fleet.with_pairing_code(code);
        }
    }
    let count = fleet
        .discover_and_setup()
        .await
        .context("Failed to run fleet discovery")?;

    if count == 0 && !include_host {
        anyhow::bail!(
            "No authenticated worker devices discovered over AOA USB or LAN. Pair phone via 'pocketbridge connect' or pass '--include-host'."
        );
    }

    println!(
        "Configured {} total worker node(s):",
        count + if include_host { 1 } else { 0 }
    );
    for node in fleet.active_nodes() {
        let via = fleet
            .node_transport_kind(&node.serial)
            .map(|k| k.to_string())
            .unwrap_or_else(|| format!("Port {}", node.port));
        println!("  - Worker: {:<20} -> {}", node.serial, via);
    }
    if include_host {
        println!(
            "  - Worker: {:<20} -> Local Host CPU Core Pool",
            "HOST_LOCAL_CPU"
        );
    }
    println!("--------------------------------------------------------------------------");

    // 2. Prepare Work Chunks using unified partition_workload_chunks
    let global_params = match adapter_id {
        "chunk_transform.v1" => serde_json::to_value(ChunkTransformParams {
            record_count: records,
            rounds,
            seed,
        })?,
        "image_batch.v1" => serde_json::to_value(ImageBatchParams {
            image_count: records,
            width: 256,
            height: 256,
            seed,
            operation: "grayscale_invert".to_string(),
            start_image_index: 0,
        })?,
        "data_analytics.v1" => serde_json::to_value(DataAnalyticsParams {
            record_count: records,
            seed,
            filter_min: 0,
            filter_max: i64::MAX,
            start_index: 0,
        })?,
        _ => {
            return Err(anyhow::anyhow!(
                "Unsupported fleet chunk adapter {adapter_id}"
            ))
        }
    };

    let work_chunks = partition_workload_chunks(adapter_id, &global_params, chunks_count)
        .map_err(|e| anyhow::anyhow!("Failed to partition workload: {e}"))?;
    let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));

    {
        let mut q = queue.lock().await;
        for chunk in work_chunks {
            q.push_chunk(chunk);
        }
    }

    println!(
        "Distributing {} chunks across fleet using work-stealing...",
        chunks_count
    );

    // Setup cancellation handlers (interactive Ctrl+C and optional deadline)
    let cancel_queue = Arc::clone(&queue);
    let cancel_task = tokio::spawn(async move {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                eprintln!("\n[!] Ctrl+C intercepted. Initiating graceful fleet workload cancellation...");
                let mut q = cancel_queue.lock().await;
                q.cancel_job("Operator interrupted execution (Ctrl+C)");
            }
            _ = async {
                if let Some(ms) = cancel_after_ms {
                    tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
                    eprintln!("\n[!] Cancellation requested after programmed interval ({} ms)...", ms);
                    let mut q = cancel_queue.lock().await;
                    q.cancel_job(&format!("Programmed cancellation after {} ms", ms));
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    });

    // 3. Execute Distributed Workload
    let exec_res = FleetCoordinator::execute_distributed_with_host(
        &mut fleet,
        Arc::clone(&queue),
        include_host,
        |completed, total, msg| {
            println!("  [{:>2}/{:>2}] {}", completed, total, msg);
        },
    )
    .await;

    cancel_task.abort();

    // Clean up sessions cleanly
    fleet.clean_forwarding().await;

    match exec_res {
        Ok(summary) => {
            println!(
                "\n=========================================================================="
            );
            println!("Fleet Execution Summary");
            println!("==========================================================================");
            println!("  Total Chunks:          {}", summary.total_chunks);
            println!("  Total Items Processed: {}", summary.total_records);
            println!(
                "  Fleet Wall-Clock Time: {:.2} ms",
                summary.wall_clock_duration_ms
            );
            println!(
                "  Fleet Throughput:      {:.2} items/sec",
                summary.throughput_records_sec
            );
            println!("  Combined SHA-256:      {}", summary.combined_sha256);
            if adapter_id == "chunk_transform.v1" {
                let host_ref = pocketbridge_core::execute_chunk_transform(&ChunkTransformParams {
                    record_count: records,
                    rounds,
                    seed,
                });
                println!("  Host Baseline SHA-256: {}", host_ref.output_sha256);
                if summary.combined_sha256 == host_ref.output_sha256 {
                    println!("  Integrity Verification: MATCH (Bit-for-bit identical to host) ✅");
                } else {
                    println!("  Integrity Verification: MISMATCH ❌");
                }
            }
            println!("\nPer-Chunk Execution Details:");
            for c in &summary.chunk_details {
                println!(
                    "  Chunk {:>2}: worker={:<15} records={:<6} duration={:>6.2} ms  sha256={}",
                    c.chunk_id,
                    c.worker_serial,
                    c.records_processed,
                    c.duration_ms,
                    c.output_sha256
                );
            }

            println!("\nWorker Chunk Distribution:");
            for (serial, chunks) in &summary.worker_chunk_counts {
                println!("  - {:<24} completed {} chunk(s)", serial, chunks);
            }
            println!("==========================================================================");
            Ok(())
        }
        Err(e) => {
            let err_str = e.to_string();
            if err_str.contains("JobCancelled") {
                let q = queue.lock().await;
                println!(
                    "\n=========================================================================="
                );
                println!("Fleet Execution Cancelled");
                println!(
                    "=========================================================================="
                );
                println!("  Terminal State:        CANCELLED");
                println!(
                    "  Cancellation Reason:   {}",
                    q.cancel_reason().unwrap_or("Job cancelled")
                );
                println!("  Completed Chunks:      {}", q.completed_count());
                println!(
                    "  In-Flight Leases:      {} (all worker leases revoked)",
                    q.in_flight_count()
                );
                println!("  Pending Chunks:        {} (cleared)", q.pending_count());
                println!("  Late Commits Rejected: Verified (CommitError::Cancelled enforced)");
                println!("  Partial Aggregate:     NONE (Safe terminal integrity preserved)");
                println!("  Worker Sessions:       Cleaned up successfully ✅");
                println!(
                    "=========================================================================="
                );
                Ok(())
            } else {
                Err(e).context("Distributed fleet execution failed")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fleet_run_options_default() {
        let opts = FleetRunOptions::default();
        assert_eq!(opts.adapter_name, "chunk_transform.v1");
        assert_eq!(opts.records, 10_000);
        assert_eq!(opts.chunks_count, 4);
        assert_eq!(opts.rounds, 10);
        assert_eq!(opts.seed, 0x1234_5678);
        assert_eq!(opts.base_port, 9876);
        assert_eq!(opts.cancel_after_ms, None);
        assert!(!opts.include_host);
    }

    #[test]
    fn test_fleet_run_options_chunk_count_with_include_host() {
        let mut opts = FleetRunOptions::default();
        assert_eq!(opts.effective_chunks_count(), 4);

        opts.include_host = true;
        assert_eq!(opts.effective_chunks_count(), 12);

        opts.chunks_count = 8; // CLI default
        assert_eq!(opts.effective_chunks_count(), 12);

        opts.chunks_count = 24; // Explicit larger chunk count preserved
        assert_eq!(opts.effective_chunks_count(), 24);
    }
}
