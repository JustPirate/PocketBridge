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
use pocketbridge_host::gateway::extract_generation_from_stdout;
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

/// Regression Bug 1:
/// `spawn_llama_inference_stream` runs `llama-cli --no-display-prompt`, so stdout often
/// begins directly with generated text (without a `> ` prompt marker).
/// `is_banner_or_error_line` currently checks `l_lower.contains("error")` and
/// `l.starts_with("build")` / `"model"` / `"available"` / `"["` / `"/"`, which silently
/// drops valid model responses mentioning "error" or starting with those words.
#[test]
fn regression_extract_generation_preserves_prose_containing_error_without_prompt_marker() {
    let prompt = "Explain Rust error handling concisely.";
    let prose = "Rust uses Result<T, E> for recoverable error handling.\nUse the ? operator to propagate errors cleanly.";

    let extracted = extract_generation_from_stdout(prose, prompt);
    assert_eq!(
        extracted, prose,
        "Valid generated prose containing 'error' must not be dropped by banner/error filter"
    );

    let single_line = "An error in reasoning occurred while parsing.";
    assert_eq!(
        extract_generation_from_stdout(single_line, "Why did it fail?"),
        single_line,
        "Single-line response mentioning 'error' must not be wiped to empty string"
    );
}

/// Regression Bug 2:
/// Worker sends incomplete/duplicate RESULT_CHUNKs (declares `total_chunks: 2` on
/// `chunk_index: 0`, omits `chunk_index: 1`, and sets `output_size_bytes` to the partial
/// buffer length). `RemoteJobClient` + `dispatch_render_job` frame mode must reject
/// incomplete chunk sets rather than silently writing truncated output.
#[tokio::test]
async fn regression_render_dispatcher_rejects_missing_or_duplicate_result_chunks() {
    let tmp = tempfile::tempdir().unwrap();
    let sock = tmp.path().join("render_incomplete_chunks.sock");
    let out = tmp.path().join("truncated_frames.bin");

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let w_port = listener.local_addr().unwrap().port();
    let (w_stop, mut stop_rx) = oneshot::channel::<()>();

    tokio::spawn(async move {
        let mut st = WorkerAuthState::new("w-chunk-gap").with_code("777888");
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

                        let partial = vec![0xCDu8; 32];
                        let partial_sha = format!("{:x}", Sha256::digest(&partial));

                        // Declare total_chunks = 2, send only chunk_index = 0 (missing chunk_index = 1)
                        write_envelope(
                            &mut s,
                            &Envelope::result_chunk(ResultChunkPayload {
                                job_id: req.job_id.clone(),
                                chunk_index: 0,
                                total_chunks: 2,
                                data_base64: base64_encode(&partial),
                                sha256: Some(partial_sha.clone()),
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
                                output_size_bytes: partial.len(),
                                output_sha256: partial_sha,
                                compute_duration_ms: 3,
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

    let opts = RenderDispatchOptions {
        worker_port: w_port,
        lan_host: Some(("127.0.0.1".into(), w_port)),
        pairing_code: Some("777888".into()),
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
        job_id: "frame-missing-chunk-1".into(),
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
    let mut terminal = None;
    while let Ok(Ok(Some(line))) =
        tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await
    {
        let ev: RenderDispatcherEvent = serde_json::from_str(&line).unwrap();
        if matches!(
            ev,
            RenderDispatcherEvent::JobCompleted { .. } | RenderDispatcherEvent::JobFailed { .. }
        ) {
            terminal = Some(ev);
            break;
        }
    }

    assert!(
        matches!(terminal, Some(RenderDispatcherEvent::JobFailed { .. })),
        "Incomplete RESULT_CHUNK sequence (1 of 2 chunks) must emit JobFailed, got: {terminal:?}"
    );
    assert!(!out.exists(), "Truncated frame output must not be written");

    cmd_tx.send(RenderDispatcherCommand::Stop).unwrap();
    drop(cmd_tx);
    let _ = mgr.await;
    let _ = w_stop.send(());
}
