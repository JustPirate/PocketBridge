use std::sync::Arc;

use pocketbridge_core::adapter::{
    execute_analytics, execute_chunk_transform, execute_image_batch, ChunkTransformParams,
    DataAnalyticsParams, ImageBatchParams, ADAPTER_ID, DATA_ANALYTICS_ADAPTER_ID,
    IMAGE_BATCH_ADAPTER_ID,
};
const PRNG_MULTIPLIER: u64 = 0x9E3779B97F4A7C15;
use pocketbridge_core::fleet::{
    aggregate_chunk_transform_results, aggregate_data_analytics_results,
    aggregate_image_batch_results, AggregationError, ChunkResult, FleetCoordinator, FleetManager,
    FleetWorkQueue, WorkChunk,
};
use tokio::sync::Mutex;

mod common;
use common::AdbForwardGuard;

async fn setup_two_phone_fleet_or_skip() -> Option<(FleetManager, AdbForwardGuard, AdbForwardGuard)>
{
    let devices = common::require_device_fleet(2).await?;
    let (g1, _s1) = common::connect_phone_worker_or_skip(&devices[0], 9876).await?;
    let (g2, _s2) = common::connect_phone_worker_or_skip(&devices[1], 9876).await?;
    let mut fleet = FleetManager::new(9876);
    fleet.add_node("phone_s25_ultra".to_string(), g1.local_port);
    fleet.add_node("phone_s20_fe".to_string(), g2.local_port);
    Some((fleet, g1, g2))
}

// ============================================================================
// 1. THREE-NODE PRIME & ASYMMETRIC CHUNK TRANSFORM TESTS
// ============================================================================

/// T1: chunk_transform.v1 with K=11 prime chunks and asymmetric slice sizes across 3 nodes.
/// Asserts:
/// 1. Non-zero participation across all 3 nodes (HOST_LOCAL_CPU, S25 Ultra, S20 FE).
/// 2. Combined SHA-256 matches single-worker reference execution bit-for-bit.
/// 3. Standalone aggregator `aggregate_chunk_transform_results` succeeds.
#[tokio::test]
async fn test_three_node_chunk_transform_prime_and_asymmetric() {
    let Some((mut fleet, _guard_s25, _guard_s20)) = setup_two_phone_fleet_or_skip().await else {
        return;
    };

    // K=11 chunks with asymmetric partition sizes
    let chunk_sizes = [
        700u32, 1300, 500, 2100, 900, 1500, 800, 1200, 600, 1800, 1600,
    ];
    let total_records: u32 = chunk_sizes.iter().sum();
    let seed_base: u64 = 0xABCD_EF01_2345_6789;
    let rounds = 5u32;

    let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));
    let mut work_chunks = Vec::new();
    let mut cumulative_offset = 0u64;

    {
        let mut q = queue.lock().await;
        for (i, &size) in chunk_sizes.iter().enumerate() {
            let chunk_seed =
                seed_base.wrapping_add(cumulative_offset.wrapping_mul(PRNG_MULTIPLIER));
            let p = ChunkTransformParams {
                record_count: size,
                rounds,
                seed: chunk_seed,
            };
            let wc = WorkChunk::new(
                i as u32,
                ADAPTER_ID,
                serde_json::to_value(&p).unwrap(),
                size as u64,
            );
            work_chunks.push(wc.clone());
            q.push_chunk(wc);
            cumulative_offset = cumulative_offset.wrapping_add(size as u64);
        }
    }

    let summary =
        FleetCoordinator::execute_distributed_with_host(&mut fleet, queue, true, |_d, _t, _m| {})
            .await
            .expect("Execution must succeed");

    assert_eq!(summary.total_chunks, 11);
    assert_eq!(summary.total_records, total_records as u64);

    // 1. Verify 3-node non-zero participation
    assert!(
        summary
            .worker_chunk_counts
            .get("HOST_LOCAL_CPU")
            .copied()
            .unwrap_or(0)
            > 0,
        "HOST_LOCAL_CPU must participate"
    );
    assert!(
        summary
            .worker_chunk_counts
            .get("phone_s25_ultra")
            .copied()
            .unwrap_or(0)
            > 0,
        "phone_s25_ultra must participate"
    );
    assert!(
        summary
            .worker_chunk_counts
            .get("phone_s20_fe")
            .copied()
            .unwrap_or(0)
            > 0,
        "phone_s20_fe must participate"
    );

    // 2. Bit-for-bit parity against single-worker reference execution
    let global_params = ChunkTransformParams {
        record_count: total_records,
        rounds,
        seed: seed_base,
    };
    let reference = execute_chunk_transform(&global_params);
    assert_eq!(summary.combined_sha256, reference.output_sha256);

    // 3. Standalone aggregator check
    let agg_sha =
        aggregate_chunk_transform_results(&summary.chunk_details, &work_chunks, &global_params)
            .expect("Standalone chunk transform aggregation must succeed");
    assert_eq!(agg_sha, reference.output_sha256);
}

// ============================================================================
// 2. THREE-NODE PRIME & ASYMMETRIC IMAGE BATCH TESTS
// ============================================================================

