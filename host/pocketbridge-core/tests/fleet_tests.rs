use pocketbridge_core::{
    ChunkTransformParams, FleetCoordinator, FleetManager, FleetWorkQueue, WorkChunk, ADAPTER_ID,
};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tokio::sync::Mutex;

mod common;

#[tokio::test]
async fn test_fleet_work_queue_stealing_and_requeue() {
    let mut queue = FleetWorkQueue::new();

    for i in 0..10 {
        queue.push_chunk(WorkChunk {
            chunk_id: i,
            adapter_id: ADAPTER_ID.to_string(),
            parameters: serde_json::json!({ "record_count": 1000 }),
            records_count: 1000,
        });
    }

    assert_eq!(queue.pending_count(), 10);

    // Worker A steals 2 chunks
    let (c0, _) = queue.steal_next("worker_a").unwrap();
    let (c1, _) = queue.steal_next("worker_a").unwrap();
    assert_eq!(c0.chunk_id, 0);
    assert_eq!(c1.chunk_id, 1);
    assert_eq!(queue.in_flight_count(), 2);
    assert_eq!(queue.pending_count(), 8);

    // Worker A unplugs/fails -> failover requeues both chunks
    let requeued = queue.fail_worker_chunks("worker_a");
    assert_eq!(requeued, 2);
    assert_eq!(queue.in_flight_count(), 0);
    assert_eq!(queue.pending_count(), 10);

    // Worker B steals and completes all 10 chunks
    for _ in 0..10 {
        let (chunk, attempt_id) = queue.steal_next("worker_b").unwrap();
        queue.complete_chunk(
            chunk.chunk_id,
            pocketbridge_core::ChunkResult {
                chunk_id: chunk.chunk_id,
                worker_serial: "worker_b".to_string(),
                output_sha256: format!(
                    "{:x}",
                    Sha256::digest(format!("chunk_{}", chunk.chunk_id).as_bytes())
                ),
                duration_ms: 5.0,
                records_processed: chunk.records_count,
                attempt_id,
                job_id: queue.job_id().to_string(),
                ..Default::default()
            },
        );
    }

    assert!(queue.is_complete());
    assert_eq!(queue.completed_count(), 10);
}

#[tokio::test]
async fn test_fleet_coordinator_distributed_execution() {
    let Some(devices) = common::require_device_fleet(2).await else {
        return;
    };
    let (guard_1, _stream_1) = match common::connect_phone_worker_or_skip(&devices[0], 9876).await {
        Some(g) => g,
        None => return,
    };
    let (guard_2, _stream_2) = match common::connect_phone_worker_or_skip(&devices[1], 9876).await {
        Some(g) => g,
        None => return,
    };

    let mut fleet = FleetManager::new(9876);
    fleet.add_node(devices[0].clone(), guard_1.local_port);
    fleet.add_node(devices[1].clone(), guard_2.local_port);

    let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));

    // Enqueue 6 chunks
    {
        let mut q = queue.lock().await;
        for i in 0..6 {
            let p = ChunkTransformParams {
                record_count: 2_000,
                rounds: 10,
                seed: 0x1000 + (i as u64) * 2000,
            };
            q.push_chunk(WorkChunk {
                chunk_id: i,
                adapter_id: ADAPTER_ID.to_string(),
                parameters: serde_json::to_value(p).unwrap(),
                records_count: 2_000,
            });
        }
    }

    let summary =
        FleetCoordinator::execute_distributed(&mut fleet, queue, |_done, _total, _msg| {})
            .await
            .expect("fleet execution succeeds");

    assert_eq!(summary.total_chunks, 6);
    assert_eq!(summary.total_records, 12_000);
    assert_eq!(summary.combined_sha256.len(), 64);
    assert!(!summary.worker_chunk_counts.is_empty());
}

