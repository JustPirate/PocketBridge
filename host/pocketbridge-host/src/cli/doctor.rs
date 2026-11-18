use anyhow::Result;
use pocketbridge_core::{profiler::build_worker_profile_from_props, AdbTransport};

use crate::tui::doctor::{
    DiagnosticCategory, DiagnosticCheck, DiagnosticStatus, DoctorEngine, DoctorReport,
};

/// Execute Doctor system health audit from CLI and report results.
pub async fn run(port: u16, json: bool) -> Result<()> {
    let adb = AdbTransport::new(port);
    let worker_profile = if adb.check_device().await.is_ok() {
        if let Ok(props) = adb.query_getprop().await {
            Some(build_worker_profile_from_props(&props))
        } else {
            None
        }
    } else {
        None
    };

    let report = DoctorEngine::run_all_checks(port, worker_profile.as_ref()).await;

    if json {
        let serialized = serde_json::to_string_pretty(&report)?;
        println!("{serialized}");
        if report.fail_count() > 0 {
            anyhow::bail!("Doctor audit detected {} failure(s)", report.fail_count());
        }
        return Ok(());
    }

    let formatted = format_doctor_report(&report);
    println!("{formatted}");

    if report.fail_count() > 0 {
        anyhow::bail!("Doctor audit detected {} failure(s)", report.fail_count());
    }

    Ok(())
}

/// Format a human-readable text report from a DoctorReport.
pub fn format_doctor_report(report: &DoctorReport) -> String {
    let mut out = String::new();
    out.push_str("==========================================================================\n");
    out.push_str("POCKETBRIDGE SYSTEM HEALTH & PREFLIGHT DIAGNOSTICS (DOCTOR)\n");
    out.push_str("==========================================================================\n");

    let (overall_badge, overall_desc) = match report.overall_status() {
        DiagnosticStatus::Pass => ("[ PASS ]", "ALL SYSTEMS OPERATIONAL"),
        DiagnosticStatus::Warn => ("[ WARN ]", "NON-CRITICAL WARNINGS DETECTED"),
        DiagnosticStatus::Fail => ("[ FAIL ]", "CRITICAL SYSTEM FAILURES DETECTED"),
        DiagnosticStatus::Blocked => ("[BLOCKED]", "PREREQUISITES GATED OR INCOMPLETE"),
    };

    out.push_str(&format!(
        "Overall Status: {} {}\n",
        overall_badge, overall_desc
    ));
    out.push_str(&format!(
        "Evaluation:     PASS: {} | WARN: {} | FAIL: {} | BLOCKED: {} ({} total checks)\n",
        report.pass_count(),
        report.warn_count(),
        report.fail_count(),
        report.blocked_count(),
        report.checks.len()
    ));
    out.push_str("Safety Mode:    Strictly Read-Only (Zero automatic repairs or mutations)\n");
    out.push_str("==========================================================================\n");
    out.push_str(&format!(
        "{:<9} {:<15} {:<30} {}\n",
        "STATUS", "CATEGORY", "CHECK NAME", "SUMMARY / DETAILS"
    ));
    out.push_str("--------------------------------------------------------------------------\n");

    for check in &report.checks {
        let badge = check.status.formatted_badge();
        let cat_str = category_label(check.category);
        let summary_snippet = if check.explanation.len() > 45 {
            format!("{}...", &check.explanation[..42])
        } else {
            check.explanation.clone()
        };
        out.push_str(&format!(
            "{:<9} {:<15} {:<30} {}\n",
            badge, cat_str, check.title, summary_snippet
        ));
    }

    let non_passing: Vec<&DiagnosticCheck> = report
        .checks
        .iter()
        .filter(|c| c.status != DiagnosticStatus::Pass)
        .collect();

    if !non_passing.is_empty() {
        out.push_str(
            "\n--------------------------------------------------------------------------\n",
        );
        out.push_str("Actionable Remediation & Diagnostics Guidance:\n");
        out.push_str(
            "--------------------------------------------------------------------------\n",
        );

        for check in non_passing {
            out.push_str(&format!(
                "• {} [{}] {}\n",
                check.status.formatted_badge(),
                category_label(check.category),
                check.title
            ));
            out.push_str(&format!("  Explanation: {}\n", check.explanation));
            if let Some(ref rem) = check.remediation {
                out.push_str(&format!("  Remediation: {}\n", rem));
            }
            out.push('\n');
        }
    }

    out.push_str("==========================================================================");
    out
}

