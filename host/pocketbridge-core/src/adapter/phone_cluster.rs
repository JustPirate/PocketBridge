use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::Mutex;

use super::data_analytics::DataAnalyticsParams;
use super::image_batch::ImageBatchParams;
use super::traits::{AdapterExecutionResult, VerificationMode, WorkloadAdapter};
use super::types::ChunkTransformParams;
use crate::error::PocketBridgeError;
use crate::fleet::{
    partition_workload_chunks, FleetCoordinator, FleetManager, FleetWorkQueue, QueueConfig,
    WorkerNodeState,
};

pub const PHONE_CLUSTER_ADAPTER_ID: &str = "phone_cluster.v1";

fn default_sub_adapter() -> String {
    "chunk_transform.v1".to_string()
}

fn default_records() -> u64 {
    100_000
}

fn default_chunks_count() -> usize {
    8
}

fn default_seed() -> u64 {
    0x1234_5678_9ABC_DEF0
}

fn default_include_host() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhoneClusterParams {
    #[serde(default = "default_sub_adapter")]
    pub sub_adapter: String,
    #[serde(default = "default_records", alias = "record_count")]
    pub records: u64,
    #[serde(default = "default_chunks_count")]
    pub chunks_count: usize,
    #[serde(default = "default_seed")]
    pub seed: u64,
    #[serde(default = "default_include_host")]
    pub include_host: bool,
    #[serde(default)]
    pub worker_ports: Vec<u16>,
}

impl Default for PhoneClusterParams {
    fn default() -> Self {
        Self {
            sub_adapter: default_sub_adapter(),
            records: default_records(),
            chunks_count: default_chunks_count(),
            seed: default_seed(),
            include_host: default_include_host(),
            worker_ports: Vec::new(),
        }
    }
}

pub struct PhoneClusterAdapter;

impl WorkloadAdapter for PhoneClusterAdapter {
    fn adapter_id(&self) -> &'static str {
        PHONE_CLUSTER_ADAPTER_ID
    }

    fn description(&self) -> &'static str {
        "Multi-phone work-stealing cluster coordinator with lease tracking and deterministic aggregation"
    }

    fn verification_mode(&self) -> VerificationMode {
        VerificationMode::SemanticStructural
    }

    fn validate_params(&self, params: &serde_json::Value) -> Result<(), PocketBridgeError> {
        let parsed: PhoneClusterParams = serde_json::from_value(params.clone()).map_err(|e| {
            PocketBridgeError::AdapterError(format!("Invalid PhoneClusterParams: {e}"))
        })?;

        if parsed.records == 0 {
            return Err(PocketBridgeError::AdapterError(
                "records must be greater than 0".into(),
            ));
        }
        if parsed.chunks_count == 0 || parsed.chunks_count > 256 {
            return Err(PocketBridgeError::AdapterError(format!(
                "chunks_count ({}) must be in range 1..=256",
                parsed.chunks_count
            )));
        }
        match parsed.sub_adapter.as_str() {
            "chunk_transform.v1" | "image_batch.v1" | "data_analytics.v1" => Ok(()),
            other => Err(PocketBridgeError::AdapterError(format!(
                "Unsupported cluster sub_adapter '{}': expected chunk_transform.v1, image_batch.v1, or data_analytics.v1",
                other
            ))),
        }
    }

    fn estimate_payload_sizes(
        &self,
        params: &serde_json::Value,
    ) -> Result<(usize, usize), PocketBridgeError> {
        let parsed: PhoneClusterParams = serde_json::from_value(params.clone()).map_err(|e| {
            PocketBridgeError::AdapterError(format!("Invalid PhoneClusterParams: {e}"))
        })?;
        let bytes = (parsed.records as usize).saturating_mul(8).max(64);
        Ok((bytes, bytes))
    }

    fn execute_local(
        &self,
        params: &serde_json::Value,
    ) -> Result<AdapterExecutionResult, PocketBridgeError> {
        let parsed: PhoneClusterParams = serde_json::from_value(params.clone()).map_err(|e| {
            PocketBridgeError::AdapterError(format!("Invalid PhoneClusterParams: {e}"))
        })?;
        self.validate_params(params)?;

        if !parsed.include_host && parsed.worker_ports.is_empty() {
            return Err(PocketBridgeError::FleetError(
                "No cluster workers configured (include_host=false and worker_ports is empty)"
                    .into(),
            ));
        }

        let t_start = Instant::now();
        let sub_params = build_sub_adapter_params(&parsed)?;
        let effective_chunks = parsed.chunks_count.min(parsed.records as usize).max(1);

        let chunks = partition_workload_chunks(&parsed.sub_adapter, &sub_params, effective_chunks)
            .map_err(|e| {
                PocketBridgeError::FleetError(format!("Cluster partitioning failed: {e}"))
            })?;

        let (summary, failover_events) = run_fleet_async(parsed.clone(), chunks)?;

        let workers_used = summary.worker_chunk_counts.len().max(1);
        let chunks_completed = summary.total_chunks;
        let aggregated_sha256 = summary.combined_sha256.clone();
        let bytes_processed = (summary.total_records as usize).saturating_mul(8);
        let duration_ms = t_start.elapsed().as_secs_f64() * 1000.0;

        Ok(AdapterExecutionResult {
            adapter_id: PHONE_CLUSTER_ADAPTER_ID.to_string(),
            status: "succeeded".to_string(),
            duration_ms,
            bytes_processed,
            output_sha256: aggregated_sha256.clone(),
            summary: format!(
                "Cluster executed {} chunks ({} records, {} workers, {} failover events) in {:.2} ms",
                chunks_completed,
                summary.total_records,
                workers_used,
                failover_events,
                duration_ms
            ),
            metadata: Some(serde_json::json!({
                "workers_used": workers_used,
                "chunks_completed": chunks_completed,
                "failover_events": failover_events,
                "aggregated_sha256": aggregated_sha256,
                "sub_adapter": parsed.sub_adapter,
            })),
        })
    }
}