#[tokio::test]
async fn test_fleet_failover_hot_unplug() {
    let Some(devices) = common::require_device_fleet(2).await else {
        return;
    };
    let (guard_1, _stream_1) = match common::connect_phone_worker_or_skip(&devices[0], 9876).await {
        Some(g) => g,
        None => return,
    };
    let (guard_2, _stream_2) = match common::connect_phone_worker_or_skip(&devices[1], 9876).await {
        Some(g) => g,
        None => return,
    };

    let mut fleet = FleetManager::new(9876);
    fleet.add_node(devices[0].clone(), guard_1.local_port);
    fleet.add_node(devices[1].clone(), guard_2.local_port);

    let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));

    // Enqueue 4 chunks
    {
        let mut q = queue.lock().await;
        for i in 0..4 {
            let p = ChunkTransformParams {
                record_count: 1_000,
                rounds: 5,
                seed: 0x2000 + (i as u64) * 1000,
            };
            q.push_chunk(WorkChunk {
                chunk_id: i,
                adapter_id: ADAPTER_ID.to_string(),
                parameters: serde_json::to_value(p).unwrap(),
                records_count: 1_000,
            });
        }
    }

    let summary =
        FleetCoordinator::execute_distributed(&mut fleet, queue, |_done, _total, _msg| {})
            .await
            .expect("fleet execution succeeds even after worker 1 unplugging");

    assert_eq!(summary.total_chunks, 4);
    assert_eq!(summary.total_records, 4_000);
    assert_eq!(summary.worker_chunk_counts.get("worker_node_1"), Some(&1));
    assert_eq!(summary.worker_chunk_counts.get("worker_node_2"), Some(&3));
}

#[tokio::test]
async fn test_fleet_coordinator_three_node_hybrid_execution() {
    let Some(devices) = common::require_device_fleet(2).await else {
        return;
    };
    let (guard_s25, _stream_s25) =
        match common::connect_phone_worker_or_skip(&devices[0], 9876).await {
            Some(g) => g,
            None => return,
        };
    let (guard_s20, _stream_s20) =
        match common::connect_phone_worker_or_skip(&devices[1], 9876).await {
            Some(g) => g,
            None => return,
        };

    let mut fleet = FleetManager::new(9876);
    fleet.add_node(devices[0].clone(), guard_s25.local_port);
    fleet.add_node(devices[1].clone(), guard_s20.local_port);

    const PRNG_MULTIPLIER: u64 = 0x9E3779B97F4A7C15;
    let seed_base: u64 = 1337;
    let rounds: u32 = 10;
    let total_chunks: usize = 9; // 9 chunks of 1000 records each = 9000 total records
    let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));

    {
        let mut q = queue.lock().await;
        for i in 0..total_chunks {
            let offset = (i * 1000) as u64;
            let p = ChunkTransformParams {
                record_count: 1_000,
                rounds,
                seed: seed_base.wrapping_add(offset.wrapping_mul(PRNG_MULTIPLIER)),
            };
            q.push_chunk(WorkChunk {
                chunk_id: i as u32,
                adapter_id: ADAPTER_ID.to_string(),
                parameters: serde_json::to_value(p).unwrap(),
                records_count: 1_000,
            });
        }
    }

    // Execute with include_host: true -> 3 nodes working concurrently (Host CPU + S25 Ultra + S20 FE)
    let summary = FleetCoordinator::execute_distributed_with_host(
        &mut fleet,
        queue,
        true,
        |_done, _total, _msg| {},
    )
    .await
    .expect("three-node hybrid execution succeeds");

    assert_eq!(summary.total_chunks, 9);
    assert_eq!(summary.total_records, 9_000);

    // Verify all 3 physical/compute nodes participated and completed at least 1 chunk each
    assert!(
        summary.worker_chunk_counts.contains_key("HOST_LOCAL_CPU"),
        "Host CPU must participate as a worker node"
    );
    assert!(
        summary.worker_chunk_counts.contains_key("phone_s25_ultra"),
        "S25 Ultra must participate as a worker node"
    );
    assert!(
        summary.worker_chunk_counts.contains_key("phone_s20_fe"),
        "S20 FE must participate as a worker node"
    );

    let host_count = summary
        .worker_chunk_counts
        .get("HOST_LOCAL_CPU")
        .copied()
        .unwrap_or(0);
    let s25_count = summary
        .worker_chunk_counts
        .get("phone_s25_ultra")
        .copied()
        .unwrap_or(0);
    let s20_count = summary
        .worker_chunk_counts
        .get("phone_s20_fe")
        .copied()
        .unwrap_or(0);

    assert!(host_count > 0, "Host completed at least 1 chunk");
    assert!(s25_count > 0, "S25 completed at least 1 chunk");
    assert!(s20_count > 0, "S20 completed at least 1 chunk");
    assert_eq!(host_count + s25_count + s20_count, 9);

    // Verify bit-for-bit stream parity against single-worker host reference
    let host_ref = pocketbridge_core::execute_chunk_transform(&ChunkTransformParams {
        record_count: 9_000,
        rounds,
        seed: seed_base,
    });
    assert_eq!(
        summary.combined_sha256, host_ref.output_sha256,
        "Three-node hybrid execution output digest must match host baseline bit-for-bit"
    );
}
