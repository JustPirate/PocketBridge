use anyhow::{Context, Result};
use pocketbridge_core::{
    format_comparison_table, format_summary_table, run_benchmark_suite, save_benchmark_report,
    AgentRole, BenchmarkConfig, BenchmarkReport, TransportPreference, TransportStream,
    UnifiedTransport,
};

async fn run_bench_session(
    stream: &mut TransportStream,
    transport_name: &str,
    runs: u32,
) -> Result<BenchmarkReport> {
    let config = BenchmarkConfig {
        payload_sizes: vec![1_000_000, 10_000_000, 100_000_000],
        runs_per_size: runs,
        include_latency_pings: true,
        latency_ping_sizes: vec![64, 1024],
        priority: Some(1),
    };

    println!("\n>> Running benchmark over {transport_name} (latency pings + 1MB, 10MB, 100MB throughput)...");
    let mut last_stage = String::new();

    let mut report = run_benchmark_suite(stream, &config, |completed, total, stage| {
        if stage != last_stage {
            println!("\n  [{transport_name}] {stage}");
            last_stage = stage.to_string();
        }
        print!(
            "\r  Progress: [{completed}/{total}] ({:.0}%)",
            (completed as f64 / total as f64) * 100.0
        );
        use std::io::Write;
        let _ = std::io::stdout().flush();
    })
    .await
    .context(format!("Benchmark execution failed over {transport_name}"))?;

    println!("\n  Completed {transport_name} benchmark.");
    report.transport = Some(transport_name.to_string());
    Ok(report)
}

pub async fn run(runs: u32, port: u16, transport: &str) -> Result<()> {
    println!("PocketBridge Link Benchmark");
    println!("--------------------------------");
    println!("Transport target: {transport}");
    println!("Runs per payload size: {runs}");
    println!("Port (for ADB): {port}\n");

    let results_dir = "benchmarks/results";
    let mode = transport.trim().to_lowercase();

    match mode.as_str() {
        "aoa" => {
            let unified = UnifiedTransport::new(port).with_preference(TransportPreference::AoaOnly);
            println!("Connecting via direct AOA 2.0 USB...");
            let (mut stream, hello, kind) = unified
                .connect_and_handshake("pocketbridge-bench", "0.1.0", AgentRole::Host)
                .await
                .context("Failed to connect via direct AOA USB")?;
            println!(
                "Connected to worker: {} (v{}) via {}",
                hello.agent_name, hello.agent_version, kind
            );

            let report = run_bench_session(&mut stream, "AOA USB Bulk", runs).await?;
            println!("\n{}", format_summary_table(&report.results));

            match save_benchmark_report(&report, results_dir).await {
                Ok(path) => println!("AOA benchmark report saved to: {}", path.display()),
                Err(e) => eprintln!("Warning: Failed to save JSON report: {e}"),
            }
        }
        "adb" => {
            let unified = UnifiedTransport::new(port).with_preference(TransportPreference::AdbOnly);
            println!("Connecting via ADB socket tunnel...");
            let (mut stream, hello, kind) = unified
                .connect_and_handshake("pocketbridge-bench", "0.1.0", AgentRole::Host)
                .await
                .context("Failed to connect via ADB tunnel")?;
            println!(
                "Connected to worker: {} (v{}) via {}",
                hello.agent_name, hello.agent_version, kind
            );

            let report = run_bench_session(&mut stream, "ADB Socket Tunnel", runs).await?;
            println!("\n{}", format_summary_table(&report.results));

            match save_benchmark_report(&report, results_dir).await {
                Ok(path) => println!("ADB benchmark report saved to: {}", path.display()),
                Err(e) => eprintln!("Warning: Failed to save JSON report: {e}"),
            }
        }
        "auto" => {
            let unified = UnifiedTransport::new(port).with_preference(TransportPreference::Auto);
            println!("Connecting via Unified dual-transport (auto fallback)...");
            let (mut stream, hello, kind) = unified
                .connect_and_handshake("pocketbridge-bench", "0.1.0", AgentRole::Host)
                .await
                .context("Failed to connect via Unified transport")?;
            println!(
                "Connected to worker: {} (v{}) via {}",
                hello.agent_name, hello.agent_version, kind
            );

            let report = run_bench_session(&mut stream, &kind.to_string(), runs).await?;
            println!("\n{}", format_summary_table(&report.results));

            match save_benchmark_report(&report, results_dir).await {
                Ok(path) => println!("Benchmark report saved to: {}", path.display()),
                Err(e) => eprintln!("Warning: Failed to save JSON report: {e}"),
            }
        }
        "compare" => {
            println!("Executing comparative benchmark: Direct AOA USB vs ADB Socket Tunnel");

            // 1. Try AOA
            let unified_aoa =
                UnifiedTransport::new(port).with_preference(TransportPreference::AoaOnly);
            let mut aoa_report = None;

            println!("\n[1/2] Attempting direct AOA USB benchmark...");
            match unified_aoa
                .connect_and_handshake("pocketbridge-bench", "0.1.0", AgentRole::Host)
                .await
            {
                Ok((mut stream, hello, _)) => {
                    println!(
                        "AOA connected to worker: {} (v{})",
                        hello.agent_name, hello.agent_version
                    );
                    match run_bench_session(&mut stream, "AOA USB Bulk", runs).await {
                        Ok(rep) => {
                            let _ = save_benchmark_report(&rep, results_dir).await;
                            aoa_report = Some(rep);
                        }
                        Err(e) => {
                            eprintln!("AOA benchmark run failed: {e}");
                        }
                    }
                }
                Err(e) => {
                    eprintln!("Could not establish direct AOA USB link: {e}");
                    println!("Note: If device is not in accessory mode, ensure worker app is open and permissions granted.");
                }
            }

            // 2. Run ADB
            println!("\n[2/2] Attempting ADB Socket Tunnel benchmark...");
            let unified_adb =
                UnifiedTransport::new(port).with_preference(TransportPreference::AdbOnly);
            let (mut adb_stream, hello_adb, _) = unified_adb
                .connect_and_handshake("pocketbridge-bench", "0.1.0", AgentRole::Host)
                .await
                .context("Failed to connect via ADB tunnel")?;
            println!(
                "ADB connected to worker: {} (v{})",
                hello_adb.agent_name, hello_adb.agent_version
            );

            let adb_report = run_bench_session(&mut adb_stream, "ADB Socket Tunnel", runs).await?;
            let _ = save_benchmark_report(&adb_report, results_dir).await;

            // 3. Print Results
            println!("\n===================================================================================================");
            if let Some(aoa_rep) = aoa_report {
                let comparison = format_comparison_table(&aoa_rep.results, &adb_report.results);
                println!("{comparison}");
            } else {
                println!("AOA was unavailable; displaying ADB benchmark results only:");
                println!("{}", format_summary_table(&adb_report.results));
            }
        }
        other => {
            anyhow::bail!(
                "Unknown transport mode '{}'. Valid options: compare, aoa, adb, auto",
                other
            );
        }
    }

    Ok(())
}
