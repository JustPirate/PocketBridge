use anyhow::Result;
use pocketbridge_core::{CostModel, DeviceProfile, Scheduler, SchedulerConfig};

pub async fn run(records: u32, rounds: u32, host_load: f64, margin: f64, port: u16) -> Result<()> {
    println!("PocketBridge Explainable Scheduler — Task Planning & Decision Analysis");
    println!("==========================================================================");
    println!(
        "Target Workload:     {} records, {} rounds per record",
        records, rounds
    );
    println!(
        "Simulated Host Load: {:.0}% available capacity (factor: {:.2})",
        host_load * 100.0,
        host_load
    );
    println!("Required Margin:     {:.2}x speedup threshold\n", margin);

    let config = SchedulerConfig {
        speedup_margin: margin,
        host_load_factor: host_load,
        ..Default::default()
    };
    let scheduler = Scheduler::new(config, CostModel::default());

    // Query live worker profile & RTT over authenticated zero-ADB UnifiedTransport
    let mut worker_profile: Option<DeviceProfile> = None;
    let mut rtt_ms: Option<f64> = None;

    if let Ok((_, _, _, profile, rtt)) = crate::cli::connect::probe_worker_session(port).await {
        worker_profile = Some(profile);
        rtt_ms = Some(rtt);
    }

    if worker_profile.is_none() {
        println!("Note: No authenticated worker detected via AOA USB or LAN. Evaluating analytical cost model using default hardware baseline estimates.\n");
    }

    let input_bytes = (records as usize) * 8;
    let output_bytes = (records as usize) * 8;

    let decision = scheduler.evaluate_task(
        records,
        rounds,
        input_bytes,
        output_bytes,
        worker_profile.as_ref(),
        rtt_ms,
    );

    let card = Scheduler::format_decision_card(&decision);
    println!("{card}");

    Ok(())
}
