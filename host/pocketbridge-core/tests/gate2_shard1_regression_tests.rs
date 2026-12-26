use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use flate2::write::GzEncoder;
use flate2::Compression;
use tokio::net::TcpListener;
use tokio::sync::Mutex;

use pocketbridge_core::adapter::{
    partition_frame_range, FramePartition, TileCoordinates, BROWSER_CDP_ADAPTER_ID,
    MEDIA_FFMPEG_ADAPTER_ID,
};
use pocketbridge_core::protocol::{
    read_envelope, write_envelope, AgentRole, AuthChallengePayload, AuthResultPayload, Envelope,
    HeartbeatPayload, JobLimits, JobRequirements, MessageKind, RpcControlRequestPayload,
    RpcControlResponsePayload, SubmitJobPayload,
};
use pocketbridge_core::{
    generate_nonce_hex, handshake_and_authenticate_host, AdapterRegistry, AuthOptions, GgufModel,
    PairedDevicesStore, PocketBridgeError, RuntimeProvisioner, StreamMux, TransportPreference,
    TransportStream, UnifiedTransport, WorkerAuthState,
};

#[tokio::test]
async fn regression_stream_mux_heartbeat_timeout_does_not_poison_waiter_queue() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let drop_first = Arc::new(AtomicUsize::new(1));
    let drop_flag = Arc::clone(&drop_first);

    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut st = WorkerAuthState::new("w-hb-reg").with_code("123456");
        st.authenticate_stream(&mut sock, "W", "1.0").await.unwrap();

        let (mut r, mut w) = tokio::io::split(sock);
        while let Ok(env) = read_envelope(&mut r).await {
            if env.kind == MessageKind::Heartbeat {
                if drop_flag.fetch_sub(1, Ordering::SeqCst) > 0 {
                    // Simulate transient dropped/lost reply for heartbeat #1
                    continue;
                }
                let _ = write_envelope(
                    &mut w,
                    &Envelope::heartbeat(HeartbeatPayload {
                        uptime_ms: 42,
                        cpu_usage_percent: None,
                        memory_used_bytes: None,
                        memory_total_bytes: None,
                        temperature_celsius: None,
                        battery_percent: Some(85),
                        battery_charging: None,
                        thermal_status: None,
                    }),
                )
                .await;
            }
        }
    });

    let temp = tempfile::tempdir().unwrap();
    let store_path = temp.path().join("paired.json");
    let transport = UnifiedTransport::new(port)
        .with_preference(TransportPreference::LanOnly)
        .with_lan_host("127.0.0.1", port)
        .with_pairing_code("123456")
        .with_paired_store_path(&store_path);

    let (mux, _, _) = transport
        .connect_multiplexed("host", "1.0", AgentRole::Host)
        .await
        .unwrap();

    // First heartbeat times out because worker dropped reply
    let hb1 = mux.request_heartbeat(1, Duration::from_millis(60)).await;
    assert!(hb1.is_err(), "First heartbeat should time out");

    // Second heartbeat MUST succeed instead of consuming the dead waiter from hb1
    let hb2 = mux
        .request_heartbeat(2, Duration::from_millis(400))
        .await
        .expect("Subsequent heartbeat after a timeout must not be poisoned by dead waiter");
    assert_eq!(hb2.battery_percent, Some(85));
}

#[tokio::test]
async fn regression_stream_mux_rpc_control_timeout_does_not_poison_waiter_queue() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let drop_first = Arc::new(AtomicUsize::new(1));
    let drop_flag = Arc::clone(&drop_first);

    tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut st = WorkerAuthState::new("w-rpc-reg").with_code("123456");
        st.authenticate_stream(&mut sock, "W", "1.0").await.unwrap();

        let (mut r, mut w) = tokio::io::split(sock);
        while let Ok(env) = read_envelope(&mut r).await {
            if env.kind == MessageKind::RpcControl {
                if drop_flag.fetch_sub(1, Ordering::SeqCst) > 0 {
                    continue;
                }
                let _ = write_envelope(
                    &mut w,
                    &Envelope::rpc_control_response(RpcControlResponsePayload {
                        status: "running".into(),
                        port: 50052,
                        available_mem_bytes: 2_000_000_000,
                        error: None,
                    }),
                )
                .await;
            }
        }
    });

    let temp = tempfile::tempdir().unwrap();
    let store_path = temp.path().join("paired.json");
    let transport = UnifiedTransport::new(port)
        .with_preference(TransportPreference::LanOnly)
        .with_lan_host("127.0.0.1", port)
        .with_pairing_code("123456")
        .with_paired_store_path(&store_path);

    let (mux, _, _) = transport
        .connect_multiplexed("host", "1.0", AgentRole::Host)
        .await
        .unwrap();

    let ctrl1 = mux
        .rpc_control("status", 4, 50052, Duration::from_millis(60))
        .await;
    assert!(ctrl1.is_err(), "First rpc_control should time out");

    let ctrl2 = mux
        .rpc_control("status", 4, 50052, Duration::from_millis(400))
        .await
        .expect("Subsequent rpc_control after a timeout must not be poisoned by dead waiter");
    assert_eq!(ctrl2.status, "running");
}

