use std::collections::HashMap;
use std::f64::consts::PI;

use base64::Engine as _;
use pocketbridge_core::adapter::{
    compute_ws_accept, AI_WHISPER_ADAPTER_ID, BROWSER_CDP_ADAPTER_ID, DATA_ANALYTICS_ADAPTER_ID,
    IMAGE_BATCH_ADAPTER_ID, LLM_LLAMA_ADAPTER_ID, MEDIA_FFMPEG_ADAPTER_ID,
    PHONE_CLUSTER_ADAPTER_ID,
};
use pocketbridge_core::plugin::PLUGIN_SYNC_CHUNK_SIZE;
use pocketbridge_core::protocol::{
    read_envelope, write_envelope, AgentRole, Envelope, MessageKind, PluginRemovePayload,
    PluginSyncAckPayload, PluginSyncBeginPayload, PluginSyncChunkPayload,
    PluginSyncCompletePayload, ResultChunkPayload, ResultManifestPayload, SubmitJobPayload,
};
use pocketbridge_core::{
    default_catalog, AdapterRegistry, BrowserTabDescriptor, DistributedLayerPlan, GgufModel,
    JobState, PluginKind, PluginManager, PluginManifest, PocketBridgeError, RemoteJobClient,
    TransportPreference, UnifiedTransport, VerificationMode, WorkerAuthState,
};
use sha2::{Digest, Sha256};
use tempfile::tempdir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[test]
fn test_all_seven_adapters_registered_and_verification_modes() {
    let reg = AdapterRegistry::with_all_standard();

    assert_eq!(
        reg.get("chunk_transform.v1").unwrap().verification_mode(),
        VerificationMode::BitExact
    );
    assert_eq!(
        reg.get(IMAGE_BATCH_ADAPTER_ID).unwrap().verification_mode(),
        VerificationMode::BitExact
    );
    assert_eq!(
        reg.get(DATA_ANALYTICS_ADAPTER_ID)
            .unwrap()
            .verification_mode(),
        VerificationMode::BitExact
    );

    for roadmap_id in [
        LLM_LLAMA_ADAPTER_ID,
        AI_WHISPER_ADAPTER_ID,
        BROWSER_CDP_ADAPTER_ID,
        MEDIA_FFMPEG_ADAPTER_ID,
        PHONE_CLUSTER_ADAPTER_ID,
    ] {
        let adapter = reg
            .get(roadmap_id)
            .unwrap_or_else(|| panic!("Missing adapter {roadmap_id} in with_all_standard()"));
        assert_eq!(
            adapter.verification_mode(),
            VerificationMode::SemanticStructural,
            "Adapter {roadmap_id} must use VerificationMode::SemanticStructural"
        );
    }
}

#[test]
fn test_ai_whisper_deterministic_wav_and_pcm_spectrogram() {
    let reg = AdapterRegistry::with_all_standard();

    // 1. Deterministic 16kHz signal
    let params = serde_json::json!({
        "sample_rate": 16000,
        "samples_count": 8000,
        "language": "en"
    });
    let res = reg.execute_local(AI_WHISPER_ADAPTER_ID, &params).unwrap();
    assert_eq!(res.status, "succeeded");
    let meta = res.metadata.as_ref().unwrap();
    let frames = meta["frames_processed"].as_u64().unwrap();
    assert!(
        frames > 40,
        "Expected >40 frames for 8000 samples, got {frames}"
    );
    assert_eq!(meta["mel_bands"].as_u64().unwrap(), 80);
    assert_eq!(meta["language"].as_str().unwrap(), "en");
    let feat_sha = meta["feature_sha256"].as_str().unwrap();
    assert_eq!(feat_sha.len(), 64);
    assert_eq!(feat_sha, res.output_sha256);
    assert!(!meta["transcript"].as_str().unwrap().is_empty());

    // 2. Real WAV file input
    let tmp = tempdir().unwrap();
    let wav_path = tmp.path().join("tone_1khz.wav");
    write_test_wav_16bit_mono(&wav_path, 16_000, 4_000, 1000.0);

    let wav_params = serde_json::json!({
        "audio_path": wav_path.display().to_string(),
        "language": "fr"
    });
    let wav_res = reg
        .execute_local(AI_WHISPER_ADAPTER_ID, &wav_params)
        .unwrap();
    assert_eq!(wav_res.status, "succeeded");
    let wav_meta = wav_res.metadata.as_ref().unwrap();
    assert_eq!(wav_meta["mel_bands"].as_u64().unwrap(), 80);
    assert_eq!(wav_meta["language"].as_str().unwrap(), "fr");
    assert_ne!(
        wav_res.output_sha256, res.output_sha256,
        "1kHz WAV must produce different mel spectrogram digest than dual-tone default"
    );

    // 3. Base64 f32 PCM input
    let pcm_bytes: Vec<u8> = (0..1024)
        .flat_map(|i| {
            let s = ((2.0 * PI * 523.25 * i as f64) / 16000.0).sin() as f32;
            s.to_le_bytes()
        })
        .collect();
    let b64 = base64::engine::general_purpose::STANDARD.encode(&pcm_bytes);
    let pcm_params = serde_json::json!({
        "pcm_f32_b64": b64,
        "sample_rate": 16000,
        "language": "de"
    });
    let pcm_res = reg
        .execute_local(AI_WHISPER_ADAPTER_ID, &pcm_params)
        .unwrap();
    assert_eq!(pcm_res.status, "succeeded");
    assert_eq!(pcm_res.metadata.as_ref().unwrap()["mel_bands"], 80);
}

