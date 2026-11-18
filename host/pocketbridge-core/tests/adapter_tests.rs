use pocketbridge_core::{
    AdapterRegistry, ChunkTransformParams, DataAnalyticsParams, ImageBatchParams, ADAPTER_ID,
    DATA_ANALYTICS_ADAPTER_ID, IMAGE_BATCH_ADAPTER_ID,
};

#[test]
fn test_adapter_registry_discovery() {
    // 1. Out of the box (Option 2 micro-kernel): built-in hardware calibration adapter is immediately ready
    let default_reg = AdapterRegistry::default();
    assert!(default_reg.get(ADAPTER_ID).is_some());
    assert!(default_reg
        .list_adapters()
        .iter()
        .any(|(id, _)| *id == ADAPTER_ID));

    // 2. Full standard suite with decoupled image and analytics adapters
    let full_reg = AdapterRegistry::with_all_standard();
    let list = full_reg.list_adapters();
    assert!(list.len() >= 3);
    assert!(full_reg.get(ADAPTER_ID).is_some());
    assert!(full_reg.get(IMAGE_BATCH_ADAPTER_ID).is_some());
    assert!(full_reg.get(DATA_ANALYTICS_ADAPTER_ID).is_some());
}

#[test]
fn test_chunk_transform_adapter_execution() {
    let registry = AdapterRegistry::default();
    let params = serde_json::to_value(ChunkTransformParams {
        record_count: 5_000,
        rounds: 10,
        seed: 0x123456789,
    })
    .unwrap();

    let res = registry.execute_local(ADAPTER_ID, &params).unwrap();
    assert_eq!(res.status, "succeeded");
    assert_eq!(res.output_sha256.len(), 64);
    assert_eq!(res.bytes_processed, 5_000 * 8);
}

#[test]
fn test_image_batch_adapter_operations() {
    let registry = AdapterRegistry::with_all_standard();

    for op in ["grayscale_invert", "box_blur_3x3", "downscale_half"] {
        let params = serde_json::to_value(ImageBatchParams {
            image_count: 4,
            width: 64,
            height: 64,
            seed: 0xFEEDFACE,
            operation: op.to_string(),
            start_image_index: 0,
        })
        .unwrap();

        let res = registry
            .execute_local(IMAGE_BATCH_ADAPTER_ID, &params)
            .unwrap();
        assert_eq!(res.status, "succeeded");
        assert_eq!(res.output_sha256.len(), 64);
        assert!(res.bytes_processed > 0);
    }
}

#[test]
fn test_data_analytics_adapter_filtering() {
    let registry = AdapterRegistry::with_all_standard();
    let params = serde_json::to_value(DataAnalyticsParams {
        record_count: 10_000,
        seed: 0x987654321,
        filter_min: 0,
        filter_max: i64::MAX,
        start_index: 0,
    })
    .unwrap();

    let res = registry
        .execute_local(DATA_ANALYTICS_ADAPTER_ID, &params)
        .unwrap();
    assert_eq!(res.status, "succeeded");
    assert_eq!(res.output_sha256.len(), 64);
    assert!(res.bytes_processed > 0);
}

mod common;

#[tokio::test]
async fn test_image_batch_remote_lifecycle() {
    use pocketbridge_core::{
        JobState, RemoteJobClient,
    };

    let Some(serial) = common::require_device().await else {
        return;
    };

    let Some((_guard, mut client_stream)) = common::connect_phone_worker_or_skip(&serial, 9876).await else {
        return;
    };

    let params = serde_json::to_value(ImageBatchParams {
        image_count: 4,
        width: 32,
        height: 32,
        seed: 0x9999,
        operation: "grayscale_invert".to_string(),
        start_image_index: 0,
    })
    .unwrap();

    let registry = AdapterRegistry::with_all_standard();
    let local_res = registry
        .execute_local(IMAGE_BATCH_ADAPTER_ID, &params)
        .unwrap();

    let result = RemoteJobClient::execute_generic_adapter_job(
        &mut client_stream,
        IMAGE_BATCH_ADAPTER_ID,
        &params,
        Some(&local_res.output_sha256),
        Some(local_res.duration_ms),
        |_frac, _msg| {},
    )
    .await
    .expect("execute generic adapter job");

    assert_eq!(result.state, JobState::Succeeded);
    assert!(result.outputs_match);
    assert_eq!(
        result.remote_sha256.as_deref(),
        Some(local_res.output_sha256.as_str())
    );
}

#[tokio::test]
async fn test_data_analytics_remote_lifecycle() {
    use pocketbridge_core::{
        JobState, RemoteJobClient,
    };

    let Some(serial) = common::require_device().await else {
        return;
    };

    let Some((_guard, mut client_stream)) = common::connect_phone_worker_or_skip(&serial, 9876).await else {
        return;
    };

    let params = serde_json::to_value(DataAnalyticsParams {
        record_count: 5_000,
        seed: 0x5555,
        filter_min: 0,
        filter_max: i64::MAX,
        start_index: 0,
    })
    .unwrap();

    let registry = AdapterRegistry::with_all_standard();
    let local_res = registry
        .execute_local(DATA_ANALYTICS_ADAPTER_ID, &params)
        .unwrap();

    let result = RemoteJobClient::execute_generic_adapter_job(
        &mut client_stream,
        DATA_ANALYTICS_ADAPTER_ID,
        &params,
        Some(&local_res.output_sha256),
        Some(local_res.duration_ms),
        |_frac, _msg| {},
    )
    .await
    .expect("execute generic adapter job");

    assert_eq!(result.state, JobState::Succeeded);
    assert!(result.outputs_match);
    assert_eq!(
        result.remote_sha256.as_deref(),
        Some(local_res.output_sha256.as_str())
    );
}

#[tokio::test]
async fn test_remote_job_cancellable_sends_cancel_envelope() {
    use pocketbridge_core::{
        JobState, RemoteJobClient,
    };

    let Some(serial) = common::require_device().await else {
        return;
    };

    let Some((_guard, mut client_stream)) = common::connect_phone_worker_or_skip(&serial, 9876).await else {
        return;
    };

    let (cancel_tx, mut cancel_rx) = tokio::sync::oneshot::channel::<()>();

    let params = serde_json::json!({
        "record_count": 1000,
        "seed": 0x1234,
        "rounds": 10
    });

    tokio::spawn(async move {
        tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
        let _ = cancel_tx.send(());
    });

    let result = RemoteJobClient::execute_generic_adapter_job_cancellable(
        &mut client_stream,
        "chunk_transform.v1",
        &params,
        None,
        None,
        |_frac, _msg| {},
        Some(&mut cancel_rx),
    )
    .await
    .expect("execute generic adapter job cancellable");

    assert_eq!(result.state, JobState::Cancelled);
    assert_eq!(
        result.error_message.as_deref(),
        Some("Job cancelled by operator (Ctrl+C)")
    );
}
