<!-- v1.0.0-status-banner -->
> **Historical Acceptance Snapshot (October 19, 2026):** Pre-`v1.0.0` acceptance criteria preserved for traceability. The `v1.0.0` release passes strict `rustfmt`, `clippy -D warnings`, `765/765` Rust tests, `81/81` Android unit tests, `lintRelease`, signed `assembleRelease`, and `dist/SHA256SUMS`; final live S25 Ultra AOA/LAN verification and GitHub Release publishing remain tracked in [TODO.md](../TODO.md). For current `v1.0.0` documentation, see [README.md](../README.md), [ARCHITECTURE.md](ARCHITECTURE.md), [PROTOCOL.md](PROTOCOL.md), [SECURITY.md](SECURITY.md), [ROADMAP.md](ROADMAP.md), and [TODO.md](../TODO.md).

---

# PocketBridge — Objective Acceptance Criteria & Measurable Milestones

**Document Version:** 1.2.0 (Post-Audit Finalized)  
**Status:** Approved Acceptance Standard  
**Architect:** Senior Distributed-Systems Architect & Technical Project Planner  
**Repository:** `/media/pirate/Shared/currently working/PocketBridge`  

---

## 🎯 Verification Standard

In PocketBridge, a capability or milestone is **never** declared complete based merely on passing mock unit tests, synthetic stubs, or documentation claims. Every acceptance test requires:
1. **Physical Hardware Execution:** Verified run on actual connected host and worker hardware.
2. **Deterministic Parity:** Output equivalence against an unpartitioned reference run.
3. **Observed Data Transfer:** Verifiable transfer of bounded data chunks or activation tensors across the physical link.
4. **Accurate Resource Records:** Telemetry confirming memory, thermal, and process state.

For every milestone, report evidence across five distinct categories:
- **Implemented in Source:** Code paths exist and are statically typed.
- **Automated-Test Verified:** Passes unit, mock, or integration test suites.
- **Tested with Connected Physical Device:** Verified over USB on target silicon (e.g. S25 Ultra).
- **Performance Measured Against Baseline:** Concrete speedup factor over host-only reference.
- **Still Scaffolded, Blocked, or Unverified:** Explicitly call out any remaining limitations.

---

## 📊 Historical Baselines (Source of Truth)

All performance targets are strictly derived from empirical baseline runs on the target hardware (Arch Linux Laptop with Intel i5-13420H + Samsung Galaxy S25 Ultra with Snapdragon 8 Elite):

