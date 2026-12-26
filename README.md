# PocketBridge ⚡

**Zero-ADB Wired USB AOA 2.0 & Authenticated LAN Compute Offloading Engine**  
*Turn your Android smartphone into a paired Linux co-processor and distributed LLM inference worker — with zero developer tools required.*

[![CI](https://github.com/JustPirate/PocketBridge/actions/workflows/ci.yml/badge.svg)](https://github.com/JustPirate/PocketBridge/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)
[![Release](https://img.shields.io/badge/Release-v1.0.0-blue.svg)](https://github.com/JustPirate/PocketBridge/releases)

<p align="center">
  <img src="assets/demo.svg" alt="PocketBridge Hybrid Co-Processing Demo" width="850">
</p>
<p align="center">
  <em>⚡ PocketBridge auto-calibrating workload partition ratio between a Linux host and Android phone over wired USB-C. (<a href="assets/demo.gif">View animated GIF</a>)</em>
</p>

---

## 🎯 Overview

Modern smartphones contain high-bandwidth LPDDR5X memory and fast ARM64 cores that normally sit idle while tethered to a laptop. **PocketBridge v1.0.0** lets end users connect an Android phone to a Linux desktop over **USB AOA 2.0 (Android Open Accessory)** or **Guided Local Network (LAN) pairing** — without enabling USB Debugging, installing ADB, or setting up Rust/Android toolchains.

### Key Capabilities

- **Zero-Developer-Setup Installation:** Install on Linux via `./install.sh`, `.deb` package, portable `.tar.gz`, or Arch `PKGBUILD`, and install the signed Android APK (`pocketbridge-worker-v1.0.0-release.apk`). Run `pocketbridge setup` to initialize config, extract bundled plugins, and auto-provision checksummed `llama-cli` (`-DGGML_RPC=ON`) and `ffmpeg` binaries into `~/.pocketbridge/bin/`.
- **Zero-ADB Transport & Mutual Authentication (`protocol_version = 2`):**
  - **USB AOA 2.0 Direct:** Uses `99-pocketbridge-aoa.rules` (`MODE="0660", TAG+="uaccess"`) so non-root Linux users communicate over direct USB bulk endpoints without ADB or `sudo`.
  - **Guided LAN Pairing:** Android advertises `_pocketbridge._tcp.` via mDNS (`NsdManager`) and displays a 6-digit pairing code and `pocketbridge://pair?...` URI.
  - **Cryptographic Security:** Mutual HMAC-SHA256 challenge-response authentication derives a persistent 256-bit `paired_token` stored in `AndroidKeyStore` (`AES/GCM/NoPadding`) on Android and `~/.pocketbridge/paired_devices.json` (`0600`) on Linux. `WorkerService` is `android:exported="false"` with `android:allowBackup="false"`.
- **In-Band GGML RPC Tunneling (`llm-llama`):** Bundles ARM64 `libggml_rpc_server.so` inside the APK (`nativeLibraryDir`) and tunnels `llama-cli --rpc` traffic over the authenticated AOA/LAN link (`RPC_CONTROL` + `RPC_TUNNEL_*`) without `adb forward` or `adb push`.
- **Ollama-Compatible Gateway with Real Token Streaming:** Intercepts `/api/generate` and `/api/chat` on `127.0.0.1:11434` (automatically resolving `11434` conflicts onto `11435..=11444` while proxying unintercepted requests upstream), streams tokens incrementally from `llama-cli` with no synthetic prefixes, and surfaces offload errors explicitly.
- **TUI Rendering Dispatcher (`distributed_rendering.v1`):** Listens on `~/.pocketbridge/render.sock` (`0600`) when activated in the TUI Dashboard, slicing tiles or frame ranges via `pocketbridge render submit` and stitching verified `TilePacket` results.
- **7 Executable Community Plugins + Core Engines:** Ships with built-in `chunk_transform.v1` & `distributed_rendering.v1`, plus 7 runnable plugins (`image-batch`, `data-analytics`, `llm-llama`, `ai-whisper`, `browser-cdp`, `media-ffmpeg`, `phone-cluster`) synced over the authenticated transport (no `adb run-as`).

---

## 🏛️ System Architecture

```mermaid
flowchart TB
    subgraph HOST["Linux Host (`pocketbridge` v1.0.0)"]
        CLI["CLI & 9-Screen TUI Control Center"]
        GW["Ollama Gateway (:11434 / 11435..11444)<br>Incremental Token Streaming"]
        REND["Render Dispatcher (~/.pocketbridge/render.sock)<br>Tile & Frame Slicing / Stitching"]
        SCHED["Explainable Scheduler & Cost Model"]
        PROV["RuntimeProvisioner (`~/.pocketbridge/bin/`)"]
        MUX["UnifiedTransport & StreamMux<br>(AOA 2.0 USB / mDNS LAN / RPC Tunnel)"]

        CLI --> SCHED
        CLI --> GW
        CLI --> REND
        GW --> MUX
        REND --> MUX
        SCHED --> MUX
    end

    subgraph LINK["Authenticated Link (`protocol_version = 2`)"]
        AUTH["Mutual HMAC-SHA256 Auth + Paired Token<br>USB AOA 2.0 Bulk OR Guided LAN TCP (:9876)"]
    end

    subgraph PHONE["Android Worker (`com.pocketbridge.worker` v1.0.0)"]
        SVC["WorkerService (`exported=false`)<br>Live Battery / Thermal / Pause Controls"]
        KS["AndroidKeyStore (`AES/GCM/NoPadding`)"]
        ENG["Native C++ & Kotlin Engines<br>(SIMD, WebView CDP, MediaCodec, Log-Mel)"]
        RPC["Bundled `libggml_rpc_server.so`<br>(Executed in `nativeLibraryDir`)"]

        SVC --> KS
        SVC --> ENG
        SVC --> RPC
    end

    MUX <==> AUTH <==> SVC
```

---

## 🚀 End-User Quick Start (Zero Developer Tools Required)

You do **not** need Rust, Cargo, Android Studio, Android SDK, or ADB.

### 1. Install PocketBridge on Linux

Choose any distribution method from the [Releases](https://github.com/JustPirate/PocketBridge/releases) page:

- **Portable Tarball + Installer (All Linux distros):**
  ```bash
  tar -xzf pocketbridge-v1.0.0-linux-x86_64.tar.gz
  ./install.sh
  ```
  *Options:* `--user` installs into `~/.local`; `--online-setup` also downloads optional `llama-cli` (`-DGGML_RPC=ON`) and `ffmpeg` runtimes during install; `--no-sudo` avoids `sudo`.

- **Debian / Ubuntu (`.deb`):**
  ```bash
  sudo dpkg -i pocketbridge_1.0.0_amd64.deb
  pocketbridge setup
  ```

- **Arch Linux (`PKGBUILD`):**
  ```bash
  cd packaging/linux
  makepkg -si
  pocketbridge setup
  ```

`pocketbridge setup` creates `~/.pocketbridge/config.json`, extracts bundled plugins into `~/.pocketbridge/plugins/`, verifies USB AOA udev rules (or run `pocketbridge setup --install-udev`), and provisions checksummed runtime binaries into `~/.pocketbridge/bin/`.

### 2. Install & Open the Android Worker App

1. Install the signed release APK (`pocketbridge-worker-v1.0.0-release.apk`) on your Android device (Android 8.0+ / API 26+).
2. Open **PocketBridge Worker**. The foreground service starts automatically and displays:
   - A rotating **6-digit Pairing Code** (with **New Code** button)
   - A **Pause Compute / Resume Compute** button
   - An **Allow Local Network (LAN)** toggle (advertises `_pocketbridge._tcp.` and shows your `pocketbridge://pair?...` URI)
   - Live **Battery**, **Temperature**, **Thermal Status**, and **RAM Headroom** telemetry.

### 3. Pair & Connect (Without ADB)

- **Via USB-C (AOA 2.0):** Plug your phone into your Linux PC via USB-C and approve the Android USB accessory prompt if shown.
- **Via Local Wi-Fi / LAN:** Enable **Allow Local Network (LAN)** in the Android app.

Pair from the terminal using the 6-digit code shown on your phone:
```bash
# Auto-discovers USB AOA or mDNS LAN worker and saves paired token
pocketbridge connect --pair-code 123456

# Or pass a direct LAN endpoint or copied pairing URI
pocketbridge connect --pair-uri "pocketbridge://pair?host=192.168.1.42&port=9876&code=123456&id=..."
pocketbridge connect --lan 192.168.1.42:9876 --pair-code 123456
```

Once paired, subsequent connections authenticate automatically using the stored `paired_token`.

### 4. Launch the Interactive TUI Control Center

```bash
pocketbridge
```

PocketBridge features **9 Dedicated TUI Views**:

| Key | View | Purpose |
|---|---|---|
| `1` | **Dashboard** | Live Linux `/proc` metrics, connected phone fleet telemetry, 1-Click Plugin Toggles (**LLM Auto-Split** & **Rendering Dispatcher**), and Live Activity Feed |
| `2` | **Devices** | Multi-node compute table and hardware profiler (SoC, RAM, battery, thermals, transport type) |
| `3` | **Bridge** | Plugin Hub & interactive Workload Runner drawer (`i` install, `u` remove, `Enter`/`w` configure & run, `x` cancel) |
| `4` | **Tasks** | Execution queue with workload classification, timing breakdown, speedup, and SHA-256 verification |
| `5` | **Scheduler** | Explainable analytical cost model, safety gates, host load simulation (`h`), scale tuning (`+`/`-`), operator approval (`a`), and dispatch (`Enter`) |
| `6` | **Insights** | Reproducible link RTT/throughput sweeps, SIMD calibration, GGUF layer partition benchmarks, and JSON report export (`s`) |
| `7` | **Doctor** | 12-point preflight health audit (host RAM/storage, transport auth, native binaries, worker thermals/battery) |
| `8` / `,` | **Settings** | 6 theme presets, border styles, connectivity/inference/scheduler/logging preferences saved to `~/.pocketbridge/config.json` |
| `9` / `0` / `l` | **Logs** | Searchable (`/`) and severity-filtered (`f`) diagnostic event stream |

**Global Shortcuts:**
- `c` — Connect & authenticate worker
- `p` — Open **Pair Android Worker** modal (enter 6-digit pairing code and optional LAN `IP:Port`)
- `d` — Disconnect active worker
- `Ctrl+P` (or `Space` outside Dashboard/Settings) — Searchable **Action Palette**
- `?` — Full keyboard **Help** cheat sheet
- `Tab` / `Shift+Tab` — Cycle views or panes
- `q` / `Ctrl+C` — Quit safely with guaranteed terminal restoration

---

## 💻 CLI Command Reference

### `pocketbridge setup` & `connect`
```bash
pocketbridge setup                       # Provision config, plugins, llama-cli (-DGGML_RPC=ON), ffmpeg
pocketbridge setup --skip-downloads      # Initialize config & plugins offline without downloading binaries
pocketbridge setup --install-udev        # Install /etc/udev/rules.d/99-pocketbridge-aoa.rules

pocketbridge connect --pair-code 123456  # Pair over USB AOA 2.0 or mDNS LAN
pocketbridge profile                     # Inspect host and authenticated worker hardware profiles
pocketbridge doctor                      # Run 12-point preflight diagnostics (--json supported)
```

### `pocketbridge run`, `exec`, `fleet` & `bench`
```bash
# Built-in SIMD calibration & hybrid co-processing
pocketbridge run -a chunk_transform --records 100000 --hybrid --approve
pocketbridge run -a chunk_transform --records 500000 --hybrid --host-ratio 0.60 --approve

# Run installed plugins across Host / Phone / Hybrid
pocketbridge run -a image_batch --records 100 --operation box_blur_3x3 --hybrid --approve
pocketbridge run -a data_analytics --records 100000 --hybrid --approve
pocketbridge run -a ai_whisper --records 16000 --remote-only --approve
pocketbridge run -a media_ffmpeg --records 30 --operation h264 --remote-only --approve

# Universal process partitioning across host and worker
pocketbridge exec -s line -i dataset.csv --approve -- tr '[:lower:]' '[:upper:]'

# Multi-device fault-tolerant fleet work stealing
pocketbridge fleet -a chunk_transform --records 1000000 --chunks 16

# Link transport latency & throughput benchmark
pocketbridge bench --runs 25 --transport compare
```

### `pocketbridge plugin` — Plugin Hub & Authenticated Over-Transport Sync
```bash
pocketbridge plugin list
pocketbridge plugin info llm-llama
pocketbridge plugin install image-batch   # Verifies SHA-256 and syncs over authenticated AOA/LAN stream
pocketbridge plugin install all           # Installs all 7 catalog plugins
pocketbridge plugin remove image-batch
```

### `pocketbridge model` — Distributed LLM Inference & Ollama Gateway
```bash
# Inspect GGUF architecture, tensor counts, and layer sizes
pocketbridge model inspect ~/.pocketbridge/models/Llama-3.2-3B-Instruct-Q4_K_M.gguf

# Calculate exact dual-device RAM allocation & layer split
pocketbridge model plan ~/.pocketbridge/models/Llama-3.2-3B-Instruct-Q4_K_M.gguf

# Hardware preflight safety gate (live worker memory & thermals, or --offline)
pocketbridge model preflight ~/.pocketbridge/models/Llama-3.2-3B-Instruct-Q4_K_M.gguf

# Run distributed split inference over authenticated AOA/LAN RPC tunnel
pocketbridge model run ~/.pocketbridge/models/Llama-3.2-3B-Instruct-Q4_K_M.gguf \
  --layers auto --ctx-size 2048 --prompt "Explain distributed layer offloading in two sentences."
```

When **LLM Auto-Split** is toggled ON in the TUI Dashboard (`[1]`):
- PocketBridge listens on `127.0.0.1:11434` (or automatically selects `11435..=11444` if another Ollama instance already holds `11434`, forwarding non-intercepted routes upstream).
- Standard Ollama clients hitting `/api/generate` or `/api/chat` receive real incremental token streams generated by `llama-cli --rpc`.

### `pocketbridge render` — Distributed Rendering Dispatcher
Toggle **Rendering Dispatcher** ON in the TUI Dashboard (`[Space]` on card 2) to listen on `~/.pocketbridge/render.sock`, or submit directly from CLI:
```bash
pocketbridge render submit \
  --backend custom \
  --scene scene.json \
  --output rendered.raw \
  --width 256 --height 256 \
  --tile-width 128 --tile-height 128 \
  --pixel-format rgba8
```

---

## 🧩 Core Engines & Bundled Plugins (`v1.0.0`)

All 7 catalog plugins ship with verified SHA-256 `payload.bin` bundles in `plugins/` and real host + Android worker implementations:

| ID / Adapter | Version | Status | Host Backend | Android Worker Backend |
|---|---|---|---|---|
| `chunk_transform.v1` | `1.0.0` | `Built-in` | Rust SIMD transform | Native C++ NEON (`libpocketbridge_native.so`) |
| `distributed_rendering.v1` | `1.0.0` | `Built-in` | `RenderDispatcherManager` tile/frame stitcher | `WorkerService` tile/frame renderer |
| **image-batch** (`image_batch.v1`) | `1.0.0` | `HardwareTested` | `ImageBatchAdapter` | `ImageBatchEngine` / native JNI |
| **data-analytics** (`data_analytics.v1`) | `1.0.0` | `HardwareTested` | `DataAnalyticsAdapter` | `DataAnalyticsEngine` |
| **llm-llama** (`llm_pipeline.v1`) | `1.0.0` | `Implemented` | `LlmLlamaAdapter` + `llama-cli --rpc` | `LlmLlamaEngine` + bundled `libggml_rpc_server.so` |
| **ai-whisper** (`ai_whisper.v1`) | `1.0.0` | `Implemented` | `AiWhisperAdapter` (80-band log-mel / `whisper-cli`) | `AiWhisperEngine` (16kHz PCM + DFT log-mel) |
| **browser-cdp** (`browser_cdp.v1`) | `1.0.0` | `Implemented` | `BrowserCdpAdapter` (RFC 6455 WebSocket CDP) | `BrowserCdpEngine` (`WebView` DOM renderer) |
| **media-ffmpeg** (`media_ffmpeg.v1`) | `1.0.0` | `Implemented` | `MediaFfmpegAdapter` (`ffmpeg`) | `MediaFfmpegEngine` (hardware `MediaCodec` H.264/HEVC) |
| **phone-cluster** (`phone_cluster.v1`) | `1.0.0` | `Implemented` | `PhoneClusterAdapter` (`FleetWorkQueue`) | `PhoneClusterEngine` (leased chunk aggregator) |

---

## 🛠️ Building from Source & Packaging (Developers / CI)

### Rust Workspace Checks & Build
```bash
cargo fmt --manifest-path host/Cargo.toml --all -- --check
cargo clippy --manifest-path host/Cargo.toml --workspace --all-targets -- -D warnings
cargo test --manifest-path host/Cargo.toml --workspace
cargo build --manifest-path host/Cargo.toml --release --workspace
```

### Android Release Keystore & Signed APK
Requires JDK 17, Android SDK 35, Build-Tools 35.0.0, NDK `28.2.13676358`, and CMake `3.22.1`:
```bash
# Generate gitignored worker-android/release.jks + worker-android/keystore.properties
./scripts/generate_release_keystore.sh

cd worker-android
./gradlew testDebugUnitTest lintRelease assembleRelease --no-daemon
apksigner verify --print-certs app/build/outputs/apk/release/app-release.apk
```

### Linux Release Packaging (`dist/`)
```bash
./scripts/package_linux.sh
cd dist && sha256sum -c SHA256SUMS
```
Generates `pocketbridge-v1.0.0-linux-x86_64.tar.gz`, `pocketbridge_1.0.0_amd64.deb`, `llama-rpc-linux-x86_64.tar.gz` (when host `llama.cpp` `-DGGML_RPC=ON` binaries exist), `pocketbridge-worker-v1.0.0-release.apk` (when signed APK exists), and `SHA256SUMS`.

### Legacy ADB Testing Script (Optional Developer Tool)
For manual ADB-tethered testing with a custom GGUF model:
```bash
MODEL_PATH=/path/to/model.gguf ./scripts/deploy_and_run.sh --preflight
MODEL_PATH=/path/to/model.gguf ./scripts/deploy_and_run.sh --run 14
```

---

## ⚠️ Technical Boundaries

1. **No Transparent Kernel RAM Pooling:** PocketBridge does not page arbitrary laptop virtual memory over USB; compute and LLM layers are partitioned explicitly via framed envelopes and `ggml-rpc`.
2. **Amdahl's Law & Offload Thresholds:** The Policy Engine keeps tiny workloads local when link transfer cost outweighs remote speedup.
3. **Thermal Envelopes:** Mobile SoCs operate under passive thermal limits; `ThermalMonitor` and `PowerStateReceiver` expose live temperature/battery headroom so the scheduler and Pause/Resume controls protect device longevity.

---

## 📚 Documentation & Website

- **Architecture:** [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
- **Wire Protocol (`v1..=2`):** [docs/PROTOCOL.md](docs/PROTOCOL.md)
- **Security & Privacy:** [docs/SECURITY.md](docs/SECURITY.md) · [SECURITY.md](SECURITY.md)
- **Roadmap & Release Status:** [docs/ROADMAP.md](docs/ROADMAP.md) · [TODO.md](TODO.md)
- **Contributing:** [CONTRIBUTING.md](CONTRIBUTING.md)
- **Product Website (`website/`):** Static landing page — preview with `cd website && npm run serve` and verify with `npm run verify`.

---

## 📄 License

Licensed under the MIT License — see [LICENSE](LICENSE).  
**Author:** [Vijaygovind Biju](https://github.com/JustPirate)