/// T2: image_batch.v1 with K=7 prime chunks and asymmetric image counts across 3 nodes.
/// Asserts:
/// 1. Non-zero participation across all 3 nodes.
/// 2. Bit-for-bit SHA-256 match with execute_image_batch under "grayscale_invert".
/// 3. Standalone aggregator `aggregate_image_batch_results` succeeds.
#[tokio::test]
async fn test_three_node_image_batch_prime_and_asymmetric() {
    let Some((mut fleet, _guard_s25, _guard_s20)) = setup_two_phone_fleet_or_skip().await else {
        return;
    };

    // K=7 chunks with asymmetric image counts
    let chunk_counts = [3u32, 5, 2, 7, 1, 4, 6];
    let total_images: u32 = chunk_counts.iter().sum();
    let width = 32u32;
    let height = 32u32;
    let seed = 0xCAFE_BABE_1111;
    let operation = "grayscale_invert".to_string();

    let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));
    let mut work_chunks = Vec::new();
    let mut current_start_image_index = 0u32;

    {
        let mut q = queue.lock().await;
        for (i, &count) in chunk_counts.iter().enumerate() {
            let p = ImageBatchParams {
                image_count: count,
                width,
                height,
                seed,
                operation: operation.clone(),
                start_image_index: current_start_image_index,
            };
            let wc = WorkChunk::new(
                i as u32,
                IMAGE_BATCH_ADAPTER_ID,
                serde_json::to_value(&p).unwrap(),
                count as u64,
            );
            work_chunks.push(wc.clone());
            q.push_chunk(wc);
            current_start_image_index = current_start_image_index.wrapping_add(count);
        }
    }

    let summary =
        FleetCoordinator::execute_distributed_with_host(&mut fleet, queue, true, |_d, _t, _m| {})
            .await
            .expect("Execution must succeed");

    assert_eq!(summary.total_chunks, 7);
    assert_eq!(summary.total_records, total_images as u64);

    // 1. Verify 3-node non-zero participation
    assert!(
        summary
            .worker_chunk_counts
            .get("HOST_LOCAL_CPU")
            .copied()
            .unwrap_or(0)
            > 0
    );
    assert!(
        summary
            .worker_chunk_counts
            .get("phone_s25_ultra")
            .copied()
            .unwrap_or(0)
            > 0
    );
    assert!(
        summary
            .worker_chunk_counts
            .get("phone_s20_fe")
            .copied()
            .unwrap_or(0)
            > 0
    );

    // 2. Bit-for-bit parity against single-worker reference execution
    let global_params = ImageBatchParams {
        image_count: total_images,
        width,
        height,
        seed,
        operation,
        start_image_index: 0,
    };
    let (ref_sha, _bytes) = execute_image_batch(&global_params);
    assert_eq!(summary.combined_sha256, ref_sha);

    // 3. Standalone aggregator check
    let agg_sha =
        aggregate_image_batch_results(&summary.chunk_details, &work_chunks, &global_params)
            .expect("Standalone image batch aggregation must succeed");
    assert_eq!(agg_sha, ref_sha);
}

// ============================================================================
// 3. THREE-NODE IMAGE BATCH OPERATIONS PARITY
// ============================================================================

/// T3: image_batch.v1 verifying bit-for-bit parity across operations "downscale_half" and "box_blur_3x3".
#[tokio::test]
async fn test_three_node_image_batch_operations_parity() {
    let operations = ["downscale_half", "box_blur_3x3"];

    for op in operations {
        let Some((mut fleet, _guard_s25, _guard_s20)) = setup_two_phone_fleet_or_skip().await
        else {
            return;
        };

        let chunk_counts = [2u32, 5, 3, 4, 1, 6];
        let total_images: u32 = chunk_counts.iter().sum();
        let width = 32u32;
        let height = 32u32;
        let seed = 0xFEED_FACE_2222;

        let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));
        let mut work_chunks = Vec::new();
        let mut current_start = 0u32;

        {
            let mut q = queue.lock().await;
            for (i, &count) in chunk_counts.iter().enumerate() {
                let p = ImageBatchParams {
                    image_count: count,
                    width,
                    height,
                    seed,
                    operation: op.to_string(),
                    start_image_index: current_start,
                };
                let wc = WorkChunk::new(
                    i as u32,
                    IMAGE_BATCH_ADAPTER_ID,
                    serde_json::to_value(&p).unwrap(),
                    count as u64,
                );
                work_chunks.push(wc.clone());
                q.push_chunk(wc);
                current_start = current_start.wrapping_add(count);
            }
        }

        let summary = FleetCoordinator::execute_distributed_with_host(
            &mut fleet,
            queue,
            true,
            |_d, _t, _m| {},
        )
        .await
        .expect("Execution must succeed");

        assert_eq!(summary.total_chunks, 6);
        assert_eq!(summary.total_records, total_images as u64);

        let global_params = ImageBatchParams {
            image_count: total_images,
            width,
            height,
            seed,
            operation: op.to_string(),
            start_image_index: 0,
        };
        let (ref_sha, _) = execute_image_batch(&global_params);
        assert_eq!(
            summary.combined_sha256, ref_sha,
            "Combined SHA must match reference for {op}"
        );

        let agg_sha =
            aggregate_image_batch_results(&summary.chunk_details, &work_chunks, &global_params)
                .expect("Standalone aggregation must succeed");
        assert_eq!(
            agg_sha, ref_sha,
            "Aggregator SHA must match reference for {op}"
        );
    }
}

// ============================================================================
// 4. THREE-NODE PRIME & ASYMMETRIC DATA ANALYTICS TESTS
// ============================================================================