#[test]
fn test_browser_cdp_local_html_dom_and_tab_routing() {
    let reg = AdapterRegistry::with_all_standard();

    let html = r#"
        <html>
          <head>
            <title>PocketBridge &amp; Edge Compute</title>
            <style>body { color: red; }</style>
            <script>console.log("secret_script_should_be_stripped");</script>
          </head>
          <body>
            <h1>Hello Cluster</h1>
            <p>First paragraph</p>
            <p>Second paragraph</p>
          </body>
        </html>
    "#;

    let tabs = vec![
        BrowserTabDescriptor {
            tab_id: 1,
            title: "Main".into(),
            url: "https://pocketbridge.local/main".into(),
            is_active: true,
            is_audible: false,
            memory_estimate_bytes: 100 * 1024 * 1024,
        },
        BrowserTabDescriptor {
            tab_id: 2,
            title: "Background".into(),
            url: "https://pocketbridge.local/bg".into(),
            is_active: false,
            is_audible: false,
            memory_estimate_bytes: 300 * 1024 * 1024,
        },
    ];

    let params = serde_json::json!({
        "html": html,
        "js_eval": "document.querySelectorAll('p').length",
        "width": 1280,
        "height": 720,
        "tabs": tabs,
    });

    let res = reg.execute_local(BROWSER_CDP_ADAPTER_ID, &params).unwrap();
    assert_eq!(res.status, "succeeded");
    let meta = res.metadata.as_ref().unwrap();
    assert_eq!(
        meta["title"].as_str().unwrap(),
        "PocketBridge & Edge Compute"
    );
    assert!(meta["dom_text_len"].as_u64().unwrap() > 10);
    assert_eq!(meta["dom_sha256"].as_str().unwrap(), res.output_sha256);
    assert_eq!(meta["eval_result"].as_str().unwrap(), "2");
    assert_eq!(meta["cdp_mode"].as_str().unwrap(), "local_dom_engine");
    assert_eq!(meta["host_tabs"].as_u64().unwrap(), 1);
    assert_eq!(meta["worker_tabs"].as_u64().unwrap(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_browser_cdp_rfc6455_websocket_client() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let srv = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();

        // Read HTTP Upgrade request
        let mut req_buf = Vec::new();
        let mut b = [0u8; 1];
        while !req_buf.ends_with(b"\r\n\r\n") {
            let n = sock.read(&mut b).await.unwrap();
            assert!(n > 0);
            req_buf.push(b[0]);
        }
        let req_str = String::from_utf8_lossy(&req_buf);
        let ws_key = req_str
            .lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                if k.trim().eq_ignore_ascii_case("Sec-WebSocket-Key") {
                    Some(v.trim().to_string())
                } else {
                    None
                }
            })
            .expect("Sec-WebSocket-Key header");

        let accept = compute_ws_accept(&ws_key);
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        sock.write_all(resp.as_bytes()).await.unwrap();

        // Process CDP JSON-RPC frames until close
        loop {
            let (opcode, payload) = read_ws_server_frame(&mut sock).await.unwrap();
            if opcode == 0x8 {
                break;
            }
            if opcode != 0x1 {
                continue;
            }
            let req: serde_json::Value = serde_json::from_slice(&payload).unwrap();
            let id = req["id"].as_u64().unwrap();
            let method = req["method"].as_str().unwrap();

            let result = match method {
                "Page.enable" | "Page.navigate" => serde_json::json!({}),
                "Runtime.evaluate" => {
                    let expr = req["params"]["expression"].as_str().unwrap_or("");
                    if expr.contains("document.title") {
                        serde_json::json!({ "result": { "value": "CDP Live Title" } })
                    } else if expr.contains("innerText") {
                        serde_json::json!({ "result": { "value": "Rendered via real RFC 6455 CDP" } })
                    } else {
                        serde_json::json!({ "result": { "value": "42" } })
                    }
                }
                _ => serde_json::json!({}),
            };

            let reply = serde_json::json!({ "id": id, "result": result });
            write_ws_server_frame(&mut sock, 0x1, reply.to_string().as_bytes())
                .await
                .unwrap();
        }
    });

    let reg = AdapterRegistry::with_all_standard();
    let params = serde_json::json!({
        "url": "https://example.org/",
        "js_eval": "6 * 7",
        "cdp_ws_url": format!("ws://{addr}/devtools/page/1"),
        "width": 1280,
        "height": 720,
    });

    let res =
        tokio::task::spawn_blocking(move || reg.execute_local(BROWSER_CDP_ADAPTER_ID, &params))
            .await
            .unwrap()
            .unwrap();
    assert_eq!(res.status, "succeeded");
    let meta = res.metadata.as_ref().unwrap();
    assert_eq!(meta["cdp_mode"].as_str().unwrap(), "cdp_websocket");
    assert_eq!(meta["title"].as_str().unwrap(), "CDP Live Title");
    assert_eq!(meta["eval_result"].as_str().unwrap(), "42");
    assert!(meta["dom_text_len"].as_u64().unwrap() > 10);

    srv.await.unwrap();
}

