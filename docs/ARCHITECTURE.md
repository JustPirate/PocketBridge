# PocketBridge Architecture Specification (`v1.0.0`)

## 1. System Overview

PocketBridge establishes an asymmetric, zero-ADB co-processing and distributed LLM inference architecture between a **Linux host** (`pocketbridge` v1.0.0) and one or more paired **Android workers** (`com.pocketbridge.worker` v1.0.0).

Host-to-worker communication operates over either:
- **Direct USB AOA 2.0 (Android Open Accessory)** using rootless `udev` rules (`packaging/linux/99-pocketbridge-aoa.rules`: `MODE="0660", TAG+="uaccess"`), or
- **Guided Local Network (LAN) pairing** over mDNS (`_pocketbridge._tcp.` via Android `NsdManager`), a 6-digit CSPRNG pairing code, and `pocketbridge://pair?...` URIs.

Both transports share the same `StreamMux` multiplexing layer, `LocalRpcTunnel`, and mutual HMAC-SHA256 authentication (`protocol_version = 2`), so end users do **not** need ADB, USB Debugging, Rust, or Android developer tools.

```mermaid
flowchart TB
    subgraph HOST["Linux Host (pocketbridge v1.0.0)"]
        CLI["CLI (setup, connect, run, exec, fleet, plugin, model, render, doctor, bench, profile, plan, tui)"]
        TUI["9-Screen Ratatui TUI Control Center"]
        GW["Ollama Gateway (:11434 / 11435..=11444)<br>Real Incremental Token Streaming"]
        REND["RenderDispatcherManager<br>(~/.pocketbridge/render.sock, 0600)"]
        SCHED["Explainable Scheduler & Policy Engine<br>(Analytical Cost Model + Safety Gates)"]
        COPROC["Hybrid Co-Processor<br>(Auto-Calibrated Partition Ratio)"]
        FLEET["Fleet Coordinator & Work-Stealing Queue"]
        PROV["RuntimeProvisioner<br>(~/.pocketbridge/bin/, checksummed)"]
        REG["AdapterRegistry & PluginManager<br>(Core + 7 Bundled Runnable Plugins)"]
        MUX["UnifiedTransport & StreamMux<br>(AOA 2.0 USB / mDNS LAN / LocalRpcTunnel)"]

        CLI --> SCHED
        CLI --> GW
        CLI --> REND
        TUI --> SCHED
        TUI --> GW
        TUI --> REND
        SCHED --> COPROC
        COPROC --> FLEET
        REG --> COPROC
        GW --> MUX
        REND --> MUX
        COPROC --> MUX
        PROV -.-> GW
        PROV -.-> REG
    end

    subgraph LINK["Authenticated Link (protocol_version = 2)"]
        AUTH["Mutual HMAC-SHA256 Auth + 256-bit Paired Token<br>USB AOA 2.0 Bulk OR Guided LAN TCP (:9876)"]
    end

    subgraph PHONE["Android Worker (com.pocketbridge.worker v1.0.0)"]
        UI["MainActivity (Compose UI)<br>Live Telemetry, Pause/Resume, Pairing Code, LAN Toggle"]
        SVC["WorkerService (exported=false, allowBackup=false)<br>Foreground Service + WakeLock + ThermalMonitor"]
        KS["AndroidKeyStore (AES/GCM/NoPadding)"]
        RUNTIME["TaskRuntime & WorkerPluginManager"]
        ENG["Native C++ NEON & Kotlin Engines<br>(SIMD, Image, Analytics, Log-Mel, WebView CDP, MediaCodec, Cluster)"]
        RPC["Bundled libggml_rpc_server.so<br>(Executed from nativeLibraryDir via in-band RPC tunnel)"]

        UI --> SVC
        SVC --> KS
        SVC --> RUNTIME
        RUNTIME --> ENG
        SVC --> RPC
    end

    MUX <==> AUTH <==> SVC
```

---

## 2. Core Subsystems

### 2.1 Zero-ADB Transport, Multiplexing & RPC Tunnel (`transport/`)
- **`AoaTransport` (`transport/aoa/`):** Negotiates AOA 2.0 (`AOA_REQ_GET_PROTOCOL`, `SEND_STRING`, `START`) over `rusb`, claims Interface 0 bulk endpoints, and works rootlessly on Linux via `99-pocketbridge-aoa.rules`.
- **Guided LAN Discovery (`_pocketbridge._tcp.`):** Discovers workers advertised on the local network when the user enables **Allow Local Network (LAN)** on Android.
- **`UnifiedTransport` & `StreamMux`:** Multiplexes control envelopes, plugin sync streams, and in-band GGML RPC traffic (`RPC_CONTROL` / `RPC_TUNNEL_*`) over a single authenticated connection without `adb forward`.

