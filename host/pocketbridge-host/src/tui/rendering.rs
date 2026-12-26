use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::sync::{oneshot, Mutex, RwLock};

use pocketbridge_core::{
    partition_frame_range, slice_canvas_tiles, stitch_tile_packets, AgentRole,
    DistributedRenderingAdapter, FramePartition, PocketBridgeError, RemoteJobClient, RenderJob,
    RenderingAdapter, SessionBroker, StreamMux, TileCoordinates, TilePacket, TransportKind,
    TransportPreference, TransportStream, UnifiedTransport, VerificationMode, DEFAULT_PORT,
    RENDERING_ADAPTER_ID,
};

pub type SharedRenderOptions = Arc<RwLock<RenderDispatchOptions>>;
pub type SharedAoaMuxSlot = Arc<Mutex<Option<Arc<StreamMux>>>>;

#[derive(Debug, Clone)]
pub enum RenderDispatcherCommand {
    Start,
    Stop,
    SubmitJob(RenderJob),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum RenderDispatcherEvent {
    Started {
        socket_path: PathBuf,
    },
    Stopped,
    JobStarted {
        job_id: String,
        total_slices: usize,
        mode: String,
    },
    SliceProgress {
        job_id: String,
        completed_slices: usize,
        total_slices: usize,
        message: String,
    },
    JobCompleted {
        job_id: String,
        output_path: PathBuf,
        bytes_written: usize,
        sha256: String,
        duration_ms: u64,
        slices: usize,
    },
    JobFailed {
        job_id: String,
        error: String,
    },
}

#[derive(Debug, Clone)]
pub struct RenderDispatchOptions {
    pub worker_port: u16,
    pub lan_host: Option<(String, u16)>,
    pub pairing_code: Option<String>,
    pub require_auth: bool,
    pub adb_fallback: bool,
}

impl Default for RenderDispatchOptions {
    fn default() -> Self {
        Self {
            worker_port: DEFAULT_PORT,
            lan_host: None,
            pairing_code: std::env::var("POCKETBRIDGE_PAIR_CODE").ok(),
            require_auth: true,
            adb_fallback: false,
        }
    }
}

pub fn default_render_socket_path() -> PathBuf {
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(home)
        .join(".pocketbridge")
        .join("render.sock")
}

pub struct RenderDispatcherManager {
    socket_path: PathBuf,
    options: SharedRenderOptions,
    aoa_mux_slot: Option<SharedAoaMuxSlot>,
    session_broker: Option<Arc<SessionBroker>>,
    event_tx: UnboundedSender<RenderDispatcherEvent>,
}

impl RenderDispatcherManager {
    pub fn new(event_tx: UnboundedSender<RenderDispatcherEvent>) -> Self {
        Self {
            socket_path: default_render_socket_path(),
            options: Arc::new(RwLock::new(RenderDispatchOptions::default())),
            aoa_mux_slot: None,
            session_broker: None,
            event_tx,
        }
    }

    pub fn with_socket_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.socket_path = path.into();
        self
    }

    pub fn with_options(mut self, options: RenderDispatchOptions) -> Self {
        self.options = Arc::new(RwLock::new(options));
        self
    }

    pub fn with_shared_options(mut self, options: SharedRenderOptions) -> Self {
        self.options = options;
        self
    }

    pub fn with_aoa_mux_slot(mut self, slot: SharedAoaMuxSlot) -> Self {
        self.aoa_mux_slot = Some(slot);
        self
    }

