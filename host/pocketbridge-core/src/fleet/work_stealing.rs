use crate::adapter::{
    execute_analytics, execute_chunk_transform, execute_image_batch, process_single_image,
    transform_record, ChunkTransformParams, DataAnalyticsParams, ImageBatchParams,
};
use crate::fleet::manager::DEFAULT_HOST_SERIAL;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};
use thiserror::Error;

/// Unique identifier for a chunk within a specific job.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ChunkKey {
    pub job_id: String,
    pub chunk_id: u32,
}

impl ChunkKey {
    pub fn new(job_id: impl Into<String>, chunk_id: u32) -> Self {
        Self {
            job_id: job_id.into(),
            chunk_id,
        }
    }
}

/// Unique identifier for a specific execution attempt of a chunk within a job.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct AttemptKey {
    pub job_id: String,
    pub chunk_id: u32,
    pub attempt_id: u64,
}

impl AttemptKey {
    pub fn new(job_id: impl Into<String>, chunk_id: u32, attempt_id: u64) -> Self {
        Self {
            job_id: job_id.into(),
            chunk_id,
            attempt_id,
        }
    }
}

/// Metadata describing an active lease on a work chunk.
#[derive(Debug, Clone)]
pub struct LeaseInfo {
    pub attempt_id: u64,
    pub worker_serial: String,
    pub leased_at: Instant,
    pub expires_at: Instant,
}

/// Authoritative state of a work chunk.
#[derive(Debug, Clone)]
pub enum ChunkState {
    Pending { retries_remaining: u32 },
    InFlight(LeaseInfo),
    Committed(ChunkResult),
    Cancelled,
}

/// A micro-chunk of work to be processed by a worker node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkChunk {
    pub chunk_id: u32,
    pub adapter_id: String,
    pub parameters: serde_json::Value,
    pub records_count: u64,
}

impl WorkChunk {
    pub fn new(
        chunk_id: u32,
        adapter_id: impl Into<String>,
        parameters: serde_json::Value,
        records_count: u64,
    ) -> Self {
        Self {
            chunk_id,
            adapter_id: adapter_id.into(),
            parameters,
            records_count,
        }
    }

    pub fn key(&self, job_id: &str) -> ChunkKey {
        ChunkKey::new(job_id, self.chunk_id)
    }
}

/// The result returned by a worker after processing a chunk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkResult {
    pub chunk_id: u32,
    pub worker_serial: String,
    pub output_sha256: String,
    pub duration_ms: f64,
    pub records_processed: u64,
    #[serde(default)]
    pub attempt_id: u64,
    #[serde(default)]
    pub job_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_data: Option<Vec<u8>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Value>,
}

impl ChunkResult {
    pub fn new(
        job_id: impl Into<String>,
        chunk_id: u32,
        attempt_id: u64,
        worker_serial: impl Into<String>,
        output_sha256: impl Into<String>,
        duration_ms: f64,
        records_processed: u64,
    ) -> Self {
        Self {
            chunk_id,
            worker_serial: worker_serial.into(),
            output_sha256: output_sha256.into(),
            duration_ms,
            records_processed,
            attempt_id,
            job_id: job_id.into(),
            output_data: None,
            metadata: None,
        }
    }

    pub fn with_output_data(mut self, data: Vec<u8>) -> Self {
        self.output_data = Some(data);
        self
    }

    pub fn with_metadata(mut self, metadata: serde_json::Value) -> Self {
        self.metadata = Some(metadata);
        self
    }
}

impl Default for ChunkResult {
    fn default() -> Self {
        Self {
            chunk_id: 0,
            worker_serial: String::new(),
            output_sha256: String::new(),
            duration_ms: 0.0,
            records_processed: 0,
            attempt_id: 0,
            job_id: String::new(),
            output_data: None,
            metadata: None,
        }
    }
}

/// Multiplier constant used for 64-bit linear PRNG chunk seed progression.
pub const PRNG_MULTIPLIER: u64 = 0x9E3779B97F4A7C15;

/// Errors returned when partitioning a workload into chunks.
#[derive(Debug, thiserror::Error, PartialEq, Clone)]
pub enum PartitionError {
    #[error("Unknown or unsupported adapter '{0}'")]
    UnknownAdapter(String),

    #[error("Invalid parameters for adapter '{adapter_id}': {details}")]
    InvalidParameters { adapter_id: String, details: String },

    #[error("Chunk count must be greater than zero")]
    ZeroChunkCount,

    #[error("Workload total items ({total_items}) must be greater than zero")]
    ZeroWorkloadSize { total_items: u64 },

    #[error("Requested chunk count ({requested}) exceeds total workload items ({available})")]
    ChunkCountExceedsWorkload { requested: usize, available: u64 },

    #[error("JSON serialization error: {0}")]
    SerializationError(String),
}

/// Configuration parameters for dynamic load balancing, EMA throughput estimation, and straggler mitigation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoadBalancingConfig {
    pub enable_straggler_mitigation: bool,
    pub straggler_tail_threshold: Duration,
    pub straggler_scale_factor: f64,
    pub ema_alpha: f64,
}

impl Default for LoadBalancingConfig {
    fn default() -> Self {
        Self {
            enable_straggler_mitigation: true,
            straggler_tail_threshold: Duration::from_millis(100),
            straggler_scale_factor: 2.0,
            ema_alpha: 0.3,
        }
    }
}

static DEFAULT_LOAD_BALANCING: LoadBalancingConfig = LoadBalancingConfig {
    enable_straggler_mitigation: true,
    straggler_tail_threshold: Duration::from_millis(100),
    straggler_scale_factor: 2.0,
    ema_alpha: 0.3,
};

/// Configuration parameters for the fleet work queue and lease watchdog.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueConfig {
    pub lease_duration: Duration,        // Default: 5,000 ms
    pub heartbeat_interval: Duration,    // Default: 2,500 ms
    pub max_retries: u32,                // Default: 3
    pub cancellation_deadline: Duration, // Target: <= 500 ms
    pub reassignment_deadline: Duration, // Target: <= 100 ms
}

impl Default for QueueConfig {
    fn default() -> Self {
        Self {
            lease_duration: Duration::from_millis(5000),
            heartbeat_interval: Duration::from_millis(2500),
            max_retries: 3,
            cancellation_deadline: Duration::from_millis(500),
            reassignment_deadline: Duration::from_millis(100),
        }
    }
}

impl std::ops::Deref for QueueConfig {
    type Target = LoadBalancingConfig;

    fn deref(&self) -> &Self::Target {
        &DEFAULT_LOAD_BALANCING
    }
}

