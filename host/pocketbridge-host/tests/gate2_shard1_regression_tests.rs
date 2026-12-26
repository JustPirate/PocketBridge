use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, UnixStream};
use tokio::sync::oneshot;

use pocketbridge_core::protocol::{
    read_envelope, write_envelope, Envelope, MessageKind, ResultChunkPayload,
    ResultManifestPayload, SubmitJobPayload,
};
use pocketbridge_core::{PixelFormat, RenderJob, RendererBackend, WorkerAuthState};
use pocketbridge_host::tui::rendering::{
    spawn_render_dispatcher, RenderDispatchOptions, RenderDispatcherCommand, RenderDispatcherEvent,
};

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

async fn spawn_frame_worker(mode: u8) -> (u16, oneshot::Sender<()>) {
    // mode 0 = valid 64B chunk + valid sha256
    // mode 1 = corrupt RESULT_CHUNK.sha256
    // mode 2 = RESULT_CHUNK.sha256 = None + corrupt RESULT_MANIFEST.output_sha256
    // mode 3 = 0 RESULT_CHUNKs with non-zero manifest.output_size_bytes
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop_tx, mut stop_rx) = oneshot::channel::<()>();

    tokio::spawn(async move {
        let mut st = WorkerAuthState::new("w-render-reg").with_code("555666");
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

                        let bytes = vec![0xABu8; 64];
                        let real_sha = format!("{:x}", Sha256::digest(&bytes));
                        let bad_sha = "00".repeat(32);

                        if mode != 3 {
                            let chunk_sha = match mode {
                                1 => Some(bad_sha.clone()),
                                2 => None,
                                _ => Some(real_sha.clone()),
                            };
                            write_envelope(
                                &mut s,
                                &Envelope::result_chunk(ResultChunkPayload {
                                    job_id: req.job_id.clone(),
                                    chunk_index: 0,
                                    total_chunks: 1,
                                    data_base64: base64_encode(&bytes),
                                    sha256: chunk_sha,
                                }),
                            )
                            .await
                            .unwrap();
                        }

                        let manifest_sha = match mode {
                            2 => bad_sha,
                            _ => real_sha,
                        };
                        write_envelope(
                            &mut s,
                            &Envelope::result_manifest(ResultManifestPayload {
                                job_id: req.job_id,
                                adapter_id: req.adapter_id,
                                status: "succeeded".into(),
                                output_size_bytes: if mode == 3 { 1024 } else { bytes.len() },
                                output_sha256: manifest_sha,
                                compute_duration_ms: 5,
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

    (port, stop_tx)
}

#[tokio::test]
async fn test_render_dispatcher_frame_dispatch_and_corrupt_sha_rejection() {
    let tmp = tempfile::tempdir().unwrap();

    // 1. Valid frame range dispatch over render.sock (0600 perms)
    {
        let sock = tmp.path().join("render_ok.sock");
        let out = tmp.path().join("frames_ok.bin");
        let (w_port, w_stop) = spawn_frame_worker(0).await;
        let opts = RenderDispatchOptions {
            worker_port: w_port,
            lan_host: Some(("127.0.0.1".into(), w_port)),
            pairing_code: Some("555666".into()),
            require_auth: true,
            adb_fallback: false,
        };
        let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel();
        let mgr = spawn_render_dispatcher(Some(sock.clone()), opts, cmd_rx, ev_tx);
        cmd_tx.send(RenderDispatcherCommand::Start).unwrap();
        let _ = tokio::time::timeout(Duration::from_secs(3), ev_rx.recv())
            .await
            .unwrap()
            .unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let job = RenderJob {
            job_id: "frame-ok".into(),
            backend: RendererBackend::Ffmpeg,
            scene_path: "/scenes/clip.mp4".into(),
            output_path: out.to_string_lossy().into(),
            output_format: "raw".into(),
            width: 8,
            height: 8,
            start_frame: 1,
            end_frame: 6,
            tile_width: None,
            tile_height: None,
            pixel_format: PixelFormat::Rgba8,
            extra_args: Vec::new(),
        };

        let us = UnixStream::connect(&sock).await.unwrap();
        let (ur, mut uw) = us.into_split();
        uw.write_all(format!("{}\n", serde_json::to_string(&job).unwrap()).as_bytes())
            .await
            .unwrap();
        uw.flush().await.unwrap();

        let mut lines = BufReader::new(ur).lines();
        let mut completed = None;
        while let Ok(Ok(Some(line))) =
            tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await
        {
            let ev: RenderDispatcherEvent = serde_json::from_str(&line).unwrap();
            if let RenderDispatcherEvent::JobCompleted {
                slices,
                bytes_written,
                ..
            } = ev
            {
                completed = Some((slices, bytes_written));
                break;
            }
        }
        assert_eq!(completed, Some((4, 256)));
        assert_eq!(std::fs::read(&out).unwrap().len(), 256);

        cmd_tx.send(RenderDispatcherCommand::Stop).unwrap();
        drop(cmd_tx);
        let _ = mgr.await;
        let _ = w_stop.send(());
    }

    // 2. Corrupt chunk.sha256 and corrupt manifest.output_sha256 both emit JobFailed
    for mode in [1u8, 2u8] {
        let sock = tmp.path().join(format!("render_bad_{mode}.sock"));
        let out = tmp.path().join(format!("frames_bad_{mode}.bin"));
        let (w_port, w_stop) = spawn_frame_worker(mode).await;
        let opts = RenderDispatchOptions {
            worker_port: w_port,
            lan_host: Some(("127.0.0.1".into(), w_port)),
            pairing_code: Some("555666".into()),
            require_auth: true,
            adb_fallback: false,
        };
        let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
        let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel();
        let mgr = spawn_render_dispatcher(Some(sock.clone()), opts, cmd_rx, ev_tx);
        cmd_tx.send(RenderDispatcherCommand::Start).unwrap();
        let _ = tokio::time::timeout(Duration::from_secs(3), ev_rx.recv())
            .await
            .unwrap()
            .unwrap();

        let job = RenderJob {
            job_id: format!("frame-bad-{mode}"),
            backend: RendererBackend::Ffmpeg,
            scene_path: "/scenes/clip.mp4".into(),
            output_path: out.to_string_lossy().into(),
            output_format: "raw".into(),
            width: 8,
            height: 8,
            start_frame: 1,
            end_frame: 4,
            tile_width: None,
            tile_height: None,
            pixel_format: PixelFormat::Rgba8,
            extra_args: Vec::new(),
        };

        let us = UnixStream::connect(&sock).await.unwrap();
        let (ur, mut uw) = us.into_split();
        uw.write_all(format!("{}\n", serde_json::to_string(&job).unwrap()).as_bytes())
            .await
            .unwrap();
        uw.flush().await.unwrap();

        let mut lines = BufReader::new(ur).lines();
        let mut failed = false;
        while let Ok(Ok(Some(line))) =
            tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await
        {
            let ev: RenderDispatcherEvent = serde_json::from_str(&line).unwrap();
            if let RenderDispatcherEvent::JobFailed { .. } = ev {
                failed = true;
                break;
            }
        }
        assert!(failed, "Corrupt SHA-256 mode {mode} must emit JobFailed");
        assert!(!out.exists(), "Corrupt output file must not be created");

        cmd_tx.send(RenderDispatcherCommand::Stop).unwrap();
        drop(cmd_tx);
        let _ = mgr.await;
        let _ = w_stop.send(());
    }
}

#[tokio::test]
async fn regression_render_dispatcher_frame_mode_rejects_empty_result_chunks() {
    let tmp = tempfile::tempdir().unwrap();
    let sock = tmp.path().join("render_empty.sock");
    let out = tmp.path().join("frames_empty.bin");
    let (w_port, w_stop) = spawn_frame_worker(3).await;
    let opts = RenderDispatchOptions {
        worker_port: w_port,
        lan_host: Some(("127.0.0.1".into(), w_port)),
        pairing_code: Some("555666".into()),
        require_auth: true,
        adb_fallback: false,
    };
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel();
    let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel();
    let mgr = spawn_render_dispatcher(Some(sock.clone()), opts, cmd_rx, ev_tx);
    cmd_tx.send(RenderDispatcherCommand::Start).unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(3), ev_rx.recv())
        .await
        .unwrap()
        .unwrap();

    let job = RenderJob {
        job_id: "frame-empty-chunks".into(),
        backend: RendererBackend::Ffmpeg,
        scene_path: "/scenes/clip.mp4".into(),
        output_path: out.to_string_lossy().into(),
        output_format: "raw".into(),
        width: 8,
        height: 8,
        start_frame: 1,
        end_frame: 4,
        tile_width: None,
        tile_height: None,
        pixel_format: PixelFormat::Rgba8,
        extra_args: Vec::new(),
    };

    let us = UnixStream::connect(&sock).await.unwrap();
    let (ur, mut uw) = us.into_split();
    uw.write_all(format!("{}\n", serde_json::to_string(&job).unwrap()).as_bytes())
        .await
        .unwrap();
    uw.flush().await.unwrap();

    let mut lines = BufReader::new(ur).lines();
    let mut terminal_ev = None;
    while let Ok(Ok(Some(line))) =
        tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await
    {
        let ev: RenderDispatcherEvent = serde_json::from_str(&line).unwrap();
        if matches!(
            ev,
            RenderDispatcherEvent::JobCompleted { .. } | RenderDispatcherEvent::JobFailed { .. }
        ) {
            terminal_ev = Some(ev);
            break;
        }
    }

    assert!(
        matches!(terminal_ev, Some(RenderDispatcherEvent::JobFailed { .. })),
        "Frame mode must reject missing/empty RESULT_CHUNKs when manifest declares output_size_bytes > 0, got: {terminal_ev:?}"
    );
    assert!(!out.exists(), "Empty frame output must not be written");

    cmd_tx.send(RenderDispatcherCommand::Stop).unwrap();
    drop(cmd_tx);
    let _ = mgr.await;
    let _ = w_stop.send(());
}
