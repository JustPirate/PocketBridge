# PocketBridge Roadmap & Milestone Progress

PocketBridge **`v1.0.0`** delivers an end-user-ready release on Linux and Android with zero developer setup required. For historical audit snapshots and earlier design phases, see [docs/CURRENT_STATE_AUDIT.md](CURRENT_STATE_AUDIT.md) and [docs/IMPLEMENTATION_ROADMAP.md](IMPLEMENTATION_ROADMAP.md).

---

## ✅ Completed Through `v1.0.0`

### Phases 0–6 — Core Engine, Scheduler, Co-Processor, Android OS & Fleet
- Framed TCP/JSON wire protocol, `chunk_transform.v1` SIMD engine (Rust + ARM64 NEON), job lifecycle tracking, analytical cost model + battery/thermal safety gates, hybrid auto-calibrated co-processing, Android WakeLocks + Thermal API integration, and `FleetWorkQueue` work stealing with failover.

### Phase 7 — Universal Process Partitioning (`exec`)
- Streaming line/byte/item partitioning on the host; honestly rejects arbitrary host ELF remote execution with clear diagnostics (named adapters only).

### Phase 8–9 — GGUF Parser, Layer Partitioner & Native Distributed LLM Inference
- Binary GGUF v2/v3 parser (`GgufModel`), dual-device RAM headroom planner (`DistributedLayerPlan`), and distributed `llama-cli --rpc` execution over an in-band authenticated RPC tunnel (`libggml_rpc_server.so` bundled in Android `nativeLibraryDir`).

### Phase 10 — All 7 Runnable Plugins & Release-Safe Sync
- All 7 catalog plugins ship with real host + Android worker implementations and checksummed `payload.bin` bundles synced over the authenticated transport (`PLUGIN_SYNC_*`, no `adb run-as`):
  - `image-batch`, `data-analytics`, `llm-llama`, `ai-whisper`, `browser-cdp`, `media-ffmpeg`, `phone-cluster`.

### `v1.0.0` Public Production Readiness
- **Zero-ADB Connectivity:** Direct USB AOA 2.0 (`StreamMux` + rootless `udev` rules) and opt-in guided mDNS LAN pairing (`_pocketbridge._tcp.`, `pocketbridge://pair?...`, 6-digit pairing code).
- **Security Hardening:** Mutual HMAC-SHA256 authentication (`protocol_version = 2`), `AndroidKeyStore` (`AES/GCM/NoPadding`) token storage, `0600` host credentials, `WorkerService` `exported="false"`, `allowBackup="false"`, and non-debug release signing (`scripts/generate_release_keystore.sh`).
- **Ollama-Compatible Gateway:** Incremental token streaming from `llama-cli --rpc`, no synthetic prefixes, explicit offload error surfacing, and automatic port `11434` conflict resolution (`11435..=11444`).
- **Active TUI Rendering Dispatcher:** `RenderDispatcherManager` listening on `~/.pocketbridge/render.sock` (`0600`) with `pocketbridge render submit` tile/frame slicing and stitching.
- **Android Worker Polish:** Compose UI showing `BuildConfig.VERSION_NAME` (`1.0.0`), live battery/temperature/thermal/RAM telemetry, Pause/Resume compute toggle, LAN toggle, custom launcher icons, and strict `lintRelease`.
- **End-User Linux Packaging & CI/CD:** `pocketbridge setup` (`RuntimeProvisioner`), `install.sh`/`uninstall.sh`, `.tar.gz`, `.deb`, Arch `PKGBUILD`, checksummed `dist/` builds, expanded `.github/workflows/ci.yml` (`cargo fmt`, strict `clippy -D warnings`, Rust & Android unit tests, `lintRelease`, signed `assembleRelease`).
- **Product Website (`website/`):** Static landing page with interactive demos and automated Playwright verification (`npm run verify`).

---

## ⏳ Remaining Verification & Release Publishing

- **Live On-Device S25 Ultra Verification:** Complete final zero-ADB USB AOA 2.0 and guided LAN pairing tests on physical hardware with `dist/pocketbridge-worker-v1.0.0-release.apk`.
- **GitHub Release & CI Secrets:** Configure the 4 Android signing secrets in GitHub Actions, verify remote CI on `origin/main`, update the release tag (currently `refs/tags/v1.0.0` points to an older commit), and publish checksummed `dist/` artifacts as a GitHub Release.

---

## 🔮 Optional Post-1.0 Roadmap

- **Desktop GUI / System Tray Companion:** Lightweight graphical wrapper around `pocketbridge`.
- **Broader Packaging & Store Distribution:** `.rpm`, Flatpak/AppImage, macOS, Windows, and F-Droid / Google Play publishing.
- **Expanded Hardware Benchmarks:** Multi-phone tests and empirical sweeps across additional Android SoCs and Whisper / MediaCodec / WebView workloads.