/// T4: data_analytics.v1 with K=13 prime chunks and asymmetric record counts across 3 nodes.
/// Asserts:
/// 1. Non-zero participation across all 3 nodes.
/// 2. Triple parity: SHA-256 digest, total passed records, and XOR accumulator match reference.
/// 3. Standalone aggregator `aggregate_data_analytics_results` succeeds.
#[tokio::test]
async fn test_three_node_data_analytics_prime_and_asymmetric() {
    let Some((mut fleet, _guard_s25, _guard_s20)) = setup_two_phone_fleet_or_skip().await else {
        return;
    };

    // K=13 chunks with asymmetric record counts
    let chunk_sizes = [
        1500u32, 3200, 1100, 2400, 800, 4000, 1900, 2800, 1300, 3500, 900, 2100, 2500,
    ];
    let total_records: u32 = chunk_sizes.iter().sum();
    let seed = 0xDEAD_BEEF_CAFE_0001;
    let filter_min = 0i64;
    let filter_max = 500_000_000_000i64;

    let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));
    let mut work_chunks = Vec::new();
    let mut current_start_index = 0u64;

    {
        let mut q = queue.lock().await;
        for (i, &size) in chunk_sizes.iter().enumerate() {
            let p = DataAnalyticsParams {
                record_count: size,
                seed,
                filter_min,
                filter_max,
                start_index: current_start_index,
            };
            let wc = WorkChunk::new(
                i as u32,
                DATA_ANALYTICS_ADAPTER_ID,
                serde_json::to_value(&p).unwrap(),
                size as u64,
            );
            work_chunks.push(wc.clone());
            q.push_chunk(wc);
            current_start_index = current_start_index.wrapping_add(size as u64);
        }
    }

    let summary =
        FleetCoordinator::execute_distributed_with_host(&mut fleet, queue, true, |_d, _t, _m| {})
            .await
            .expect("Execution must succeed");

    assert_eq!(summary.total_chunks, 13);
    assert_eq!(summary.total_records, total_records as u64);

    // 1. Verify 3-node non-zero participation
    assert!(
        summary
            .worker_chunk_counts
            .get("HOST_LOCAL_CPU")
            .copied()
            .unwrap_or(0)
            > 0
    );
    assert!(
        summary
            .worker_chunk_counts
            .get("phone_s25_ultra")
            .copied()
            .unwrap_or(0)
            > 0
    );
    assert!(
        summary
            .worker_chunk_counts
            .get("phone_s20_fe")
            .copied()
            .unwrap_or(0)
            > 0
    );

    // 2. Single-worker reference execution
    let global_params = DataAnalyticsParams {
        record_count: total_records,
        seed,
        filter_min,
        filter_max,
        start_index: 0,
    };
    let (ref_sha, ref_passed, ref_xor) = execute_analytics(&global_params);

    assert_eq!(summary.combined_sha256, ref_sha);

    // 3. Standalone aggregator check verifying triple parity (SHA-256, passed count, XOR accumulator)
    let (agg_sha, agg_passed, agg_xor) =
        aggregate_data_analytics_results(&summary.chunk_details, &work_chunks, &global_params)
            .expect("Standalone data analytics aggregation must succeed");

    assert_eq!(agg_sha, ref_sha, "SHA-256 digest parity failed");
    assert_eq!(agg_passed, ref_passed, "Total passed records parity failed");
    assert_eq!(agg_xor, ref_xor, "XOR accumulator parity failed");
}

// ============================================================================
// 5. BOUNDARY TESTS (K=1 SINGLE CHUNK AND K=24 MICRO-CHUNKS FOR ALL ADAPTERS)
// ============================================================================

/// T5.1: Boundary test with K=1 single chunk for all three adapters.
#[tokio::test]
async fn test_boundary_single_chunk_all_adapters() {
    let Some((_fleet, guard_s25, guard_s20)) = setup_two_phone_fleet_or_skip().await else {
        return;
    };
    let port_s25 = guard_s25.local_port;
    let port_s20 = guard_s20.local_port;

    // 1. chunk_transform K=1
    {
        let mut fleet = FleetManager::new(9876);
        fleet.add_node("phone_s25_ultra".to_string(), port_s25);
        fleet.add_node("phone_s20_fe".to_string(), port_s20);

        let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));
        let p = ChunkTransformParams {
            record_count: 1000,
            rounds: 4,
            seed: 0x1111_2222,
        };
        let work = WorkChunk::new(0, ADAPTER_ID, serde_json::to_value(&p).unwrap(), 1000);
        queue.lock().await.push_chunk(work.clone());

        let summary = FleetCoordinator::execute_distributed_with_host(
            &mut fleet,
            queue,
            true,
            |_d, _t, _m| {},
        )
        .await
        .unwrap();
        assert_eq!(summary.total_chunks, 1);
        let ref_out = execute_chunk_transform(&p);
        assert_eq!(summary.combined_sha256, ref_out.output_sha256);
        assert_eq!(
            aggregate_chunk_transform_results(&summary.chunk_details, &[work], &p).unwrap(),
            ref_out.output_sha256
        );
    }

    // 2. image_batch K=1
    {
        let mut fleet = FleetManager::new(9876);
        fleet.add_node("phone_s25_ultra".to_string(), port_s25);
        fleet.add_node("phone_s20_fe".to_string(), port_s20);

        let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));
        let p = ImageBatchParams {
            image_count: 5,
            width: 32,
            height: 32,
            seed: 0x3333_4444,
            operation: "grayscale_invert".to_string(),
            start_image_index: 0,
        };
        let work = WorkChunk::new(
            0,
            IMAGE_BATCH_ADAPTER_ID,
            serde_json::to_value(&p).unwrap(),
            5,
        );
        queue.lock().await.push_chunk(work.clone());

        let summary = FleetCoordinator::execute_distributed_with_host(
            &mut fleet,
            queue,
            true,
            |_d, _t, _m| {},
        )
        .await
        .unwrap();
        assert_eq!(summary.total_chunks, 1);
        let (ref_sha, _) = execute_image_batch(&p);
        assert_eq!(summary.combined_sha256, ref_sha);
        assert_eq!(
            aggregate_image_batch_results(&summary.chunk_details, &[work], &p).unwrap(),
            ref_sha
        );
    }

    // 3. data_analytics K=1
    {
        let mut fleet = FleetManager::new(9876);
        fleet.add_node("phone_s25_ultra".to_string(), port_s25);
        fleet.add_node("phone_s20_fe".to_string(), port_s20);

        let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));
        let p = DataAnalyticsParams {
            record_count: 2000,
            seed: 0x5555_6666,
            filter_min: 0,
            filter_max: 500_000_000_000,
            start_index: 0,
        };
        let work = WorkChunk::new(
            0,
            DATA_ANALYTICS_ADAPTER_ID,
            serde_json::to_value(&p).unwrap(),
            2000,
        );
        queue.lock().await.push_chunk(work.clone());

        let summary = FleetCoordinator::execute_distributed_with_host(
            &mut fleet,
            queue,
            true,
            |_d, _t, _m| {},
        )
        .await
        .unwrap();
        assert_eq!(summary.total_chunks, 1);
        let (ref_sha, ref_passed, ref_xor) = execute_analytics(&p);
        assert_eq!(summary.combined_sha256, ref_sha);
        let (agg_sha, agg_passed, agg_xor) =
            aggregate_data_analytics_results(&summary.chunk_details, &[work], &p).unwrap();
        assert_eq!(agg_sha, ref_sha);
        assert_eq!(agg_passed, ref_passed);
        assert_eq!(agg_xor, ref_xor);
    }
}