    pub fn with_session_broker(mut self, broker: Arc<SessionBroker>) -> Self {
        self.session_broker = Some(broker);
        self
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub async fn run(self, mut cmd_rx: UnboundedReceiver<RenderDispatcherCommand>) {
        let mut listener_stop_tx: Option<oneshot::Sender<()>> = None;
        let mut listener_task: Option<tokio::task::JoinHandle<()>> = None;
        let mut active = false;

        while let Some(cmd) = cmd_rx.recv().await {
            match cmd {
                RenderDispatcherCommand::Start => {
                    if active {
                        continue;
                    }
                    if let Some(parent) = self.socket_path.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    if self.socket_path.exists() {
                        let _ = std::fs::remove_file(&self.socket_path);
                    }

                    match UnixListener::bind(&self.socket_path) {
                        Ok(listener) => {
                            #[cfg(unix)]
                            {
                                use std::os::unix::fs::PermissionsExt;
                                let _ = std::fs::set_permissions(
                                    &self.socket_path,
                                    std::fs::Permissions::from_mode(0o600),
                                );
                            }
                            active = true;
                            let _ = self.event_tx.send(RenderDispatcherEvent::Started {
                                socket_path: self.socket_path.clone(),
                            });

                            let (stop_tx, mut stop_rx) = oneshot::channel::<()>();
                            listener_stop_tx = Some(stop_tx);
                            let event_tx_clone = self.event_tx.clone();
                            let opts_clone = Arc::clone(&self.options);
                            let aoa_slot_clone = self.aoa_mux_slot.clone();
                            let broker_clone = self.session_broker.clone();
                            let sock_path_clone = self.socket_path.clone();

                            listener_task = Some(tokio::spawn(async move {
                                loop {
                                    tokio::select! {
                                        _ = &mut stop_rx => break,
                                        accept_res = listener.accept() => {
                                            match accept_res {
                                                Ok((stream, _)) => {
                                                    let ev_tx = event_tx_clone.clone();
                                                    let opts = Arc::clone(&opts_clone);
                                                    let aoa_slot = aoa_slot_clone.clone();
                                                    let broker = broker_clone.clone();
                                                    tokio::spawn(async move {
                                                        handle_unix_socket_client(
                                                            stream, opts, aoa_slot, broker, ev_tx,
                                                        )
                                                        .await;
                                                    });
                                                }
                                                Err(e) => {
                                                    let _ = event_tx_clone.send(RenderDispatcherEvent::JobFailed {
                                                        job_id: "dispatcher".into(),
                                                        error: format!("Unix socket accept error: {e}"),
                                                    });
                                                    break;
                                                }
                                            }
                                        }
                                    }
                                }
                                let _ = std::fs::remove_file(&sock_path_clone);
                            }));
                        }
                        Err(e) => {
                            let _ = self.event_tx.send(RenderDispatcherEvent::JobFailed {
                                job_id: "dispatcher".into(),
                                error: format!(
                                    "Failed to bind render socket {}: {e}",
                                    self.socket_path.display()
                                ),
                            });
                        }
                    }
                }
                RenderDispatcherCommand::Stop => {
                    if let Some(tx) = listener_stop_tx.take() {
                        let _ = tx.send(());
                    }
                    if let Some(task) = listener_task.take() {
                        let _ = task.await;
                    }
                    if self.socket_path.exists() {
                        let _ = std::fs::remove_file(&self.socket_path);
                    }
                    if active {
                        active = false;
                        let _ = self.event_tx.send(RenderDispatcherEvent::Stopped);
                    }
                }
                RenderDispatcherCommand::SubmitJob(job) => {
                    let ev_tx = self.event_tx.clone();
                    let opts_arc = Arc::clone(&self.options);
                    let aoa_slot = self.aoa_mux_slot.clone();
                    let broker = self.session_broker.clone();
                    tokio::spawn(async move {
                        let opts = opts_arc.read().await.clone();
                        release_idle_aoa_mux_slot(aoa_slot.as_ref(), broker.as_ref()).await;
                        let _ = dispatch_render_job(job, &opts, &ev_tx, None).await;
                    });
                }
            }
        }

        if let Some(tx) = listener_stop_tx.take() {
            let _ = tx.send(());
        }
        if let Some(task) = listener_task.take() {
            let _ = task.await;
        }
        if self.socket_path.exists() {
            let _ = std::fs::remove_file(&self.socket_path);
        }
    }
}

pub fn spawn_render_dispatcher(
    socket_path: Option<PathBuf>,
    options: RenderDispatchOptions,
    cmd_rx: UnboundedReceiver<RenderDispatcherCommand>,
    event_tx: UnboundedSender<RenderDispatcherEvent>,
) -> tokio::task::JoinHandle<()> {
    let mut mgr = RenderDispatcherManager::new(event_tx).with_options(options);
    if let Some(path) = socket_path {
        mgr = mgr.with_socket_path(path);
    }
    tokio::spawn(mgr.run(cmd_rx))
}

pub fn spawn_render_dispatcher_shared(
    socket_path: Option<PathBuf>,
    options: SharedRenderOptions,
    aoa_mux_slot: Option<SharedAoaMuxSlot>,
    session_broker: Option<Arc<SessionBroker>>,
    cmd_rx: UnboundedReceiver<RenderDispatcherCommand>,
    event_tx: UnboundedSender<RenderDispatcherEvent>,
) -> tokio::task::JoinHandle<()> {
    let mut mgr = RenderDispatcherManager::new(event_tx).with_shared_options(options);
    if let Some(path) = socket_path {
        mgr = mgr.with_socket_path(path);
    }
    if let Some(slot) = aoa_mux_slot {
        mgr = mgr.with_aoa_mux_slot(slot);
    }
    if let Some(broker) = session_broker {
        mgr = mgr.with_session_broker(broker);
    }
    tokio::spawn(mgr.run(cmd_rx))
}

/// Release any idle AOA `StreamMux` held by TUI telemetry / `SessionBroker` so USB
/// Interface 0 is free before opening a dedicated `UnifiedTransport` session.
pub async fn release_idle_aoa_mux_slot(
    aoa_mux_slot: Option<&SharedAoaMuxSlot>,
    session_broker: Option<&Arc<SessionBroker>>,
) {
    let mut released_aoa = false;
    if let Some(slot) = aoa_mux_slot {
        let mut guard = slot.lock().await;
        let is_aoa = guard
            .as_ref()
            .map(|m| m.kind() == TransportKind::Aoa)
            .unwrap_or(false);
        if is_aoa {
            if let Some(mux) = guard.take() {
                mux.shutdown();
                drop(mux);
                released_aoa = true;
            }
        }
    }
    if released_aoa {
        if let Some(broker) = session_broker {
            broker.clear().await;
        }
        tokio::task::yield_now().await;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn handle_unix_socket_client(
    stream: UnixStream,
    options: SharedRenderOptions,
    aoa_mux_slot: Option<SharedAoaMuxSlot>,
    session_broker: Option<Arc<SessionBroker>>,
    event_tx: UnboundedSender<RenderDispatcherEvent>,
) {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();

    let Ok(Some(line)) = lines.next_line().await else {
        return;
    };

    let job: RenderJob = match serde_json::from_str(&line) {
        Ok(j) => j,
        Err(e) => {
            let err_ev = RenderDispatcherEvent::JobFailed {
                job_id: "invalid".into(),
                error: format!("Invalid RenderJob JSON: {e}"),
            };
            let _ = event_tx.send(err_ev.clone());
            if let Ok(json_line) = serde_json::to_string(&err_ev) {
                let _ = writer.write_all(format!("{json_line}\n").as_bytes()).await;
            }
            return;
        }
    };

    let opts = options.read().await.clone();
    release_idle_aoa_mux_slot(aoa_mux_slot.as_ref(), session_broker.as_ref()).await;
    let _ = dispatch_render_job(job, &opts, &event_tx, Some(&mut writer)).await;
}

async fn connect_authenticated_worker(
    opts: &RenderDispatchOptions,
) -> Result<TransportStream, PocketBridgeError> {
    let mut transport = UnifiedTransport::new(opts.worker_port)
        .with_require_auth(opts.require_auth)
        .with_adb_fallback(opts.adb_fallback);

    if let Some((ref host, port)) = opts.lan_host {
        transport = transport
            .with_lan_host(host, port)
            .with_preference(TransportPreference::LanOnly);
    } else if opts.adb_fallback {
        transport = transport.with_preference(TransportPreference::Auto);
    } else {
        transport = transport.with_preference(TransportPreference::AoaOrLan);
    }

    if let Some(ref code) = opts.pairing_code {
        transport = transport.with_pairing_code(code);
    }

    let (stream, _hello, _kind) = transport
        .connect_and_handshake(
            "pocketbridge-render-dispatcher",
            env!("CARGO_PKG_VERSION"),
            AgentRole::Host,
        )
        .await?;
    Ok(stream)
}

async fn emit_event(
    event: RenderDispatcherEvent,
    event_tx: &UnboundedSender<RenderDispatcherEvent>,
    mut socket_writer: Option<&mut tokio::net::unix::OwnedWriteHalf>,
) {
    let _ = event_tx.send(event.clone());
    if let Some(ref mut w) = socket_writer {
        if let Ok(line) = serde_json::to_string(&event) {
            let _ = w.write_all(format!("{line}\n").as_bytes()).await;
            let _ = w.flush().await;
        }
    }
}

/// Slice/partition `RenderJob`, dispatch slices over authenticated `UnifiedTransport`
/// (`distributed_rendering.v1`), verify `RESULT_CHUNK` + `RESULT_MANIFEST` (`output_sha256`),
/// stitch rendered outputs, and write the output file.
pub async fn dispatch_render_job(
    job: RenderJob,
    opts: &RenderDispatchOptions,
    event_tx: &UnboundedSender<RenderDispatcherEvent>,
    mut socket_writer: Option<&mut tokio::net::unix::OwnedWriteHalf>,
) -> Result<RenderDispatcherEvent, PocketBridgeError> {
    let started = Instant::now();

    if job.width == 0 || job.height == 0 {
        let err_msg = format!(
            "Invalid canvas dimensions: {}x{} (must be > 0)",
            job.width, job.height
        );
        let ev = RenderDispatcherEvent::JobFailed {
            job_id: job.job_id.clone(),
            error: err_msg.clone(),
        };
        emit_event(ev, event_tx, socket_writer.as_deref_mut()).await;
        return Err(PocketBridgeError::AdapterError(err_msg));
    }
    if job.scene_path.trim().is_empty() || job.output_path.trim().is_empty() {
        let err_msg = "RenderJob scene_path and output_path must be non-empty".to_string();
        let ev = RenderDispatcherEvent::JobFailed {
            job_id: job.job_id.clone(),
            error: err_msg.clone(),
        };
        emit_event(ev, event_tx, socket_writer.as_deref_mut()).await;
        return Err(PocketBridgeError::AdapterError(err_msg));
    }
    if job.start_frame > job.end_frame {
        let err_msg = format!(
            "Invalid frame range: start_frame ({}) > end_frame ({})",
            job.start_frame, job.end_frame
        );
        let ev = RenderDispatcherEvent::JobFailed {
            job_id: job.job_id.clone(),
            error: err_msg.clone(),
        };
        emit_event(ev, event_tx, socket_writer.as_deref_mut()).await;
        return Err(PocketBridgeError::AdapterError(err_msg));
    }

    let mut stream = match connect_authenticated_worker(opts).await {
        Ok(s) => s,
        Err(e) => {
            let err_msg = format!("Failed to connect to authenticated render worker: {e}");
            let ev = RenderDispatcherEvent::JobFailed {
                job_id: job.job_id.clone(),
                error: err_msg.clone(),
            };
            emit_event(ev, event_tx, socket_writer.as_deref_mut()).await;
            return Err(e);
        }
    };

    let adapter = DistributedRenderingAdapter::new(job.backend.clone());
    let is_tiled = job.start_frame == job.end_frame;

    if is_tiled {
        let tw = job
            .tile_width
            .unwrap_or_else(|| (job.width / 2).max(1))
            .min(job.width);
        let th = job
            .tile_height
            .unwrap_or_else(|| (job.height / 2).max(1))
            .min(job.height);

        let tiles: Vec<TileCoordinates> = match slice_canvas_tiles(job.width, job.height, tw, th) {
            Ok(t) => t,
            Err(e) => {
                let err_msg = format!("Tile slicing failed: {e}");
                let ev = RenderDispatcherEvent::JobFailed {
                    job_id: job.job_id.clone(),
                    error: err_msg.clone(),
                };
                emit_event(ev, event_tx, socket_writer.as_deref_mut()).await;
                return Err(e.into());
            }
        };

        let total_slices = tiles.len();
        emit_event(
            RenderDispatcherEvent::JobStarted {
                job_id: job.job_id.clone(),
                total_slices,
                mode: format!("spatial_tiles ({}x{})", tw, th),
            },
            event_tx,
            socket_writer.as_deref_mut(),
        )
        .await;

        let mut packets = Vec::with_capacity(total_slices);
        for (idx, tc) in tiles.into_iter().enumerate() {
            let cli_cmd = adapter
                .build_renderer_command(&job, Some(&tc), None)
                .unwrap_or_default();
            let slice_params = serde_json::json!({
                "job_id": job.job_id,
                "mode": "tile",
                "backend": job.backend.as_str(),
                "scene_path": job.scene_path,
                "output_path": job.output_path,
                "output_format": job.output_format,
                "width": job.width,
                "height": job.height,
                "pixel_format": job.pixel_format.as_str(),
                "tile": tc,
                "command": cli_cmd,
            });

            let remote_out = RemoteJobClient::execute_generic_adapter_job_full(
                &mut stream,
                RENDERING_ADAPTER_ID,
                &slice_params,
                None,
                None,
                VerificationMode::SemanticStructural,
                |_, _| {},
                None,
            )
            .await;

            let remote_out = match remote_out {
                Ok(out) => out,
                Err(e) => {
                    let err_msg = format!("Tile {} dispatch failed: {e}", tc.tile_index);
                    let ev = RenderDispatcherEvent::JobFailed {
                        job_id: job.job_id.clone(),
                        error: err_msg.clone(),
                    };
                    emit_event(ev, event_tx, socket_writer.as_deref_mut()).await;
                    return Err(e);
                }
            };

            if !remote_out.execution.outputs_match {
                let err_msg = remote_out
                    .execution
                    .error_message
                    .unwrap_or_else(|| format!("Tile {} verification failed", tc.tile_index));
                let ev = RenderDispatcherEvent::JobFailed {
                    job_id: job.job_id.clone(),
                    error: err_msg.clone(),
                };
                emit_event(ev, event_tx, socket_writer.as_deref_mut()).await;
                return Err(PocketBridgeError::AdapterError(err_msg));
            }

            let expected_len = tc.expected_byte_len(job.pixel_format);
            if remote_out.output_bytes.len() != expected_len {
                let err_msg = format!(
                    "Tile {} returned {} bytes, expected {} bytes for {}x{} {:?}",
                    tc.tile_index,
                    remote_out.output_bytes.len(),
                    expected_len,
                    tc.width,
                    tc.height,
                    job.pixel_format
                );
                let ev = RenderDispatcherEvent::JobFailed {
                    job_id: job.job_id.clone(),
                    error: err_msg.clone(),
                };
                emit_event(ev, event_tx, socket_writer.as_deref_mut()).await;
                return Err(PocketBridgeError::AdapterError(err_msg));
            }

            packets.push(TilePacket::with_worker(
                tc,
                remote_out.output_bytes,
                "worker",
            ));

            emit_event(
                RenderDispatcherEvent::SliceProgress {
                    job_id: job.job_id.clone(),
                    completed_slices: idx + 1,
                    total_slices,
                    message: format!(
                        "Tile {}/{} ({}x{} at {},{}) verified",
                        idx + 1,
                        total_slices,
                        tc.width,
                        tc.height,
                        tc.x,
                        tc.y
                    ),
                },
                event_tx,
                socket_writer.as_deref_mut(),
            )
            .await;
        }

        let stitched = match stitch_tile_packets(&packets, job.width, job.height, job.pixel_format)
        {
            Ok(buf) => buf,
            Err(e) => {
                let err_msg = format!("Tile stitching failed: {e}");
                let ev = RenderDispatcherEvent::JobFailed {
                    job_id: job.job_id.clone(),
                    error: err_msg.clone(),
                };
                emit_event(ev, event_tx, socket_writer.as_deref_mut()).await;
                return Err(e.into());
            }
        };

        write_output_and_finish(
            &job,
            &stitched,
            total_slices,
            started.elapsed(),
            event_tx,
            socket_writer,
        )
        .await
    } else {
        let total_frames = (job.end_frame - job.start_frame + 1) as usize;
        let partitions: Vec<FramePartition> =
            match partition_frame_range(job.start_frame, job.end_frame, total_frames.min(4)) {
                Ok(p) => p,
                Err(e) => {
                    let err_msg = format!("Frame partitioning failed: {e}");
                    let ev = RenderDispatcherEvent::JobFailed {
                        job_id: job.job_id.clone(),
                        error: err_msg.clone(),
                    };
                    emit_event(ev, event_tx, socket_writer.as_deref_mut()).await;
                    return Err(e.into());
                }
            };

        let total_slices = partitions.len();
        emit_event(
            RenderDispatcherEvent::JobStarted {
                job_id: job.job_id.clone(),
                total_slices,
                mode: format!("frame_partitions ({}..={})", job.start_frame, job.end_frame),
            },
            event_tx,
            socket_writer.as_deref_mut(),
        )
        .await;

        let mut combined_bytes = Vec::new();
        for (idx, part) in partitions.into_iter().enumerate() {
            let cli_cmd = adapter
                .build_renderer_command(&job, None, Some((part.start_frame, part.end_frame)))
                .unwrap_or_default();
            let slice_params = serde_json::json!({
                "job_id": job.job_id,
                "mode": "frames",
                "backend": job.backend.as_str(),
                "scene_path": job.scene_path,
                "output_path": job.output_path,
                "output_format": job.output_format,
                "width": job.width,
                "height": job.height,
                "pixel_format": job.pixel_format.as_str(),
                "start_frame": part.start_frame,
                "end_frame": part.end_frame,
                "frame_count": part.frame_count,
                "command": cli_cmd,
            });

            let remote_out = RemoteJobClient::execute_generic_adapter_job_full(
                &mut stream,
                RENDERING_ADAPTER_ID,
                &slice_params,
                None,
                None,
                VerificationMode::SemanticStructural,
                |_, _| {},
                None,
            )
            .await;

            let remote_out = match remote_out {
                Ok(out) => out,
                Err(e) => {
                    let err_msg = format!(
                        "Frame partition {}..={} dispatch failed: {e}",
                        part.start_frame, part.end_frame
                    );
                    let ev = RenderDispatcherEvent::JobFailed {
                        job_id: job.job_id.clone(),
                        error: err_msg.clone(),
                    };
                    emit_event(ev, event_tx, socket_writer.as_deref_mut()).await;
                    return Err(e);
                }
            };

            if !remote_out.execution.outputs_match {
                let err_msg = remote_out.execution.error_message.unwrap_or_else(|| {
                    format!(
                        "Frame partition {}..={} verification failed",
                        part.start_frame, part.end_frame
                    )
                });
                let ev = RenderDispatcherEvent::JobFailed {
                    job_id: job.job_id.clone(),
                    error: err_msg.clone(),
                };
                emit_event(ev, event_tx, socket_writer.as_deref_mut()).await;
                return Err(PocketBridgeError::AdapterError(err_msg));
            }

            if remote_out.output_bytes.is_empty()
                || remote_out.manifest.output_size_bytes == 0
                || remote_out.output_bytes.len() != remote_out.manifest.output_size_bytes
            {
                let err_msg = format!(
                    "Frame partition {}..={} returned invalid payload length: got {} bytes, manifest declared {} bytes",
                    part.start_frame,
                    part.end_frame,
                    remote_out.output_bytes.len(),
                    remote_out.manifest.output_size_bytes
                );
                let ev = RenderDispatcherEvent::JobFailed {
                    job_id: job.job_id.clone(),
                    error: err_msg.clone(),
                };
                emit_event(ev, event_tx, socket_writer.as_deref_mut()).await;
                return Err(PocketBridgeError::AdapterError(err_msg));
            }

            combined_bytes.extend_from_slice(&remote_out.output_bytes);
            emit_event(
                RenderDispatcherEvent::SliceProgress {
                    job_id: job.job_id.clone(),
                    completed_slices: idx + 1,
                    total_slices,
                    message: format!(
                        "Frames {}..={} ({}/{}) verified",
                        part.start_frame,
                        part.end_frame,
                        idx + 1,
                        total_slices
                    ),
                },
                event_tx,
                socket_writer.as_deref_mut(),
            )
            .await;
        }

        write_output_and_finish(
            &job,
            &combined_bytes,
            total_slices,
            started.elapsed(),
            event_tx,
            socket_writer,
        )
        .await
    }
}

async fn write_output_and_finish(
    job: &RenderJob,
    output_bytes: &[u8],
    slices: usize,
    elapsed: Duration,
    event_tx: &UnboundedSender<RenderDispatcherEvent>,
    socket_writer: Option<&mut tokio::net::unix::OwnedWriteHalf>,
) -> Result<RenderDispatcherEvent, PocketBridgeError> {
    let out_path = PathBuf::from(&job.output_path);
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::write(&out_path, output_bytes)?;

    let mut hasher = Sha256::new();
    hasher.update(output_bytes);
    let sha256 = format!("{:x}", hasher.finalize());

    let ev = RenderDispatcherEvent::JobCompleted {
        job_id: job.job_id.clone(),
        output_path: out_path,
        bytes_written: output_bytes.len(),
        sha256,
        duration_ms: elapsed.as_millis() as u64,
        slices,
    };
    emit_event(ev.clone(), event_tx, socket_writer).await;
    Ok(ev)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pocketbridge_core::protocol::{
        read_envelope, write_envelope, Envelope, MessageKind, ResultChunkPayload,
        ResultManifestPayload, SubmitJobPayload,
    };
    use pocketbridge_core::WorkerAuthState;
    use tokio::net::TcpListener;

    fn b64(input: &[u8]) -> String {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for c in input.chunks(3) {
            let b0 = c[0] as u32;
            let b1 = if c.len() > 1 { c[1] as u32 } else { 0 };
            let b2 = if c.len() > 2 { c[2] as u32 } else { 0 };
            let tri = (b0 << 16) | (b1 << 8) | b2;
            out.push(T[((tri >> 18) & 0x3F) as usize] as char);
            out.push(T[((tri >> 12) & 0x3F) as usize] as char);
            out.push(if c.len() > 1 {
                T[((tri >> 6) & 0x3F) as usize] as char
            } else {
                '='
            });
            out.push(if c.len() > 2 {
                T[(tri & 0x3F) as usize] as char
            } else {
                '='
            });
        }
        out
    }

    #[tokio::test]
    async fn multiframe_job_from_default_uses_frame_partitions_not_tile_mode() {
        let tmp = tempfile::tempdir().unwrap();
        let out_path = tmp.path().join("anim.bin");

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let w_port = listener.local_addr().unwrap().port();
        let (stop_tx, mut stop_rx) = oneshot::channel::<()>();

        tokio::spawn(async move {
            let mut st = WorkerAuthState::new("w-mf").with_code("123456");
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    res = listener.accept() => {
                        let Ok((mut s, _)) = res else { break };
                        if st.authenticate_stream(&mut s, "W", "1.0").await.is_err() {
                            continue;
                        }
                        while let Ok(env) = read_envelope(&mut s).await {
                            if env.kind != MessageKind::SubmitJob {
                                continue;
                            }
                            let req: SubmitJobPayload = serde_json::from_value(env.payload).unwrap();
                            write_envelope(&mut s, &Envelope::job_accepted(&req.job_id, "a1", 1))
                                .await
                                .unwrap();
                            assert_eq!(req.input_parameters["mode"], "frames");
                            let bytes = vec![0x2Au8; 16];
                            let sha = format!("{:x}", Sha256::digest(&bytes));
                            write_envelope(
                                &mut s,
                                &Envelope::result_chunk(ResultChunkPayload {
                                    job_id: req.job_id.clone(),
                                    chunk_index: 0,
                                    total_chunks: 1,
                                    data_base64: b64(&bytes),
                                    sha256: Some(sha.clone()),
                                }),
                            )
                            .await
                            .unwrap();
                            write_envelope(
                                &mut s,
                                &Envelope::result_manifest(ResultManifestPayload {
                                    job_id: req.job_id,
                                    adapter_id: req.adapter_id,
                                    status: "succeeded".into(),
                                    output_size_bytes: bytes.len(),
                                    output_sha256: sha,
                                    compute_duration_ms: 1,
                                    records_processed: 1,
                                    metadata: serde_json::json!({"mode": "frames"}),
                                }),
                            )
                            .await
                            .unwrap();
                        }
                    }
                }
            }
        });

        let job = RenderJob {
            output_path: out_path.to_string_lossy().into(),
            width: 8,
            height: 8,
            start_frame: 1,
            end_frame: 4,
            ..RenderJob::default()
        };
        assert!(job.tile_width.is_some() && job.tile_height.is_some());

        let opts = RenderDispatchOptions {
            worker_port: w_port,
            lan_host: Some(("127.0.0.1".into(), w_port)),
            pairing_code: Some("123456".into()),
            require_auth: true,
            adb_fallback: false,
        };
        let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel();
        let res = dispatch_render_job(job, &opts, &ev_tx, None).await.unwrap();
        assert!(matches!(
            res,
            RenderDispatcherEvent::JobCompleted { slices: 4, .. }
        ));

        let first = ev_rx.recv().await.unwrap();
        assert!(matches!(
            first,
            RenderDispatcherEvent::JobStarted { ref mode, .. } if mode.starts_with("frame_partitions")
        ));
        let _ = stop_tx.send(());
    }
}
