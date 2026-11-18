use pocketbridge_core::{
    CostModel, DeviceProfile, ExecutionTarget, Scheduler, SchedulerConfig,
};

async fn base_worker_profile() -> DeviceProfile {
    let mut profile = pocketbridge_core::profiler::collect_host_profile()
        .await
        .expect("collect real host profile");
    profile.role = "worker".into();
    profile.ram_available_bytes = Some(profile.ram_total_bytes / 2);
    profile
}

#[tokio::test]
async fn test_scheduler_speedup_evaluation() {
    let scheduler = Scheduler::default();
    let mut worker_profile = base_worker_profile().await;
    worker_profile.battery_percent = Some(85);
    worker_profile.battery_charging = Some(true);
    worker_profile.thermal_status = Some("none".into());

    // When laptop is idle, local compute is faster for small/medium jobs
    let decision = scheduler.evaluate_task(
        500_000,
        50,
        64 * 1024,
        64 * 1024,
        Some(&worker_profile),
        Some(2.0),
    );

    assert!(decision.constraints.all_passed());
    assert!(!decision.approved_for_offload);
    assert_eq!(decision.target, ExecutionTarget::LocalHost);
    assert!(decision.decision_reason.contains("Keep on local host"));
}

#[tokio::test]
async fn test_scheduler_battery_rejection() {
    let scheduler = Scheduler::default();
    // 14% battery and discharging
    let mut worker_profile = base_worker_profile().await;
    worker_profile.battery_percent = Some(14);
    worker_profile.battery_charging = Some(false);
    worker_profile.thermal_status = Some("none".into());

    let decision = scheduler.evaluate_task(
        500_000,
        50,
        64 * 1024,
        64 * 1024,
        Some(&worker_profile),
        Some(2.0),
    );

    assert!(!decision.constraints.battery_ok);
    assert!(!decision.approved_for_offload);
    assert_eq!(decision.target, ExecutionTarget::LocalHost);
    assert!(decision.decision_reason.contains("Phone battery is low"));
}

#[tokio::test]
async fn test_scheduler_battery_charging_ok() {
    let scheduler = Scheduler::default();
    // 14% battery but plugged into charger
    let mut worker_profile = base_worker_profile().await;
    worker_profile.battery_percent = Some(14);
    worker_profile.battery_charging = Some(true);
    worker_profile.thermal_status = Some("none".into());

    let decision = scheduler.evaluate_task(
        500_000,
        50,
        64 * 1024,
        64 * 1024,
        Some(&worker_profile),
        Some(2.0),
    );

    assert!(decision.constraints.battery_ok);
}

#[tokio::test]
async fn test_scheduler_thermal_rejection() {
    let scheduler = Scheduler::default();
    let mut worker_profile = base_worker_profile().await;
    worker_profile.battery_percent = Some(90);
    worker_profile.battery_charging = Some(true);
    worker_profile.thermal_status = Some("severe".into());

    let decision = scheduler.evaluate_task(
        500_000,
        50,
        64 * 1024,
        64 * 1024,
        Some(&worker_profile),
        Some(2.0),
    );

    assert!(!decision.constraints.thermal_ok);
    assert!(!decision.approved_for_offload);
    assert_eq!(decision.target, ExecutionTarget::LocalHost);
    assert!(decision.decision_reason.contains("thermal throttling"));
}

#[tokio::test]
async fn test_scheduler_host_load_compensation() {
    // Simulate host CPU being 85% busy (host load factor = 0.15)
    let config = SchedulerConfig {
        host_load_factor: 0.15,
        ..Default::default()
    };
    let scheduler = Scheduler::new(config, CostModel::default());
    let mut worker_profile = base_worker_profile().await;
    worker_profile.battery_percent = Some(90);
    worker_profile.battery_charging = Some(true);
    worker_profile.thermal_status = Some("none".into());

    let decision = scheduler.evaluate_task(
        2_000_000,
        50,
        64 * 1024,
        64 * 1024,
        Some(&worker_profile),
        Some(2.0),
    );

    assert!(decision.constraints.all_passed());
    // Under heavy host load, offloading to phone is predicted to be faster!
    assert!(decision.approved_for_offload);
    assert_eq!(decision.target, ExecutionTarget::RemoteWorker);
    assert!(decision.decision_reason.contains("Offload to phone worker"));
}

#[tokio::test]
async fn test_scheduler_link_latency_rejection() {
    let scheduler = Scheduler::default();
    let mut worker_profile = base_worker_profile().await;
    worker_profile.battery_percent = Some(90);
    worker_profile.battery_charging = Some(true);
    worker_profile.thermal_status = Some("none".into());

    // Excessive RTT: 450 ms (threshold is 250 ms)
    let decision = scheduler.evaluate_task(
        500_000,
        50,
        64 * 1024,
        64 * 1024,
        Some(&worker_profile),
        Some(450.0),
    );

    assert!(!decision.constraints.link_ok);
    assert!(!decision.approved_for_offload);
    assert!(decision.decision_reason.contains("ADB link latency"));
}