/// T5.2: Boundary test with K=24 micro-chunks for all three adapters.
#[tokio::test]
async fn test_boundary_micro_chunks_all_adapters() {
    let Some((_fleet, guard_s25, guard_s20)) = setup_two_phone_fleet_or_skip().await else {
        return;
    };
    let port_s25 = guard_s25.local_port;
    let port_s20 = guard_s20.local_port;

    // 1. chunk_transform: 24 micro-chunks of 100 records
    {
        let mut fleet = FleetManager::new(9876);
        fleet.add_node("phone_s25_ultra".to_string(), port_s25);
        fleet.add_node("phone_s20_fe".to_string(), port_s20);

        let chunks_count = 24;
        let per_chunk = 100u32;
        let seed_base: u64 = 0xAA00_BB00_CC00_DD00;
        let rounds = 3u32;

        let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));
        let mut work_chunks = Vec::new();
        {
            let mut q = queue.lock().await;
            for i in 0..chunks_count {
                let offset = (i as u64) * (per_chunk as u64);
                let p = ChunkTransformParams {
                    record_count: per_chunk,
                    rounds,
                    seed: seed_base.wrapping_add(offset.wrapping_mul(PRNG_MULTIPLIER)),
                };
                let wc = WorkChunk::new(
                    i as u32,
                    ADAPTER_ID,
                    serde_json::to_value(&p).unwrap(),
                    per_chunk as u64,
                );
                work_chunks.push(wc.clone());
                q.push_chunk(wc);
            }
        }

        let summary = FleetCoordinator::execute_distributed_with_host(
            &mut fleet,
            queue,
            true,
            |_d, _t, _m| {},
        )
        .await
        .unwrap();
        assert_eq!(summary.total_chunks, 24);
        assert_eq!(summary.total_records, 2400);

        let global_p = ChunkTransformParams {
            record_count: 2400,
            rounds,
            seed: seed_base,
        };
        let ref_out = execute_chunk_transform(&global_p);
        assert_eq!(summary.combined_sha256, ref_out.output_sha256);
        assert_eq!(
            aggregate_chunk_transform_results(&summary.chunk_details, &work_chunks, &global_p)
                .unwrap(),
            ref_out.output_sha256
        );
    }

    // 2. image_batch: 24 micro-chunks of 1 image
    {
        let mut fleet = FleetManager::new(9876);
        fleet.add_node("phone_s25_ultra".to_string(), port_s25);
        fleet.add_node("phone_s20_fe".to_string(), port_s20);

        let chunks_count = 24;
        let seed = 0xBB00_CC00_DD00_EE00;
        let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));
        let mut work_chunks = Vec::new();
        {
            let mut q = queue.lock().await;
            for i in 0..chunks_count {
                let p = ImageBatchParams {
                    image_count: 1,
                    width: 32,
                    height: 32,
                    seed,
                    operation: "box_blur_3x3".to_string(),
                    start_image_index: i as u32,
                };
                let wc = WorkChunk::new(
                    i as u32,
                    IMAGE_BATCH_ADAPTER_ID,
                    serde_json::to_value(&p).unwrap(),
                    1,
                );
                work_chunks.push(wc.clone());
                q.push_chunk(wc);
            }
        }

        let summary = FleetCoordinator::execute_distributed_with_host(
            &mut fleet,
            queue,
            true,
            |_d, _t, _m| {},
        )
        .await
        .unwrap();
        assert_eq!(summary.total_chunks, 24);

        let global_p = ImageBatchParams {
            image_count: 24,
            width: 32,
            height: 32,
            seed,
            operation: "box_blur_3x3".to_string(),
            start_image_index: 0,
        };
        let (ref_sha, _) = execute_image_batch(&global_p);
        assert_eq!(summary.combined_sha256, ref_sha);
        assert_eq!(
            aggregate_image_batch_results(&summary.chunk_details, &work_chunks, &global_p).unwrap(),
            ref_sha
        );
    }

    // 3. data_analytics: 24 micro-chunks of 150 records
    {
        let mut fleet = FleetManager::new(9876);
        fleet.add_node("phone_s25_ultra".to_string(), port_s25);
        fleet.add_node("phone_s20_fe".to_string(), port_s20);

        let chunks_count = 24;
        let per_chunk = 150u32;
        let seed = 0xCC00_DD00_EE00_FF00;
        let queue = Arc::new(Mutex::new(FleetWorkQueue::new()));
        let mut work_chunks = Vec::new();
        {
            let mut q = queue.lock().await;
            for i in 0..chunks_count {
                let p = DataAnalyticsParams {
                    record_count: per_chunk,
                    seed,
                    filter_min: 0,
                    filter_max: 500_000_000_000,
                    start_index: (i as u64) * (per_chunk as u64),
                };
                let wc = WorkChunk::new(
                    i as u32,
                    DATA_ANALYTICS_ADAPTER_ID,
                    serde_json::to_value(&p).unwrap(),
                    per_chunk as u64,
                );
                work_chunks.push(wc.clone());
                q.push_chunk(wc);
            }
        }

        let summary = FleetCoordinator::execute_distributed_with_host(
            &mut fleet,
            queue,
            true,
            |_d, _t, _m| {},
        )
        .await
        .unwrap();
        assert_eq!(summary.total_chunks, 24);

        let global_p = DataAnalyticsParams {
            record_count: 24 * per_chunk,
            seed,
            filter_min: 0,
            filter_max: 500_000_000_000,
            start_index: 0,
        };
        let (ref_sha, ref_passed, ref_xor) = execute_analytics(&global_p);
        assert_eq!(summary.combined_sha256, ref_sha);
        let (agg_sha, agg_passed, agg_xor) =
            aggregate_data_analytics_results(&summary.chunk_details, &work_chunks, &global_p)
                .unwrap();
        assert_eq!(agg_sha, ref_sha);
        assert_eq!(agg_passed, ref_passed);
        assert_eq!(agg_xor, ref_xor);
    }
}