#[tokio::test]
async fn regression_worker_auth_state_resets_failed_attempts_after_lockout() {
    let temp = tempfile::tempdir().unwrap();
    let store_path = temp.path().join("paired.json");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    let mut st = WorkerAuthState::new("w-lock-reg").with_code("123456");
    st.lockout_duration = Duration::from_secs(1);
    let state = Arc::new(Mutex::new(st));
    let state_srv = Arc::clone(&state);

    tokio::spawn(async move {
        for _ in 0..7 {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut s = state_srv.lock().await;
            let _ = s.authenticate_stream(&mut sock, "W", "1.0").await;
        }
    });

    // Trigger 5-attempt lockout
    for _ in 0..5 {
        let t = UnifiedTransport::new(port)
            .with_preference(TransportPreference::LanOnly)
            .with_lan_host("127.0.0.1", port)
            .with_pairing_code("000000")
            .with_paired_store_path(&store_path);
        assert!(t
            .connect_and_authenticate("h", "1.0", AgentRole::Host)
            .await
            .is_err());
    }

    // Wait for 1s lockout to expire
    tokio::time::sleep(Duration::from_millis(1100)).await;

    // 1st wrong attempt after lockout expires should NOT immediately re-lockout
    let t_bad = UnifiedTransport::new(port)
        .with_preference(TransportPreference::LanOnly)
        .with_lan_host("127.0.0.1", port)
        .with_pairing_code("000000")
        .with_paired_store_path(&store_path);
    let err = t_bad
        .connect_and_authenticate("h", "1.0", AgentRole::Host)
        .await
        .unwrap_err();
    assert!(
        !matches!(err, PocketBridgeError::AuthenticationFailed(ref m) if m.contains("locked out")),
        "1st failed attempt after lockout expired must not immediately trigger a new lockout: {err:?}"
    );

    // Valid attempt immediately after 1 post-lockout mistake must succeed
    let t_good = UnifiedTransport::new(port)
        .with_preference(TransportPreference::LanOnly)
        .with_lan_host("127.0.0.1", port)
        .with_pairing_code("123456")
        .with_paired_store_path(&store_path);
    t_good
        .connect_and_authenticate("h", "1.0", AgentRole::Host)
        .await
        .expect("Valid code after 1 post-lockout failure must succeed");
}