fn build_sub_adapter_params(
    params: &PhoneClusterParams,
) -> Result<serde_json::Value, PocketBridgeError> {
    match params.sub_adapter.as_str() {
        "image_batch.v1" => {
            let count = (params.records.clamp(1, 256)) as u32;
            Ok(serde_json::to_value(ImageBatchParams {
                image_count: count,
                width: 64,
                height: 64,
                seed: params.seed,
                operation: "grayscale_invert".to_string(),
                start_image_index: 0,
            })?)
        }
        "data_analytics.v1" => {
            let count = (params.records.min(u32::MAX as u64)) as u32;
            Ok(serde_json::to_value(DataAnalyticsParams {
                record_count: count,
                seed: params.seed,
                filter_min: 0,
                filter_max: i64::MAX,
                start_index: 0,
            })?)
        }
        _ => {
            let count = (params.records.min(u32::MAX as u64)) as u32;
            Ok(serde_json::to_value(ChunkTransformParams {
                record_count: count,
                rounds: 4,
                seed: params.seed,
            })?)
        }
    }
}

fn run_fleet_async(
    params: PhoneClusterParams,
    chunks: Vec<crate::fleet::WorkChunk>,
) -> Result<(crate::fleet::FleetExecutionSummary, usize), PocketBridgeError> {
    let fut = async move {
        let mut fleet = FleetManager::new(9876);
        for (idx, &port) in params.worker_ports.iter().enumerate() {
            fleet.add_node(format!("cluster-worker-{idx}-{port}"), port);
        }

        let mut queue = FleetWorkQueue::with_config(
            format!("cluster-{}", uuid::Uuid::new_v4()),
            QueueConfig::default(),
        );
        for chunk in chunks {
            queue.push_chunk(chunk);
        }
        let queue_arc = Arc::new(Mutex::new(queue));

        let summary = FleetCoordinator::execute_distributed_with_host(
            &mut fleet,
            Arc::clone(&queue_arc),
            params.include_host,
            |_done, _total, _msg| {},
        )
        .await?;

        let failed_nodes = fleet
            .nodes
            .iter()
            .filter(|n| {
                matches!(
                    n.state,
                    WorkerNodeState::Failed | WorkerNodeState::Disconnected
                )
            })
            .count();

        Ok((summary, failed_nodes))
    };

    if tokio::runtime::Handle::try_current().is_ok() {
        let join = std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(PocketBridgeError::Io)?;
            rt.block_on(fut)
        });
        return join
            .join()
            .map_err(|_| PocketBridgeError::FleetError("Cluster coordinator thread panicked".into()))?;
    }

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(PocketBridgeError::Io)?;
    rt.block_on(fut)
}
