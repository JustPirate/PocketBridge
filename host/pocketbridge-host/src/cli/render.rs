use std::path::PathBuf;
use std::str::FromStr;

use anyhow::{Context, Result};
use clap::Subcommand;
use pocketbridge_core::{PixelFormat, RenderJob, RendererBackend, DEFAULT_PORT};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

use crate::tui::rendering::{
    default_render_socket_path, dispatch_render_job, RenderDispatchOptions, RenderDispatcherEvent,
};

#[derive(Subcommand, Debug)]
pub enum RenderCommands {
    /// Submit a distributed rendering job to the active TUI RenderDispatcher or directly over authenticated transport
    Submit {
        /// Renderer backend: blender, ffmpeg, or custom
        #[arg(long, default_value = "custom")]
        backend: String,
        /// Input scene or media path
        #[arg(long)]
        scene: String,
        /// Output file path
        #[arg(long)]
        output: String,
        /// Output format (e.g. PNG, RAW, MP4)
        #[arg(long, default_value = "RAW")]
        format: String,
        /// Canvas width in pixels
        #[arg(long, default_value_t = 64)]
        width: u32,
        /// Canvas height in pixels
        #[arg(long, default_value_t = 64)]
        height: u32,
        /// Tile width in pixels (enables spatial tile slicing)
        #[arg(long)]
        tile_width: Option<u32>,
        /// Tile height in pixels (enables spatial tile slicing)
        #[arg(long)]
        tile_height: Option<u32>,
        /// Start frame (for frame range partitioning)
        #[arg(long, default_value_t = 1)]
        start_frame: u32,
        /// End frame (for frame range partitioning)
        #[arg(long, default_value_t = 1)]
        end_frame: u32,
        /// Pixel format: rgb8, rgba8, bgr8, bgra8, gray8
        #[arg(long, default_value = "rgba8")]
        pixel_format: String,
        /// Worker port (default: 9876)
        #[arg(short, long, default_value_t = DEFAULT_PORT)]
        port: u16,
        /// Explicit LAN worker endpoint IP:PORT
        #[arg(long)]
        lan: Option<String>,
        /// 6-digit pairing code if worker is not yet paired
        #[arg(long)]
        pair_code: Option<String>,
        /// Optional override path for render dispatcher Unix socket
        #[arg(long)]
        socket: Option<PathBuf>,
    },
}

pub async fn execute(cmd: RenderCommands) -> Result<()> {
    match cmd {
        RenderCommands::Submit {
            backend,
            scene,
            output,
            format,
            width,
            height,
            tile_width,
            tile_height,
            start_frame,
            end_frame,
            pixel_format,
            port,
            lan,
            pair_code,
            socket,
        } => {
            let backend_parsed = RendererBackend::from_str(&backend)
                .map_err(|e| anyhow::anyhow!("Invalid renderer backend '{backend}': {e}"))?;
            let pix_fmt = PixelFormat::from_str(&pixel_format)
                .map_err(|e| anyhow::anyhow!("Invalid pixel format '{pixel_format}': {e}"))?;

            let job_id = format!("render-{:x}", chrono::Utc::now().timestamp_millis());
            let job = RenderJob {
                job_id,
                backend: backend_parsed,
                scene_path: scene,
                output_path: output,
                output_format: format,
                width,
                height,
                start_frame,
                end_frame,
                tile_width,
                tile_height,
                pixel_format: pix_fmt,
                extra_args: Vec::new(),
            };

            let sock_path = socket.unwrap_or_else(default_render_socket_path);
            if sock_path.exists() {
                if let Ok(stream) = UnixStream::connect(&sock_path).await {
                    println!(
                        "Submitting render job {} to active dispatcher ({})...",
                        job.job_id,
                        sock_path.display()
                    );
                    return submit_via_unix_socket(stream, &job).await;
                }
            }

            // Direct dispatch over authenticated UnifiedTransport when TUI socket is not running
            let lan_host = match lan {
                Some(ref raw) => Some(parse_host_port(raw)?),
                None => None,
            };
            let opts = RenderDispatchOptions {
                worker_port: port,
                lan_host,
                pairing_code: pair_code.or_else(|| std::env::var("POCKETBRIDGE_PAIR_CODE").ok()),
                require_auth: true,
                adb_fallback: false,
            };
            let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel();
            let printer = tokio::spawn(async move {
                while let Some(ev) = ev_rx.recv().await {
                    print_render_event(&ev);
                }
            });

            let res = dispatch_render_job(job, &opts, &ev_tx, None).await;
            drop(ev_tx);
            let _ = printer.await;
            res.context("Distributed render dispatch failed")?;
            Ok(())
        }
    }
}

async fn submit_via_unix_socket(stream: UnixStream, job: &RenderJob) -> Result<()> {
    let (reader, mut writer) = stream.into_split();
    let payload = format!("{}\n", serde_json::to_string(job)?);
    writer.write_all(payload.as_bytes()).await?;
    writer.flush().await?;

    let mut lines = BufReader::new(reader).lines();
    let mut succeeded = false;
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        if let Ok(ev) = serde_json::from_str::<RenderDispatcherEvent>(&line) {
            print_render_event(&ev);
            match ev {
                RenderDispatcherEvent::JobCompleted { .. } => {
                    succeeded = true;
                    break;
                }
                RenderDispatcherEvent::JobFailed { error, .. } => {
                    anyhow::bail!("Render job failed: {error}");
                }
                _ => {}
            }
        }
    }

    if !succeeded {
        anyhow::bail!("Render dispatcher closed connection before completion");
    }
    Ok(())
}

fn print_render_event(ev: &RenderDispatcherEvent) {
    match ev {
        RenderDispatcherEvent::Started { socket_path } => {
            println!("Dispatcher listening on {}", socket_path.display());
        }
        RenderDispatcherEvent::Stopped => {
            println!("Dispatcher stopped.");
        }
        RenderDispatcherEvent::JobStarted {
            job_id,
            total_slices,
            mode,
        } => {
            println!("Started job {job_id}: {total_slices} slice(s) [{mode}]");
        }
        RenderDispatcherEvent::SliceProgress {
            completed_slices,
            total_slices,
            message,
            ..
        } => {
            println!("  [{completed_slices}/{total_slices}] {message}");
        }
        RenderDispatcherEvent::JobCompleted {
            job_id,
            output_path,
            bytes_written,
            sha256,
            duration_ms,
            slices,
        } => {
            println!(
                "Completed job {job_id}: wrote {bytes_written} bytes ({slices} slices) to {} in {duration_ms}ms [sha256={sha256}]",
                output_path.display()
            );
        }
        RenderDispatcherEvent::JobFailed { job_id, error } => {
            eprintln!("Job {job_id} failed: {error}");
        }
    }
}

fn parse_host_port(raw: &str) -> Result<(String, u16)> {
    let trimmed = raw.trim();
    if let Some((h, p)) = trimmed.rsplit_once(':') {
        let port = p
            .parse::<u16>()
            .with_context(|| format!("Invalid port in LAN address '{raw}'"))?;
        let host = h.trim_matches(|c| c == '[' || c == ']').to_string();
        if host.is_empty() {
            anyhow::bail!("Empty host in LAN address '{raw}'");
        }
        Ok((host, port))
    } else {
        Ok((trimmed.to_string(), DEFAULT_PORT))
    }
}
