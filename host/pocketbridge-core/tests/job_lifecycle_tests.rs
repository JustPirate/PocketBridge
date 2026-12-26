use pocketbridge_core::{ChunkTransformParams, JobState, LocalExecutor, RemoteJobClient};

mod common;

#[test]
fn test_local_chunk_transform_deterministic() {
    let params = ChunkTransformParams {
        record_count: 10_000,
        rounds: 10,
        seed: 0xDEADBEEFCAFEBABE,
    };

    let out1 = LocalExecutor::run_transform(&params);
    let out2 = LocalExecutor::run_transform(&params);

    assert_eq!(out1.output_sha256, out2.output_sha256);
    assert_eq!(out1.records_processed, 10_000);
    assert_eq!(out1.output_size_bytes, 80_000);
    assert!(!out1.output_sha256.is_empty());
}

#[tokio::test]
async fn test_worker_job_lifecycle() {
    let Some(serial) = common::require_device().await else {
        return;
    };

    let Some((_guard, mut client_stream)) =
        common::connect_phone_worker_or_skip(&serial, 9876).await
    else {
        return;
    };

    let params = ChunkTransformParams {
        record_count: 5_000,
        rounds: 5,
        seed: 0x9988776655443322,
    };

    let local_ref = LocalExecutor::run_transform(&params);

    let mut progress_count = 0;
    let res = RemoteJobClient::execute_remote_job(
        &mut client_stream,
        &params,
        Some(&local_ref),
        |_fraction, _msg| {
            progress_count += 1;
        },
    )
    .await
    .expect("execute remote job");

    assert_eq!(res.state, JobState::Succeeded);
    assert!(res.outputs_match);
    assert_eq!(res.local_sha256, res.remote_sha256);
    assert!(res.speedup.is_some());
    assert!(progress_count >= 2);
}
