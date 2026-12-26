pub mod health;
pub mod manager;
pub mod work_stealing;

use std::sync::Arc;
use std::time::Instant;
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tracing::{debug, error, info, warn};

pub use health::FleetHealthMonitor;
pub use manager::{FleetManager, WorkerKind, WorkerNode, WorkerNodeState, DEFAULT_HOST_SERIAL};
pub use work_stealing::{
    aggregate_chunk_transform_results, aggregate_data_analytics_results,
    aggregate_image_batch_results, partition_workload_chunks, AggregationError, AttemptKey,
    ChunkKey, ChunkResult, ChunkState, CommitError, FleetExecutionSummary, FleetWorkQueue,
    JobFailedError, LeaseInfo, LoadBalancingConfig, PartitionError, QueueConfig, StaleLeaseEvent,
    WorkChunk, WorkerThroughputStats, PRNG_MULTIPLIER,
};

use crate::adapter::AdapterRegistry;
use crate::error::PocketBridgeError;
use crate::job::{JobExecutionResult, JobState, RemoteJobClient};
use crate::protocol::{read_envelope, write_envelope, AgentRole, Envelope, MessageKind};

#[derive(Debug)]
enum WorkerEvent {
    ConfirmedDisconnect {
        serial: String,
        port: u16,
        reason: String,
    },
    SuspectedTimeout {
        serial: String,
        chunk_id: u32,
        attempt_id: u64,
    },
    ChunkCompleted {
        serial: String,
        chunk_id: u32,
        attempt_id: u64,
    },
    WorkerExited {
        serial: String,
    },
    WatchdogStaleLease {
        worker_serial: String,
        chunk_id: u32,
        expired_attempt_id: u64,
    },
    WatchdogJobFailed {
        reason: String,
    },
    CancellationDetected,
    Heartbeat {
        chunk_id: u32,
        attempt_id: u64,
    },
}

fn is_socket_disconnect(err: &std::io::Error) -> bool {
    use std::io::ErrorKind;
    matches!(
        err.kind(),
        ErrorKind::UnexpectedEof
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::BrokenPipe
            | ErrorKind::NotConnected
    )
}

fn is_confirmed_disconnect_error(err: &PocketBridgeError) -> bool {
    match err {
        PocketBridgeError::Io(io_err) => is_socket_disconnect(io_err),
        PocketBridgeError::ConnectionFailed(_) => true,
        _ => false,
    }
}

pub struct FleetCoordinator;

impl FleetCoordinator {
    /// Execute a distributed workload across a fleet of workers using dynamic work stealing,
    /// lease tracking, health fencing, and failover recovery.
    pub async fn execute_distributed<F>(
        fleet: &mut FleetManager,
        queue: Arc<Mutex<FleetWorkQueue>>,
        progress: F,
    ) -> Result<FleetExecutionSummary, PocketBridgeError>
    where
        F: FnMut(usize, usize, &str) + Send + 'static,
    {
        Self::execute_distributed_with_host(fleet, queue, false, progress).await
    }