#[test]
fn test_media_ffmpeg_h264_and_hevc_real_encode() {
    let reg = AdapterRegistry::with_all_standard();

    for (codec, expected_container) in [("h264", "h264"), ("hevc", "hevc")] {
        let params = serde_json::json!({
            "width": 128,
            "height": 96,
            "frame_count": 8,
            "codec": codec,
            "start_frame": 0
        });
        let res = reg.execute_local(MEDIA_FFMPEG_ADAPTER_ID, &params).unwrap();
        assert_eq!(res.status, "succeeded");
        let meta = res.metadata.as_ref().unwrap();
        let encoded_bytes = meta["encoded_bytes"].as_u64().unwrap();
        assert!(
            encoded_bytes > 100,
            "Expected real {codec} bitstream > 100 bytes, got {encoded_bytes}"
        );
        assert_eq!(meta["codec"].as_str().unwrap(), codec);
        assert_eq!(meta["frames_encoded"].as_u64().unwrap(), 8);
        assert_eq!(
            meta["container_format"].as_str().unwrap(),
            expected_container
        );
        assert_eq!(
            meta["bitstream_sha256"].as_str().unwrap(),
            res.output_sha256
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_phone_cluster_local_and_multi_worker_work_stealing() {
    let reg = AdapterRegistry::with_all_standard();

    // 1. Local cluster execution via FleetWorkQueue + FleetCoordinator
    let local_params = serde_json::json!({
        "sub_adapter": "chunk_transform.v1",
        "records": 4000,
        "chunks_count": 4,
        "seed": 123456,
        "include_host": true
    });
    let local_res = reg
        .execute_local(PHONE_CLUSTER_ADAPTER_ID, &local_params)
        .unwrap();
    assert_eq!(local_res.status, "succeeded");
    let local_meta = local_res.metadata.as_ref().unwrap();
    assert_eq!(local_meta["workers_used"].as_u64().unwrap(), 1);
    assert_eq!(local_meta["chunks_completed"].as_u64().unwrap(), 4);
    assert_eq!(local_meta["failover_events"].as_u64().unwrap(), 0);
    assert_eq!(
        local_meta["aggregated_sha256"].as_str().unwrap(),
        local_res.output_sha256
    );

    // 2. Multi-worker cluster with a real TCP mock worker + host
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let worker_port = listener.local_addr().unwrap().port();
    let worker_handle = tokio::spawn(async move {
        // Accept connections from FleetCoordinator per stolen chunk
        while let Ok((mut sock, _)) = listener.accept().await {
            tokio::spawn(async move {
                let hello = read_envelope(&mut sock).await.unwrap();
                assert_eq!(hello.kind, MessageKind::Hello);
                write_envelope(
                    &mut sock,
                    &Envelope::hello("cluster-mock-phone", "1.0.0", AgentRole::Worker),
                )
                .await
                .unwrap();

                let submit = read_envelope(&mut sock).await.unwrap();
                if submit.kind != MessageKind::SubmitJob {
                    return;
                }
                let job: SubmitJobPayload = serde_json::from_value(submit.payload).unwrap();
                write_envelope(
                    &mut sock,
                    &Envelope::job_accepted(&job.job_id, "att-1", 100),
                )
                .await
                .unwrap();
                write_envelope(&mut sock, &Envelope::job_started(&job.job_id, 101))
                    .await
                    .unwrap();

                let reg = AdapterRegistry::with_all_standard();
                let out = reg
                    .execute_local(&job.adapter_id, &job.input_parameters)
                    .unwrap();
                let rec = job.input_parameters["record_count"].as_u64().unwrap_or(1);

                write_envelope(
                    &mut sock,
                    &Envelope::result_manifest(ResultManifestPayload {
                        job_id: job.job_id,
                        adapter_id: job.adapter_id,
                        status: "succeeded".into(),
                        output_size_bytes: out.bytes_processed,
                        output_sha256: out.output_sha256,
                        compute_duration_ms: 1,
                        records_processed: rec,
                        metadata: out.metadata.unwrap_or_else(|| serde_json::json!({})),
                    }),
                )
                .await
                .unwrap();
            });
        }
    });

    let multi_params = serde_json::json!({
        "sub_adapter": "chunk_transform.v1",
        "records": 8000,
        "chunks_count": 8,
        "seed": 987654,
        "include_host": true,
        "worker_ports": [worker_port]
    });
    let multi_res = tokio::task::spawn_blocking(move || {
        reg.execute_local(PHONE_CLUSTER_ADAPTER_ID, &multi_params)
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(multi_res.status, "succeeded");
    let multi_meta = multi_res.metadata.as_ref().unwrap();
    assert_eq!(multi_meta["chunks_completed"].as_u64().unwrap(), 8);
    assert!(multi_meta["workers_used"].as_u64().unwrap() >= 1);

    worker_handle.abort();
}

#[test]
fn test_llm_llama_validation_layer_planning_and_missing_model_error() {
    let reg = AdapterRegistry::with_all_standard();
    let adapter = reg.get(LLM_LLAMA_ADAPTER_ID).unwrap();

    // 1. Rejects empty model / prompt
    assert!(adapter
        .validate_params(&serde_json::json!({ "model": "", "prompt": "hi" }))
        .is_err());
    assert!(adapter
        .validate_params(&serde_json::json!({ "model": "foo.gguf", "prompt": "" }))
        .is_err());

    // 2. Honest clear error when model does not exist (never fabricates completion)
    let err = reg
        .execute_local(
            LLM_LLAMA_ADAPTER_ID,
            &serde_json::json!({
                "model": "/nonexistent/path/does_not_exist_12345.gguf",
                "prompt": "Hello world",
                "ctx_size": 512,
                "tokens": 16
            }),
        )
        .unwrap_err();
    assert!(
        matches!(err, PocketBridgeError::ModelError(_)),
        "Expected clear ModelError when model is missing, got: {err:?}"
    );

    // 3. Verify GGUF v3 parsing + DistributedLayerPlan layer planning
    let tmp = tempdir().unwrap();
    let gguf_path = tmp.path().join("mini_test.gguf");
    write_minimal_gguf_v3(&gguf_path, "llama", 8, 512);
    let model = GgufModel::open(&gguf_path).expect("Minimal GGUF v3 must parse cleanly");
    assert_eq!(model.architecture, "llama");
    assert_eq!(model.block_count, 8);
    let plan = DistributedLayerPlan::plan_with_context(
        &model,
        4 * 1024 * 1024 * 1024,
        2 * 1024 * 1024 * 1024,
        512,
        480.0,
    );
    assert_eq!(plan.total_layers, 8);
    assert!(plan.host_layers_count >= 1);
    assert!(plan.worker_layers_count >= 1);
    assert_eq!(plan.host_layers_count + plan.worker_layers_count, 8);
}

#[tokio::test]
async fn test_authenticated_plugin_sync_chunks_and_remove_over_stream() {
    let tmp_host = tempdir().unwrap();
    let tmp_worker = tempdir().unwrap();
    let store_path = tmp_host.path().join("paired_devices.json");
    let manager = PluginManager::new(tmp_host.path().join("plugins"));

    // Install a catalog plugin (ai-whisper ~42 KiB) AND a multi-chunk custom plugin (> 64 KiB)
    let whisper_manifest = manager
        .install_from_catalog("ai-whisper", 16384, None)
        .unwrap();

    let big_payload: Vec<u8> = (0..(PLUGIN_SYNC_CHUNK_SIZE * 2 + 1234))
        .map(|i| (i % 251) as u8)
        .collect();
    let mut big_hasher = Sha256::new();
    big_hasher.update(&big_payload);
    let big_sha = format!("{:x}", big_hasher.finalize());
    let mut big_manifest = PluginManifest::new(
        "big-bundle",
        "Big Bundle",
        "1.0.0",
        "Multi-chunk sync verification plugin",
        PluginKind::Native,
        "chunk_transform.v1",
    );
    big_manifest.sha256 = Some(big_sha.clone());
    big_manifest.size_bytes = big_payload.len() as u64;
    manager
        .install_manifest(&big_manifest, Some(&big_payload))
        .unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let worker_plugins_dir = tmp_worker.path().to_path_buf();

    let srv = tokio::spawn(async move {
        let mut auth_state = WorkerAuthState::new("worker-sync-test").with_code("246810");
        let mut staged: HashMap<String, (PluginSyncBeginPayload, Vec<u8>, u32)> = HashMap::new();

        // Session 1: Unauthenticated PLUGIN_SYNC_BEGIN must be rejected
        {
            let (mut sock, _) = listener.accept().await.unwrap();
            let first = read_envelope(&mut sock).await.unwrap();
            assert_eq!(first.kind, MessageKind::PluginSyncBegin);
            write_envelope(
                &mut sock,
                &Envelope::job_error("", "UNAUTHENTICATED", "Auth required before plugin sync"),
            )
            .await
            .unwrap();
        }

        // Session 2: Authenticated pairing + sync 2 plugins + remove 1 plugin
        {
            let (mut sock, _) = listener.accept().await.unwrap();
            let (_hello, _client_id) = auth_state
                .authenticate_stream(&mut sock, "SyncMockPhone", "1.0.0")
                .await
                .unwrap();

            loop {
                let env = match read_envelope(&mut sock).await {
                    Ok(e) => e,
                    Err(_) => break,
                };
                match env.kind {
                    MessageKind::PluginSyncBegin => {
                        let begin: PluginSyncBeginPayload =
                            serde_json::from_value(env.payload).unwrap();
                        if PluginManifest::validate_id(&begin.plugin_id).is_err() {
                            write_envelope(
                                &mut sock,
                                &Envelope::plugin_sync_ack(PluginSyncAckPayload {
                                    plugin_id: begin.plugin_id,
                                    success: false,
                                    error: Some("Invalid plugin_id".into()),
                                }),
                            )
                            .await
                            .unwrap();
                            continue;
                        }
                        let pid = begin.plugin_id.clone();
                        staged.insert(pid.clone(), (begin, Vec::new(), 0));
                        write_envelope(
                            &mut sock,
                            &Envelope::plugin_sync_ack(PluginSyncAckPayload {
                                plugin_id: pid,
                                success: true,
                                error: None,
                            }),
                        )
                        .await
                        .unwrap();
                    }
                    MessageKind::PluginSyncChunk => {
                        let chunk: PluginSyncChunkPayload =
                            serde_json::from_value(env.payload).unwrap();
                        let bytes = base64::engine::general_purpose::STANDARD
                            .decode(chunk.data_base64.as_bytes())
                            .unwrap();
                        let entry = staged.get_mut(&chunk.plugin_id).unwrap();
                        assert_eq!(chunk.offset, entry.1.len() as u64);
                        entry.1.extend_from_slice(&bytes);
                        entry.2 += 1;
                    }
                    MessageKind::PluginSyncComplete => {
                        let comp: PluginSyncCompletePayload =
                            serde_json::from_value(env.payload).unwrap();
                        let (begin, buf, chunk_count) = staged.remove(&comp.plugin_id).unwrap();
                        assert_eq!(buf.len() as u64, begin.payload_size_bytes);
                        if begin.plugin_id == "big-bundle" {
                            assert_eq!(chunk_count, 3, "Expected 3 chunks of <= 64 KiB");
                        }
                        let mut h = Sha256::new();
                        h.update(&buf);
                        let actual_sha = format!("{:x}", h.finalize());
                        assert_eq!(actual_sha, comp.payload_sha256);

                        let pdir = worker_plugins_dir.join(&begin.plugin_id);
                        std::fs::create_dir_all(&pdir).unwrap();
                        std::fs::write(pdir.join("manifest.json"), &begin.manifest_json).unwrap();
                        std::fs::write(pdir.join("payload.bin"), &buf).unwrap();

                        write_envelope(
                            &mut sock,
                            &Envelope::plugin_sync_ack(PluginSyncAckPayload {
                                plugin_id: comp.plugin_id,
                                success: true,
                                error: None,
                            }),
                        )
                        .await
                        .unwrap();
                    }
                    MessageKind::PluginRemove => {
                        let rem: PluginRemovePayload = serde_json::from_value(env.payload).unwrap();
                        let pdir = worker_plugins_dir.join(&rem.plugin_id);
                        if pdir.exists() {
                            std::fs::remove_dir_all(&pdir).unwrap();
                        }
                        write_envelope(
                            &mut sock,
                            &Envelope::plugin_sync_ack(PluginSyncAckPayload {
                                plugin_id: rem.plugin_id,
                                success: true,
                                error: None,
                            }),
                        )
                        .await
                        .unwrap();
                    }
                    _ => break,
                }
            }
        }
    });

    // Session 1: verify unauthenticated sync fails cleanly
    {
        let mut raw_stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let err = manager
            .sync_to_worker_over_stream(&whisper_manifest, &mut raw_stream)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("UNAUTHENTICATED"));
    }

    // Session 2: authenticated sync + remove
    let transport = UnifiedTransport::new(port)
        .with_preference(TransportPreference::LanOnly)
        .with_lan_host("127.0.0.1", port)
        .with_pairing_code("246810")
        .with_paired_store_path(&store_path);

    let (mut auth_stream, auth_info, _) = transport
        .connect_and_authenticate("host-sync-test", "1.0.0", AgentRole::Host)
        .await
        .unwrap();
    assert!(auth_info.authenticated);

    let note1 = manager
        .sync_to_worker_over_stream(&whisper_manifest, &mut auth_stream)
        .await
        .unwrap();
    assert!(note1.contains("ai-whisper"));
    assert!(tmp_worker.path().join("ai-whisper/payload.bin").is_file());

    let note2 = manager
        .sync_to_worker_over_stream(&big_manifest, &mut auth_stream)
        .await
        .unwrap();
    assert!(note2.contains(&big_sha));
    assert_eq!(
        std::fs::read(tmp_worker.path().join("big-bundle/payload.bin")).unwrap(),
        big_payload
    );

    manager
        .remove_from_worker_over_stream("big-bundle", &mut auth_stream)
        .await
        .unwrap();
    assert!(!tmp_worker.path().join("big-bundle").exists());

    drop(auth_stream);
    srv.await.unwrap();
}

#[tokio::test]
async fn test_remote_job_semantic_structural_verification_for_all_roadmap_adapters() {
    let reg = AdapterRegistry::with_all_standard();

    let mut cases: Vec<(&str, serde_json::Value, serde_json::Value, Vec<u8>)> = vec![
        (
            LLM_LLAMA_ADAPTER_ID,
            serde_json::json!({ "model": "llama-3-8b", "prompt": "hi", "ctx_size": 512, "tokens": 16 }),
            serde_json::json!({
                "tokens_generated": 16,
                "prompt_tokens": 2,
                "gen_tokens": 16,
                "text": "Distributed inference ready",
                "rpc_port": 50052
            }),
            Vec::new(),
        ),
        (
            AI_WHISPER_ADAPTER_ID,
            serde_json::json!({ "sample_rate": 16000, "samples_count": 4000, "language": "en" }),
            serde_json::json!({
                "frames_processed": 24,
                "mel_bands": 80,
                "transcript": "[whisper:tiny]",
                "language": "en",
                "feature_sha256": "a".repeat(64)
            }),
            Vec::new(),
        ),
        (
            BROWSER_CDP_ADAPTER_ID,
            serde_json::json!({ "html": "<title>Test</title><body>Hi</body>", "width": 1280, "height": 720 }),
            serde_json::json!({
                "title": "Test",
                "dom_text_len": 2,
                "dom_sha256": "b".repeat(64),
                "eval_result": "",
                "cdp_mode": "android_webview"
            }),
            Vec::new(),
        ),
        (
            MEDIA_FFMPEG_ADAPTER_ID,
            serde_json::json!({ "width": 128, "height": 96, "frame_count": 4, "codec": "h264" }),
            serde_json::json!({
                "encoded_bytes": 12,
                "codec": "h264",
                "frames_encoded": 4,
                "container_format": "annexb",
                "bitstream_sha256": ""
            }),
            vec![
                0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1e, 0x00, 0x00, 0x00, 0x01,
            ],
        ),
        (
            PHONE_CLUSTER_ADAPTER_ID,
            serde_json::json!({ "sub_adapter": "chunk_transform.v1", "records": 1000, "chunks_count": 4 }),
            serde_json::json!({
                "workers_used": 2,
                "chunks_completed": 4,
                "failover_events": 0,
                "aggregated_sha256": "c".repeat(64)
            }),
            Vec::new(),
        ),
    ];

    let (mut client_stream, mut server_stream) = tokio::io::duplex(64 * 1024);
    let case_count = cases.len();

    let srv = tokio::spawn(async move {
        for _ in 0..case_count {
            let env = read_envelope(&mut server_stream).await.unwrap();
            assert_eq!(env.kind, MessageKind::SubmitJob);
            let job: SubmitJobPayload = serde_json::from_value(env.payload).unwrap();

            write_envelope(
                &mut server_stream,
                &Envelope::job_accepted(&job.job_id, "att-1", 100),
            )
            .await
            .unwrap();
            write_envelope(&mut server_stream, &Envelope::job_started(&job.job_id, 101))
                .await
                .unwrap();

            let idx = cases
                .iter()
                .position(|(id, _, _, _)| *id == job.adapter_id)
                .unwrap();
            let (_, _, mut meta, chunk_bytes) = cases.remove(idx);

            let sha = if !chunk_bytes.is_empty() {
                let mut h = Sha256::new();
                h.update(&chunk_bytes);
                let hex = format!("{:x}", h.finalize());
                if let Some(obj) = meta.as_object_mut() {
                    if obj.contains_key("bitstream_sha256") {
                        obj.insert("bitstream_sha256".into(), serde_json::json!(hex));
                    }
                }
                let b64 = base64::engine::general_purpose::STANDARD.encode(&chunk_bytes);
                write_envelope(
                    &mut server_stream,
                    &Envelope::result_chunk(ResultChunkPayload {
                        job_id: job.job_id.clone(),
                        chunk_index: 0,
                        total_chunks: 1,
                        data_base64: b64,
                        sha256: Some(hex.clone()),
                    }),
                )
                .await
                .unwrap();
                hex
            } else {
                let mut h = Sha256::new();
                h.update(job.adapter_id.as_bytes());
                format!("{:x}", h.finalize())
            };

            write_envelope(
                &mut server_stream,
                &Envelope::result_manifest(ResultManifestPayload {
                    job_id: job.job_id,
                    adapter_id: job.adapter_id,
                    status: "succeeded".into(),
                    output_size_bytes: chunk_bytes.len(),
                    output_sha256: sha,
                    compute_duration_ms: 5,
                    records_processed: 4,
                    metadata: meta,
                }),
            )
            .await
            .unwrap();
        }
    });

    // Reconstruct inputs on client side
    let client_cases = vec![
        (
            LLM_LLAMA_ADAPTER_ID,
            serde_json::json!({ "model": "llama-3-8b", "prompt": "hi", "ctx_size": 512, "tokens": 16 }),
            0usize,
        ),
        (
            AI_WHISPER_ADAPTER_ID,
            serde_json::json!({ "sample_rate": 16000, "samples_count": 4000, "language": "en" }),
            0usize,
        ),
        (
            BROWSER_CDP_ADAPTER_ID,
            serde_json::json!({ "html": "<title>Test</title><body>Hi</body>", "width": 1280, "height": 720 }),
            0usize,
        ),
        (
            MEDIA_FFMPEG_ADAPTER_ID,
            serde_json::json!({ "width": 128, "height": 96, "frame_count": 4, "codec": "h264" }),
            12usize,
        ),
        (
            PHONE_CLUSTER_ADAPTER_ID,
            serde_json::json!({ "sub_adapter": "chunk_transform.v1", "records": 1000, "chunks_count": 4 }),
            0usize,
        ),
    ];

    for (adapter_id, params, expected_chunk_len) in client_cases {
        let mode = reg.get(adapter_id).unwrap().verification_mode();
        assert_eq!(mode, VerificationMode::SemanticStructural);

        let out = RemoteJobClient::execute_generic_adapter_job_full(
            &mut client_stream,
            adapter_id,
            &params,
            Some(&"f".repeat(64)), // Intentionally different from worker SHA to verify non-bit-exact policy
            Some(10.0),
            mode,
            |_frac, _msg| {},
            None,
        )
        .await
        .unwrap();

        assert_eq!(
            out.execution.state,
            JobState::Succeeded,
            "SemanticStructural job failed for {adapter_id}: {:?}",
            out.execution.error_message
        );
        assert!(out.execution.outputs_match);
        assert_eq!(out.output_bytes.len(), expected_chunk_len);
    }

    srv.await.unwrap();
}

#[test]
fn test_all_catalog_manifests_match_workspace_plugins_dir() {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let plugins_dir = manifest_dir.join("../..").join("plugins");
    assert!(plugins_dir.is_dir(), "Top-level plugins/ dir must exist");

    for cat in default_catalog() {
        let pdir = plugins_dir.join(&cat.id);
        assert!(pdir.is_dir(), "Missing plugins/{}/ directory", cat.id);
        let disk_manifest: PluginManifest =
            serde_json::from_str(&std::fs::read_to_string(pdir.join("manifest.json")).unwrap())
                .unwrap();
        assert_eq!(disk_manifest.id, cat.id);
        assert_eq!(disk_manifest.adapter_id, cat.adapter_id);
        assert_eq!(disk_manifest.sha256, cat.sha256);
        assert_eq!(disk_manifest.size_bytes, cat.size_bytes);

        let payload = std::fs::read(pdir.join("payload.bin")).unwrap();
        assert_eq!(payload.len() as u64, cat.size_bytes);
        let mut h = Sha256::new();
        h.update(&payload);
        let actual = format!("{:x}", h.finalize());
        assert_eq!(Some(actual), cat.sha256);
    }
}

#[test]
fn test_media_ffmpeg_end_frame_u32_max_does_not_panic() {
    let reg = AdapterRegistry::with_all_standard();
    let adapter = reg.get(MEDIA_FFMPEG_ADAPTER_ID).unwrap();
    let params = serde_json::json!({
        "width": 64,
        "height": 64,
        "frame_count": 4,
        "start_frame": 0,
        "end_frame": u32::MAX,
        "codec": "h264"
    });
    // Must either reject cleanly with Err(AdapterError) or saturate without panicking
    let _ = adapter.estimate_payload_sizes(&params);
}

fn write_test_wav_16bit_mono(path: &std::path::Path, sample_rate: u32, count: usize, freq_hz: f64) {
    let data_bytes = (count * 2) as u32;
    let riff_size = 36 + data_bytes;
    let mut buf = Vec::with_capacity(44 + data_bytes as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&riff_size.to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&sample_rate.to_le_bytes());
    buf.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    buf.extend_from_slice(&2u16.to_le_bytes());
    buf.extend_from_slice(&16u16.to_le_bytes());
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_bytes.to_le_bytes());
    for i in 0..count {
        let s = (0.6 * (2.0 * PI * freq_hz * i as f64 / sample_rate as f64).sin() * 32767.0) as i16;
        buf.extend_from_slice(&s.to_le_bytes());
    }
    std::fs::write(path, buf).unwrap();
}

fn write_minimal_gguf_v3(path: &std::path::Path, arch: &str, blocks: u32, embd: u32) {
    let mut buf = Vec::new();
    // Magic "GGUF", version 3, tensor_count 0, metadata_kv_count 2
    buf.extend_from_slice(b"GGUF");
    buf.extend_from_slice(&3u32.to_le_bytes());
    buf.extend_from_slice(&0u64.to_le_bytes());
    buf.extend_from_slice(&3u64.to_le_bytes());

    fn push_str(out: &mut Vec<u8>, s: &str) {
        out.extend_from_slice(&(s.len() as u64).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
    }

    // 1. general.architecture (type 8 = string)
    push_str(&mut buf, "general.architecture");
    buf.extend_from_slice(&8u32.to_le_bytes());
    push_str(&mut buf, arch);

    // 2. <arch>.block_count (type 4 = u32)
    push_str(&mut buf, &format!("{arch}.block_count"));
    buf.extend_from_slice(&4u32.to_le_bytes());
    buf.extend_from_slice(&blocks.to_le_bytes());

    // 3. <arch>.embedding_length (type 4 = u32)
    push_str(&mut buf, &format!("{arch}.embedding_length"));
    buf.extend_from_slice(&4u32.to_le_bytes());
    buf.extend_from_slice(&embd.to_le_bytes());

    std::fs::write(path, buf).unwrap();
}

async fn read_ws_server_frame(sock: &mut tokio::net::TcpStream) -> std::io::Result<(u8, Vec<u8>)> {
    let mut hdr = [0u8; 2];
    sock.read_exact(&mut hdr).await?;
    let opcode = hdr[0] & 0x0F;
    let masked = (hdr[1] & 0x80) != 0;
    let len_code = hdr[1] & 0x7F;
    let len: usize = match len_code {
        0..=125 => len_code as usize,
        126 => {
            let mut b = [0u8; 2];
            sock.read_exact(&mut b).await?;
            u16::from_be_bytes(b) as usize
        }
        _ => {
            let mut b = [0u8; 8];
            sock.read_exact(&mut b).await?;
            u64::from_be_bytes(b) as usize
        }
    };
    let mask = if masked {
        let mut m = [0u8; 4];
        sock.read_exact(&mut m).await?;
        Some(m)
    } else {
        None
    };
    let mut payload = vec![0u8; len];
    if len > 0 {
        sock.read_exact(&mut payload).await?;
    }
    if let Some(m) = mask {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= m[i % 4];
        }
    }
    Ok((opcode, payload))
}

async fn write_ws_server_frame(
    sock: &mut tokio::net::TcpStream,
    opcode: u8,
    payload: &[u8],
) -> std::io::Result<()> {
    let mut frame = Vec::with_capacity(payload.len() + 10);
    frame.push(0x80 | (opcode & 0x0F));
    if payload.len() < 126 {
        frame.push(payload.len() as u8);
    } else if payload.len() <= 0xFFFF {
        frame.push(126);
        frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    }
    frame.extend_from_slice(payload);
    sock.write_all(&frame).await?;
    sock.flush().await
}
