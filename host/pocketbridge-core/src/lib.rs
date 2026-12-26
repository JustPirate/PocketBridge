pub mod adapter;
pub mod auth;
pub mod benchmark;
pub mod coprocessor;
pub mod error;
pub mod fleet;
pub mod job;
pub mod profiler;
pub mod protocol;
pub mod provisioner;
pub mod ai;
pub mod browser;
pub mod plugin;
pub mod scheduler;
pub mod transport;
pub mod universal;
pub mod llm;
pub mod storage;

pub use auth::{
    compute_auth_proof, compute_server_proof, constant_time_hex_eq, derive_paired_token,
    derive_pairing_key, generate_nonce_hex, generate_pairing_code, handshake_and_authenticate_host,
    AuthOptions, AuthenticatedSessionInfo, PairedDeviceRecord, PairedDevicesStore, PairingUri,
    WorkerAuthState,
};
pub use provisioner::{ProvisionReport, RuntimeProvisioner};

pub use storage::{
    StorageGuard, StoragePreflight, LARGE_MODEL_THRESHOLD_BYTES,
    MIN_LARGE_ARTIFACT_SPACE_BYTES, MIN_METADATA_OS_RESERVE_BYTES,
    SMALL_WRITE_THRESHOLD_BYTES,
};

pub use plugin::{
    default_catalog, find_catalog_plugin, find_planned_plugin, planned_catalog, CapabilityStatus,
    DynamicPluginAdapter, PluginKind, PluginManifest, PluginManager, PluginRequirements,
};

pub use llm::{
    check_preflight, discover_models, parse_llama_output, resolve_model_path,
    resolve_project_root, validate_context_size, validate_layers, validate_model_path,
    validate_prompt, ActivationFrame, DiscoveredModel, DistributedLayerPlan,
    DistributedTokenResult, GgmlType, GgufModel, GgufTensorInfo, GgufValue,
    InferenceMessage, InferenceOptions, InferencePreflightResult, InferenceResult,
    InferenceSupervisor, LayerFootprint, ValidationError, GGUF_MAGIC,
};

pub use ai::{
    ActivationTensorPayload, ModelPipelineConfig, SpeculativeCoordinator, SpeculativeRoundResult,
    AI_PIPELINE_ADAPTER_ID,
};
pub use browser::{
    BrowserRendererRouter, BrowserTabDescriptor, TabExecutionTarget, TabRenderPayload,
    TabRenderStatus, BROWSER_ADAPTER_ID,
};
pub use universal::{
    PartitionStrategy, UniversalExecPayload, UniversalExecResult, UniversalPartitionPlan,
    UniversalPartitioner, UNIVERSAL_ADAPTER_ID,
};

pub use adapter::{
    execute_analytics, execute_chunk_transform, execute_image_batch, generate_image_batch_manifest,
    generate_renderer_command, partition_frame_range, partition_frames, process_single_image,
    slice_canvas_tiles, slice_tiles, stitch_tile_packets, stitch_tiles, transform_record,
    validate_image_batch_manifest, AdapterExecutionResult, AdapterRegistry, ChunkTransformParams,
    DataAnalyticsParams, DeviceWorker, DistributedRenderingAdapter, FramePartition,
    ImageBatchAdapter, ImageBatchManifest, ImageBatchParams, ImageItemManifest, PixelFormat,
    RenderJob, RendererBackend, RenderingAdapter, RenderingAdapterImpl, RenderingError,
    TileCoordinates, TilePacket, TransformOutput, WorkloadAdapter, ADAPTER_ID,
    DATA_ANALYTICS_ADAPTER_ID, IMAGE_BATCH_ADAPTER_ID, RENDERING_ADAPTER_ID,
};
pub use coprocessor::{partition_workload, CoProcessingResult, CoProcessor, PartitionConfig};
pub use fleet::{
    aggregate_chunk_transform_results, aggregate_data_analytics_results,
    aggregate_image_batch_results, AggregationError, AttemptKey, ChunkKey, ChunkResult,
    ChunkState, CommitError, FleetCoordinator, FleetExecutionSummary, FleetHealthMonitor,
    FleetManager, FleetWorkQueue, JobFailedError, LeaseInfo, QueueConfig, StaleLeaseEvent,
    WorkChunk, WorkerNode, WorkerNodeState,
};
pub use benchmark::{
    calculate_stats, format_bytes, format_comparison_table, format_summary_table,
    run_benchmark_suite, run_single_echo, save_benchmark_report, BenchmarkConfig, BenchmarkReport,
    BenchmarkStats, PayloadSizeResult, SampleResult, TestType,
};
pub use error::PocketBridgeError;
pub use job::remote_client::{RemoteJobOutput, VerificationMode};
pub use job::{JobExecutionResult, JobState, LocalExecutor, RemoteJobClient};
pub use profiler::{collect_host_profile, DeviceProfile};
pub use protocol::{
    drain_raw_stream, drain_raw_stream_digest, read_envelope, write_envelope, write_raw_stream,
    write_raw_stream_digest, AgentRole, AuthChallengePayload, AuthProofPayload,
    AuthResultPayload, BenchmarkEchoPayload, BenchmarkEchoReplyPayload, CancelJobPayload,
    Envelope, HeartbeatPayload, HelloPayload, JobAcceptedPayload, JobCancelledPayload,
    JobErrorPayload, JobLimits, JobProgressPayload, JobRejectedPayload, JobRequirements,
    JobStartedPayload, MessageKind, PluginRemovePayload, PluginSyncAckPayload,
    PluginSyncBeginPayload, PluginSyncChunkPayload, PluginSyncCompletePayload,
    ResultChunkPayload, ResultManifestPayload, RpcControlRequestPayload,
    RpcControlResponsePayload, RpcTunnelClosePayload, RpcTunnelDataPayload,
    RpcTunnelOpenRequestPayload, RpcTunnelOpenResponsePayload, SubmitJobPayload,
};
pub use scheduler::{
    ConstraintEvaluation, CostEstimate, CostModel, ExecutionTarget, PerformanceBaseline,
    PolicyEngine, Scheduler, SchedulerConfig, SchedulingDecision,
};
pub use transport::{
    ensure_adb_on_path, AdbTransport, AoaConfig, AoaDeviceInfo, AoaStream, AoaTransport,
    ControlChannel, DeviceMemoryInfo, LanDiscoveredDevice, LanTransport, LocalRpcTunnel,
    SessionBroker, StreamMux, TransportKind, TransportPreference, TransportStream,
    UnifiedTransport, DEFAULT_PORT, GOOGLE_VID, POCKETBRIDGE_SERVICE_TYPE,
};
