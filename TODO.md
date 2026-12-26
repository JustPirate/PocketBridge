# PocketBridge — Release Status & Post-1.0 Roadmap

PocketBridge `v1.0.0` is consumer-ready with zero-ADB connectivity (USB AOA 2.0 & guided mDNS LAN pairing), mutual HMAC-SHA256 authentication, signed Android release builds, real-time Ollama gateway token streaming, active TUI Rendering Dispatcher, all 7 runnable roadmap plugins, and checksummed Linux packaging.

## Completed in `v1.0.0`
- [x] **Zero-Developer-Setup Linux Packaging & Provisioning**
  - [x] End-user Linux installer/uninstaller (`scripts/install.sh`, `scripts/uninstall.sh`), `.tar.gz` bundle, `.deb` package, and Arch `PKGBUILD` (`packaging/linux/`).
  - [x] First-run `RuntimeProvisioner` (`pocketbridge setup`) initializing config, bundled plugins, checksummed `llama-cli` (`-DGGML_RPC=ON`) & `ffmpeg`, and rootless USB AOA 2.0 `udev` rules.
- [x] **Zero-ADB Transport, Pairing & Security Hardening**
  - [x] Direct USB AOA 2.0 transport with `StreamMux` single-pipe multiplexing and `LocalRpcTunnel` (`RPC_CONTROL` / `RPC_TUNNEL_*`) replacing mandatory `adb forward` / `adb push`.
  - [x] Guided LAN discovery (`_pocketbridge._tcp.` mDNS + `pocketbridge://pair?...` URI + 6-digit CSPRNG pairing code) and TUI `PairWorker` modal (`p`).
  - [x] Mutual HMAC-SHA256 authentication (`protocol_version = 2`), `AndroidKeyStore` (`AES/GCM/NoPadding`) token persistence, `WorkerService` `exported="false"`, and `allowBackup="false"`.
- [x] **Gateway, Android Worker UI, TUI Rendering Dispatcher & All 7 Plugins**
  - [x] Ollama gateway incremental token streaming, no `"PocketBridge: "` prefix, truthful offload error surfacing, and automatic port `11434` conflict resolution (`11435..=11444`).
  - [x] Android Worker UI displaying `BuildConfig.VERSION_NAME` (`1.0.0`), live battery/temperature/thermal telemetry, Pause/Resume compute controls, custom launcher icons, strict `lintRelease`, and non-debug release signing (`scripts/generate_release_keystore.sh`).
  - [x] Active `RenderDispatcherManager` (`~/.pocketbridge/render.sock`, `pocketbridge render submit`).
  - [x] All 7 runnable plugins (`image-batch`, `data-analytics`, `llm-llama`, `ai-whisper`, `browser-cdp`, `media-ffmpeg`, `phone-cluster`) with checksummed `payload.bin` bundles and authenticated over-transport worker sync.
- [x] **Repository Hygiene & CI/CD**
  - [x] Reconciled `main` with `origin/main`, removed stray `.log` files and hardcoded developer paths.
  - [x] Expanded `.github/workflows/ci.yml` enforcing `cargo fmt --check`, strict `clippy -D warnings`, Rust & Android unit tests, `lintRelease`, signed `assembleRelease`, and checksummed `dist/` release artifacts.

## Optional Post-1.0 Enhancements
- [ ] **Desktop GUI Companion / System Tray:** Optional lightweight GUI/tray wrapper around `pocketbridge` for users who prefer graphical window management over the terminal TUI.
- [ ] **RPM / Flatpak / macOS / Windows Packaging:** Expand packaging targets beyond `.deb`, `.tar.gz`, and Arch `PKGBUILD`.
- [ ] **Additional Hardware-Tested Benchmarks:** Publish empirical multi-device benchmark sweeps across additional Android SoCs and Whisper/MediaCodec/WebView workloads.
