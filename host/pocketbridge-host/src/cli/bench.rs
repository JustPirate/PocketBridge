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

fn apply_env_pair_code(mut transport: UnifiedTransport) -> UnifiedTransport {
    if let Ok(code) = std::env::var("POCKETBRIDGE_PAIR_CODE") {
        let trimmed = code.trim();
        if !trimmed.is_empty() {
            transport = transport.with_pairing_code(trimmed);
        }
    }
    transport
}

pub async fn run(runs: u32, port: u16, transport: &str) -> Result<()> {
    println!("PocketBridge Link Benchmark");
    println!("--------------------------------");
    println!("Transport target: {transport}");
    println!("Runs per payload size: {runs}");
    println!("Port: {port}\n");

    let results_dir = "benchmarks/results";
    let mode = transport.trim().to_lowercase();
    let version = env!("CARGO_PKG_VERSION");

    match mode.as_str() {
        "aoa" => {
            let unified = apply_env_pair_code(
                UnifiedTransport::new(port).with_preference(TransportPreference::AoaOnly),
            );
            println!("Connecting via direct AOA 2.0 USB...");
            let (mut stream, hello, kind) = unified
                .connect_and_handshake("pocketbridge-bench", version, AgentRole::Host)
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
        "lan" => {
            let unified = apply_env_pair_code(
                UnifiedTransport::new(port).with_preference(TransportPreference::LanOnly),
            );
            println!("Connecting via guided LAN TCP...");
            let (mut stream, hello, kind) = unified
                .connect_and_handshake("pocketbridge-bench", version, AgentRole::Host)
                .await
                .context("Failed to connect via LAN TCP")?;
            println!(
                "Connected to worker: {} (v{}) via {}",
                hello.agent_name, hello.agent_version, kind
            );

            let report = run_bench_session(&mut stream, "LAN Direct TCP", runs).await?;
            println!("\n{}", format_summary_table(&report.results));

            match save_benchmark_report(&report, results_dir).await {
                Ok(path) => println!("LAN benchmark report saved to: {}", path.display()),
                Err(e) => eprintln!("Warning: Failed to save JSON report: {e}"),
            }
        }
        "adb" => {
            let unified = apply_env_pair_code(
                UnifiedTransport::new(port).with_preference(TransportPreference::AdbOnly),
            );
            println!("Connecting via legacy ADB socket tunnel...");
            let (mut stream, hello, kind) = unified
                .connect_and_handshake("pocketbridge-bench", version, AgentRole::Host)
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
            let unified = apply_env_pair_code(
                UnifiedTransport::new(port).with_preference(TransportPreference::AoaOrLan),
            );
            println!("Connecting via Unified zero-ADB transport (AOA USB / LAN)...");
            let (mut stream, hello, kind) = unified
                .connect_and_handshake("pocketbridge-bench", version, AgentRole::Host)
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
            println!("Executing comparative benchmark: Direct AOA USB vs LAN Direct TCP");

            // 1. Try AOA
            let unified_aoa = apply_env_pair_code(
                UnifiedTransport::new(port).with_preference(TransportPreference::AoaOnly),
            );
            let mut aoa_report = None;

            println!("\n[1/2] Attempting direct AOA USB benchmark...");
            match unified_aoa
                .connect_and_handshake("pocketbridge-bench", version, AgentRole::Host)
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
                    println!("Note: Ensure worker app is open and paired.");
                }
            }

            // 2. Run LAN (or explicit ADB fallback if LAN unavailable and ADB configured)
            println!("\n[2/2] Attempting LAN Direct TCP benchmark...");
            let unified_lan = apply_env_pair_code(
                UnifiedTransport::new(port).with_preference(TransportPreference::LanOnly),
            );
            let secondary_report = match unified_lan
                .connect_and_handshake("pocketbridge-bench", version, AgentRole::Host)
                .await
            {
                Ok((mut lan_stream, hello_lan, _)) => {
                    println!(
                        "LAN connected to worker: {} (v{})",
                        hello_lan.agent_name, hello_lan.agent_version
                    );
                    let rep = run_bench_session(&mut lan_stream, "LAN Direct TCP", runs).await?;
                    let _ = save_benchmark_report(&rep, results_dir).await;
                    Some(rep)
                }
                Err(lan_err) => {
                    eprintln!(
                        "LAN unavailable ({lan_err}); trying legacy ADB tunnel if attached..."
                    );
                    let unified_adb = apply_env_pair_code(
                        UnifiedTransport::new(port).with_preference(TransportPreference::AdbOnly),
                    );
                    match unified_adb
                        .connect_and_handshake("pocketbridge-bench", version, AgentRole::Host)
                        .await
                    {
                        Ok((mut adb_stream, hello_adb, _)) => {
                            println!(
                                "ADB connected to worker: {} (v{})",
                                hello_adb.agent_name, hello_adb.agent_version
                            );
                            let rep = run_bench_session(&mut adb_stream, "ADB Socket Tunnel", runs)
                                .await?;
                            let _ = save_benchmark_report(&rep, results_dir).await;
                            Some(rep)
                        }
                        Err(_) => None,
                    }
                }
            };

            // 3. Print Results
            println!("\n===================================================================================================");
            match (aoa_report, secondary_report) {
                (Some(aoa_rep), Some(sec_rep)) => {
                    let comparison = format_comparison_table(&aoa_rep.results, &sec_rep.results);
                    println!("{comparison}");
                }
                (Some(aoa_rep), None) => {
                    println!("Secondary transport unavailable; displaying AOA benchmark results:");
                    println!("{}", format_summary_table(&aoa_rep.results));
                }
                (None, Some(sec_rep)) => {
                    println!("AOA unavailable; displaying secondary transport benchmark results:");
                    println!("{}", format_summary_table(&sec_rep.results));
                }
                (None, None) => {
                    anyhow::bail!(
                        "No transport (AOA USB, LAN TCP, or ADB) reachable for benchmark"
                    );
                }
            }
        }
        other => {
            anyhow::bail!(
                "Unknown transport mode '{}'. Valid options: compare, aoa, lan, adb, auto",
                other
            );
        }
    }

    Ok(())
}
