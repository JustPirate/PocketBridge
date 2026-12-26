use std::time::Instant;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite};
use tracing::{debug, info};
use uuid::Uuid;

use super::state::{JobExecutionResult, JobState};
use crate::adapter::{ChunkTransformParams, TransformOutput, ADAPTER_ID};
use crate::error::PocketBridgeError;
use crate::protocol::{
    current_unix_ms, read_envelope, write_envelope, Envelope, JobAcceptedPayload, JobLimits,
    JobProgressPayload, JobRejectedPayload, JobRequirements, MessageKind, ResultChunkPayload,
    ResultManifestPayload, SubmitJobPayload,
};

/// Result verification strategy used by `RemoteJobClient` and `WorkloadAdapter`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerificationMode {
    /// Output SHA-256 from worker must match host local SHA-256 bit-for-bit.
    #[default]
    BitExact,
    /// Cross-architecture / non-deterministic verification:
    /// validates `status == "succeeded"`, valid 64-char hex `output_sha256`,
    /// `records_processed > 0`, non-empty structural metadata object, and
    /// matching SHA-256 for any returned `RESULT_CHUNK` bytes.
    SemanticStructural,
}

/// Full remote job output including assembled `RESULT_CHUNK` bytes and manifest metadata.
#[derive(Debug, Clone)]
pub struct RemoteJobOutput {
    pub execution: JobExecutionResult,
    pub manifest: ResultManifestPayload,
    pub output_bytes: Vec<u8>,
}

pub struct RemoteJobClient;