    /// Execute a distributed workload across a fleet of workers, optionally including the local host CPU
    /// as an active compute worker in the same coordinated task.
    pub async fn execute_distributed_with_host<F>(
        fleet: &mut FleetManager,
        queue: Arc<Mutex<FleetWorkQueue>>,
        include_host: bool,
        progress: F,
    ) -> Result<FleetExecutionSummary, PocketBridgeError>
    where
        F: FnMut(usize, usize, &str) + Send + 'static,
    {
        if include_host {
            let has_local = fleet
                .nodes
                .iter()
                .any(|n| matches!(n.kind, WorkerKind::LocalCpu { .. }));
            if !has_local {
                fleet.add_local_node(DEFAULT_HOST_SERIAL);
            }
        }

        let nodes_to_execute: Vec<WorkerNode> = fleet
            .active_nodes()
            .into_iter()
            .filter(|n| include_host || n.is_remote())
            .cloned()
            .collect();

        if nodes_to_execute.is_empty() {
            return Err(PocketBridgeError::FleetError(
                "No active workers available in fleet to execute workload".into(),
            ));
        }

        let total_initial_chunks = {
            let q = queue.lock().await;
            q.pending_count()
        };

        info!(
            "Starting distributed execution of {} chunks across {} worker nodes (include_host: {})",
            total_initial_chunks,
            nodes_to_execute.len(),
            include_host
        );

        let t_start = Instant::now();
        let progress_mutex = Arc::new(Mutex::new(progress));

        let (event_tx, mut event_rx) = tokio::sync::mpsc::channel::<WorkerEvent>(64);
        let (abort_tx, abort_rx) = tokio::sync::watch::channel(false);

        // Spawn watchdog loop to monitor leases and worker timeouts
        let watchdog_queue = Arc::clone(&queue);
        let mut watchdog_abort = abort_rx.clone();
        let event_tx_watchdog = event_tx.clone();
        let watchdog_handle = tokio::spawn(async move {
            let tick = std::time::Duration::from_millis(25);
            loop {
                tokio::select! {
                    _ = watchdog_abort.changed() => break,
                    _ = tokio::time::sleep(tick) => {
                        let mut q = watchdog_queue.lock().await;
                        if q.is_cancelled() {
                            let _ = event_tx_watchdog.send(WorkerEvent::CancellationDetected).await;
                            break;
                        }
                        if q.is_failed() {
                            let reason = q.failure_reason().unwrap_or("Queue marked failed").to_string();
                            let _ = event_tx_watchdog.send(WorkerEvent::WatchdogJobFailed { reason }).await;
                            break;
                        }
                        if q.is_complete() {
                            break;
                        }
                        let now = Instant::now();
                        match q.expire_stale_leases(now) {
                            Ok(events) => {
                                for ev in events {
                                    match ev {
                                        StaleLeaseEvent::Requeued {
                                            chunk_id,
                                            expired_attempt_id,
                                            worker_serial,
                                            retries_remaining,
                                        } => {
                                            warn!(
                                                "Watchdog: Chunk {} lease attempt {} expired on worker {}. Requeued ({} retries remaining).",
                                                chunk_id, expired_attempt_id, worker_serial, retries_remaining
                                            );
                                            q.fence_worker(&worker_serial);
                                            let _ = event_tx_watchdog
                                                .send(WorkerEvent::WatchdogStaleLease {
                                                    worker_serial,
                                                    chunk_id,
                                                    expired_attempt_id,
                                                })
                                                .await;
                                        }
                                        StaleLeaseEvent::RetriesExhausted {
                                            chunk_id,
                                            expired_attempt_id,
                                            worker_serial,
                                        } => {
                                            error!(
                                                "Watchdog: Chunk {} attempt {} on worker {} exhausted retry budget!",
                                                chunk_id, expired_attempt_id, worker_serial
                                            );
                                            q.fence_worker(&worker_serial);
                                            let _ = event_tx_watchdog
                                                .send(WorkerEvent::WatchdogStaleLease {
                                                    worker_serial,
                                                    chunk_id,
                                                    expired_attempt_id,
                                                })
                                                .await;
                                        }
                                    }
                                }
                            }
                            Err(job_failed) => {
                                error!("Watchdog: lease expiration triggered job failure: {}", job_failed);
                                q.fence_worker(&job_failed.worker_serial);
                                let _ = event_tx_watchdog
                                    .send(WorkerEvent::WatchdogJobFailed {
                                        reason: job_failed.to_string(),
                                    })
                                    .await;
                                break;
                            }
                        }
                    }
                }
            }
        });

        let has_remote_workers = nodes_to_execute.iter().any(|n| n.is_remote());
        let mut handles = Vec::new();

        for node in &nodes_to_execute {
            let serial = node.serial.clone();
            let queue_clone = Arc::clone(&queue);
            let progress_clone = Arc::clone(&progress_mutex);
            let event_tx_worker = event_tx.clone();
            let mut abort_worker = abort_rx.clone();

            match &node.kind {
                WorkerKind::LocalCpu { .. } => {
                    let handle = tokio::spawn(async move {
                        debug!("Local CPU worker task started for {serial}");
                        let registry = AdapterRegistry::with_all_standard();

                        loop {
                            if *abort_worker.borrow() {
                                break;
                            }

                            // If remote workers are also participating in the fleet, yield cooperatively
                            // while there are pending chunks so that remote TCP handshakes and chunk stealing
                            // can participate fairly without being starved by sub-millisecond local execution.
                            let has_pending = {
                                if let Ok(q) = queue_clone.try_lock() {
                                    q.pending_count() > 0
                                } else {
                                    true
                                }
                            };
                            if has_remote_workers && has_pending {
                                tokio::select! {
                                    _ = abort_worker.changed() => break,
                                    _ = tokio::time::sleep(std::time::Duration::from_millis(2)) => {}
                                }
                            }

                            // 1. Steal next chunk
                            let steal_res = {
                                let mut q = queue_clone.lock().await;
                                if q.is_complete() || q.is_cancelled() || q.is_failed() {
                                    break;
                                }
                                q.steal_next(&serial)
                            };

                            let (chunk, attempt_id) = match steal_res {
                                Some(pair) => pair,
                                None => {
                                    let q = queue_clone.lock().await;
                                    if q.is_complete() || q.is_cancelled() || q.is_failed() {
                                        break;
                                    }
                                    if q.is_worker_fenced(&serial) {
                                        debug!(
                                            "Local worker {serial} is fenced; stopping task loop"
                                        );
                                        break;
                                    }
                                    drop(q);

                                    tokio::select! {
                                        _ = abort_worker.changed() => break,
                                        _ = tokio::time::sleep(std::time::Duration::from_millis(20)) => {}
                                    }
                                    continue;
                                }
                            };

                            // 2. Execute locally
                            let adapter = match registry.get(&chunk.adapter_id) {
                                Some(a) => a,
                                None => {
                                    error!(
                                        "Local worker {serial}: adapter {} not found",
                                        chunk.adapter_id
                                    );
                                    let mut q = queue_clone.lock().await;
                                    q.fail_and_requeue(chunk.chunk_id);
                                    break;
                                }
                            };

                            let params = chunk.parameters.clone();
                            let t_exec = Instant::now();

                            let exec_res = tokio::select! {
                                _ = abort_worker.changed() => {
                                    debug!("Local worker {serial} aborted during execution");
                                    break;
                                }
                                res = tokio::task::spawn_blocking(move || {
                                    adapter.execute_local(&params)
                                }) => res,
                            };

                            let duration_ms = t_exec.elapsed().as_secs_f64() * 1000.0;

                            match exec_res {
                                Ok(Ok(out)) => {
                                    let chunk_result = ChunkResult::new(
                                        "",
                                        chunk.chunk_id,
                                        attempt_id,
                                        serial.clone(),
                                        &out.output_sha256,
                                        duration_ms,
                                        chunk.records_count,
                                    );

                                    let mut q = queue_clone.lock().await;
                                    let commit_res =
                                        q.commit_chunk(chunk.chunk_id, attempt_id, chunk_result);
                                    match commit_res {
                                        Ok(()) => {
                                            let completed = q.completed_count();
                                            let remaining = q.pending_count() + q.in_flight_count();
                                            drop(q);

                                            let mut prog = progress_clone.lock().await;
                                            prog(
                                                completed,
                                                completed + remaining,
                                                &format!(
                                                    "Chunk {} completed by {} in {:.2} ms (sha: {})",
                                                    chunk.chunk_id,
                                                    serial,
                                                    duration_ms,
                                                    if out.output_sha256.len() >= 8 {
                                                        &out.output_sha256[..8]
                                                    } else {
                                                        &out.output_sha256
                                                    }
                                                ),
                                            );

                                            let _ = event_tx_worker
                                                .send(WorkerEvent::ChunkCompleted {
                                                    serial: serial.clone(),
                                                    chunk_id: chunk.chunk_id,
                                                    attempt_id,
                                                })
                                                .await;
                                        }
                                        Err(CommitError::SupersededAttempt {
                                            active,
                                            received,
                                        }) => {
                                            debug!(
                                                "Local chunk {} attempt {} superseded by active attempt {}: result dropped idempotently",
                                                chunk.chunk_id, received, active
                                            );
                                        }
                                        Err(e) => {
                                            warn!(
                                                "Local chunk {} attempt {} commit rejected: {}",
                                                chunk.chunk_id, attempt_id, e
                                            );
                                        }
                                    }
                                }
                                Ok(Err(e)) => {
                                    error!(
                                        "Local execution of chunk {} failed: {}",
                                        chunk.chunk_id, e
                                    );
                                    let mut q = queue_clone.lock().await;
                                    q.fail_and_requeue(chunk.chunk_id);
                                }
                                Err(e) => {
                                    error!("Local worker panic on chunk {}: {}", chunk.chunk_id, e);
                                    let mut q = queue_clone.lock().await;
                                    q.fail_and_requeue(chunk.chunk_id);
                                }
                            }
                        }

                        let _ = event_tx_worker
                            .send(WorkerEvent::WorkerExited {
                                serial: serial.clone(),
                            })
                            .await;
                    });

                    handles.push(handle);
                }
                WorkerKind::RemoteAdb { forwarded_port, .. } => {
                    let port = *forwarded_port;
                    let handle = tokio::spawn(async move {
                        debug!("Worker task started for {} (port {})", serial, port);

                        loop {
                            if *abort_worker.borrow() {
                                break;
                            }

                            // 1. Steal next chunk
                            let steal_res = {
                                let mut q = queue_clone.lock().await;
                                if q.is_complete() || q.is_cancelled() || q.is_failed() {
                                    break;
                                }
                                q.steal_next(&serial)
                            };

                            let (chunk, attempt_id) = match steal_res {
                                Some(pair) => pair,
                                None => {
                                    let q = queue_clone.lock().await;
                                    if q.is_complete() || q.is_cancelled() || q.is_failed() {
                                        break;
                                    }
                                    if q.is_worker_fenced(&serial) {
                                        debug!("Worker {} is fenced; stopping task loop", serial);
                                        break;
                                    }
                                    drop(q);

                                    tokio::select! {
                                        _ = abort_worker.changed() => break,
                                        _ = tokio::time::sleep(std::time::Duration::from_millis(50)) => {}
                                    }
                                    continue;
                                }
                            };

                            // 2. Connect to worker
                            let mut stream = match TcpStream::connect(("127.0.0.1", port)).await {
                                Ok(s) => {
                                    let _ = s.set_nodelay(true);
                                    s
                                }
                                Err(e) => {
                                    error!(
                                        "Failed to connect to worker {} on port {}: {e}",
                                        serial, port
                                    );
                                    let _ = event_tx_worker
                                        .send(WorkerEvent::ConfirmedDisconnect {
                                            serial: serial.clone(),
                                            port,
                                            reason: format!("TCP connect failed: {e}"),
                                        })
                                        .await;
                                    let mut q = queue_clone.lock().await;
                                    q.fence_worker(&serial);
                                    break;
                                }
                            };

                            // Handshake
                            let hello =
                                Envelope::hello("pocketbridge-fleet", "0.1.0", AgentRole::Host);
                            if let Err(e) = write_envelope(&mut stream, &hello).await {
                                error!("Worker {} disconnected during hello write: {e}", serial);
                                let _ = event_tx_worker
                                    .send(WorkerEvent::ConfirmedDisconnect {
                                        serial: serial.clone(),
                                        port,
                                        reason: format!("Hello handshake write error: {e}"),
                                    })
                                    .await;
                                let mut q = queue_clone.lock().await;
                                q.fence_worker(&serial);
                                break;
                            }
                            match read_envelope(&mut stream).await {
                                Ok(reply) if reply.kind == MessageKind::Hello => {
                                    // Handshake ok
                                }
                                Ok(reply) => {
                                    error!(
                                        "Worker {} protocol error: unexpected envelope {:?}",
                                        serial, reply.kind
                                    );
                                    let _ = event_tx_worker
                                        .send(WorkerEvent::ConfirmedDisconnect {
                                            serial: serial.clone(),
                                            port,
                                            reason: format!(
                                                "Unexpected hello reply: {:?}",
                                                reply.kind
                                            ),
                                        })
                                        .await;
                                    let mut q = queue_clone.lock().await;
                                    q.fence_worker(&serial);
                                    break;
                                }
                                Err(e) => {
                                    error!("Worker {} disconnected during hello read: {e}", serial);
                                    let _ = event_tx_worker
                                        .send(WorkerEvent::ConfirmedDisconnect {
                                            serial: serial.clone(),
                                            port,
                                            reason: format!("Hello handshake read error: {e}"),
                                        })
                                        .await;
                                    let mut q = queue_clone.lock().await;
                                    q.fence_worker(&serial);
                                    break;
                                }
                            }

                            // 3. Execute remote chunk
                            let queue_prog = Arc::clone(&queue_clone);
                            let chunk_id_prog = chunk.chunk_id;
                            let event_tx_prog = event_tx_worker.clone();

                            let exec_res: Result<JobExecutionResult, _> = tokio::select! {
                                _ = abort_worker.changed() => {
                                    debug!("Worker {serial} aborted");
                                    break;
                                }
                                res = RemoteJobClient::execute_generic_adapter_job(
                                    &mut stream,
                                    &chunk.adapter_id,
                                    &chunk.parameters,
                                    None,
                                    None,
                                    move |_frac, _msg| {
                                        if let Ok(mut q) = queue_prog.try_lock() {
                                            q.renew_lease(chunk_id_prog, attempt_id, Instant::now());
                                        }
                                        let _ = event_tx_prog.try_send(WorkerEvent::Heartbeat {
                                            chunk_id: chunk_id_prog,
                                            attempt_id,
                                        });
                                    },
                                ) => res,
                            };

                            match exec_res {
                                Ok(res) if res.state == JobState::Succeeded => {
                                    let sha = res.remote_sha256.unwrap_or_default();
                                    let duration = res
                                        .remote_compute_ms
                                        .unwrap_or(res.remote_total_ms.unwrap_or(0.0));
                                    let chunk_result = ChunkResult::new(
                                        "",
                                        chunk.chunk_id,
                                        attempt_id,
                                        serial.clone(),
                                        &sha,
                                        duration,
                                        res.records_processed,
                                    );

                                    let mut q = queue_clone.lock().await;
                                    let commit_res =
                                        q.commit_chunk(chunk.chunk_id, attempt_id, chunk_result);
                                    match commit_res {
                                        Ok(()) => {
                                            let completed = q.completed_count();
                                            let remaining = q.pending_count() + q.in_flight_count();
                                            drop(q);

                                            let mut prog = progress_clone.lock().await;
                                            prog(
                                                completed,
                                                completed + remaining,
                                                &format!(
                                                    "Chunk {} completed by {} in {:.2} ms (sha: {})",
                                                    chunk.chunk_id,
                                                    serial,
                                                    duration,
                                                    if sha.len() >= 8 { &sha[..8] } else { &sha }
                                                ),
                                            );

                                            let _ = event_tx_worker
                                                .send(WorkerEvent::ChunkCompleted {
                                                    serial: serial.clone(),
                                                    chunk_id: chunk.chunk_id,
                                                    attempt_id,
                                                })
                                                .await;
                                        }
                                        Err(CommitError::SupersededAttempt {
                                            active,
                                            received,
                                        }) => {
                                            debug!(
                                                "Remote chunk {} attempt {} on worker {} superseded by active attempt {}: result dropped idempotently",
                                                chunk.chunk_id, received, serial, active
                                            );
                                        }
                                        Err(e) => {
                                            warn!(
                                                "Chunk {} attempt {} result commit rejected: {}",
                                                chunk.chunk_id, attempt_id, e
                                            );
                                        }
                                    }
                                }
                                Ok(res) => {
                                    warn!(
                                        "Chunk {} attempt {} failed on worker {}: state {:?}",
                                        chunk.chunk_id, attempt_id, serial, res.state
                                    );
                                    let _ = event_tx_worker
                                        .send(WorkerEvent::SuspectedTimeout {
                                            serial: serial.clone(),
                                            chunk_id: chunk.chunk_id,
                                            attempt_id,
                                        })
                                        .await;
                                    let mut q = queue_clone.lock().await;
                                    q.fail_and_requeue(chunk.chunk_id);
                                    if q.is_failed() {
                                        let reason = q
                                            .failure_reason()
                                            .unwrap_or("Retry budget exhausted")
                                            .to_string();
                                        let _ = event_tx_worker
                                            .send(WorkerEvent::WatchdogJobFailed { reason })
                                            .await;
                                    }
                                }
                                Err(e) if is_confirmed_disconnect_error(&e) => {
                                    error!("Worker {} confirmed socket disconnect: {e}", serial);
                                    let _ = event_tx_worker
                                        .send(WorkerEvent::ConfirmedDisconnect {
                                            serial: serial.clone(),
                                            port,
                                            reason: format!("Socket IO disconnect: {e}"),
                                        })
                                        .await;
                                    let mut q = queue_clone.lock().await;
                                    q.fence_worker(&serial);
                                    break;
                                }
                                Err(e) => {
                                    warn!(
                                        "Chunk {} execution error on worker {}: {e}. Requeueing...",
                                        chunk.chunk_id, serial
                                    );
                                    let _ = event_tx_worker
                                        .send(WorkerEvent::SuspectedTimeout {
                                            serial: serial.clone(),
                                            chunk_id: chunk.chunk_id,
                                            attempt_id,
                                        })
                                        .await;
                                    let mut q = queue_clone.lock().await;
                                    q.fail_and_requeue(chunk.chunk_id);
                                    if q.is_failed() {
                                        let reason = q
                                            .failure_reason()
                                            .unwrap_or("Retry budget exhausted")
                                            .to_string();
                                        let _ = event_tx_worker
                                            .send(WorkerEvent::WatchdogJobFailed { reason })
                                            .await;
                                    }
                                }
                            }
                        }

                        let _ = event_tx_worker
                            .send(WorkerEvent::WorkerExited {
                                serial: serial.clone(),
                            })
                            .await;
                    });

                    handles.push(handle);
                }
            }
        }

        // Coordinator event-processing loop
        drop(event_tx);
        let mut active_workers: std::collections::HashSet<String> =
            nodes_to_execute.iter().map(|n| n.serial.clone()).collect();

        let tick = std::time::Duration::from_millis(25);
        loop {
            let event = tokio::select! {
                ev = event_rx.recv() => ev,
                _ = tokio::time::sleep(tick) => {
                    let q = queue.lock().await;
                    if q.is_complete() || q.is_cancelled() || q.is_failed() {
                        break;
                    }
                    if active_workers.is_empty() && !q.is_complete() {
                        warn!("All workers disconnected or exited while workload is incomplete!");
                        break;
                    }
                    continue;
                }
            };

            let Some(event) = event else {
                break;
            };

            match event {
                WorkerEvent::ConfirmedDisconnect {
                    serial,
                    port,
                    reason,
                } => {
                    warn!("Worker {serial} (port {port}) confirmed disconnect: {reason}");
                    fleet.mark_state(&serial, WorkerNodeState::Disconnected);
                    fleet.invalidate_session(&serial);
                    let _ = fleet.teardown_node_session(&serial).await;
                    active_workers.remove(&serial);
                }
                WorkerEvent::WorkerExited { serial } => {
                    debug!("Worker {serial} task loop exited");
                    active_workers.remove(&serial);
                }
                WorkerEvent::ChunkCompleted {
                    serial,
                    chunk_id,
                    attempt_id,
                } => {
                    debug!("Worker {serial} completed chunk {chunk_id} (attempt {attempt_id})");
                    let q = queue.lock().await;
                    if q.is_complete() {
                        break;
                    }
                }
                WorkerEvent::SuspectedTimeout {
                    serial,
                    chunk_id,
                    attempt_id,
                } => {
                    debug!("Worker {serial} reported failure/timeout on chunk {chunk_id} (attempt {attempt_id})");
                }
                WorkerEvent::WatchdogStaleLease {
                    worker_serial,
                    chunk_id,
                    expired_attempt_id,
                } => {
                    warn!("Watchdog reported lease expiration for worker {worker_serial} on chunk {chunk_id} (attempt {expired_attempt_id})");
                    fleet.mark_state(&worker_serial, WorkerNodeState::Failed);
                    active_workers.remove(&worker_serial);
                }
                WorkerEvent::WatchdogJobFailed { reason } => {
                    error!("Watchdog reported job failure: {reason}");
                    break;
                }
                WorkerEvent::CancellationDetected => {
                    debug!("Cancellation detected by watchdog");
                    break;
                }
                WorkerEvent::Heartbeat {
                    chunk_id,
                    attempt_id,
                } => {
                    let mut q = queue.lock().await;
                    q.renew_lease(chunk_id, attempt_id, Instant::now());
                }
            }

            let q = queue.lock().await;
            if q.is_complete() || q.is_cancelled() || q.is_failed() {
                break;
            }
            if active_workers.is_empty() && !q.is_complete() {
                warn!("All workers disconnected, fenced, or exited while workload is incomplete!");
                break;
            }
        }

        // Drain any pending buffered events (such as late disconnects) before terminating
        while let Ok(event) = event_rx.try_recv() {
            match event {
                WorkerEvent::ConfirmedDisconnect {
                    serial,
                    port,
                    reason,
                } => {
                    warn!("Post-loop drain: Worker {serial} (port {port}) confirmed disconnect: {reason}");
                    fleet.mark_state(&serial, WorkerNodeState::Disconnected);
                    fleet.invalidate_session(&serial);
                    let _ = fleet.teardown_node_session(&serial).await;
                    active_workers.remove(&serial);
                }
                WorkerEvent::WorkerExited { serial } => {
                    debug!("Post-loop drain: Worker {serial} exited");
                    active_workers.remove(&serial);
                }
                WorkerEvent::WatchdogStaleLease { worker_serial, .. } => {
                    fleet.mark_state(&worker_serial, WorkerNodeState::Failed);
                    active_workers.remove(&worker_serial);
                }
                _ => {}
            }
        }

        // Signal abort to watchdog and workers
        let _ = abort_tx.send(true);
        for h in &handles {
            h.abort();
        }
        watchdog_handle.abort();
        let _ = watchdog_handle.await;
        for h in handles {
            let _ = h.await;
        }

        let wall_clock_ms = t_start.elapsed().as_secs_f64() * 1000.0;
        let mut q = queue.lock().await;

        if q.is_failed() {
            let reason = q.failure_reason().unwrap_or("Retry budget exhausted");
            return Err(PocketBridgeError::FleetError(format!(
                "JobFailed: {reason}. Detailed report: fleet execution aborted due to retry budget exhaustion."
            )));
        }

        if q.is_cancelled() {
            let reason = q.cancel_reason().unwrap_or("Job cancelled");
            return Err(PocketBridgeError::FleetError(format!(
                "JobCancelled: {reason}"
            )));
        }

        if !q.is_complete() {
            if !q.is_failed() {
                q.fail_job("All active workers failed or disconnected");
            }
            return Err(PocketBridgeError::FleetError(format!(
                "JobFailed: Fleet execution incomplete: only {} of {} chunks completed. Detailed failure report: all active workers failed or disconnected.",
                q.completed_count(),
                total_initial_chunks
            )));
        }

        let summary = q.aggregate_results(wall_clock_ms);
        Ok(summary)
    }
}