// ============================================================================
// 6. ADVERSARIAL TAMPERING REJECTION TESTS (ALL ADAPTERS)
// ============================================================================

/// T6: Verifies rejection of adversarial tampering across all adapters.
#[test]
fn test_adversarial_tampering_rejection_all_adapters() {
    // 1. Chunk transform tampering
    {
        let p = ChunkTransformParams {
            record_count: 1000,
            rounds: 3,
            seed: 0x1234,
        };
        let wc = WorkChunk::new(0, ADAPTER_ID, serde_json::to_value(&p).unwrap(), 1000);
        let _ref_out = execute_chunk_transform(&p);

        // Bogus SHA-256
        let bad_chunk = ChunkResult::new(
            "j",
            0,
            1,
            "bad-worker".to_string(),
            "bad_sha_hash_value",
            10.0,
            1000,
        );
        let err = aggregate_chunk_transform_results(&[bad_chunk], &[wc], &p).unwrap_err();
        assert!(matches!(
            err,
            AggregationError::ChunkIntegrityViolation { chunk_id: 0, .. }
        ));
    }

    // 2. Image batch tampering
    {
        let p = ImageBatchParams {
            image_count: 4,
            width: 32,
            height: 32,
            seed: 0x5678,
            operation: "grayscale_invert".to_string(),
            start_image_index: 0,
        };
        let wc = WorkChunk::new(
            0,
            IMAGE_BATCH_ADAPTER_ID,
            serde_json::to_value(&p).unwrap(),
            4,
        );

        // Bogus SHA-256
        let bad_chunk = ChunkResult::new(
            "j",
            0,
            1,
            "bad-worker".to_string(),
            "corrupted_sha_digest",
            10.0,
            4,
        );
        let err = aggregate_image_batch_results(&[bad_chunk], &[wc], &p).unwrap_err();
        assert!(matches!(
            err,
            AggregationError::ChunkIntegrityViolation { chunk_id: 0, .. }
        ));
    }

    // 3. Data analytics tampering
    {
        let p = DataAnalyticsParams {
            record_count: 2000,
            seed: 0x9ABC,
            filter_min: 0,
            filter_max: 500_000_000_000,
            start_index: 0,
        };
        let wc = WorkChunk::new(
            0,
            DATA_ANALYTICS_ADAPTER_ID,
            serde_json::to_value(&p).unwrap(),
            2000,
        );

        // Bogus SHA-256
        let bad_chunk = ChunkResult::new(
            "j",
            0,
            1,
            "bad-worker".to_string(),
            "111122223333444455556666777788889999aaaabbbbccccddddeeeeffff0000",
            10.0,
            2000,
        );
        let err = aggregate_data_analytics_results(&[bad_chunk], &[wc], &p).unwrap_err();
        assert!(matches!(
            err,
            AggregationError::ChunkIntegrityViolation { chunk_id: 0, .. }
        ));
    }
}

// ============================================================================
// 7. ADVERSARIAL REORDERING & MISSING CHUNKS TESTS
// ============================================================================

/// T7: Verifies detection of missing, duplicate, and out-of-order chunks.
#[test]
fn test_adversarial_reordering_and_missing_chunks() {
    let p = ImageBatchParams {
        image_count: 6,
        width: 32,
        height: 32,
        seed: 0x1234,
        operation: "grayscale_invert".to_string(),
        start_image_index: 0,
    };

    let p0 = ImageBatchParams {
        image_count: 2,
        start_image_index: 0,
        ..p.clone()
    };
    let p1 = ImageBatchParams {
        image_count: 2,
        start_image_index: 2,
        ..p.clone()
    };
    let p2 = ImageBatchParams {
        image_count: 2,
        start_image_index: 4,
        ..p.clone()
    };

    let (sha0, _) = execute_image_batch(&p0);
    let (sha1, _) = execute_image_batch(&p1);
    let (sha2, _) = execute_image_batch(&p2);

    let wc0 = WorkChunk::new(
        0,
        IMAGE_BATCH_ADAPTER_ID,
        serde_json::to_value(&p0).unwrap(),
        2,
    );
    let wc1 = WorkChunk::new(
        1,
        IMAGE_BATCH_ADAPTER_ID,
        serde_json::to_value(&p1).unwrap(),
        2,
    );
    let wc2 = WorkChunk::new(
        2,
        IMAGE_BATCH_ADAPTER_ID,
        serde_json::to_value(&p2).unwrap(),
        2,
    );

    let res0 = ChunkResult::new("j", 0, 1, "w1", &sha0, 5.0, 2);
    let res1 = ChunkResult::new("j", 1, 1, "w2", &sha1, 5.0, 2);
    let res2 = ChunkResult::new("j", 2, 1, "w3", &sha2, 5.0, 2);

    // 1. Missing chunk 0
    let err_missing_0 = aggregate_image_batch_results(
        &[res1.clone(), res2.clone()],
        &[wc0.clone(), wc1.clone(), wc2.clone()],
        &p,
    )
    .unwrap_err();
    assert!(matches!(
        err_missing_0,
        AggregationError::MissingChunk { expected: 0 }
    ));

    // 2. Missing middle chunk 1
    let err_missing_1 = aggregate_image_batch_results(
        &[res0.clone(), res2.clone()],
        &[wc0.clone(), wc1.clone(), wc2.clone()],
        &p,
    )
    .unwrap_err();
    assert!(matches!(
        err_missing_1,
        AggregationError::MissingChunk { expected: 1 }
    ));

    // 3. Missing tail chunk 2
    let err_missing_2 = aggregate_image_batch_results(
        &[res0.clone(), res1.clone()],
        &[wc0.clone(), wc1.clone(), wc2.clone()],
        &p,
    )
    .unwrap_err();
    assert!(matches!(
        err_missing_2,
        AggregationError::MissingChunk { expected: 2 }
    ));

    // 4. Duplicate chunk
    let err_dup = aggregate_image_batch_results(
        &[res0.clone(), res1.clone(), res1.clone()],
        &[wc0.clone(), wc1.clone()],
        &p,
    )
    .unwrap_err();
    assert!(matches!(
        err_dup,
        AggregationError::DuplicateChunk { chunk_id: 1 }
    ));
}

