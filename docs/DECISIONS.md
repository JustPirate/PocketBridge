# Architecture Decision Records

These records document architectural decisions, trade-offs, and evolution across **PocketBridge** through **`v1.0.0`**. Historical records are preserved verbatim with explicit status updates where superseded by `v1.0.0`.

## ADR-001 — Start with a host coordinator and phone worker
**Status:** Accepted  
**Decision:** The laptop remains the host and policy authority; the phone runs a worker agent.  
**Consequence:** Work uses named adapters rather than pretending to merge OS address spaces.

## ADR-002 — Rust for the Linux host
**Status:** Accepted  
**Decision:** Use Rust for `pocketbridge-core` (engine) and `pocketbridge-host` (CLI, TUI, gateway, render IPC).  
**Consequence:** Platform-specific Android concerns live in Kotlin/NDK behind the wire protocol.

## ADR-003 — Strictly Wired USB-to-USB Link via ADB Forwarding
**Status:** **Superseded by ADR-011 (`v1.0.0`)**  
**Original Decision:** Prototype used ADB-forwarded TCP (`127.0.0.1:9876`) exclusively, requiring USB Debugging and excluding Wi-Fi/LAN.  
**Why Superseded:** End users must not need developer tools or USB Debugging. ADB remains only an optional legacy fallback.

## ADR-004 — Explicit job contracts before transparent acceleration
**Status:** Accepted  
**Decision:** Only offload jobs declared compatible by a registered adapter with structured parameters.

## ADR-005 — No remote-memory pooling
**Status:** Accepted  
**Decision:** Do not expose phone RAM as Linux swap or claim transparent kernel RAM expansion.

## ADR-006 — Benchmark end-to-end performance
**Status:** Accepted  
**Decision:** All speedup claims include startup, queueing, transfer, compute, and validation overhead.

## ADR-007 — Dynamic Capability-Based Workload Partitioning
**Status:** Accepted  
**Decision:** Auto-calibrate `--hybrid` host/worker splits using live hardware profiles and thermal/battery health.

## ADR-008 — Universal Process Partitioning via Stream Slicing
**Status:** **Amended (`v1.0.0`)**  
**Updated Reality:** `pocketbridge exec` supports local stream slicing and dispatching named registered adapters, and explicitly rejects remote execution of arbitrary Linux ELF binaries on Android with clear diagnostics.

## ADR-009 — AI Speculative Decoding & Layer Splitting over USB
**Status:** **Amended (`v1.0.0`)**  
**Updated Reality:** Real distributed LLM inference uses GGUF binary parsing (`GgufModel`), dual-device RAM headroom planning (`DistributedLayerPlan`), and `llama-cli --rpc` over an authenticated in-band tunnel to the bundled ARM64 `libggml_rpc_server.so` (ADR-013). Earlier speculative-decoding calculations remain theoretical helpers, not an active draft runtime.

## ADR-010 — Modular Plugin Architecture
**Status:** **Amended (`v1.0.0`)**  
**Updated Reality:** In `v1.0.0`, all 7 catalog plugins (`image-batch`, `data-analytics`, `llm-llama`, `ai-whisper`, `browser-cdp`, `media-ffmpeg`, `phone-cluster`) ship with real host and Android worker implementations plus checksummed `payload.bin` bundles synced over the authenticated transport (no `adb run-as`). Built-in engines are `chunk_transform.v1` and `distributed_rendering.v1`.

## ADR-011 — Zero-ADB Dual Transport: USB AOA 2.0 + Opt-In Guided LAN Pairing (`v1.0.0`)
**Status:** Accepted  
**Decision:** Support direct USB AOA 2.0 (`StreamMux`, rootless `99-pocketbridge-aoa.rules`) as the primary wired link and opt-in mDNS LAN (`_pocketbridge._tcp.`, `pocketbridge://pair?...`, 6-digit pairing code) as the wireless option.  
**Consequence:** End users pair and run workloads without ADB, USB Debugging, or root privileges.

## ADR-012 — Mutual HMAC-SHA256 Authentication & Hardened Android Service (`v1.0.0`)
**Status:** Accepted  
**Decision:** Introduce `protocol_version = 2` mutual HMAC-SHA256 challenge-response authentication (`AUTH_CHALLENGE`, `AUTH_PROOF`, `AUTH_RESULT`), persisting 256-bit `paired_token`s in `AndroidKeyStore` (`AES/GCM/NoPadding`) and `~/.pocketbridge/paired_devices.json` (`0600`). Set `WorkerService` `android:exported="false"` and `android:allowBackup="false"`, and sign releases with a dedicated non-debug keystore (`scripts/generate_release_keystore.sh`).

## ADR-013 — In-Band GGML RPC Tunneling & Bundled `libggml_rpc_server.so` (`v1.0.0`)
**Status:** Accepted  
**Decision:** Bundle ARM64 `libggml_rpc_server.so` inside the APK (`nativeLibraryDir`) and multiplex `llama-cli --rpc` traffic over `RPC_CONTROL` / `RPC_TUNNEL_*` frames on the authenticated AOA/LAN link.  
**Consequence:** Distributed LLM inference requires zero `adb push` and zero `adb forward`.

## ADR-014 — Real-Streaming Ollama Gateway & Active Rendering Dispatcher (`v1.0.0`)
**Status:** Accepted  
**Decision:** Upgrade the Ollama gateway (`/api/generate`, `/api/chat`) to stream real `llama-cli` tokens incrementally without synthetic prefixes, surface offload errors explicitly, and resolve port `11434` conflicts onto `11435..=11444` while proxying unintercepted routes upstream. Activate `RenderDispatcherManager` on `~/.pocketbridge/render.sock` (`0600`) for `pocketbridge render submit`.

## ADR-015 — End-User First-Run Provisioning & Linux Packaging (`v1.0.0`)
**Status:** Accepted  
**Decision:** Ship `pocketbridge setup` (`RuntimeProvisioner`) to initialize config, bundled plugins, checksummed `llama-cli` (`-DGGML_RPC=ON`) & `ffmpeg`, and udev rules, distributed via `install.sh`, `.tar.gz`, `.deb`, and Arch `PKGBUILD`, plus signed Android release APKs with SHA-256 checksums.