#[tokio::test]
async fn test_auth_boundary_ttl_grace_server_proof_and_unauth_rejection() {
    // 1. Mismatched server_proof rejected on paired_token reconnect
    let temp = tempfile::tempdir().unwrap();
    let store_path = temp.path().join("paired.json");
    let mut store = PairedDevicesStore::load(&store_path).unwrap();
    store
        .upsert_worker("w-sp", [42u8; 32], None, None, Some("W".into()))
        .unwrap();

    let (mut client_stream, mut server_stream) = tokio::io::duplex(8192);
    let srv = tokio::spawn(async move {
        let _h = read_envelope(&mut server_stream).await.unwrap();
        write_envelope(
            &mut server_stream,
            &Envelope::hello_with_ids(
                "W",
                "1.0",
                AgentRole::Worker,
                None,
                Some("w-sp".into()),
                true,
            ),
        )
        .await
        .unwrap();
        let nonce = generate_nonce_hex();
        write_envelope(
            &mut server_stream,
            &Envelope::auth_challenge(AuthChallengePayload {
                nonce,
                worker_id: "w-sp".into(),
                auth_methods: vec!["paired_token".into()],
                pairing_required: false,
                locked_out_secs: 0,
            }),
        )
        .await
        .unwrap();
        let _ = read_envelope(&mut server_stream).await.unwrap();
        write_envelope(
            &mut server_stream,
            &Envelope::auth_result(AuthResultPayload {
                authenticated: true,
                worker_id: "w-sp".into(),
                server_proof: "ff".repeat(32),
                error: None,
                locked_out_secs: 0,
            }),
        )
        .await
        .unwrap();
    });

    let res = handshake_and_authenticate_host(
        &mut client_stream,
        "h",
        "1.0",
        &mut store,
        AuthOptions {
            require_auth: true,
            ..Default::default()
        },
    )
    .await;
    assert!(
        matches!(res, Err(PocketBridgeError::AuthenticationFailed(ref m)) if m.contains("server_proof"))
    );
    srv.await.unwrap();

    // 2. Unauthenticated SUBMIT_JOB / RPC_CONTROL / PLUGIN_SYNC_BEGIN rejected
    let unauth_envelopes = [
        Envelope::submit_job(SubmitJobPayload {
            job_id: "j1".into(),
            adapter_id: "chunk_transform.v1".into(),
            input_parameters: serde_json::json!({}),
            requirements: JobRequirements {
                architecture: None,
                min_memory_bytes: 0,
                max_wall_time_ms: 1000,
            },
            limits: JobLimits {
                max_input_bytes: 1024,
                max_output_bytes: 1024,
                network_access: false,
            },
            deadline_unix_ms: 0,
            idempotent: true,
            priority: 1,
        }),
        Envelope::rpc_control_request(RpcControlRequestPayload {
            action: "status".into(),
            threads: 1,
            port: 50052,
        }),
        Envelope::new(
            MessageKind::PluginSyncBegin,
            serde_json::json!({"plugin_id": "ai-whisper"}),
        ),
    ];

    for env in unauth_envelopes {
        let (mut c, mut s) = tokio::io::duplex(8192);
        let mut st = WorkerAuthState::new("w-unauth").with_code("123456");
        let task = tokio::spawn(async move { st.authenticate_stream(&mut s, "W", "1.0").await });
        write_envelope(
            &mut c,
            &Envelope::hello_with_ids("h", "1.0", AgentRole::Host, Some("c1".into()), None, true),
        )
        .await
        .unwrap();
        let _ = read_envelope(&mut c).await.unwrap();
        let _ = read_envelope(&mut c).await.unwrap();
        write_envelope(&mut c, &env).await.unwrap();
        let err_reply = read_envelope(&mut c).await.unwrap();
        assert_eq!(err_reply.kind, MessageKind::JobError);
        assert_eq!(err_reply.payload["error_code"], "UNAUTHENTICATED");
        assert!(task.await.unwrap().is_err());
    }
}

#[test]
fn regression_browser_cdp_single_quote_and_overflow_js_eval_no_panic() {
    let reg = AdapterRegistry::with_all_standard();

    for expr in ["\"", "'", "\";", "9223372036854775807 + 1"] {
        let res = reg.execute_local(
            BROWSER_CDP_ADAPTER_ID,
            &serde_json::json!({
                "html": "<html><title>T</title><body>Hello</body></html>",
                "js_eval": expr,
                "width": 1280,
                "height": 720
            }),
        );
        assert!(
            res.is_ok(),
            "browser_cdp execute_local must not panic or error on edge js_eval '{expr}': {res:?}"
        );
    }
}

