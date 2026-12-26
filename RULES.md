# PocketBridge — Project Rules & Engineering Guidelines (`v1.0.0`)

This document outlines the core architectural rules, engineering standards, and repository conventions that govern development on **PocketBridge**.

---

## 🏛️ Core Architectural Rules

1. **Explicit Support Beats Magic:**
   - Do not claim or attempt to provide "transparent hardware pooling" (e.g., merging phone RAM into the Linux host or treating the phone GPU as a native Linux desktop GPU).
   - Offloaded workloads must use named **Workload Adapters** with explicit input/output contracts, serialization schemas, and resource limits.

2. **Measure Before Claiming Speedup:**
   - Every speedup calculation must include end-to-end overhead:
     $$\text{Speedup} = \frac{\text{Local Duration}}{\text{Remote Total Duration}}$$
   - $\text{Remote Total Duration}$ **must** include input transfer, startup/queueing, remote compute, and result transfer time. Never cherry-pick compute-only numbers or fabricate benchmarks.

3. **Fail-Safe & Zero-Silent-Fallback by Default:**
   - Unexpected disconnects (cable unplugged, worker killed, LAN drop) must never hang the host or mark an unverified job successful.
   - Non-idempotent jobs must never be blindly retried without explicit deduplication keys.
   - When remote offload fails (e.g., RPC failure in the Ollama gateway), surface the failure clearly instead of silently hiding it.

4. **Security & Privacy by Default (`protocol_version = 2`):**
   - Require explicit pairing and mutual HMAC-SHA256 authentication before accepting jobs, plugin syncs, or RPC tunnels.
   - Keep host listeners local (`127.0.0.1:11434` / `11435..=11444`, `~/.pocketbridge/render.sock` with `0600`), keep Android `WorkerService` `exported="false"` and `allowBackup="false"`, and keep LAN advertising strictly opt-in.
   - Run USB AOA 2.0 rootlessly via `udev` (`99-pocketbridge-aoa.rules`). Never accept arbitrary shell command strings over the protocol.

5. **Bounded Resource Usage ($O(1)$ Memory Streaming):**
   - Stream large payloads, plugin bundles, and RPC traffic in bounded chunks. Control envelopes are capped at `4 MB` (`MAX_ENVELOPE_SIZE`).

6. **Zero Hardcoded Developer Paths & Clean Releases:**
   - Never place user-specific paths (e.g., `/home/<user>/`, external mount names) in runtime host, Android, or end-user scripts.
   - Never commit `.log` files, `node_modules/`, `dist/`, `.jks`/`.keystore` files, or `keystore.properties`.

---

## 🛠️ Code & Verification Standards (Matching CI)

### Rust (Host Workspace)
- Keep shared protocol, transport, auth, scheduler, adapter, plugin, fleet, LLM, and provisioner logic in `pocketbridge-core` (never import `ratatui` or `crossterm` there).
- Keep CLI subcommands, Ollama gateway, render IPC server, and Ratatui TUI in `pocketbridge-host`.
- Before committing:
  - `cargo fmt --manifest-path host/Cargo.toml --all -- --check`
  - `cargo clippy --manifest-path host/Cargo.toml --workspace --all-targets -- -D warnings`
  - `cargo test --manifest-path host/Cargo.toml --workspace`

### Kotlin / C++ (Android Worker)
- Use Kotlin coroutines with cooperative cancellation, foreground service lifecycle, `WakeLock` release on completion/pause/cancel, and official thermal/battery APIs.
- Before committing:
  - `./gradlew testDebugUnitTest lintRelease --no-daemon`
  - `./gradlew assembleRelease --no-daemon` (signed with non-debug release keystore)

### Website (`website/`)
- Verify with `cd website && npm run verify`.

---

## 📁 Repository Structure (`v1.0.0`)

```text
PocketBridge/
├── README.md                 # Product overview, end-user quickstart, CLI & plugin reference
├── TODO.md                   # v1.0.0 release status, remaining checks & post-1.0 roadmap
├── RULES.md                  # Authoritative architectural rules & engineering standards
├── CONTRIBUTING.md           # Contribution workflow and CI checks
├── SECURITY.md               # Security policy & advisory reporting
├── LICENSE                   # MIT license
├── .gitignore                # Build outputs, logs, signing keys, dist/, website caches
│
├── host/                     # Rust Workspace (`v1.0.0`)
│   ├── pocketbridge-core/    # Core engine: protocol, auth, AOA/LAN/RPC transport, scheduler, fleet, llm, plugins, provisioner, storage
│   └── pocketbridge-host/    # CLI, 9-screen Ratatui TUI, Ollama gateway, RenderDispatcherManager
│
├── worker-android/           # Signed Android Worker (`com.pocketbridge.worker` v1.0.0)
│   └── app/src/main/         # Compose UI, WorkerService, Keystore auth, UsbAccessoryManager, mDNS LAN, C++/Kotlin engines, libggml_rpc_server.so
│
├── plugins/                  # 7 bundled runnable plugin packages (manifest + checksummed payload.bin)
├── packaging/linux/          # 99-pocketbridge-aoa.rules, PKGBUILD, pocketbridge.desktop
├── scripts/                  # install.sh, uninstall.sh, package_linux.sh, generate_release_keystore.sh, legacy deploy_and_run.sh
├── website/                  # Static product landing page + Playwright verification
├── docs/                     # Living specs (ARCHITECTURE, PROTOCOL, SECURITY, ROADMAP) + historical audit records
├── benchmarks/results/       # Empirical benchmark JSON outputs
└── .github/workflows/ci.yml  # CI: fmt, clippy, Rust & Android tests, lintRelease, signed release & dist checksums
```

### Workload Adapter Symmetry
Every offloadable workload implements matching deterministic logic in:
- Rust: `host/pocketbridge-core/src/adapter/<adapter_name>.rs`
- Android: `worker-android/app/src/main/java/com/pocketbridge/worker/runtime/<AdapterName>Engine.kt`