### 2.2 Mutual Authentication & Pairing (`protocol/`)
- First-time pairing uses a rotating 6-digit pairing code shown on Android (or `pocketbridge://pair?...` URI).
- Mutual HMAC-SHA256 challenge-response (`AUTH_CHALLENGE`, `AUTH_PROOF`, `AUTH_RESULT` at `protocol_version = 2`) derives a persistent 256-bit `paired_token`.
- Stored in `AndroidKeyStore` (`AES/GCM/NoPadding`) on Android and `~/.pocketbridge/paired_devices.json` (`0600`) on Linux.

### 2.3 First-Run Provisioner & Storage Safety
- **`RuntimeProvisioner` (`pocketbridge setup`):** Creates `~/.pocketbridge/config.json`, extracts bundled plugins into `~/.pocketbridge/plugins/`, validates USB AOA udev rules, and provisions checksummed `llama-cli` (`-DGGML_RPC=ON`) and `ffmpeg` runtimes into `~/.pocketbridge/bin/`.
- **`StorageGuard` (`storage.rs`):** Destination-aware `statvfs` free-space checks protecting constrained partitions while permitting small config/metadata writes.

### 2.4 Adapter Registry & 7 Bundled Runnable Plugins (`adapter/`, `plugin/`)
- **Built-in Engines:** `chunk_transform.v1` (SIMD benchmark) and `distributed_rendering.v1` (spatial tile and temporal frame slicing/stitching).
- **7 Bundled Plugins (`plugins/`):** `image-batch`, `data-analytics`, `llm-llama`, `ai-whisper`, `browser-cdp`, `media-ffmpeg`, and `phone-cluster` — each shipped with checksummed `payload.bin` bundles and synced over the authenticated transport (`PLUGIN_SYNC_*` / `PLUGIN_REMOVE`, no `adb run-as`).

### 2.5 Ollama-Compatible Gateway (`pocketbridge-host/src/gateway/`)
- Serves `/api/generate` and `/api/chat` on `127.0.0.1:11434` (automatically selecting `11435..=11444` on conflict and proxying unintercepted routes upstream).
- Parses GGUF weights via `GgufModel`, plans host/worker split via `DistributedLayerPlan`, launches `llama-cli --rpc` over the in-band RPC tunnel, streams real tokens incrementally with no synthetic prefixes, and surfaces offload failures explicitly.

### 2.6 Active Rendering Dispatcher (`render`)
- `RenderDispatcherManager` binds `~/.pocketbridge/render.sock` (`0600`) when toggled ON in the TUI Dashboard.
- Accepts tile/frame jobs via `pocketbridge render submit`, dispatches slices to connected workers, and stitches verified `TilePacket` outputs.

### 2.7 Scheduler, Hybrid Co-Processor & Fleet (`scheduler/`, `coprocessor/`, `fleet/`)
- **Cost Model & Policy Gates:** Evaluates `T_local / (T_transfer + T_remote)` against `speedup_margin` (default `1.15x`), battery cutoff, thermal status, memory headroom, and link RTT.
- **Hybrid Co-Processing:** Auto-calibrates host/worker split ratios from live hardware profiles.
- **Multi-Worker Fleet:** `FleetWorkQueue` coordinates concurrent chunks with bounded leases, work stealing, deduplication, and failover.

### 2.8 Android Worker (`worker-android/`)
- **Security:** `WorkerService` is `android:exported="false"`, `android:allowBackup="false"`, and requires mutual authentication before executing jobs.
- **Lifecycle & Telemetry:** Compose UI (`MainActivity.kt`) displays `BuildConfig.VERSION_NAME` (`1.0.0`), live battery/temperature/thermal status/RAM headroom, Pause/Resume compute toggle, rotating 6-digit pairing code, and LAN toggle, with custom launcher icons and non-debug release signing (`scripts/generate_release_keystore.sh`).
- **Native Libraries:** Bundles ARM64 SIMD (`libpocketbridge_native.so`) and `libggml_rpc_server.so` executed directly from `nativeLibraryDir`.

### 2.9 9-Screen Ratatui TUI (`pocketbridge-host/src/tui/`)
`[1] Dashboard`, `[2] Devices`, `[3] Bridge`, `[4] Tasks`, `[5] Scheduler`, `[6] Insights`, `[7] Doctor`, `[8] Settings`, `[9] Logs` — plus global `PairWorker` modal (`p`), Action Palette (`Ctrl+P`/`Space`), and Help overlay (`?`).

---

## 3. Wire Protocol Summary

See [PROTOCOL.md](PROTOCOL.md) for the complete specification. Envelopes use a **4-byte big-endian length prefix + UTF-8 JSON** (`MAX_ENVELOPE_SIZE = 4 MB`) carrying `protocol_version`, `message_id`, `session_id`, `kind`, `sent_at_unix_ms`, optional `priority`, and `payload`.
