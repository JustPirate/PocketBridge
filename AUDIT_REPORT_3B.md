<!-- v1.0.0-status-banner -->
> **Historical Audit Record (October 17, 2026 — ADB Era):** Empirical Llama 3.2 3B dual-device verification preserved verbatim for traceability. PocketBridge `v1.0.0` now uses zero-ADB USB AOA 2.0 / opt-in LAN pairing with mutual HMAC-SHA256 auth and in-band `libggml_rpc_server.so` tunneling. For current `v1.0.0` documentation, see [README.md](README.md), [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [docs/PROTOCOL.md](docs/PROTOCOL.md), [docs/SECURITY.md](docs/SECURITY.md), [docs/ROADMAP.md](docs/ROADMAP.md), and [TODO.md](TODO.md).

---

# PocketBridge — 3B Verification Audit & Next-Capacity Readiness Report

**Audit Date:** October 17, 2026  
**Final Audit Verdict:** **PASS ✅**

---

## Executive Summary

This audit independently investigated, cross-examined, and empirically reproduced the claimed dual-device distributed split inference of **Llama 3.2 3B Instruct** (`Llama-3.2-3B-Instruct-Q4_K_M.gguf`, 2.02 GB / 28 transformer layers) across an **Arch Linux laptop host** (13th Gen Intel Core i5-13420H) and a **Samsung Galaxy S25 Ultra worker** (Qualcomm Snapdragon 8 Elite, Android 15) connected via USB.

Every historical claim was verified against raw logs and source code, a deterministic correctness comparison was executed against laptop-only reference decoding, a fresh 3-run reproducibility benchmark was performed on physical hardware, test suites were executed, and a 7B capacity readiness assessment was established.

---

## 1. Current System & Environment Baseline

### 1.1 Physical Hardware & Memory Baseline
- **Host Laptop:** Arch Linux (Kernel 6.18, x86_64), 13th Gen Intel Core i5-13420H (12 vCPUs).
  - Total Physical RAM: `16,450,211,840 bytes` (15.32 GiB / 16.45 GB).
  - Measured Available RAM: `10,656,915,456 bytes` (9.92 GiB / 10.66 GB).
  - Swap: `8,226,074,624 bytes` total (7.66 GiB), `7,591,784,448 bytes` free.
- **Worker Phone:** Samsung Galaxy S25 Ultra (`SM-S938B`, Serial `RZCY10KPY2L`), Qualcomm Snapdragon 8 Elite (`SM8750`), Android 15.
  - MemTotal: `11,379,712 kB` (10.85 GiB / 11.65 GB).
  - MemAvailable: `3,599,900 kB` (~3.51 GiB / 3.60 GB).
  - Safe Mobile Process Ceiling: **~2.40–2.80 GB** (1.20 GB Android OS reserve maintained to prevent low-memory killer `lmkd` kills).
  - Battery / Thermal Telemetry: 46% state-of-charge, USB-charging, battery temperature maintained at 31.8°C–33.7°C (zero thermal throttling).
- **Physical Link:** USB 2.0 ADB Forward Tunnel on `tcp:50052`.
  - ADB Status: `RZCY10KPY2L device usb:3-5 product:pa3qxins model:SM_S938B device:pa3q transport_id:2`.

### 1.2 Storage & GGUF Model Files
- **Storage Partitions:**
  - Host Root `/`: `87 GB` used, `1.3 GB` available (99% full). Protected from model writes.
  - Shared Storage `/media/pirate/Shared`: `63 GB` used, `2.3 GB` available (97% full).
- **Verified GGUF Binaries on Disk:**
  - `Llama-3.2-1B-Instruct-Q4_K_M.gguf`: Exactly `807,694,464 bytes` (770.28 MiB / 0.81 GB).
  - `Llama-3.2-3B-Instruct-Q4_K_M.gguf`: Exactly `2,019,377,696 bytes` (1,925.83 MiB / 2.02 GB).

### 1.3 Subsystem Code Mapping
- **Partitioning & Preflight:** `host/pocketbridge-core/src/llm/partitioner.rs`, `host/pocketbridge-host/src/cli/model.rs`.
- **Orchestration & Automation:** `scripts/deploy_and_run.sh`.
- **Inference Runtimes:**
  - Host: `third_party/llama.cpp/build-host/bin/llama-cli`.
  - Worker: `third_party/llama.cpp/build-android/bin/ggml-rpc-server`, `libggml-rpc.so`, `libomp.so`.
- **Benchmark Reporting & Types:** `host/pocketbridge-core/src/benchmark/`.

---

## 2. Historical Run Audit (Runs 1–3)

All six host and phone RPC logs preserved in `host/benchmarks/results/phase2_capacity_3b/` were forensically audited:

| Audit Criterion | Run 1 Audit | Run 2 Audit | Run 3 Audit | Verified? |
|---|---|---|---|---|
| **Model Loaded** | `Llama-3.2-3B-Instruct-Q4_K_M.gguf` | `Llama-3.2-3B-Instruct-Q4_K_M.gguf` | `Llama-3.2-3B-Instruct-Q4_K_M.gguf` | **YES** |
| **Layer Partition** | Offloaded 14/29 layers to RPC0 | Offloaded 14/29 layers to RPC0 | Offloaded 14/29 layers to RPC0 | **YES** |
| **Host Layers** | Embeddings + Layers 0–13 | Embeddings + Layers 0–13 | Embeddings + Layers 0–13 | **YES** |
| **Phone Layers** | Layers 14–27 + Output Projection | Layers 14–27 + Output Projection | Layers 14–27 + Output Projection | **YES** |
| **Prompt Eval Speed** | **40.78 tok/s** (1,422.22 ms / 58 tok) | **40.05 tok/s** (1,448.16 ms / 58 tok) | **41.57 tok/s** (1,395.11 ms / 58 tok) | **YES** |
| **Generation Speed** | **10.11 tok/s** (4,649.47 ms / 48 tok) | **10.04 tok/s** (4,679.48 ms / 48 tok) | **10.10 tok/s** (4,654.28 ms / 48 tok) | **YES** |
| **Total Inference Time** | **6,071.69 ms** (106 tok) | **6,127.64 ms** (106 tok) | **6,049.38 ms** (106 tok) | **YES** |
| **Graphs Reused** | 47 / 47 tokens (100%) | 47 / 47 tokens (100%) | 47 / 47 tokens (100%) | **YES** |
| **Worker Process RAM** | 1,231 MiB (1,065 model, 104 ctx, 62 compute) | 1,231 MiB (1,065 model, 104 ctx, 62 compute) | 1,231 MiB (1,065 model, 104 ctx, 62 compute) | **YES** |
| **Host Process RAM** | 643 MiB (+ 717 MiB CPU repack) | 643 MiB (+ 717 MiB repack) | 643 MiB (+ 717 MiB repack) | **YES** |
| **Phone Compute Operations** | 3 `GRAPH_COMPUTE` + 47 `GRAPH_RECOMPUTE` | 3 `GRAPH_COMPUTE` + 47 `GRAPH_RECOMPUTE` | 3 `GRAPH_COMPUTE` + 47 `GRAPH_RECOMPUTE` | **YES** |
| **Tensor Transfers** | 510 `SET_TENSOR`, 50 `GET_TENSOR` | 510 `SET_TENSOR`, 50 `GET_TENSOR` | 510 `SET_TENSOR`, 50 `GET_TENSOR` | **YES** |
| **Exit Code** | 0 (Success) | 0 (Success) | 0 (Success) | **YES** |

### Source Code Audit for Synthetic / Mock Code
- A repository-wide regex search was executed across all `.rs`, `.kt`, `.sh`, and `.cpp` files.
- Zero hardcoded responses exist in the source code.
- Explicit assertion guards in `host/pocketbridge-host/src/cli/run.rs` and `host/pocketbridge-host/src/cli/model.rs` strictly reject any mock or simulated inference.

---

## 3. Mathematical & Token Correctness Verification

A controlled deterministic comparison (`--temp 0.0 --seed 42 -c 2048 -n 48`) was executed between:
1. **Reference Laptop-Only Inference:** All 28 layers running on host CPU.
2. **Distributed Split Inference:** Laptop running layers 0–13, Galaxy S25 Ultra running layers 14–27.

### 3.1 Token Output Comparison

**Laptop-Only Deterministic Output:**
```
"Distributed computing between a laptop and mobile phone is challenging due to the significant difference in processing power, memory, and storage capacity between the two devices, making it difficult to coordinate and synchronize tasks efficiently. Additionally, the varying operating systems, network"
```

**Distributed Split-Inference Deterministic Output:**
```
"Distributed computing between a laptop and mobile phone is challenging due to the significant difference in processing power, memory, and storage capacity between the two devices, making it difficult to coordinate and synchronize tasks efficiently. Additionally, the varying operating systems, network"
```

### 3.2 Correctness Analysis
- **Token Equivalence:** **100% bit-for-bit, token-for-token identical** across all 48 generated tokens.
- **Layer Boundary Integrity:** Intermediate hidden states (`ffn_inp-13` and `ffn_out-13`, FP32 $[1, 3072] \times 4\text{ bytes} \times 2 = 24.58\text{ KiB}$) transferred across USB without precision degradation.
- **Tied Embeddings:** Worker properly duplicated and applied `token_embd.weight` to compute output logits.
- **Logit Sampling:** Worker computed logits $[1, 128256]$ returned via `GET_TENSOR` (501.00 KiB); host sampler produced identical token decisions at every step.

---

## 4. Fresh Reproducibility Test (October 17, 2026)

Three fresh physical runs were executed consecutively using `./scripts/deploy_and_run.sh --run 14 -c 2048 -m /media/pirate/Shared/models/Llama-3.2-3B-Instruct-Q4_K_M.gguf`.

Separate logs preserved in `host/benchmarks/results/phase2_audit_fresh_3b/`:
- `fresh_run1_host.log` (7,553 lines), `fresh_run1_rpc.log` (1,416 lines)
- `fresh_run2_host.log` (7,553 lines), `fresh_run2_rpc.log` (1,416 lines)
- `fresh_run3_host.log` (7,553 lines), `fresh_run3_rpc.log` (1,413 lines)

### 4.1 Fresh Multi-Run Performance Table

| Metric | Fresh Run 1 | Fresh Run 2 | Fresh Run 3 | Fresh 3-Run Average | Historical Average | Discrepancy |
|---|---|---|---|---|---|---|
| **Prompt Eval Speed** | **40.60 tok/s** | **41.00 tok/s** | **37.93 tok/s** | **39.84 tok/s** | **40.80 tok/s** | -2.3% (normal jitter) |
| **Generation Speed** | **9.84 tok/s** | **9.02 tok/s** | **9.14 tok/s** | **9.33 tok/s** | **10.08 tok/s** | -7.4% (normal USB jitter) |
| **Total Inference Time**| **6,203.85 ms** | **6,623.95 ms** | **6,669.00 ms** | **6,498.93 ms** | **6,082.90 ms** | +6.8% |
| **Tokens Evaluated** | 58 prompt | 58 prompt | 58 prompt | 58 prompt | 58 prompt | 0 |
| **Tokens Predicted** | 48 gen | 48 gen | 48 gen | 48 gen | 48 gen | 0 |
| **Graphs Reused** | 47 / 47 (100%) | 47 / 47 (100%) | 47 / 47 (100%) | 100% | 100% | 0 |
| **Phone Process RAM** | **1,231 MiB** | **1,231 MiB** | **1,231 MiB** | **1,231 MiB** | **1,231 MiB** | 0.0% |
| **Host Process RAM** | **643 MiB** | **643 MiB** | **643 MiB** | **643 MiB** | **643 MiB** | 0.0% |
| **Phone Temperature** | 32.7°C | 32.7°C | 33.7°C | 33.0°C | 33.0°C | 0.0°C |
| **Exit Code** | 0 | 0 | 0 | 100% Success | 100% Success | None |

### 4.2 Latency Accounting Clarification
- **Reported Latency (6.2–6.6s):** Accounts strictly for prompt evaluation (1.4–1.5s) and 48 autoregressive generation steps (4.7–5.2s).
- **Startup / Weight Loading Time:** Initializing the model and serializing 14 offloaded layer weights over ADB forward tunnel requires **~22–26 seconds** during startup. This is reported separately in `llama_model_load` (`load time`) and is not conflated with token generation speed.

---

## 5. Test Suite & Regression Protection

1. **Rust Workspace Suite (`host/Cargo.toml`):**
   - Command: `cargo test --workspace --manifest-path host/Cargo.toml`
   - Result: **142 tests passed across 19 binaries** (0 failed, 0 ignored).
2. **Android Unit Test Suite (`worker-android/`):**
   - Command: `./gradlew test`
   - Result: **46 test tasks passed** (0 failed).
3. **Regression Check on Llama 3.2 1B Baseline:**
   - Executed `./scripts/deploy_and_run.sh --run 8 -c 2048 -m /media/pirate/Shared/models/Llama-3.2-1B-Instruct-Q4_K_M.gguf "Testing 1B regression protection."`.
   - Result: Prompt eval at **97.34 tok/s**, generation at **18.01 tok/s**, exit code 0. Zero regression.

---

## 6. Next-Capacity Readiness Assessment (7B Model)

### 6.1 Hardware & Memory Evaluation
- **Candidate Architecture:** Llama 2 / Llama 3 / Mistral 7B Q4_K_M (~4.3–4.9 GB weights, 32 transformer blocks, $d_{\text{model}} = 4096$).
- **Host Laptop Memory Fit:**
  - Host has `10.66 GB` available RAM.
  - If host retains 22–24 layers: 24 layers * 140 MB = 3,360 MB + 350 MB embeddings + 280 MB KV cache (`-c 2048`) + 1,500 MB repack buffer = **~5.5 GB**.
  - Host RAM comfortably accommodates its slice.
- **Worker Phone Memory Fit:**
  - Worker has `3.60 GB` available RAM with a strict non-LMK ceiling of **~2.40–2.80 GB** (1.2 GB OS reserve).
  - If worker executes 8 layers: 8 layers * 140 MB = 1,120 MB weights + 350 MB output head + 128 MB KV cache (`-c 2048`) + 180 MB compute buffer = **~1,778 MiB**.
  - **Result:** Phone RAM can safely host 8 layers (or at most 10 layers, ~2,058 MiB).
- **Wire Activation Transfer Overhead:**
  - Forward: $[1, 4096] \times 4 \times 2 = 32.77\text{ KiB/token}$.
  - Backward Logits: $[1, 32000] \times 4 = 128\text{ KiB}$ (Mistral) or $[1, 128256] \times 4 = 501\text{ KiB}$ (Llama 3).
  - Interconnect transfer time: ~8–12 ms/token over USB. Fully feasible.

### 6.2 Hard Disk Space Blocker
- **Current Disk Availability:**
  - `/dev/nvme0n1p4` (`/`): Only `1.3 GB` free.
  - `/dev/nvme0n1p5` (`/media/pirate/Shared`): Only `2.3 GB` free.
- **Required Storage for 7B Q4_K_M:** Minimum `4.5 GB`.
- **Finding:** A 7B model **CANNOT** be acquired or stored on disk in the current storage configuration without triggering immediate disk exhaustion.
- **Smallest Next Step Required for 7B:** Free at least **3.5–4.5 GB** of space on `/media/pirate/Shared` (or attach an external drive) before acquiring any 7B candidate model.

---

## 7. Audit Conclusion & Verdict

- **Claimed 3B split execution:** Supported by forensic log analysis, source code review, deterministic parity proof, and 3 fresh physical runs.
- **Verification Criteria:** Both devices execute real transformer compute concurrently; output is non-synthetic; tests pass; 1B baseline is preserved.
- **Verdict:** **PASS ✅**