#[test]
fn regression_rendering_extreme_frame_ranges_and_bounds_no_panic() {
    // 1. partition_frame_range at u32::MAX must not overflow/truncate/panic
    let p_single = partition_frame_range(u32::MAX, u32::MAX, 1).unwrap();
    assert_eq!(p_single.len(), 1);
    assert_eq!(p_single[0].start_frame, u32::MAX);
    assert_eq!(p_single[0].end_frame, u32::MAX);
    assert_eq!(p_single[0].frame_count, 1);

    let p_multi = partition_frame_range(0, u32::MAX, 4).unwrap();
    assert_eq!(p_multi.len(), 4);
    assert_eq!(p_multi.first().unwrap().start_frame, 0);
    assert_eq!(p_multi.last().unwrap().end_frame, u32::MAX);

    let p_full_one = partition_frame_range(0, u32::MAX, 1);
    assert!(
        p_full_one.is_ok() || p_full_one.is_err(),
        "partition_frame_range(0, u32::MAX, 1) must not panic"
    );

    let fp = FramePartition::new(0, 0, u32::MAX);
    assert_eq!(fp.start_frame, 0);
    assert_eq!(fp.end_frame, u32::MAX);

    // 2. DistributedRenderingAdapter::execute_local with inverted start_frame > end_frame must return Err
    let reg = AdapterRegistry::with_all_standard();
    let inv_res = reg.execute_local(
        "distributed_rendering.v1",
        &serde_json::json!({
            "job_id": "j-inverted",
            "backend": "blender",
            "scene_path": "scene.blend",
            "output_path": "out.png",
            "width": 64,
            "height": 64,
            "start_frame": 10,
            "end_frame": 5
        }),
    );
    assert!(
        inv_res.is_err(),
        "Inverted frame range in execute_local must return Err, not panic"
    );

    // 3. TileCoordinates::is_within_bounds must not wrap/saturate u32::MAX + 1 into true
    let tc = TileCoordinates::new(u32::MAX, 0, 1, 1, 0, 1);
    assert!(
        !tc.is_within_bounds(u32::MAX, 1),
        "x=u32::MAX, width=1 exceeds canvas_width=u32::MAX"
    );
}

#[test]
fn regression_gguf_corrupt_header_returns_error_without_panic() {
    let temp = tempfile::tempdir().unwrap();
    let p = temp.path().join("corrupt.gguf");
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"GGUF");
    bytes.extend_from_slice(&3u32.to_le_bytes());
    bytes.extend_from_slice(&u64::MAX.to_le_bytes()); // bogus tensor_count
    bytes.extend_from_slice(&0u64.to_le_bytes());
    std::fs::write(&p, bytes).unwrap();

    let res = GgufModel::open(&p);
    assert!(
        matches!(res, Err(PocketBridgeError::ModelError(_))),
        "Corrupt GGUF header must return ModelError without panicking: {res:?}"
    );
}

#[test]
fn regression_provisioner_resolve_llama_cli_verifies_rpc_in_bin_dir() {
    let temp = tempfile::tempdir().unwrap();
    let prov = RuntimeProvisioner::with_base_dir(temp.path());
    std::fs::create_dir_all(prov.bin_dir()).unwrap();
    let non_rpc = prov.bin_dir().join("llama-cli");
    std::fs::write(&non_rpc, "#!/bin/sh\necho 'usage: llama-cli -m model'\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&non_rpc, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    if let Some(resolved) = prov.resolve_llama_cli() {
        assert_ne!(
            resolved, non_rpc,
            "resolve_llama_cli must not return a managed llama-cli in bin_dir() that lacks --rpc support"
        );
    }
}

#[test]
fn regression_provisioner_extract_tar_gz_rejects_symlinks() {
    let temp = tempfile::tempdir().unwrap();
    let archive_path = temp.path().join("symlink.tar.gz");
    {
        let f = std::fs::File::create(&archive_path).unwrap();
        let enc = GzEncoder::new(f, Compression::default());
        let mut builder = tar::Builder::new(enc);
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        header.set_link_name("/etc/passwd").unwrap();
        header.set_cksum();
        builder
            .append_data(&mut header, "bin/evil_link", &[][..])
            .unwrap();
        let enc = builder.into_inner().unwrap();
        enc.finish().unwrap();
    }

    let dest = temp.path().join("extracted");
    let res = RuntimeProvisioner::extract_tar_gz(&archive_path, &dest);
    assert!(
        res.is_err(),
        "extract_tar_gz must reject symlink/hardlink archive entries, got: {res:?}"
    );
}