/// Real-time throughput metrics and Exponential Moving Average (EMA) statistics for a worker node.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkerThroughputStats {
    pub worker_serial: String,
    pub completed_chunks: u32,
    pub total_records: u64,
    pub total_duration_ms: f64,
    /// Exponential Moving Average of chunk duration in milliseconds.
    pub ema_duration_ms: f64,
    /// Exponential Moving Average of chunk completion rate (chunks/sec).
    pub ema_chunks_per_sec: f64,
    /// Exponential Moving Average of record throughput (records/sec).
    pub ema_records_per_sec: f64,
    /// Exponential Moving Average of byte throughput (bytes/sec).
    pub ema_bytes_per_sec: f64,
    /// Duration of the most recently committed chunk in milliseconds.
    pub last_duration_ms: f64,
}

impl WorkerThroughputStats {
    pub fn new(worker_serial: impl Into<String>) -> Self {
        Self {
            worker_serial: worker_serial.into(),
            completed_chunks: 0,
            total_records: 0,
            total_duration_ms: 0.0,
            ema_duration_ms: 0.0,
            ema_chunks_per_sec: 0.0,
            ema_records_per_sec: 0.0,
            ema_bytes_per_sec: 0.0,
            last_duration_ms: 0.0,
        }
    }

    /// Update EMA throughput upon chunk completion.
    pub fn update(
        &mut self,
        duration_ms: f64,
        records_processed: u64,
        bytes_processed: u64,
        alpha: f64,
    ) {
        let duration_sec = (duration_ms / 1000.0).max(0.0001);
        let inst_chunks_sec = 1.0 / duration_sec;
        let inst_records_sec = (records_processed as f64) / duration_sec;
        let inst_bytes_sec = (bytes_processed as f64) / duration_sec;

        if self.completed_chunks == 0 {
            self.ema_duration_ms = duration_ms;
            self.ema_chunks_per_sec = inst_chunks_sec;
            self.ema_records_per_sec = inst_records_sec;
            self.ema_bytes_per_sec = inst_bytes_sec;
        } else {
            self.ema_duration_ms = alpha * duration_ms + (1.0 - alpha) * self.ema_duration_ms;
            self.ema_chunks_per_sec =
                alpha * inst_chunks_sec + (1.0 - alpha) * self.ema_chunks_per_sec;
            self.ema_records_per_sec =
                alpha * inst_records_sec + (1.0 - alpha) * self.ema_records_per_sec;
            self.ema_bytes_per_sec =
                alpha * inst_bytes_sec + (1.0 - alpha) * self.ema_bytes_per_sec;
        }

        self.completed_chunks += 1;
        self.total_records += records_processed;
        self.total_duration_ms += duration_ms;
        self.last_duration_ms = duration_ms;
    }
}

/// Errors returned when attempting to commit a chunk result.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CommitError {
    #[error("Superseded attempt: chunk is in-flight with attempt {active}, but received attempt {received}")]
    SupersededAttempt { active: u64, received: u64 },
    #[error("Expired attempt {received}: chunk {chunk_id} is no longer in-flight (current state: {current_state})")]
    ExpiredAttempt {
        chunk_id: u32,
        received: u64,
        current_state: String,
    },
    #[error("Chunk {0} already committed")]
    AlreadyCommitted(u32),
    #[error("Chunk {0} is cancelled")]
    Cancelled(u32),
    #[error("Chunk {0} not found")]
    NotFound(u32),
    #[error("Worker mismatch: active lease belongs to {active_worker}, but result submitted by {submitted_worker}")]
    WorkerMismatch {
        active_worker: String,
        submitted_worker: String,
    },
}

/// Errors returned during result aggregation and stream reconstruction validation.
#[derive(Debug, thiserror::Error, PartialEq, Clone)]
pub enum AggregationError {
    #[error("Missing chunk in sequence: expected chunk_id {expected}, but not found")]
    MissingChunk { expected: u32 },
    #[error("Duplicate chunk result for chunk_id {chunk_id}")]
    DuplicateChunk { chunk_id: u32 },
    #[error("Chunk integrity violation for chunk {chunk_id}: computed sha256 {actual} != manifest {expected}")]
    ChunkIntegrityViolation {
        chunk_id: u32,
        expected: String,
        actual: String,
    },
    #[error("Stream reconstructed SHA-256 mismatch against single-worker reference: actual {actual} != reference {reference}")]
    ReferenceDigestMismatch { actual: String, reference: String },
    #[error("Image batch manifest error: {0}")]
    ManifestError(String),
    #[error(
        "Parameter continuity violation for chunk {chunk_id}: expected {expected}, got {actual}"
    )]
    ParameterContinuityViolation {
        chunk_id: u32,
        expected: String,
        actual: String,
    },
    #[error("Parameter or dimension mismatch in chunk {chunk_id}: {reason}")]
    ParameterMismatch { chunk_id: u32, reason: String },
}

/// Error returned when retry budget is exhausted for a work chunk.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("JobFailed: chunk {chunk_id} in job '{job_id}' exceeded retry budget ({max_retries} max retries). Last worker: '{worker_serial}'. {reason}")]
pub struct JobFailedError {
    pub job_id: String,
    pub chunk_id: u32,
    pub max_retries: u32,
    pub worker_serial: String,
    pub reason: String,
}