fn category_label(cat: DiagnosticCategory) -> &'static str {
    match cat {
        DiagnosticCategory::Host => "Host",
        DiagnosticCategory::Memory => "Memory",
        DiagnosticCategory::Storage => "Storage",
        DiagnosticCategory::Configuration => "Config",
        DiagnosticCategory::Connectivity => "Connectivity",
        DiagnosticCategory::WorkerFleet => "WorkerFleet",
        DiagnosticCategory::Runtimes => "Runtimes",
        DiagnosticCategory::Scheduler => "Scheduler",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_doctor_report_all_pass() {
        let report = DoctorReport {
            timestamp_epoch_ms: 1000,
            checks: vec![
                DiagnosticCheck {
                    id: "chk1".into(),
                    category: DiagnosticCategory::Host,
                    title: "Host Architecture".into(),
                    status: DiagnosticStatus::Pass,
                    explanation: "x86_64 host verified".into(),
                    remediation: None,
                    recorded_at_epoch_ms: Some(1000),
                },
                DiagnosticCheck {
                    id: "chk2".into(),
                    category: DiagnosticCategory::Storage,
                    title: "Storage Guards".into(),
                    status: DiagnosticStatus::Pass,
                    explanation: "200 GB available".into(),
                    remediation: None,
                    recorded_at_epoch_ms: Some(1000),
                },
            ],
        };

        let output = format_doctor_report(&report);
        assert!(output.contains("[ PASS ] ALL SYSTEMS OPERATIONAL"));
        assert!(output.contains("PASS: 2 | WARN: 0 | FAIL: 0 | BLOCKED: 0"));
        assert!(output.contains("Host Architecture"));
        assert!(!output.contains("Actionable Remediation"));
    }

    #[test]
    fn test_format_doctor_report_with_failures_and_remediation() {
        let report = DoctorReport {
            timestamp_epoch_ms: 2000,
            checks: vec![
                DiagnosticCheck {
                    id: "adb_auth".into(),
                    category: DiagnosticCategory::Connectivity,
                    title: "ADB Device Authorization".into(),
                    status: DiagnosticStatus::Fail,
                    explanation: "Device unauthorized on USB".into(),
                    remediation: Some(
                        "Accept the 'Allow USB debugging' prompt on phone screen".into(),
                    ),
                    recorded_at_epoch_ms: Some(2000),
                },
                DiagnosticCheck {
                    id: "cluster_gate".into(),
                    category: DiagnosticCategory::WorkerFleet,
                    title: "Multi-Device Cluster Readiness".into(),
                    status: DiagnosticStatus::Blocked,
                    explanation: "Only 1 physical phone attached. Cluster requires >= 2 devices."
                        .into(),
                    remediation: Some(
                        "Attach a second physical phone to enable data-parallel cluster".into(),
                    ),
                    recorded_at_epoch_ms: Some(2000),
                },
            ],
        };

        let output = format_doctor_report(&report);
        assert!(output.contains("[ FAIL ] CRITICAL SYSTEM FAILURES DETECTED"));
        assert!(output.contains("FAIL: 1 | BLOCKED: 1"));
        assert!(output.contains("Actionable Remediation & Diagnostics Guidance:"));
        assert!(output.contains("Accept the 'Allow USB debugging' prompt on phone screen"));
        assert!(output.contains("Attach a second physical phone to enable data-parallel cluster"));
    }

    #[test]
    fn test_doctor_json_serialization() {
        let report = DoctorReport {
            timestamp_epoch_ms: 3000,
            checks: vec![DiagnosticCheck {
                id: "json_chk".into(),
                category: DiagnosticCategory::Configuration,
                title: "Config File".into(),
                status: DiagnosticStatus::Pass,
                explanation: "Valid JSON config".into(),
                remediation: None,
                recorded_at_epoch_ms: Some(3000),
            }],
        };

        let json = serde_json::to_string(&report).expect("serializes cleanly");
        assert!(json.contains("json_chk"));
        assert!(json.contains("Config File"));
    }
}