| Workload / Model | Measured Baseline Speed | Hardware Layer Partition | Memory Allocation | Log Source |
|---|---|---|---|---|
| **Llama 3.2 1B Q4_K_M** | **85.5 tok/s** prompt eval<br>**17.4 tok/s** generation | 8 layers host / 8 layers phone | Host: ~450 MB<br>Phone: ~520 MB | `deploy_and_run.sh --run 8` |
| **Llama 3.2 3B Q4_K_M** | **40.8 tok/s** prompt eval<br>**10.1 tok/s** generation | 14 layers host / 14 layers phone (+1 output) | Host: 643 MB (+717 MB repack)<br>Phone: 1,231 MiB | [`AUDIT_REPORT_3B.md`](file:///media/pirate/Shared/currently%20working/PocketBridge/AUDIT_REPORT_3B.md)<br>`llama-cli-host-3b.log` |
| **Mistral 7B v0.3 Q4_K_M** | **13.01 tok/s** prompt eval<br>**5.35 tok/s** generation | 16 layers host / 16 layers phone (+1 output) | Host: 720 MB (+1.6 GB repack)<br>Phone: 2,331 MiB | [`AUDIT_REPORT_7B.md`](file:///media/pirate/Shared/currently%20working/PocketBridge/AUDIT_REPORT_7B.md)<br>`llama-cli-host.log` |
| **`chunk_transform.v1`** | **~2.4M records/sec** (Host AVX2)<br>**~2.1M records/sec** (Snapdragon 8 Elite NEON) | 50% Host / 50% Phone | Negligible (< 50 MB) | `host/benchmarks/results/` |
| **USB Link RTT** | **0.82 ms** (64 B packet)<br>**34.2 MB/s** (10 MB packet) | Wired ADB forward tunnel (`tcp:9876`) | N/A | `pocketbridge bench` |

---

## 🧪 Detailed Acceptance Test Specifications

### Test 1: Host Plus One Phone Baseline Compute
- **Scenario:** Single Samsung Galaxy S25 Ultra connected via USB-C.
- **Command:** `pocketbridge run -a chunk_transform --records 500000 --hybrid`
- **Acceptance Criteria:**
  - `pocketbridge` detects phone serial `RZCY10KPY2L` and queries `/proc/meminfo`.
  - Workload is partitioned: 250,000 records to host, 250,000 records to phone.
  - Remote execution envelope `SUBMIT_JOB` sent over `127.0.0.1:9876`; phone replies `JOB_ACCEPTED`, `JOB_STARTED`, and streams `JOB_PROGRESS`.
  - Android WakeLock is held for the duration of execution and released at completion.
  - Output correctness: records are sorted by index; streaming SHA-256 over concatenated output blocks matches unpartitioned local reference run.
  - Effective speedup $S \ge 1.4\times$ over single-threaded host baseline.

---

### Test 2: Host Plus Two or More Phones (Multi-Device Fleet)
- **Scenario:** Two Android devices connected via USB hub (or one physical phone + one authorized emulator).
- **Command:** `pocketbridge fleet -a chunk_transform --records 1000000 --chunks 20`
- **Acceptance Criteria:**
  - Coordinator discovers both devices via `adb devices -l` and establishes distinct port forwards (`127.0.0.1:9876` and `127.0.0.1:9877`).
  - No port conflicts, session aliasing, or cross-talk between devices.
  - 20 micro-chunks are enqueued into `FleetWorkQueue`; both workers steal and execute chunks concurrently.
  - Work completion table records non-zero completed chunks for every active device.
  - Total fleet throughput (records/sec) exceeds the single-phone baseline by at least $1.5\times$.
  - Result correctness: partial chunk outputs sorted by `chunk_id` form an identical stream to reference execution.

---

### Test 3: Device Identity, Session Isolation and Worker Targeting
- **Scenario:** Disconnect and reconnect devices in reverse order to induce ADB index shifts.
- **Command:** `pocketbridge profile --device <serial>`
- **Acceptance Criteria:**
  - Coordinator identifies workers strictly by hardware serial string (`ro.serialno`), not transient array index.
  - Reconnecting a device re-associates its historical telemetry without duplicating entries.
  - Unauthorized or offline devices are quarantined with diagnostic guidance and never scheduled.
  - Commands targeted to Device A (`--device RZCY10KPY2L`) are strictly dispatched to Device A's port forward.

---

### Test 4: Real Distributed Inference & Output Correctness
- **Scenario:** Distributed split inference of Mistral 7B across laptop and phone.
- **Command:** `pocketbridge model run /run/media/pirate/New Volume/models/Mistral-7B-Instruct-v0.3-Q4_K_M.gguf --ctx-size 2048 --prompt "Explain why distributed computing between a laptop and mobile phone is challenging. Provide a direct 2-sentence response."`
- **Acceptance Criteria:**
  - Rust partition planner automatically allocates 16 blocks to Host and 16 blocks (+1 output layer) to Phone.
  - Safe headroom buffer ($1,200\text{ MB}$) is strictly preserved; phone process memory does not exceed $2,500\text{ MiB}$.
  - Intermediate activation tensor ($[4096, 1]$ FP32, 16.38 KiB) streams across `127.0.0.1:50052` per token.
  - Logit tensor ($[32768, 1]$ FP32, 128.00 KiB) is retrieved from phone per token.
  - Generated text is coherent, relevant, and non-repetitive.
  - Generation speed $\ge 5.0\text{ tok/s}$.
  - Deterministic token parity: matches host-only decoding token-for-token with `--temp 0.0 --seed 42`.

---

### Test 5: Automatic Placement & Resource Accounting with Thermal Hysteresis
- **Scenario:** Scheduler evaluates tasks with varying compute densities and fluctuating device thermals.
- **Acceptance Criteria:**
  - **Low-Compute Task (`--records 500`):** Cost model determines transfer time ($> 1\text{ ms}$) exceeds compute time ($< 0.2\text{ ms}$); scheduler automatically chooses `LocalOnly` with rationale: `"Transfer overhead exceeds compute acceleration"`.
  - **High-Compute Task (`--records 500000`):** Scheduler automatically chooses `Hybrid` with auto-calibrated partition ratio.
  - **Thermal Hysteresis:**
    - Battery temp $> 40.0^{\circ}\text{C}$ scales offload ratio down by $0.5\times$.
    - Temperature must cool below $38.0^{\circ}\text{C}$ before full ratio is restored.
    - Battery temp $> 42.0^{\circ}\text{C}$ declines offloading; resumes only when temp cools to $\le 39.0^{\circ}\text{C}$.
  - **Low Battery Gate:** If phone battery $< 15\%$ and not charging, scheduler rejects offloading with safety gate message.

---

### Test 6: Device Disconnection and Fault-Tolerant Recovery
- **Scenario:** Abrupt cable unplug during multi-chunk batch execution.
- **Command:** `pocketbridge fleet -a chunk_transform --records 500000 --chunks 10`
- **Acceptance Criteria:**
  - While chunks 3 and 4 are in flight on Worker 1, physically unplug Worker 1's USB cable.
  - Coordinator detects socket EOF/drop within $1.0\text{ second}$.
  - In-flight chunks 3 and 4 are atomically returned to `FleetWorkQueue`.
  - Remaining worker (or host CPU) steals the requeued chunks and completes them.
  - Total job succeeds with exit code 0; summary table flags Worker 1 as `Disconnected (Failover Recovered)`.
  - Late-arriving duplicate results from timed-out workers are safely deduplicated.

---

### Test 7: Cancellation and Explicit Process Cleanup
- **Scenario:** Abort an active distributed task via SIGINT (`Ctrl+C`) or TUI `Esc`.
- **Acceptance Criteria:**
  - Host coordinator intercepts signal immediately.
  - For batch tasks: Coordinator sends `CANCEL_JOB` envelope; Android worker cancels Kotlin coroutine, releases WakeLock, and updates notification to idle within $500\text{ ms}$.
  - For LLM inference: Host terminates `llama-cli` child process handle, executes targeted kill of the specific remote server PID (`kill <PID>`), and removes port forward `50052`.
  - Broad `pkill -f` commands are avoided; no unintended host or device processes are affected.
  - Terminal raw mode is disabled and screen is restored cleanly.
  - Zero orphaned processes on host laptop; zero background compute daemons running on phone.

---

### Test 8: Existing 1B, 3B, and 7B Inference Regressions
- **Scenario:** Re-run baseline models after code changes to guarantee zero performance or correctness degradation.
- **Acceptance Criteria:**
  - **Llama 3.2 1B:** Generation speed must remain $\ge 15.0\text{ tok/s}$.
  - **Llama 3.2 3B:** Generation speed must remain $\ge 9.5\text{ tok/s}$; prompt eval $\ge 38.0\text{ tok/s}$.
  - **Mistral 7B:** Generation speed must remain $\ge 5.0\text{ tok/s}$; prompt eval $\ge 12.0\text{ tok/s}$.
  - All 196 unit and integration tests must continue to pass cleanly.

---

### Test 9: End-to-End Performance & Transfer Overhead Amortization
- **Scenario:** Measure wall-clock time including data transfer for real image payloads.
- **Command:** `pocketbridge run -a image_batch --records 1000 --hybrid` vs. `--local-only`
- **Acceptance Criteria:**
  - Wall-clock time includes: Input serialization + USB transmission + Mobile compute + Result transmission + Output verification.
  - For batch size $\ge 1,000$ images (256x256), the hybrid wall-clock time must demonstrate a net positive speedup ($S \ge 1.3\times$) over local-only execution.
  - If speedup is $< 1.0\times$, scheduler cost model must be adjusted to require higher record counts before selecting remote execution.