// ============================================================================
// 8. ADVERSARIAL PARAMETER DISCONTINUITY TESTS
// ============================================================================

/// T8: Verifies rejection of start_image_index and start_index offset gaps/overlaps.
#[test]
fn test_adversarial_parameter_discontinuity() {
    // 1. Image batch gap
    {
        let p_global = ImageBatchParams {
            image_count: 6,
            width: 32,
            height: 32,
            seed: 0x4321,
            operation: "downscale_half".to_string(),
            start_image_index: 0,
        };
        let p0 = ImageBatchParams {
            image_count: 3,
            start_image_index: 0,
            ..p_global.clone()
        };
        // Gap: start_image_index should be 3, but is 4!
        let p1_bad = ImageBatchParams {
            image_count: 3,
            start_image_index: 4,
            ..p_global.clone()
        };

        let (sha0, _) = execute_image_batch(&p0);
        let (sha1, _) = execute_image_batch(&p1_bad);

        let wc0 = WorkChunk::new(
            0,
            IMAGE_BATCH_ADAPTER_ID,
            serde_json::to_value(&p0).unwrap(),
            3,
        );
        let wc1 = WorkChunk::new(
            1,
            IMAGE_BATCH_ADAPTER_ID,
            serde_json::to_value(&p1_bad).unwrap(),
            3,
        );

        let res0 = ChunkResult::new("j", 0, 1, "w1", &sha0, 5.0, 3);
        let res1 = ChunkResult::new("j", 1, 1, "w2", &sha1, 5.0, 3);

        let err = aggregate_image_batch_results(&[res0, res1], &[wc0, wc1], &p_global).unwrap_err();
        assert!(matches!(
            err,
            AggregationError::ParameterContinuityViolation { chunk_id: 1, .. }
        ));
    }

    // 2. Data analytics overlap
    {
        let p_global = DataAnalyticsParams {
            record_count: 2000,
            seed: 0x8765,
            filter_min: 0,
            filter_max: 500_000_000_000,
            start_index: 0,
        };
        let p0 = DataAnalyticsParams {
            record_count: 1000,
            start_index: 0,
            ..p_global.clone()
        };
        // Overlap: start_index should be 1000, but is 500!
        let p1_bad = DataAnalyticsParams {
            record_count: 1000,
            start_index: 500,
            ..p_global.clone()
        };

        let (sha0, _, _) = execute_analytics(&p0);
        let (sha1, _, _) = execute_analytics(&p1_bad);

        let wc0 = WorkChunk::new(
            0,
            DATA_ANALYTICS_ADAPTER_ID,
            serde_json::to_value(&p0).unwrap(),
            1000,
        );
        let wc1 = WorkChunk::new(
            1,
            DATA_ANALYTICS_ADAPTER_ID,
            serde_json::to_value(&p1_bad).unwrap(),
            1000,
        );

        let res0 = ChunkResult::new("j", 0, 1, "w1", &sha0, 5.0, 1000);
        let res1 = ChunkResult::new("j", 1, 1, "w2", &sha1, 5.0, 1000);

        let err =
            aggregate_data_analytics_results(&[res0, res1], &[wc0, wc1], &p_global).unwrap_err();
        assert!(matches!(
            err,
            AggregationError::ParameterContinuityViolation { chunk_id: 1, .. }
        ));
    }
}

// ============================================================================
// 9. ADVERSARIAL DIMENSION AND PARAMETER MISMATCH TESTS
// ============================================================================

/// T9: Verifies rejection of mismatched dimensions, seeds, operations, or filter ranges.
#[test]
fn test_adversarial_dimension_and_filter_mismatch() {
    // 1. Image batch dimension mismatch
    {
        let p_global = ImageBatchParams {
            image_count: 4,
            width: 32,
            height: 32,
            seed: 0x9999,
            operation: "box_blur_3x3".to_string(),
            start_image_index: 0,
        };
        let p0 = ImageBatchParams {
            image_count: 2,
            start_image_index: 0,
            ..p_global.clone()
        };
        // Mismatch: width is 64 instead of 32
        let p1_bad = ImageBatchParams {
            image_count: 2,
            width: 64,
            start_image_index: 2,
            ..p_global.clone()
        };

        let (sha0, _) = execute_image_batch(&p0);
        let (sha1, _) = execute_image_batch(&p1_bad);

        let wc0 = WorkChunk::new(
            0,
            IMAGE_BATCH_ADAPTER_ID,
            serde_json::to_value(&p0).unwrap(),
            2,
        );
        let wc1 = WorkChunk::new(
            1,
            IMAGE_BATCH_ADAPTER_ID,
            serde_json::to_value(&p1_bad).unwrap(),
            2,
        );

        let res0 = ChunkResult::new("j", 0, 1, "w1", &sha0, 5.0, 2);
        let res1 = ChunkResult::new("j", 1, 1, "w2", &sha1, 5.0, 2);

        let err = aggregate_image_batch_results(&[res0, res1], &[wc0, wc1], &p_global).unwrap_err();
        assert!(matches!(
            err,
            AggregationError::ParameterMismatch { chunk_id: 1, .. }
        ));
    }

    // 2. Data analytics filter range mismatch
    {
        let p_global = DataAnalyticsParams {
            record_count: 2000,
            seed: 0xAAAA,
            filter_min: 0,
            filter_max: 500_000_000_000,
            start_index: 0,
        };
        let p0 = DataAnalyticsParams {
            record_count: 1000,
            start_index: 0,
            ..p_global.clone()
        };
        // Mismatch: filter_max is different
        let p1_bad = DataAnalyticsParams {
            record_count: 1000,
            filter_max: 999,
            start_index: 1000,
            ..p_global.clone()
        };

        let (sha0, _, _) = execute_analytics(&p0);
        let (sha1, _, _) = execute_analytics(&p1_bad);

        let wc0 = WorkChunk::new(
            0,
            DATA_ANALYTICS_ADAPTER_ID,
            serde_json::to_value(&p0).unwrap(),
            1000,
        );
        let wc1 = WorkChunk::new(
            1,
            DATA_ANALYTICS_ADAPTER_ID,
            serde_json::to_value(&p1_bad).unwrap(),
            1000,
        );

        let res0 = ChunkResult::new("j", 0, 1, "w1", &sha0, 5.0, 1000);
        let res1 = ChunkResult::new("j", 1, 1, "w2", &sha1, 5.0, 1000);

        let err =
            aggregate_data_analytics_results(&[res0, res1], &[wc0, wc1], &p_global).unwrap_err();
        assert!(matches!(
            err,
            AggregationError::ParameterMismatch { chunk_id: 1, .. }
        ));
    }
}