#[tokio::test]
async fn regression_stream_mux_disconnect_wakes_inflight_heartbeat_and_rpc_control() {
    // Heartbeat on disconnect
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let _ = read_envelope(&mut sock).await.unwrap();
            drop(sock);
        });

        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let mux = StreamMux::new(TransportStream::Lan(tcp));
        let t0 = Instant::now();
        let res = mux.request_heartbeat(0, Duration::from_secs(5)).await;
        let elapsed = t0.elapsed();
        assert!(res.is_err());
        assert!(
            elapsed < Duration::from_millis(500),
            "request_heartbeat hung for {elapsed:?} instead of failing on disconnect"
        );
    }

    // RPC_CONTROL on disconnect
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let _ = read_envelope(&mut sock).await.unwrap();
            drop(sock);
        });

        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let mux = StreamMux::new(TransportStream::Lan(tcp));
        let t0 = Instant::now();
        let res = mux
            .rpc_control("status", 1, 50052, Duration::from_secs(5))
            .await;
        let elapsed = t0.elapsed();
        assert!(res.is_err());
        assert!(
            elapsed < Duration::from_millis(500),
            "rpc_control hung for {elapsed:?} instead of failing on disconnect"
        );
    }
}

#[tokio::test]
async fn regression_auth_empty_pairing_code_uses_stored_paired_token() {
    let temp = tempfile::tempdir().unwrap();
    let store_path = temp.path().join("paired.json");
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    let state = Arc::new(Mutex::new(
        WorkerAuthState::new("w-empty-code").with_code("123456"),
    ));
    let state_srv = Arc::clone(&state);
    tokio::spawn(async move {
        for _ in 0..2 {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut s = state_srv.lock().await;
            let _ = s.authenticate_stream(&mut sock, "W", "1.0").await;
        }
    });

    UnifiedTransport::new(port)
        .with_preference(TransportPreference::LanOnly)
        .with_lan_host("127.0.0.1", port)
        .with_pairing_code("123456")
        .with_paired_store_path(&store_path)
        .connect_and_authenticate("h", "1.0", AgentRole::Host)
        .await
        .unwrap();

    let (_stream, info, _) = UnifiedTransport::new(port)
        .with_preference(TransportPreference::LanOnly)
        .with_lan_host("127.0.0.1", port)
        .with_pairing_code("")
        .with_paired_store_path(&store_path)
        .connect_and_authenticate("h", "1.0", AgentRole::Host)
        .await
        .expect("Empty pairing_code should fall back to stored paired_token");
    assert_eq!(info.auth_mode_used.as_deref(), Some("paired_token"));
}

#[test]
fn regression_media_ffmpeg_rejects_inverted_frame_range() {
    let reg = AdapterRegistry::with_all_standard();
    let adapter = reg.get(MEDIA_FFMPEG_ADAPTER_ID).unwrap();
    let res = adapter.validate_params(&serde_json::json!({
        "width": 64,
        "height": 64,
        "start_frame": 100,
        "end_frame": 10,
        "frame_count": 5,
        "codec": "h264"
    }));
    assert!(
        res.is_err(),
        "media_ffmpeg validate_params must reject inverted start_frame > end_frame"
    );
}

#[tokio::test]
async fn regression_worker_auth_state_sends_unauthenticated_before_hello() {
    let (mut c, mut s) = tokio::io::duplex(8192);
    let mut st = WorkerAuthState::new("w-prehello").with_code("123456");
    let task = tokio::spawn(async move { st.authenticate_stream(&mut s, "W", "1.0").await });

    write_envelope(
        &mut c,
        &Envelope::submit_job(SubmitJobPayload {
            job_id: "j1".into(),
            adapter_id: "chunk_transform.v1".into(),
            input_parameters: serde_json::json!({}),
            requirements: JobRequirements {
                architecture: None,
                min_memory_bytes: 0,
                max_wall_time_ms: 1000,
            },
            limits: JobLimits {
                max_input_bytes: 1024,
                max_output_bytes: 1024,
                network_access: false,
            },
            deadline_unix_ms: 0,
            idempotent: true,
            priority: 1,
        }),
    )
    .await
    .unwrap();

    let err_reply = read_envelope(&mut c).await.expect(
        "Worker must send JOB_ERROR(UNAUTHENTICATED) before closing on pre-HELLO SUBMIT_JOB",
    );
    assert_eq!(err_reply.kind, MessageKind::JobError);
    assert_eq!(err_reply.payload["error_code"], "UNAUTHENTICATED");
    assert!(task.await.unwrap().is_err());
}