/// Event emitted during lease expiration check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StaleLeaseEvent {
    Requeued {
        chunk_id: u32,
        expired_attempt_id: u64,
        worker_serial: String,
        retries_remaining: u32,
    },
    RetriesExhausted {
        chunk_id: u32,
        expired_attempt_id: u64,
        worker_serial: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetExecutionSummary {
    pub adapter_id: String,
    pub total_chunks: usize,
    pub total_records: u64,
    pub wall_clock_duration_ms: f64,
    pub combined_sha256: String,
    pub worker_chunk_counts: HashMap<String, u32>,
    pub throughput_records_sec: f64,
    pub chunk_details: Vec<ChunkResult>,
    pub summary: String,
    #[serde(default)]
    pub worker_stats: HashMap<String, WorkerThroughputStats>,
}

/// Authoritative dynamic work-stealing queue with generation tracking, lease management,
/// timeout expiration, health fencing, and idempotent result commitment.
pub struct FleetWorkQueue {
    job_id: String,
    config: QueueConfig,
    load_balancing: LoadBalancingConfig,
    worker_stats: HashMap<String, WorkerThroughputStats>,
    speculatively_stolen: HashSet<u32>,
    chunks: HashMap<u32, WorkChunk>,
    states: HashMap<u32, ChunkState>,
    retries: HashMap<u32, u32>,
    pending_queue: VecDeque<u32>,
    attempt_counters: HashMap<u32, u64>,
    fenced_workers: HashSet<String>,
    is_cancelled: bool,
    cancel_reason: Option<String>,
    is_failed: bool,
    failure_reason: Option<String>,
    completed: Vec<ChunkResult>,
}

impl Default for FleetWorkQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl FleetWorkQueue {
    pub fn new() -> Self {
        Self::with_job_id(format!("job-{}", uuid::Uuid::new_v4()))
    }

    pub fn with_job_id(job_id: impl Into<String>) -> Self {
        Self::with_config(job_id, QueueConfig::default())
    }

    pub fn with_config(job_id: impl Into<String>, config: QueueConfig) -> Self {
        Self {
            job_id: job_id.into(),
            config,
            load_balancing: LoadBalancingConfig::default(),
            worker_stats: HashMap::new(),
            speculatively_stolen: HashSet::new(),
            chunks: HashMap::new(),
            states: HashMap::new(),
            retries: HashMap::new(),
            pending_queue: VecDeque::new(),
            attempt_counters: HashMap::new(),
            fenced_workers: HashSet::new(),
            is_cancelled: false,
            cancel_reason: None,
            is_failed: false,
            failure_reason: None,
            completed: Vec::new(),
        }
    }

    pub fn with_config_and_load_balancing(
        job_id: impl Into<String>,
        config: QueueConfig,
        load_balancing: LoadBalancingConfig,
    ) -> Self {
        let mut q = Self::with_config(job_id, config);
        q.load_balancing = load_balancing;
        q
    }

    pub fn load_balancing_config(&self) -> &LoadBalancingConfig {
        &self.load_balancing
    }

    pub fn set_load_balancing_config(&mut self, config: LoadBalancingConfig) {
        self.load_balancing = config;
    }

    pub fn set_straggler_mitigation(&mut self, enabled: bool) {
        self.load_balancing.enable_straggler_mitigation = enabled;
    }

    pub fn set_straggler_tail_threshold(&mut self, threshold: Duration) {
        self.load_balancing.straggler_tail_threshold = threshold;
    }

    pub fn set_straggler_scale_factor(&mut self, factor: f64) {
        self.load_balancing.straggler_scale_factor = factor;
    }

    pub fn set_ema_alpha(&mut self, alpha: f64) {
        self.load_balancing.ema_alpha = alpha;
    }

    pub fn worker_stats(&self) -> &HashMap<String, WorkerThroughputStats> {
        &self.worker_stats
    }

    pub fn job_id(&self) -> &str {
        &self.job_id
    }

    pub fn config(&self) -> &QueueConfig {
        &self.config
    }

    pub fn chunk_key(&self, chunk_id: u32) -> ChunkKey {
        ChunkKey::new(&self.job_id, chunk_id)
    }

    pub fn active_attempt_key(&self, chunk_id: u32) -> Option<AttemptKey> {
        match self.states.get(&chunk_id) {
            Some(ChunkState::InFlight(lease)) => {
                Some(AttemptKey::new(&self.job_id, chunk_id, lease.attempt_id))
            }
            _ => None,
        }
    }

    pub fn current_attempt_id(&self, chunk_id: u32) -> Option<u64> {
        self.attempt_counters.get(&chunk_id).copied()
    }

    pub fn get_state(&self, chunk_id: u32) -> Option<&ChunkState> {
        self.states.get(&chunk_id)
    }

    pub fn get_chunk(&self, chunk_id: u32) -> Option<&WorkChunk> {
        self.chunks.get(&chunk_id)
    }

    pub fn push_chunk(&mut self, chunk: WorkChunk) {
        let id = chunk.chunk_id;
        self.chunks.insert(id, chunk);
        self.retries.insert(id, self.config.max_retries);
        self.states.insert(
            id,
            ChunkState::Pending {
                retries_remaining: self.config.max_retries,
            },
        );
        self.attempt_counters.insert(id, 0);
        self.pending_queue.push_back(id);
    }

    /// Inspect in-flight chunks to find an eligible straggler chunk for `requesting_worker`.
    ///
    /// Eligibility criteria:
    /// 1. Pending queue is empty and straggler mitigation is enabled.
    /// 2. Target chunk is InFlight on a different worker.
    /// 3. Requesting worker is faster than current lease holder (Host CPU > all, or requester EMA > 1.5x holder EMA).
    /// 4. Elapsed in-flight time >= straggler_tail_threshold (tail phase) OR >= 2x holder EMA duration.
    /// 5. Chunk has not already been speculatively stolen.
    pub fn find_straggler_chunk(&self, requesting_worker: &str, now: Instant) -> Option<u32> {
        if !self.load_balancing.enable_straggler_mitigation || !self.pending_queue.is_empty() {
            return None;
        }

        let is_host = requesting_worker == DEFAULT_HOST_SERIAL;
        let req_rate = self
            .worker_stats
            .get(requesting_worker)
            .map(|s| s.ema_chunks_per_sec)
            .unwrap_or(0.0);

        let mut candidates: Vec<(u32, Duration, f64)> = Vec::new();

        for (&chunk_id, state) in &self.states {
            if self.speculatively_stolen.contains(&chunk_id) {
                continue;
            }

            if let ChunkState::InFlight(lease) = state {
                if lease.worker_serial == requesting_worker {
                    continue;
                }

                let holder_stats = self.worker_stats.get(&lease.worker_serial);
                let holder_rate = holder_stats.map(|s| s.ema_chunks_per_sec).unwrap_or(0.0);

                // Speed hierarchy check: Requester must be strictly faster
                let is_faster = is_host || (req_rate > 1.5 * holder_rate && req_rate > 0.0);
                if !is_faster {
                    continue;
                }

                let elapsed = now.saturating_duration_since(lease.leased_at);

                // Threshold check:
                // Tail phase: in_flight_count <= 3 and elapsed >= straggler_tail_threshold
                // Or Relative straggler: elapsed >= holder_ema_duration * straggler_scale_factor
                let holder_ema_dur = holder_stats.map(|s| s.ema_duration_ms).unwrap_or(100.0);
                let relative_threshold = Duration::from_secs_f64(
                    (holder_ema_dur * self.load_balancing.straggler_scale_factor) / 1000.0,
                );

                let is_tail_straggler = self.in_flight_count() <= 3
                    && elapsed >= self.load_balancing.straggler_tail_threshold;
                let is_relative_straggler = elapsed >= relative_threshold
                    && elapsed >= self.load_balancing.straggler_tail_threshold;

                if is_tail_straggler || is_relative_straggler {
                    candidates.push((chunk_id, elapsed, holder_rate));
                }
            }
        }

        // Steal the chunk that has been running longest
        candidates.sort_by_key(|b| std::cmp::Reverse(b.1));
        candidates.first().map(|(id, _, _)| *id)
    }

    /// Steal next chunk for a worker node. Fenced workers cannot steal.
    /// Increments attempt generation monotonically, records lease, and transitions to `InFlight`.
    /// When the pending queue is exhausted, opportunistically steals an eligible straggler chunk.
    pub fn steal_next(&mut self, worker_serial: &str) -> Option<(WorkChunk, u64)> {
        if self.is_cancelled || self.is_failed {
            return None;
        }
        if self.fenced_workers.contains(worker_serial) {
            return None;
        }

        // 1. Primary path: Pop from pending queue
        while let Some(chunk_id) = self.pending_queue.pop_front() {
            if let Some(ChunkState::Pending { .. }) = self.states.get(&chunk_id) {
                let attempt = self.attempt_counters.entry(chunk_id).or_insert(0);
                *attempt += 1;
                let attempt_id = *attempt;
                let now = Instant::now();
                let lease = LeaseInfo {
                    attempt_id,
                    worker_serial: worker_serial.to_string(),
                    leased_at: now,
                    expires_at: now + self.config.lease_duration,
                };
                self.states.insert(chunk_id, ChunkState::InFlight(lease));
                if let Some(chunk) = self.chunks.get(&chunk_id) {
                    return Some((chunk.clone(), attempt_id));
                }
            }
        }

        // 2. Opportunistic Straggler Path: Speculatively steal in-flight straggler
        let now = Instant::now();
        if let Some(straggler_id) = self.find_straggler_chunk(worker_serial, now) {
            let attempt = self.attempt_counters.entry(straggler_id).or_insert(0);
            *attempt += 1;
            let attempt_id = *attempt;
            let lease = LeaseInfo {
                attempt_id,
                worker_serial: worker_serial.to_string(),
                leased_at: now,
                expires_at: now + self.config.lease_duration,
            };
            self.states
                .insert(straggler_id, ChunkState::InFlight(lease));
            self.speculatively_stolen.insert(straggler_id);

            tracing::info!(
                "Opportunistic Work-Stealing: Fast worker '{}' speculatively stole straggler chunk {} (attempt {})",
                worker_serial, straggler_id, attempt_id
            );

            if let Some(chunk) = self.chunks.get(&straggler_id) {
                return Some((chunk.clone(), attempt_id));
            }
        }

        None
    }

    /// Authoritatively commit a completed chunk result.
    /// Only commits if `attempt_id` matches the active `InFlight` lease.
    /// Late results from superseded or expired attempts are dropped idempotently without corrupting state.
    /// Completed chunks remain permanent.
    pub fn commit_chunk(
        &mut self,
        chunk_id: u32,
        attempt_id: u64,
        result: ChunkResult,
    ) -> Result<(), CommitError> {
        if self.is_cancelled {
            return Err(CommitError::Cancelled(chunk_id));
        }

        match self.states.get_mut(&chunk_id) {
            Some(ChunkState::Committed(existing)) => {
                // If attempt matches the existing commit, accept duplicate idempotently
                if existing.attempt_id == attempt_id {
                    Ok(())
                } else {
                    // Late result from superseded attempt arriving after chunk was already committed
                    Err(CommitError::SupersededAttempt {
                        active: existing.attempt_id,
                        received: attempt_id,
                    })
                }
            }
            Some(ChunkState::InFlight(lease)) => {
                if lease.attempt_id != attempt_id {
                    Err(CommitError::SupersededAttempt {
                        active: lease.attempt_id,
                        received: attempt_id,
                    })
                } else if lease.worker_serial != result.worker_serial {
                    Err(CommitError::WorkerMismatch {
                        active_worker: lease.worker_serial.clone(),
                        submitted_worker: result.worker_serial.clone(),
                    })
                } else {
                    let mut res = result;
                    res.attempt_id = attempt_id;
                    res.job_id = self.job_id.clone();
                    self.states
                        .insert(chunk_id, ChunkState::Committed(res.clone()));
                    self.completed.push(res.clone());

                    // Update real-time throughput metrics & EMA for the committing worker
                    let bytes = res
                        .output_data
                        .as_ref()
                        .map(|d| d.len() as u64)
                        .unwrap_or(res.records_processed.saturating_mul(8));

                    self.worker_stats
                        .entry(res.worker_serial.clone())
                        .or_insert_with(|| WorkerThroughputStats::new(&res.worker_serial))
                        .update(
                            res.duration_ms,
                            res.records_processed,
                            bytes,
                            self.load_balancing.ema_alpha,
                        );

                    Ok(())
                }
            }
            Some(ChunkState::Pending { .. }) => Err(CommitError::ExpiredAttempt {
                chunk_id,
                received: attempt_id,
                current_state: "Pending".to_string(),
            }),
            Some(ChunkState::Cancelled) => Err(CommitError::Cancelled(chunk_id)),
            None => Err(CommitError::NotFound(chunk_id)),
        }
    }

    /// Backward-compatible completion helper: commits with active in-flight lease attempt_id or 1.
    pub fn complete_chunk(&mut self, chunk_id: u32, result: ChunkResult) {
        let attempt_id = match self.states.get(&chunk_id) {
            Some(ChunkState::InFlight(lease)) => lease.attempt_id,
            _ => self.attempt_counters.get(&chunk_id).copied().unwrap_or(1),
        };
        let _ = self.commit_chunk(chunk_id, attempt_id, result);
    }

    /// Renew the lease of an in-flight chunk (e.g. on worker heartbeat).
    pub fn renew_lease(&mut self, chunk_id: u32, attempt_id: u64, now: Instant) -> bool {
        if let Some(ChunkState::InFlight(lease)) = self.states.get_mut(&chunk_id) {
            if lease.attempt_id == attempt_id {
                lease.expires_at = now + self.config.lease_duration;
                return true;
            }
        }
        false
    }

    /// Watchdog: check in-flight chunks and expire stale leases where `now >= expires_at`.
    /// If retries remaining > 0, decrements retries, transitions to `Pending`, and pushes to the front
    /// of the pending queue for fast reassignment (<= 100 ms).
    /// If retries are exhausted (0 remaining), fails the job explicitly with `JobFailedError`.
    pub fn expire_stale_leases(
        &mut self,
        now: Instant,
    ) -> Result<Vec<StaleLeaseEvent>, JobFailedError> {
        if self.is_cancelled || self.is_failed {
            return Ok(Vec::new());
        }

        let stale_chunks: Vec<(u32, LeaseInfo)> = self
            .states
            .iter()
            .filter_map(|(&id, state)| {
                if let ChunkState::InFlight(lease) = state {
                    if now >= lease.expires_at {
                        return Some((id, lease.clone()));
                    }
                }
                None
            })
            .collect();

        let mut events = Vec::new();

        for (chunk_id, lease) in stale_chunks {
            let retries_left = self.retries.get_mut(&chunk_id).copied().unwrap_or(0);
            if retries_left > 0 {
                let remaining = retries_left - 1;
                self.retries.insert(chunk_id, remaining);
                self.states.insert(
                    chunk_id,
                    ChunkState::Pending {
                        retries_remaining: remaining,
                    },
                );
                self.pending_queue.push_front(chunk_id);
                events.push(StaleLeaseEvent::Requeued {
                    chunk_id,
                    expired_attempt_id: lease.attempt_id,
                    worker_serial: lease.worker_serial,
                    retries_remaining: remaining,
                });
            } else {
                self.is_failed = true;
                let err = JobFailedError {
                    job_id: self.job_id.clone(),
                    chunk_id,
                    max_retries: self.config.max_retries,
                    worker_serial: lease.worker_serial.clone(),
                    reason: "Retry budget exhausted after timeout expiration".to_string(),
                };
                self.failure_reason = Some(err.to_string());
                events.push(StaleLeaseEvent::RetriesExhausted {
                    chunk_id,
                    expired_attempt_id: lease.attempt_id,
                    worker_serial: lease.worker_serial,
                });
                return Err(err);
            }
        }

        Ok(events)
    }

    /// Fail an in-flight chunk and requeue it.
    pub fn fail_and_requeue(&mut self, chunk_id: u32) {
        if let Some(ChunkState::InFlight(lease)) = self.states.get(&chunk_id).cloned() {
            let retries_left = self.retries.get_mut(&chunk_id).copied().unwrap_or(0);
            if retries_left > 0 {
                let remaining = retries_left - 1;
                self.retries.insert(chunk_id, remaining);
                self.states.insert(
                    chunk_id,
                    ChunkState::Pending {
                        retries_remaining: remaining,
                    },
                );
                self.pending_queue.push_front(chunk_id);
            } else {
                self.is_failed = true;
                self.failure_reason = Some(format!(
                    "JobFailed: chunk {} in job '{}' exhausted retry budget ({}) after failure on worker '{}'",
                    chunk_id, self.job_id, self.config.max_retries, lease.worker_serial
                ));
            }
        }
    }

    /// When a node unplugs or disconnects, re-queue all of its in-flight micro-chunks immediately.
    /// Committed chunks are permanent and are never requeued.
    pub fn fail_worker_chunks(&mut self, worker_serial: &str) -> usize {
        let to_requeue: Vec<u32> = self
            .states
            .iter()
            .filter_map(|(&id, state)| {
                if let ChunkState::InFlight(lease) = state {
                    if lease.worker_serial == worker_serial {
                        return Some(id);
                    }
                }
                None
            })
            .collect();

        let count = to_requeue.len();
        for id in to_requeue {
            self.fail_and_requeue(id);
        }
        count
    }

    /// Health fencing: marks a worker as unhealthy/fenced, preventing it from stealing further chunks,
    /// and immediately reclaims all of its in-flight chunks.
    pub fn fence_worker(&mut self, worker_serial: &str) -> Vec<u32> {
        self.fenced_workers.insert(worker_serial.to_string());
        let in_flight_ids: Vec<u32> = self
            .states
            .iter()
            .filter_map(|(&id, state)| {
                if let ChunkState::InFlight(lease) = state {
                    if lease.worker_serial == worker_serial {
                        return Some(id);
                    }
                }
                None
            })
            .collect();

        for &id in &in_flight_ids {
            let rem = self
                .retries
                .get(&id)
                .copied()
                .unwrap_or(self.config.max_retries);
            self.states.insert(
                id,
                ChunkState::Pending {
                    retries_remaining: rem,
                },
            );
            self.pending_queue.push_front(id);
        }

        in_flight_ids
    }

    pub fn is_worker_fenced(&self, worker_serial: &str) -> bool {
        self.fenced_workers.contains(worker_serial)
    }

    pub fn unfence_worker(&mut self, worker_serial: &str) {
        self.fenced_workers.remove(worker_serial);
    }

    /// Cancel the job: cancels pending and in-flight chunks within configured deadline (<= 500 ms),
    /// releasing all worker leases.
    pub fn cancel_job(&mut self, reason: &str) {
        self.is_cancelled = true;
        self.cancel_reason = Some(reason.to_string());
        self.pending_queue.clear();
        for state in self.states.values_mut() {
            if matches!(state, ChunkState::Pending { .. } | ChunkState::InFlight(_)) {
                *state = ChunkState::Cancelled;
            }
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.is_cancelled
    }

    pub fn cancel_reason(&self) -> Option<&str> {
        self.cancel_reason.as_deref()
    }

    pub fn is_failed(&self) -> bool {
        self.is_failed
    }

    pub fn fail_job(&mut self, reason: &str) {
        self.is_failed = true;
        self.failure_reason = Some(reason.to_string());
    }

    pub fn failure_reason(&self) -> Option<&str> {
        self.failure_reason.as_deref()
    }

    pub fn is_complete(&self) -> bool {
        !self.chunks.is_empty()
            && self.completed.len() == self.chunks.len()
            && !self.is_cancelled
            && !self.is_failed
    }

    pub fn pending_count(&self) -> usize {
        self.pending_queue.len()
    }

    pub fn in_flight_count(&self) -> usize {
        self.states
            .values()
            .filter(|s| matches!(s, ChunkState::InFlight(_)))
            .count()
    }

    pub fn completed_count(&self) -> usize {
        self.completed.len()
    }

    pub fn aggregate_results(&self, wall_clock_ms: f64) -> FleetExecutionSummary {
        let mut hasher = Sha256::new();
        let mut total_records = 0u64;
        let mut worker_counts: HashMap<String, u32> = HashMap::new();

        let mut sorted = self.completed.clone();
        sorted.sort_by_key(|c| c.chunk_id);

        let adapter_id = self
            .chunks
            .values()
            .next()
            .map(|c| c.adapter_id.as_str())
            .unwrap_or("unknown")
            .to_string();

        for c in &sorted {
            total_records += c.records_processed;
            *worker_counts.entry(c.worker_serial.clone()).or_insert(0) += 1;

            if let Some(ref data) = c.output_data {
                let actual_chunk_sha = format!("{:x}", Sha256::digest(data));
                if actual_chunk_sha == c.output_sha256 {
                    hasher.update(data);
                } else {
                    hasher.update(c.output_sha256.as_bytes());
                }
            } else if adapter_id == "chunk_transform.v1" {
                if let Some(work) = self.chunks.get(&c.chunk_id) {
                    if let Ok(params) =
                        serde_json::from_value::<ChunkTransformParams>(work.parameters.clone())
                    {
                        let mut buf = Vec::with_capacity((params.record_count * 8) as usize);
                        for i in 0..params.record_count {
                            let val = transform_record(i as u64, params.seed, params.rounds);
                            buf.extend_from_slice(&val.to_be_bytes());
                        }
                        let actual_chunk_sha = format!("{:x}", Sha256::digest(&buf));
                        if actual_chunk_sha == c.output_sha256 {
                            hasher.update(&buf);
                        } else {
                            hasher.update(c.output_sha256.as_bytes());
                        }
                    } else {
                        hasher.update(c.output_sha256.as_bytes());
                    }
                } else {
                    hasher.update(c.output_sha256.as_bytes());
                }
            } else if adapter_id == "image_batch.v1" {
                if let Some(work) = self.chunks.get(&c.chunk_id) {
                    if let Ok(params) =
                        serde_json::from_value::<ImageBatchParams>(work.parameters.clone())
                    {
                        let mut buf = Vec::new();
                        for i in 0..params.image_count {
                            let global_idx = params.start_image_index.wrapping_add(i);
                            process_single_image(&params, global_idx, &mut buf);
                        }
                        let actual_chunk_sha = format!("{:x}", Sha256::digest(&buf));
                        if actual_chunk_sha == c.output_sha256 {
                            hasher.update(&buf);
                        } else {
                            hasher.update(c.output_sha256.as_bytes());
                        }
                    } else {
                        hasher.update(c.output_sha256.as_bytes());
                    }
                } else {
                    hasher.update(c.output_sha256.as_bytes());
                }
            } else if adapter_id == "data_analytics.v1" {
                if let Some(work) = self.chunks.get(&c.chunk_id) {
                    if let Ok(params) =
                        serde_json::from_value::<DataAnalyticsParams>(work.parameters.clone())
                    {
                        let mut buf = Vec::new();
                        for i in 0..params.record_count {
                            let r = params.start_index.wrapping_add(i as u64);
                            let v_raw =
                                params.seed.wrapping_add(r.wrapping_mul(0x517CC1B727220A95))
                                    ^ ((r.wrapping_mul(0x9E3779B97F4A7C15)) >> 17);
                            let v = v_raw as i64;
                            if v >= params.filter_min && v <= params.filter_max {
                                buf.extend_from_slice(&v.to_be_bytes());
                            }
                        }
                        let actual_chunk_sha = format!("{:x}", Sha256::digest(&buf));
                        if actual_chunk_sha == c.output_sha256 {
                            hasher.update(&buf);
                        } else {
                            hasher.update(c.output_sha256.as_bytes());
                        }
                    } else {
                        hasher.update(c.output_sha256.as_bytes());
                    }
                } else {
                    hasher.update(c.output_sha256.as_bytes());
                }
            } else {
                hasher.update(c.output_sha256.as_bytes());
            }
        }

        let combined_sha256 = format!("{:x}", hasher.finalize());
        let throughput = if wall_clock_ms > 0.0 {
            (total_records as f64) / (wall_clock_ms / 1000.0)
        } else {
            0.0
        };

        FleetExecutionSummary {
            adapter_id,
            total_chunks: sorted.len(),
            total_records,
            wall_clock_duration_ms: wall_clock_ms,
            combined_sha256,
            worker_chunk_counts: worker_counts,
            throughput_records_sec: throughput,
            chunk_details: sorted.clone(),
            summary: format!(
                "Fleet processed {} chunks ({} records) in {:.2} ms ({:.0} records/sec)",
                sorted.len(),
                total_records,
                wall_clock_ms,
                throughput
            ),
            worker_stats: self.worker_stats.clone(),
        }
    }
}

/// Validate and aggregate chunk_transform results by reconstructing the stream in strict sequence
/// and comparing the combined SHA-256 digest against single-worker reference execution.
pub fn aggregate_chunk_transform_results(
    chunks: &[ChunkResult],
    work_chunks: &[WorkChunk],
    global_params: &ChunkTransformParams,
) -> Result<String, AggregationError> {
    if chunks.is_empty() {
        if !work_chunks.is_empty() {
            return Err(AggregationError::MissingChunk { expected: 0 });
        }
        return Err(AggregationError::ManifestError(
            "No chunks to aggregate".into(),
        ));
    }

    // Check for duplicate chunk_ids
    let mut seen = HashSet::new();
    for chunk in chunks {
        if !seen.insert(chunk.chunk_id) {
            return Err(AggregationError::DuplicateChunk {
                chunk_id: chunk.chunk_id,
            });
        }
    }

    let mut sorted = chunks.to_vec();
    sorted.sort_by_key(|c| c.chunk_id);

    // 1. Validate contiguous sequence 0..K-1
    for (expected_id, chunk) in sorted.iter().enumerate() {
        if chunk.chunk_id != expected_id as u32 {
            return Err(AggregationError::MissingChunk {
                expected: expected_id as u32,
            });
        }
    }

    // If work_chunks has more chunks than sorted, the next chunk is missing
    if sorted.len() < work_chunks.len() {
        return Err(AggregationError::MissingChunk {
            expected: sorted.len() as u32,
        });
    }

    // 2. Stream reconstructed chunk bytes through SHA-256 hasher
    let mut hasher = Sha256::new();
    let mut total_records = 0u64;

    for chunk in &sorted {
        // Find matching work chunk definition
        let work = work_chunks
            .iter()
            .find(|w| w.chunk_id == chunk.chunk_id)
            .ok_or(AggregationError::MissingChunk {
                expected: chunk.chunk_id,
            })?;

        let params: ChunkTransformParams = serde_json::from_value(work.parameters.clone())
            .map_err(|e| AggregationError::ManifestError(format!("Invalid chunk params: {e}")))?;

        // Reconstruct or extract chunk output bytes
        let chunk_bytes = if let Some(ref data) = chunk.output_data {
            data.clone()
        } else {
            // Deterministically generate transformed chunk records
            let mut buf = Vec::with_capacity((params.record_count as usize) * 8);
            for i in 0..params.record_count {
                let val = transform_record(i as u64, params.seed, params.rounds);
                buf.extend_from_slice(&val.to_be_bytes());
            }
            buf
        };

        // Verify chunk self-integrity
        let mut chunk_hasher = Sha256::new();
        chunk_hasher.update(&chunk_bytes);
        let actual_chunk_sha = format!("{:x}", chunk_hasher.finalize());
        if actual_chunk_sha != chunk.output_sha256 {
            return Err(AggregationError::ChunkIntegrityViolation {
                chunk_id: chunk.chunk_id,
                expected: chunk.output_sha256.clone(),
                actual: actual_chunk_sha,
            });
        }

        hasher.update(&chunk_bytes);
        total_records += chunk.records_processed;
    }

    if total_records != global_params.record_count as u64 {
        return Err(AggregationError::ManifestError(format!(
            "Total records processed mismatch: expected {}, got {}",
            global_params.record_count, total_records
        )));
    }

    let combined_sha256 = format!("{:x}", hasher.finalize());

    // 3. Compute single-worker reference execution
    let ref_out = execute_chunk_transform(global_params);
    if combined_sha256 != ref_out.output_sha256 {
        return Err(AggregationError::ReferenceDigestMismatch {
            actual: combined_sha256,
            reference: ref_out.output_sha256,
        });
    }

    Ok(combined_sha256)
}

/// Validate and aggregate image_batch results by reconstructing the stream in strict sequence,
/// enforcing parameter continuity (start_image_index progression) and parameter consistency,
/// verifying chunk self-integrity, and asserting bit-for-bit SHA-256 parity against
/// single-worker reference execution.
pub fn aggregate_image_batch_results(
    chunks: &[ChunkResult],
    work_chunks: &[WorkChunk],
    global_params: &ImageBatchParams,
) -> Result<String, AggregationError> {
    if chunks.is_empty() {
        if !work_chunks.is_empty() {
            return Err(AggregationError::MissingChunk { expected: 0 });
        }
        return Err(AggregationError::ManifestError(
            "No chunks to aggregate".into(),
        ));
    }

    // 1. Check for duplicate chunk_ids
    let mut seen = HashSet::new();
    for chunk in chunks {
        if !seen.insert(chunk.chunk_id) {
            return Err(AggregationError::DuplicateChunk {
                chunk_id: chunk.chunk_id,
            });
        }
    }

    let mut sorted = chunks.to_vec();
    sorted.sort_by_key(|c| c.chunk_id);

    // 2. Validate contiguous sequence 0..K-1
    for (expected_id, chunk) in sorted.iter().enumerate() {
        if chunk.chunk_id != expected_id as u32 {
            return Err(AggregationError::MissingChunk {
                expected: expected_id as u32,
            });
        }
    }

    if sorted.len() < work_chunks.len() {
        return Err(AggregationError::MissingChunk {
            expected: sorted.len() as u32,
        });
    }

    // 3. Stream reconstructed chunk bytes and verify continuity
    let mut hasher = Sha256::new();
    let mut expected_next_image_index = 0u32;
    let mut _total_records = 0u64;

    for chunk in &sorted {
        let work = work_chunks
            .iter()
            .find(|w| w.chunk_id == chunk.chunk_id)
            .ok_or(AggregationError::MissingChunk {
                expected: chunk.chunk_id,
            })?;

        let params: ImageBatchParams = serde_json::from_value(work.parameters.clone())
            .map_err(|e| AggregationError::ManifestError(format!("Invalid chunk params: {e}")))?;

        // Enforce parameter continuity across chunks
        if params.start_image_index != expected_next_image_index {
            return Err(AggregationError::ParameterContinuityViolation {
                chunk_id: chunk.chunk_id,
                expected: format!("start_image_index = {expected_next_image_index}"),
                actual: format!("start_image_index = {}", params.start_image_index),
            });
        }

        // Enforce parameter and dimension consistency
        if params.width != global_params.width || params.height != global_params.height {
            return Err(AggregationError::ParameterMismatch {
                chunk_id: chunk.chunk_id,
                reason: format!(
                    "dimensions {}x{} != global {}x{}",
                    params.width, params.height, global_params.width, global_params.height
                ),
            });
        }
        if params.seed != global_params.seed {
            return Err(AggregationError::ParameterMismatch {
                chunk_id: chunk.chunk_id,
                reason: format!(
                    "seed 0x{:016X} != global seed 0x{:016X}",
                    params.seed, global_params.seed
                ),
            });
        }
        if params.operation != global_params.operation {
            return Err(AggregationError::ParameterMismatch {
                chunk_id: chunk.chunk_id,
                reason: format!(
                    "operation '{}' != global operation '{}'",
                    params.operation, global_params.operation
                ),
            });
        }

        // Reconstruct or extract chunk output bytes
        let chunk_bytes = if let Some(ref data) = chunk.output_data {
            data.clone()
        } else {
            let mut buf = Vec::new();
            for i in 0..params.image_count {
                let global_idx = params.start_image_index.wrapping_add(i);
                process_single_image(&params, global_idx, &mut buf);
            }
            buf
        };

        // Verify chunk self-integrity
        let mut chunk_hasher = Sha256::new();
        chunk_hasher.update(&chunk_bytes);
        let actual_chunk_sha = format!("{:x}", chunk_hasher.finalize());
        if actual_chunk_sha != chunk.output_sha256 {
            return Err(AggregationError::ChunkIntegrityViolation {
                chunk_id: chunk.chunk_id,
                expected: chunk.output_sha256.clone(),
                actual: actual_chunk_sha,
            });
        }

        hasher.update(&chunk_bytes);
        expected_next_image_index = expected_next_image_index.wrapping_add(params.image_count);
        _total_records += chunk.records_processed;
    }

    if expected_next_image_index != global_params.image_count {
        return Err(AggregationError::ManifestError(format!(
            "Total images processed mismatch: expected {}, got {}",
            global_params.image_count, expected_next_image_index
        )));
    }

    let combined_sha256 = format!("{:x}", hasher.finalize());

    // 4. Compute single-worker reference execution and verify bit-for-bit parity
    let (ref_sha, _total_bytes) = execute_image_batch(global_params);
    if combined_sha256 != ref_sha {
        return Err(AggregationError::ReferenceDigestMismatch {
            actual: combined_sha256,
            reference: ref_sha,
        });
    }

    Ok(combined_sha256)
}

/// Validate and aggregate data_analytics results by reconstructing the filtered record stream
/// in strict sequence, enforcing parameter continuity (start_index progression) and filter consistency,
/// verifying chunk self-integrity, and asserting bit-for-bit parity in SHA-256, total passed records,
/// and XOR accumulator against single-worker reference execution.
pub fn aggregate_data_analytics_results(
    chunks: &[ChunkResult],
    work_chunks: &[WorkChunk],
    global_params: &DataAnalyticsParams,
) -> Result<(String, u64, u64), AggregationError> {
    if chunks.is_empty() {
        if !work_chunks.is_empty() {
            return Err(AggregationError::MissingChunk { expected: 0 });
        }
        return Err(AggregationError::ManifestError(
            "No chunks to aggregate".into(),
        ));
    }

    // 1. Check for duplicate chunk_ids
    let mut seen = HashSet::new();
    for chunk in chunks {
        if !seen.insert(chunk.chunk_id) {
            return Err(AggregationError::DuplicateChunk {
                chunk_id: chunk.chunk_id,
            });
        }
    }

    let mut sorted = chunks.to_vec();
    sorted.sort_by_key(|c| c.chunk_id);

    // 2. Validate contiguous sequence 0..K-1
    for (expected_id, chunk) in sorted.iter().enumerate() {
        if chunk.chunk_id != expected_id as u32 {
            return Err(AggregationError::MissingChunk {
                expected: expected_id as u32,
            });
        }
    }

    if sorted.len() < work_chunks.len() {
        return Err(AggregationError::MissingChunk {
            expected: sorted.len() as u32,
        });
    }

    // 3. Stream reconstructed filtered records and accumulate metrics
    let mut hasher = Sha256::new();
    let mut expected_next_index = 0u64;
    let mut total_passed = 0u64;
    let mut total_xor = 0u64;

    for chunk in &sorted {
        let work = work_chunks
            .iter()
            .find(|w| w.chunk_id == chunk.chunk_id)
            .ok_or(AggregationError::MissingChunk {
                expected: chunk.chunk_id,
            })?;

        let params: DataAnalyticsParams = serde_json::from_value(work.parameters.clone())
            .map_err(|e| AggregationError::ManifestError(format!("Invalid chunk params: {e}")))?;

        // Enforce parameter continuity across chunks
        if params.start_index != expected_next_index {
            return Err(AggregationError::ParameterContinuityViolation {
                chunk_id: chunk.chunk_id,
                expected: format!("start_index = {expected_next_index}"),
                actual: format!("start_index = {}", params.start_index),
            });
        }

        // Enforce parameter consistency
        if params.seed != global_params.seed {
            return Err(AggregationError::ParameterMismatch {
                chunk_id: chunk.chunk_id,
                reason: format!(
                    "seed 0x{:016X} != global seed 0x{:016X}",
                    params.seed, global_params.seed
                ),
            });
        }
        if params.filter_min != global_params.filter_min
            || params.filter_max != global_params.filter_max
        {
            return Err(AggregationError::ParameterMismatch {
                chunk_id: chunk.chunk_id,
                reason: format!(
                    "filter range [{}, {}] != global [{}, {}]",
                    params.filter_min,
                    params.filter_max,
                    global_params.filter_min,
                    global_params.filter_max
                ),
            });
        }

        // Deterministically generate filtered chunk records and compute self-integrity
        let mut chunk_buf = Vec::new();
        let mut chunk_passed = 0u64;
        let mut chunk_xor = 0u64;

        for i in 0..params.record_count {
            let r = params.start_index.wrapping_add(i as u64);
            let v_raw = params.seed.wrapping_add(r.wrapping_mul(0x517CC1B727220A95))
                ^ ((r.wrapping_mul(0x9E3779B97F4A7C15)) >> 17);
            let v = v_raw as i64;
            if v >= params.filter_min && v <= params.filter_max {
                chunk_buf.extend_from_slice(&v.to_be_bytes());
                chunk_passed += 1;
                chunk_xor ^= v_raw;
            }
        }

        let chunk_bytes = if let Some(ref data) = chunk.output_data {
            data.clone()
        } else {
            chunk_buf
        };

        // Verify chunk self-integrity
        let mut chunk_hasher = Sha256::new();
        chunk_hasher.update(&chunk_bytes);
        let actual_chunk_sha = format!("{:x}", chunk_hasher.finalize());
        if actual_chunk_sha != chunk.output_sha256 {
            return Err(AggregationError::ChunkIntegrityViolation {
                chunk_id: chunk.chunk_id,
                expected: chunk.output_sha256.clone(),
                actual: actual_chunk_sha,
            });
        }

        hasher.update(&chunk_bytes);
        total_passed += chunk_passed;
        total_xor ^= chunk_xor;
        expected_next_index = expected_next_index.wrapping_add(params.record_count as u64);
    }

    if expected_next_index != global_params.record_count as u64 {
        return Err(AggregationError::ManifestError(format!(
            "Total records processed mismatch: expected {}, got {}",
            global_params.record_count, expected_next_index
        )));
    }

    let combined_sha256 = format!("{:x}", hasher.finalize());

    // 4. Compute single-worker reference execution and verify parity across SHA, passed, and XOR
    let (ref_sha, ref_passed, ref_xor) = execute_analytics(global_params);
    if combined_sha256 != ref_sha {
        return Err(AggregationError::ReferenceDigestMismatch {
            actual: combined_sha256,
            reference: ref_sha,
        });
    }
    if total_passed != ref_passed {
        return Err(AggregationError::ManifestError(format!(
            "Passed records count mismatch: expected {ref_passed}, got {total_passed}"
        )));
    }
    if total_xor != ref_xor {
        return Err(AggregationError::ManifestError(format!(
            "XOR accumulator mismatch: expected 0x{ref_xor:016X}, got 0x{total_xor:016X}"
        )));
    }

    Ok((combined_sha256, total_passed, total_xor))
}

enum AdapterParams {
    ChunkTransform(ChunkTransformParams),
    ImageBatch(ImageBatchParams),
    DataAnalytics(DataAnalyticsParams),
}

/// Partitions a global workload into K contiguous, non-overlapping WorkChunks
/// with fair remainder distribution and exact adapter-specific parameter offsets.
pub fn partition_workload_chunks(
    adapter_id: &str,
    global_params: &serde_json::Value,
    chunk_count: usize,
) -> Result<Vec<WorkChunk>, PartitionError> {
    if chunk_count == 0 {
        return Err(PartitionError::ZeroChunkCount);
    }

    // 1. Extract total items and validate adapter
    let (total_items, adapter_params) =
        match adapter_id {
            "chunk_transform.v1" => {
                let p: ChunkTransformParams = serde_json::from_value(global_params.clone())
                    .map_err(|e| PartitionError::InvalidParameters {
                        adapter_id: adapter_id.to_string(),
                        details: e.to_string(),
                    })?;
                (p.record_count as u64, AdapterParams::ChunkTransform(p))
            }
            "image_batch.v1" => {
                let p: ImageBatchParams =
                    serde_json::from_value(global_params.clone()).map_err(|e| {
                        PartitionError::InvalidParameters {
                            adapter_id: adapter_id.to_string(),
                            details: e.to_string(),
                        }
                    })?;
                (p.image_count as u64, AdapterParams::ImageBatch(p))
            }
            "data_analytics.v1" => {
                let p: DataAnalyticsParams = serde_json::from_value(global_params.clone())
                    .map_err(|e| PartitionError::InvalidParameters {
                        adapter_id: adapter_id.to_string(),
                        details: e.to_string(),
                    })?;
                (p.record_count as u64, AdapterParams::DataAnalytics(p))
            }
            other => return Err(PartitionError::UnknownAdapter(other.to_string())),
        };

    if total_items == 0 {
        return Err(PartitionError::ZeroWorkloadSize { total_items });
    }

    if (chunk_count as u64) > total_items {
        return Err(PartitionError::ChunkCountExceedsWorkload {
            requested: chunk_count,
            available: total_items,
        });
    }

    // 2. Fair remainder distribution: S_k = floor(N/K) + 1 for k < remainder, else floor(N/K)
    let k = chunk_count as u64;
    let base_size = total_items / k;
    let remainder = total_items % k;

    let mut chunks = Vec::with_capacity(chunk_count);
    let mut current_offset = 0u64;

    for i in 0..chunk_count {
        let chunk_size = if (i as u64) < remainder {
            base_size + 1
        } else {
            base_size
        };

        let chunk_params = match &adapter_params {
            AdapterParams::ChunkTransform(p) => {
                let chunk_seed = p
                    .seed
                    .wrapping_add(current_offset.wrapping_mul(PRNG_MULTIPLIER));
                serde_json::to_value(ChunkTransformParams {
                    record_count: chunk_size as u32,
                    rounds: p.rounds,
                    seed: chunk_seed,
                })
            }
            AdapterParams::ImageBatch(p) => {
                let chunk_start = p.start_image_index.wrapping_add(current_offset as u32);
                serde_json::to_value(ImageBatchParams {
                    image_count: chunk_size as u32,
                    width: p.width,
                    height: p.height,
                    seed: p.seed,
                    operation: p.operation.clone(),
                    start_image_index: chunk_start,
                })
            }
            AdapterParams::DataAnalytics(p) => {
                let chunk_start = p.start_index.wrapping_add(current_offset);
                serde_json::to_value(DataAnalyticsParams {
                    record_count: chunk_size as u32,
                    seed: p.seed,
                    filter_min: p.filter_min,
                    filter_max: p.filter_max,
                    start_index: chunk_start,
                })
            }
        }
        .map_err(|e| PartitionError::SerializationError(e.to_string()))?;

        chunks.push(WorkChunk::new(
            i as u32,
            adapter_id,
            chunk_params,
            chunk_size,
        ));

        current_offset += chunk_size;
    }

    Ok(chunks)
}
