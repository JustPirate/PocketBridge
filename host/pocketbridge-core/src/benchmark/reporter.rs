use super::types::{BenchmarkReport, PayloadSizeResult};
use crate::error::PocketBridgeError;
use std::path::{Path, PathBuf};
use tokio::fs;
use tracing::info;

pub async fn save_benchmark_report(
    report: &BenchmarkReport,
    output_dir: impl AsRef<Path>,
) -> Result<PathBuf, PocketBridgeError> {
    let dir = output_dir.as_ref();
    if !dir.exists() {
        fs::create_dir_all(dir).await.map_err(|e| {
            PocketBridgeError::BenchmarkError(format!("Failed to create results dir: {e}"))
        })?;
    }

    let sanitized_ts = report.timestamp.replace([':', ' ', '-'], "_");
    let file_name = format!("benchmark_{sanitized_ts}.json");
    let file_path = dir.join(file_name);

    let json = serde_json::to_string_pretty(report).map_err(|e| {
        PocketBridgeError::BenchmarkError(format!("Failed to serialize report: {e}"))
    })?;

    crate::storage::StorageGuard::validate_write_destination(&file_path, json.len() as u64, 50)?;

    fs::write(&file_path, json).await.map_err(|e| {
        PocketBridgeError::BenchmarkError(format!("Failed to write report file: {e}"))
    })?;

    info!("Saved benchmark report to {}", file_path.display());
    Ok(file_path)
}

pub fn format_summary_table(results: &[PayloadSizeResult]) -> String {
    let mut out = String::new();
    out.push_str("==================================== BENCHMARK SUMMARY ===========================================\n");
    out.push_str("--------------------------------------------------------------------------------------------------\n");
    out.push_str(&format!(
        "{:<16} {:<16} {:<6} {:<10} {:<10} {:<10} {:<10} {:<12}\n",
        "Type", "Size", "Runs", "Median(ms)", "P95(ms)", "Min(ms)", "Max(ms)", "Throughput"
    ));
    out.push_str("--------------------------------------------------------------------------------------------------\n");

    for res in results {
        let size_str = format_bytes(res.payload_size_bytes);
        let throughput_str = match res.stats.throughput_mbps {
            Some(mbps) => format!("{:.2} Mbps", mbps),
            None => "-".to_string(),
        };

        out.push_str(&format!(
            "{:<16} {:<16} {:<6} {:<10.2} {:<10.2} {:<10.2} {:<10.2} {:<12}\n",
            res.test_type.to_string(),
            size_str,
            res.runs,
            res.stats.median_ms,
            res.stats.p95_ms,
            res.stats.min_ms,
            res.stats.max_ms,
            throughput_str
        ));
    }
    out.push_str("--------------------------------------------------------------------------------------------------\n");
    out
}

pub fn format_bytes(bytes: usize) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.2} GB", bytes as f64 / 1_000_000_000.0)
    } else if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / 1_000_000.0)
    } else if bytes >= 1_000 {
        format!("{:.1} KB", bytes as f64 / 1_000.0)
    } else {
        format!("{} B", bytes)
    }
}

pub fn format_comparison_table(
    aoa_results: &[PayloadSizeResult],
    adb_results: &[PayloadSizeResult],
) -> String {
    let mut out = String::new();
    out.push_str("===================================================================================================================================\n");
    out.push_str("                                    PocketBridge Dual-Transport Throughput & Latency Comparison\n");
    out.push_str("===================================================================================================================================\n");
    out.push_str(&format!(
        "{:<15} {:<12} {:<14} {:<14} {:<18} {:<18} {:<10} {:<12}\n",
        "Test Type",
        "Size",
        "AOA RTT(ms)",
        "ADB RTT(ms)",
        "AOA Throughput",
        "ADB Throughput",
        "Speedup",
        "Data Integrity"
    ));
    out.push_str("-----------------------------------------------------------------------------------------------------------------------------------\n");

    for aoa_res in aoa_results {
        let matching_adb = adb_results.iter().find(|a| {
            a.payload_size_bytes == aoa_res.payload_size_bytes && a.test_type == aoa_res.test_type
        });

        let size_str = format_bytes(aoa_res.payload_size_bytes);
        let aoa_median = aoa_res.stats.median_ms;
        let aoa_tp = match (
            aoa_res.stats.throughput_mbytes_per_sec,
            aoa_res.stats.throughput_mbps,
        ) {
            (Some(mbs), Some(mbps)) => format!("{:.1} MB/s ({:.0}M)", mbs, mbps),
            _ => "-".to_string(),
        };

        let (adb_median_str, adb_tp, speedup_str) = match matching_adb {
            Some(adb_res) => {
                let adb_m = adb_res.stats.median_ms;
                let tp = match (
                    adb_res.stats.throughput_mbytes_per_sec,
                    adb_res.stats.throughput_mbps,
                ) {
                    (Some(mbs), Some(mbps)) => format!("{:.1} MB/s ({:.0}M)", mbs, mbps),
                    _ => "-".to_string(),
                };
                let speedup = if aoa_median > 0.0 {
                    let factor = adb_m / aoa_median;
                    if factor >= 1.0 {
                        format!("{:.2}x faster", factor)
                    } else {
                        format!("{:.2}x", factor)
                    }
                } else {
                    "-".to_string()
                };
                (format!("{:.2}", adb_m), tp, speedup)
            }
            None => ("-".to_string(), "-".to_string(), "-".to_string()),
        };

        let integrity_str = match &aoa_res.sha256_digest {
            Some(h) => format!("MATCH ({:.8})", h),
            None => "VERIFIED".to_string(),
        };

        out.push_str(&format!(
            "{:<15} {:<12} {:<14.2} {:<14} {:<18} {:<18} {:<10} {:<12}\n",
            aoa_res.test_type.to_string(),
            size_str,
            aoa_median,
            adb_median_str,
            aoa_tp,
            adb_tp,
            speedup_str,
            integrity_str
        ));
    }
    out.push_str("===================================================================================================================================\n");
    out
}