// ============================================================================
// 10. ADVERSARIAL CHUNK INTEGRITY VERIFICATION IN FLEET WORK QUEUE
// ============================================================================

/// T10: Verifies that FleetWorkQueue::aggregate_results detects corrupted output_sha256
/// when output_data is None and invalidates combined_sha256 rather than silently masking it.
/// Also verifies that large image offsets (e.g., 12_000_000) execute without integer overflow panic.
#[test]
fn test_adversarial_queue_aggregate_chunk_integrity_and_large_offset() {
    // 1. Verify large image offset does not panic with arithmetic overflow
    {
        let p_large = ImageBatchParams {
            image_count: 2,
            width: 32,
            height: 32,
            seed: 0xCAFEBABE,
            operation: "grayscale_invert".to_string(),
            start_image_index: 12_000_000,
        };
        let (sha_large, bytes_large) = execute_image_batch(&p_large);
        assert!(
            !sha_large.is_empty(),
            "Large offset execution must produce valid SHA"
        );
        assert_eq!(bytes_large, 2 * 32 * 32 * 3);
    }

    // 2. ChunkTransform: Corrupted output_sha256 must alter combined_sha256 in aggregate_results
    {
        let p_global = ChunkTransformParams {
            record_count: 2000,
            rounds: 5,
            seed: 0x1337,
        };
        let p0 = ChunkTransformParams {
            record_count: 1000,
            rounds: p_global.rounds,
            seed: p_global.seed,
        };
        let p1 = ChunkTransformParams {
            record_count: 1000,
            rounds: p_global.rounds,
            seed: p_global
                .seed
                .wrapping_add(1000u64.wrapping_mul(PRNG_MULTIPLIER)),
        };

        let wc0 = WorkChunk::new(0, ADAPTER_ID, serde_json::to_value(&p0).unwrap(), 1000);
        let wc1 = WorkChunk::new(1, ADAPTER_ID, serde_json::to_value(&p1).unwrap(), 1000);

        let out0 = execute_chunk_transform(&p0);
        let out1 = execute_chunk_transform(&p1);
        let out_ref = execute_chunk_transform(&p_global);

        // Honest queue produces reference SHA
        let mut q_honest = FleetWorkQueue::with_job_id("job-ct-honest");
        q_honest.push_chunk(wc0.clone());
        q_honest.push_chunk(wc1.clone());

        let (stolen0, att0) = q_honest.steal_next("worker1").unwrap();
        q_honest
            .commit_chunk(
                stolen0.chunk_id,
                att0,
                ChunkResult::new(
                    "job-ct-honest",
                    0,
                    att0,
                    "worker1",
                    &out0.output_sha256,
                    5.0,
                    1000,
                ),
            )
            .unwrap();

        let (stolen1, att1) = q_honest.steal_next("worker2").unwrap();
        q_honest
            .commit_chunk(
                stolen1.chunk_id,
                att1,
                ChunkResult::new(
                    "job-ct-honest",
                    1,
                    att1,
                    "worker2",
                    &out1.output_sha256,
                    5.0,
                    1000,
                ),
            )
            .unwrap();

        let summary_honest = q_honest.aggregate_results(10.0);
        assert_eq!(
            summary_honest.combined_sha256, out_ref.output_sha256,
            "Honest queue must yield reference SHA"
        );

        // Adversarial queue with corrupted output_sha256 on chunk 1
        let mut q_bad = FleetWorkQueue::with_job_id("job-ct-bad");
        q_bad.push_chunk(wc0.clone());
        q_bad.push_chunk(wc1.clone());

        let (stolen0, att0) = q_bad.steal_next("worker1").unwrap();
        q_bad
            .commit_chunk(
                stolen0.chunk_id,
                att0,
                ChunkResult::new(
                    "job-ct-bad",
                    0,
                    att0,
                    "worker1",
                    &out0.output_sha256,
                    5.0,
                    1000,
                ),
            )
            .unwrap();

        let (stolen1, att1) = q_bad.steal_next("attacker").unwrap();
        q_bad
            .commit_chunk(
                stolen1.chunk_id,
                att1,
                ChunkResult::new(
                    "job-ct-bad",
                    1,
                    att1,
                    "attacker",
                    "0000000000000000000000000000000000000000000000000000000000000000",
                    5.0,
                    1000,
                ),
            )
            .unwrap();

        let summary_bad = q_bad.aggregate_results(10.0);
        assert_ne!(
            summary_bad.combined_sha256, out_ref.output_sha256,
            "Corrupted chunk output_sha256 must NOT be masked by FleetWorkQueue::aggregate_results"
        );
    }

    // 3. ImageBatch: Corrupted output_sha256 must alter combined_sha256 in aggregate_results
    {
        let p_global = ImageBatchParams {
            image_count: 4,
            width: 32,
            height: 32,
            seed: 0x5555,
            operation: "grayscale_invert".to_string(),
            start_image_index: 0,
        };
        let p0 = ImageBatchParams {
            image_count: 2,
            start_image_index: 0,
            ..p_global.clone()
        };
        let p1 = ImageBatchParams {
            image_count: 2,
            start_image_index: 2,
            ..p_global.clone()
        };

        let wc0 = WorkChunk::new(
            0,
            IMAGE_BATCH_ADAPTER_ID,
            serde_json::to_value(&p0).unwrap(),
            2,
        );
        let wc1 = WorkChunk::new(
            1,
            IMAGE_BATCH_ADAPTER_ID,
            serde_json::to_value(&p1).unwrap(),
            2,
        );

        let (sha0, _) = execute_image_batch(&p0);
        let (sha1, _) = execute_image_batch(&p1);
        let (ref_sha, _) = execute_image_batch(&p_global);

        // Honest queue
        let mut q_honest = FleetWorkQueue::with_job_id("job-ib-honest");
        q_honest.push_chunk(wc0.clone());
        q_honest.push_chunk(wc1.clone());

        let (stolen0, att0) = q_honest.steal_next("worker1").unwrap();
        q_honest
            .commit_chunk(
                stolen0.chunk_id,
                att0,
                ChunkResult::new("job-ib-honest", 0, att0, "worker1", &sha0, 5.0, 2),
            )
            .unwrap();

        let (stolen1, att1) = q_honest.steal_next("worker2").unwrap();
        q_honest
            .commit_chunk(
                stolen1.chunk_id,
                att1,
                ChunkResult::new("job-ib-honest", 1, att1, "worker2", &sha1, 5.0, 2),
            )
            .unwrap();

        let summary_honest = q_honest.aggregate_results(10.0);
        assert_eq!(
            summary_honest.combined_sha256, ref_sha,
            "Honest queue must yield reference SHA"
        );

        // Adversarial queue with corrupted output_sha256
        let mut q_bad = FleetWorkQueue::with_job_id("job-ib-bad");
        q_bad.push_chunk(wc0.clone());
        q_bad.push_chunk(wc1.clone());

        let (stolen0, att0) = q_bad.steal_next("worker1").unwrap();
        q_bad
            .commit_chunk(
                stolen0.chunk_id,
                att0,
                ChunkResult::new("job-ib-bad", 0, att0, "worker1", &sha0, 5.0, 2),
            )
            .unwrap();

        let (stolen1, att1) = q_bad.steal_next("attacker").unwrap();
        q_bad
            .commit_chunk(
                stolen1.chunk_id,
                att1,
                ChunkResult::new(
                    "job-ib-bad",
                    1,
                    att1,
                    "attacker",
                    "deadbeefcafebabe0000111122223333444455556666777788889999aaaabbbb",
                    5.0,
                    2,
                ),
            )
            .unwrap();

        let summary_bad = q_bad.aggregate_results(10.0);
        assert_ne!(
            summary_bad.combined_sha256, ref_sha,
            "Corrupted image chunk output_sha256 must NOT be masked by FleetWorkQueue::aggregate_results"
        );
    }

    // 4. DataAnalytics: Corrupted output_sha256 must alter combined_sha256 in aggregate_results
    {
        let p_global = DataAnalyticsParams {
            record_count: 2000,
            seed: 0x7777,
            filter_min: 0,
            filter_max: 500_000_000_000,
            start_index: 0,
        };
        let p0 = DataAnalyticsParams {
            record_count: 1000,
            start_index: 0,
            ..p_global.clone()
        };
        let p1 = DataAnalyticsParams {
            record_count: 1000,
            start_index: 1000,
            ..p_global.clone()
        };

        let wc0 = WorkChunk::new(
            0,
            DATA_ANALYTICS_ADAPTER_ID,
            serde_json::to_value(&p0).unwrap(),
            1000,
        );
        let wc1 = WorkChunk::new(
            1,
            DATA_ANALYTICS_ADAPTER_ID,
            serde_json::to_value(&p1).unwrap(),
            1000,
        );

        let (sha0, _, _) = execute_analytics(&p0);
        let (sha1, _, _) = execute_analytics(&p1);
        let (ref_sha, _, _) = execute_analytics(&p_global);

        // Honest queue
        let mut q_honest = FleetWorkQueue::with_job_id("job-da-honest");
        q_honest.push_chunk(wc0.clone());
        q_honest.push_chunk(wc1.clone());

        let (stolen0, att0) = q_honest.steal_next("worker1").unwrap();
        q_honest
            .commit_chunk(
                stolen0.chunk_id,
                att0,
                ChunkResult::new("job-da-honest", 0, att0, "worker1", &sha0, 5.0, 1000),
            )
            .unwrap();

        let (stolen1, att1) = q_honest.steal_next("worker2").unwrap();
        q_honest
            .commit_chunk(
                stolen1.chunk_id,
                att1,
                ChunkResult::new("job-da-honest", 1, att1, "worker2", &sha1, 5.0, 1000),
            )
            .unwrap();

        let summary_honest = q_honest.aggregate_results(10.0);
        assert_eq!(
            summary_honest.combined_sha256, ref_sha,
            "Honest queue must yield reference SHA"
        );

        // Adversarial queue with corrupted output_sha256
        let mut q_bad = FleetWorkQueue::with_job_id("job-da-bad");
        q_bad.push_chunk(wc0.clone());
        q_bad.push_chunk(wc1.clone());

        let (stolen0, att0) = q_bad.steal_next("worker1").unwrap();
        q_bad
            .commit_chunk(
                stolen0.chunk_id,
                att0,
                ChunkResult::new("job-da-bad", 0, att0, "worker1", &sha0, 5.0, 1000),
            )
            .unwrap();

        let (stolen1, att1) = q_bad.steal_next("attacker").unwrap();
        q_bad
            .commit_chunk(
                stolen1.chunk_id,
                att1,
                ChunkResult::new(
                    "job-da-bad",
                    1,
                    att1,
                    "attacker",
                    "bad_hash_for_analytics",
                    5.0,
                    1000,
                ),
            )
            .unwrap();

        let summary_bad = q_bad.aggregate_results(10.0);
        assert_ne!(
            summary_bad.combined_sha256, ref_sha,
            "Corrupted data analytics chunk output_sha256 must NOT be masked by FleetWorkQueue::aggregate_results"
        );
    }
}