impl RemoteJobClient {
    /// Validate a `ResultManifestPayload` and optional assembled `RESULT_CHUNK` bytes
    /// under the specified `VerificationMode`.
    pub fn verify_manifest(
        mode: VerificationMode,
        local_sha256: Option<&str>,
        manifest: &ResultManifestPayload,
        assembled_chunks: &[u8],
    ) -> Result<(), String> {
        if !assembled_chunks.is_empty() {
            let mut hasher = Sha256::new();
            hasher.update(assembled_chunks);
            let actual_sha = format!("{:x}", hasher.finalize());
            if !actual_sha.eq_ignore_ascii_case(&manifest.output_sha256) {
                return Err(format!(
                    "RESULT_CHUNK SHA-256 mismatch: expected {}, got {}",
                    manifest.output_sha256, actual_sha
                ));
            }
            if manifest.output_size_bytes > 0
                && assembled_chunks.len() != manifest.output_size_bytes
            {
                return Err(format!(
                    "RESULT_CHUNK size mismatch: manifest declares {} bytes, received {} bytes",
                    manifest.output_size_bytes,
                    assembled_chunks.len()
                ));
            }
        }

        if manifest.status != "succeeded" {
            return Err(format!(
                "Worker reported non-succeeded status '{}'",
                manifest.status
            ));
        }

        match mode {
            VerificationMode::BitExact => {
                if let Some(local) = local_sha256 {
                    if !local.eq_ignore_ascii_case(&manifest.output_sha256) {
                        return Err(
                            "Output SHA-256 verification mismatch between host and worker".into(),
                        );
                    }
                }
                Ok(())
            }
            VerificationMode::SemanticStructural => {
                let sha = manifest.output_sha256.trim();
                if sha.len() != 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
                    return Err(format!(
                        "SemanticStructural verification failed: invalid 64-char hex output_sha256 '{}'",
                        manifest.output_sha256
                    ));
                }
                if manifest.records_processed == 0 {
                    return Err(
                        "SemanticStructural verification failed: records_processed must be > 0"
                            .into(),
                    );
                }
                match &manifest.metadata {
                    serde_json::Value::Object(map) if !map.is_empty() => {}
                    _ => {
                        return Err(
                            "SemanticStructural verification failed: non-empty structural metadata object required"
                                .into(),
                        );
                    }
                }
                Ok(())
            }
        }
    }

    /// Submit and execute a chunk_transform job on the remote Android worker.
    pub async fn execute_remote_job<S, F>(
        stream: &mut S,
        params: &ChunkTransformParams,
        local_ref: Option<&TransformOutput>,
        progress: F,
    ) -> Result<JobExecutionResult, PocketBridgeError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
        F: FnMut(f32, &str),
    {
        let params_val = serde_json::to_value(params)?;
        Self::execute_generic_adapter_job(
            stream,
            ADAPTER_ID,
            &params_val,
            local_ref.map(|l| l.output_sha256.as_str()),
            local_ref.map(|l| l.duration_ms),
            progress,
        )
        .await
    }

    /// Submit and execute any registered workload adapter job on the remote Android worker.
    pub async fn execute_generic_adapter_job<S, F>(
        stream: &mut S,
        adapter_id: &str,
        params: &serde_json::Value,
        local_sha256: Option<&str>,
        local_duration_ms: Option<f64>,
        progress: F,
    ) -> Result<JobExecutionResult, PocketBridgeError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
        F: FnMut(f32, &str),
    {
        Self::execute_generic_adapter_job_cancellable_with_mode(
            stream,
            adapter_id,
            params,
            local_sha256,
            local_duration_ms,
            VerificationMode::BitExact,
            progress,
            None,
        )
        .await
    }

    /// Submit and execute any registered workload adapter job with explicit `VerificationMode`.
    pub async fn execute_generic_adapter_job_with_mode<S, F>(
        stream: &mut S,
        adapter_id: &str,
        params: &serde_json::Value,
        local_sha256: Option<&str>,
        local_duration_ms: Option<f64>,
        verification_mode: VerificationMode,
        progress: F,
    ) -> Result<JobExecutionResult, PocketBridgeError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
        F: FnMut(f32, &str),
    {
        Self::execute_generic_adapter_job_cancellable_with_mode(
            stream,
            adapter_id,
            params,
            local_sha256,
            local_duration_ms,
            verification_mode,
            progress,
            None,
        )
        .await
    }

    /// Submit and execute any registered workload adapter job with optional cancellation receiver.
    pub async fn execute_generic_adapter_job_cancellable<S, F>(
        stream: &mut S,
        adapter_id: &str,
        params: &serde_json::Value,
        local_sha256: Option<&str>,
        local_duration_ms: Option<f64>,
        progress: F,
        cancel_rx: Option<&mut tokio::sync::oneshot::Receiver<()>>,
    ) -> Result<JobExecutionResult, PocketBridgeError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
        F: FnMut(f32, &str),
    {
        Self::execute_generic_adapter_job_cancellable_with_mode(
            stream,
            adapter_id,
            params,
            local_sha256,
            local_duration_ms,
            VerificationMode::BitExact,
            progress,
            cancel_rx,
        )
        .await
    }

    /// Submit and execute any registered workload adapter job with explicit `VerificationMode` and cancellation.
    #[allow(clippy::too_many_arguments)]
    pub async fn execute_generic_adapter_job_cancellable_with_mode<S, F>(
        stream: &mut S,
        adapter_id: &str,
        params: &serde_json::Value,
        local_sha256: Option<&str>,
        local_duration_ms: Option<f64>,
        verification_mode: VerificationMode,
        progress: F,
        cancel_rx: Option<&mut tokio::sync::oneshot::Receiver<()>>,
    ) -> Result<JobExecutionResult, PocketBridgeError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
        F: FnMut(f32, &str),
    {
        let out = Self::execute_generic_adapter_job_full(
            stream,
            adapter_id,
            params,
            local_sha256,
            local_duration_ms,
            verification_mode,
            progress,
            cancel_rx,
        )
        .await?;
        Ok(out.execution)
    }

    /// Submit and execute a remote job returning full manifest metadata and assembled `RESULT_CHUNK` bytes.
    #[allow(clippy::too_many_arguments)]
    pub async fn execute_generic_adapter_job_full<S, F>(
        stream: &mut S,
        adapter_id: &str,
        params: &serde_json::Value,
        local_sha256: Option<&str>,
        local_duration_ms: Option<f64>,
        verification_mode: VerificationMode,
        mut progress: F,
        mut cancel_rx: Option<&mut tokio::sync::oneshot::Receiver<()>>,
    ) -> Result<RemoteJobOutput, PocketBridgeError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
        F: FnMut(f32, &str),
    {
        let job_id = Uuid::new_v4().to_string();
        info!("Submitting job {job_id} ({adapter_id}) to worker");

        let t_total_start = Instant::now();

        let submit_payload = SubmitJobPayload {
            job_id: job_id.clone(),
            adapter_id: adapter_id.to_string(),
            input_parameters: params.clone(),
            requirements: JobRequirements {
                architecture: Some("aarch64".into()),
                min_memory_bytes: 16 * 1024 * 1024,
                max_wall_time_ms: 60_000,
            },
            limits: JobLimits {
                max_input_bytes: 50 * 1024 * 1024,
                max_output_bytes: 50 * 1024 * 1024,
                network_access: false,
            },
            deadline_unix_ms: current_unix_ms() + 60_000,
            idempotent: true,
            priority: 1,
        };

        let submit_env = Envelope::submit_job(submit_payload);
        let t_upload_start = Instant::now();
        write_envelope(stream, &submit_env).await?;
        let upload_duration_ms = t_upload_start.elapsed().as_secs_f64() * 1000.0;

        progress(0.05, "Job submitted. Awaiting worker acceptance...");

        let empty_manifest = |status: &str| ResultManifestPayload {
            job_id: job_id.clone(),
            adapter_id: adapter_id.to_string(),
            status: status.to_string(),
            output_size_bytes: 0,
            output_sha256: String::new(),
            compute_duration_ms: 0,
            records_processed: 0,
            metadata: serde_json::Value::Null,
        };

        let accept_env = tokio::select! {
            env_res = read_envelope(stream) => env_res?,
            _ = async {
                if let Some(ref mut rx) = cancel_rx {
                    let _ = rx.await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {
                info!("Cancellation received before worker acceptance. Sending CancelJob.");
                let cancel_env = Envelope::cancel_job(&job_id, "Operator interrupted execution (Ctrl+C)");
                let _ = write_envelope(stream, &cancel_env).await;
                return Ok(RemoteJobOutput {
                    execution: JobExecutionResult {
                        job_id: job_id.clone(),
                        adapter_id: adapter_id.to_string(),
                        state: JobState::Cancelled,
                        local_duration_ms,
                        remote_upload_ms: Some(upload_duration_ms),
                        remote_compute_ms: None,
                        remote_download_ms: None,
                        remote_total_ms: Some(t_total_start.elapsed().as_secs_f64() * 1000.0),
                        speedup: None,
                        local_sha256: local_sha256.map(|s| s.to_string()),
                        remote_sha256: None,
                        outputs_match: false,
                        records_processed: 0,
                        output_size_bytes: None,
                        error_message: Some("Job cancelled by operator (Ctrl+C)".into()),
                    },
                    manifest: empty_manifest("cancelled"),
                    output_bytes: Vec::new(),
                });
            }
        };

        match accept_env.kind {
            MessageKind::JobAccepted => {
                let accepted: JobAcceptedPayload = serde_json::from_value(accept_env.payload)?;
                debug!(
                    "Worker accepted job {} with attempt {}",
                    accepted.job_id, accepted.attempt_id
                );
            }
            MessageKind::JobRejected => {
                let rejected: JobRejectedPayload = serde_json::from_value(accept_env.payload)?;
                return Ok(RemoteJobOutput {
                    execution: JobExecutionResult {
                        job_id: job_id.clone(),
                        adapter_id: adapter_id.to_string(),
                        state: JobState::Failed,
                        local_duration_ms,
                        remote_upload_ms: Some(upload_duration_ms),
                        remote_compute_ms: None,
                        remote_download_ms: None,
                        remote_total_ms: None,
                        speedup: None,
                        local_sha256: local_sha256.map(|s| s.to_string()),
                        remote_sha256: None,
                        outputs_match: false,
                        records_processed: 0,
                        output_size_bytes: None,
                        error_message: Some(format!(
                            "Worker rejected: {} ({})",
                            rejected.reason, rejected.code
                        )),
                    },
                    manifest: empty_manifest("rejected"),
                    output_bytes: Vec::new(),
                });
            }
            MessageKind::JobError => {
                let err: crate::protocol::JobErrorPayload =
                    serde_json::from_value(accept_env.payload)?;
                return Ok(RemoteJobOutput {
                    execution: JobExecutionResult {
                        job_id: job_id.clone(),
                        adapter_id: adapter_id.to_string(),
                        state: JobState::Failed,
                        local_duration_ms,
                        remote_upload_ms: Some(upload_duration_ms),
                        remote_compute_ms: None,
                        remote_download_ms: None,
                        remote_total_ms: None,
                        speedup: None,
                        local_sha256: local_sha256.map(|s| s.to_string()),
                        remote_sha256: None,
                        outputs_match: false,
                        records_processed: 0,
                        output_size_bytes: None,
                        error_message: Some(format!(
                            "Worker error: {} ({})",
                            err.message, err.error_code
                        )),
                    },
                    manifest: empty_manifest("failed"),
                    output_bytes: Vec::new(),
                });
            }
            other => {
                return Err(PocketBridgeError::UnexpectedMessage {
                    expected: "JOB_ACCEPTED".into(),
                    got: format!("{:?}", other),
                });
            }
        }

        let mut received_chunks: Vec<(u32, Vec<u8>)> = Vec::new();
        let mut download_duration_ms = 0.0f64;
        let manifest: ResultManifestPayload;

        loop {
            let env = tokio::select! {
                env_res = read_envelope(stream) => env_res?,
                _ = async {
                    if let Some(ref mut rx) = cancel_rx {
                        let _ = rx.await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {
                    info!("Cancellation received during job execution. Sending CancelJob.");
                    let cancel_env = Envelope::cancel_job(&job_id, "Operator interrupted execution (Ctrl+C)");
                    let _ = write_envelope(stream, &cancel_env).await;
                    return Ok(RemoteJobOutput {
                        execution: JobExecutionResult {
                            job_id: job_id.clone(),
                            adapter_id: adapter_id.to_string(),
                            state: JobState::Cancelled,
                            local_duration_ms,
                            remote_upload_ms: Some(upload_duration_ms),
                            remote_compute_ms: None,
                            remote_download_ms: None,
                            remote_total_ms: Some(t_total_start.elapsed().as_secs_f64() * 1000.0),
                            speedup: None,
                            local_sha256: local_sha256.map(|s| s.to_string()),
                            remote_sha256: None,
                            outputs_match: false,
                            records_processed: 0,
                            output_size_bytes: None,
                            error_message: Some("Job cancelled by operator (Ctrl+C)".into()),
                        },
                        manifest: empty_manifest("cancelled"),
                        output_bytes: Vec::new(),
                    });
                }
            };
            match env.kind {
                MessageKind::JobStarted => {
                    progress(0.10, "Worker started compute execution");
                }
                MessageKind::JobProgress => {
                    if let Ok(prog) = serde_json::from_value::<JobProgressPayload>(env.payload) {
                        let pct = (prog.progress_fraction * 100.0).clamp(0.0, 100.0);
                        progress(
                            prog.progress_fraction,
                            &format!("Worker computing... ({:.0}%)", pct),
                        );
                    }
                }
                MessageKind::ResultChunk => {
                    let t_chunk_start = Instant::now();
                    let chunk: ResultChunkPayload = serde_json::from_value(env.payload)?;
                    let bytes = base64::engine::general_purpose::STANDARD
                        .decode(chunk.data_base64.as_bytes())
                        .map_err(|e| {
                            PocketBridgeError::AdapterError(format!(
                                "Invalid base64 in RESULT_CHUNK {}: {e}",
                                chunk.chunk_index
                            ))
                        })?;
                    if let Some(ref expected_sha) = chunk.sha256 {
                        let mut hasher = Sha256::new();
                        hasher.update(&bytes);
                        let actual = format!("{:x}", hasher.finalize());
                        if !actual.eq_ignore_ascii_case(expected_sha) {
                            return Err(PocketBridgeError::AdapterError(format!(
                                "RESULT_CHUNK {} SHA-256 mismatch: expected {}, got {}",
                                chunk.chunk_index, expected_sha, actual
                            )));
                        }
                    }
                    received_chunks.push((chunk.chunk_index, bytes));
                    download_duration_ms += t_chunk_start.elapsed().as_secs_f64() * 1000.0;
                }
                MessageKind::ResultManifest => {
                    let t_dl_start = Instant::now();
                    manifest = serde_json::from_value(env.payload)?;
                    download_duration_ms += t_dl_start.elapsed().as_secs_f64() * 1000.0;
                    progress(1.0, "Result received and verified");
                    break;
                }
                MessageKind::JobError => {
                    let err: crate::protocol::JobErrorPayload =
                        serde_json::from_value(env.payload)?;
                    return Ok(RemoteJobOutput {
                        execution: JobExecutionResult {
                            job_id: job_id.clone(),
                            adapter_id: adapter_id.to_string(),
                            state: JobState::Failed,
                            local_duration_ms,
                            remote_upload_ms: Some(upload_duration_ms),
                            remote_compute_ms: None,
                            remote_download_ms: None,
                            remote_total_ms: None,
                            speedup: None,
                            local_sha256: local_sha256.map(|s| s.to_string()),
                            remote_sha256: None,
                            outputs_match: false,
                            records_processed: 0,
                            output_size_bytes: None,
                            error_message: Some(format!(
                                "Worker error: {} ({})",
                                err.message, err.error_code
                            )),
                        },
                        manifest: empty_manifest("failed"),
                        output_bytes: Vec::new(),
                    });
                }
                MessageKind::Cancelled => {
                    return Ok(RemoteJobOutput {
                        execution: JobExecutionResult {
                            job_id: job_id.clone(),
                            adapter_id: adapter_id.to_string(),
                            state: JobState::Cancelled,
                            local_duration_ms,
                            remote_upload_ms: Some(upload_duration_ms),
                            remote_compute_ms: None,
                            remote_download_ms: None,
                            remote_total_ms: None,
                            speedup: None,
                            local_sha256: local_sha256.map(|s| s.to_string()),
                            remote_sha256: None,
                            outputs_match: false,
                            records_processed: 0,
                            output_size_bytes: None,
                            error_message: Some("Job cancelled by worker".into()),
                        },
                        manifest: empty_manifest("cancelled"),
                        output_bytes: Vec::new(),
                    });
                }
                other => {
                    debug!("Ignoring message kind during execution: {:?}", other);
                }
            }
        }

        received_chunks.sort_by_key(|(idx, _)| *idx);
        let assembled_bytes: Vec<u8> = received_chunks
            .into_iter()
            .flat_map(|(_, b)| b.into_iter())
            .collect();

        let remote_total_ms = t_total_start.elapsed().as_secs_f64() * 1000.0;
        let verify_res = Self::verify_manifest(
            verification_mode,
            local_sha256,
            &manifest,
            &assembled_bytes,
        );
        let outputs_match = verify_res.is_ok();
        let error_message = verify_res.err();

        let mut res = JobExecutionResult {
            job_id,
            adapter_id: adapter_id.to_string(),
            state: if outputs_match {
                JobState::Succeeded
            } else {
                JobState::Failed
            },
            local_duration_ms,
            remote_upload_ms: Some(upload_duration_ms),
            remote_compute_ms: Some(manifest.compute_duration_ms as f64),
            remote_download_ms: Some(download_duration_ms),
            remote_total_ms: Some(remote_total_ms),
            speedup: None,
            local_sha256: local_sha256.map(|s| s.to_string()),
            remote_sha256: Some(manifest.output_sha256.clone()),
            outputs_match,
            records_processed: manifest.records_processed,
            output_size_bytes: Some(manifest.output_size_bytes),
            error_message,
        };

        res.calculate_speedup();
        Ok(RemoteJobOutput {
            execution: res,
            manifest,
            output_bytes: assembled_bytes,
        })
    }
}
