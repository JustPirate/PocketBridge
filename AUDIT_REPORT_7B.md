<!-- v1.0.0-status-banner -->
> **Historical Audit Record (October 19, 2026 — ADB Era):** Empirical Mistral 7B dual-device trial preserved verbatim for traceability. PocketBridge `v1.0.0` now uses zero-ADB USB AOA 2.0 / opt-in LAN pairing with mutual HMAC-SHA256 auth and in-band `libggml_rpc_server.so` tunneling. For current `v1.0.0` documentation, see [README.md](README.md), [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [docs/PROTOCOL.md](docs/PROTOCOL.md), [docs/SECURITY.md](docs/SECURITY.md), [docs/ROADMAP.md](docs/ROADMAP.md), and [TODO.md](TODO.md).

---

# PocketBridge — 7B Distributed Inference Trial & Capacity Report

**Trial Date:** October 19, 2026  
**Final Status:** **PASS ✅**

---

## 1. Executive Summary

This report documents the first successful end-to-end distributed inference execution of a 7-billion-parameter LLM (**Mistral 7B Instruct v0.3 Q4_K_M**, 4.37 GB) partitioned automatically across physical devices:
1. **Host Laptop:** Arch Linux (Kernel 6.18, x86_64), 13th Gen Intel Core i5-13420H (12 vCPUs).
2. **Worker Phone:** Samsung Galaxy S25 Ultra (`SM-S938B`, Serial `RZCY10KPY2L`), Qualcomm Snapdragon 8 Elite (`SM8750`), Android 15.

The trial was executed strictly under automatic layer allocation without manual layer counts, adhering to the mathematical constraints of the Rust GGUF partition planner.

---

## 2. GGUF Candidate & Storage Verification

### 2.1 Storage Verification
- **External Storage Mount:** `/run/media/pirate/New Volume/`
- **Underlying Block Device:** `/dev/sda1` (Foxin 256GB SSD, Serial `TD24110020242`, NTFS filesystem).
- **Available Capacity:** `236 GB` free (only 2% utilized).
- **Filesystem Remediation:** The NTFS filesystem initially had `$MFTMirr` inconsistency and dirty bit set from a prior unclean unmount, mounting read-only (`ro`). Remediation was executed via `ntfsfix -b -d /dev/sda1`, successfully mounting read-write (`rw`) at `/run/media/pirate/New Volume/`.
- **Target Storage Integrity:** Host root (`/`, 1.3 GB free) and Shared partition (`/media/pirate/Shared`, 2.3 GB free) were strictly protected from 7B model writes.

### 2.2 Model Verification
- **Model Name:** `Mistral-7B-Instruct-v0.3-Q4_K_M.gguf`
- **Source:** Hugging Face `bartowski/Mistral-7B-Instruct-v0.3-GGUF`
- **Exact File Size:** `4,372,812,000 bytes` (4.07 GiB / 4.37 GB).
- **SHA-256 Digest:** `1270d22c0fbb3d092fb725d4d96c457b7b687a5f5a715abe1e818da303e562b6` (100% verified bit-for-bit against upstream HuggingFace linked ETag).
- **Architecture:** `llama` (Mistral architecture)
  - Transformer Blocks: 32 layers
  - Context Window: 32,768 tokens (eval context: 2,048)
  - Embedding Length: 4,096 dimensions
  - Feed-Forward Length: 14,336 dimensions
  - Attention Heads: 32 query heads / 8 KV heads (Grouped Query Attention, 4:1 ratio)
  - Quantization: `Q4_K_M` (mix of Q4_K and Q6_K tensors, file type 15)

---

## 3. Preflight & Planner Architecture

### 3.1 Mathematical Partition Planning
The Rust GGUF partition planner (`pocketbridge-core/src/llm/partitioner.rs`) evaluates candidate cut points $k \in [0, N-2]$ by calculating:
$$\text{Memory}_{\text{host}}(k) = \text{Weights}_{\text{embd}} + \sum_{i=0}^k \text{Weights}_i + \text{KV}(C, k+1) + \text{Compute}(B)$$
$$\text{Memory}_{\text{worker}}(k) = \text{Weights}_{\text{head}} + \text{Weights}_{\text{norm}} + \sum_{i=k+1}^{N-1} \text{Weights}_i + \text{KV}(C, N - k - 1) + \text{Compute}(B)$$

Where:
- Tied embeddings are accounted for: worker LM head duplicates embedding table if untied head is omitted.
- KV Cache for Mistral GQA: $2 \times n_{\text{kv\_heads}} (8) \times d_{\text{head}} (128) \times 2\text{ bytes} = 4,096\text{ bytes/token/layer}$.
- Context length $C = 2048$.
- Physical safe limit: Worker available RAM (`~3,980 MB`) minus a conservative `1,200 MB` Android OS reserve = `~2,780 MB` non-LMK safe headroom.

### 3.2 Planner Decisions
- **Total Blocks:** 32 layers
- **Host Allocation:** Layers 0–15 (16 layers, ~2,292 MB total memory: 2,170 MB weights + 128 MB KV + 126 MB compute)
- **Phone Allocation:** Layers 16–31 (16 layers) + Output Layer = **17 GPU Layers** (~2,325 MB total memory: 2,101 MB weights + 128 MB KV + 102 MB compute)
- **Safe Limit Validation:** $2,325\text{ MB} \le 2,780\text{ MB}$ safe headroom. Fits within phone RAM without triggering `lmkd`.

---

## 4. Multi-Run Empirical Results

Three consecutive distributed inference runs were performed using:
`./scripts/deploy_and_run.sh --run -m "/run/media/pirate/New Volume/models/Mistral-7B-Instruct-v0.3-Q4_K_M.gguf" -c 2048 -p "Explain why distributed computing between a laptop and mobile phone is challenging. Provide a direct 2-sentence response."`

Separate raw logs are preserved in `host/benchmarks/results/phase3_capacity_7b/`:
- Run 1: `run1_host.log` (9,156 lines), `run1_rpc.log` (1,483 lines)
- Run 2: `run2_host.log` (9,156 lines), `run2_rpc.log` (1,483 lines)
- Run 3: `run3_host.log` (9,156 lines), `run3_rpc.log` (1,483 lines)

### 4.1 Performance Summary Table

| Metric | Run 1 | Run 2 | Run 3 | 3-Run Average |
|---|---|---|---|---|
| **Model** | Mistral 7B v0.3 Q4_K_M | Mistral 7B v0.3 Q4_K_M | Mistral 7B v0.3 Q4_K_M | — |
| **Layer Partition** | 16 Host / 16 Phone (+1 output) | 16 Host / 16 Phone (+1 output) | 16 Host / 16 Phone (+1 output) | **16 Host / 17 GPU** |
| **Prompt Tokens** | 30 | 30 | 30 | 30 |
| **Generated Tokens** | 48 | 48 | 48 | 48 |
| **Prompt Eval Speed** | **13.05 tok/s** (2,298.32 ms) | **12.96 tok/s** (2,314.34 ms) | **13.02 tok/s** (2,303.62 ms) | **13.01 tok/s** |
| **Generation Speed** | **5.14 tok/s** (9,147.68 ms) | **5.30 tok/s** (8,863.15 ms) | **5.60 tok/s** (8,388.35 ms) | **5.35 tok/s** |
| **End-to-End Inference Latency** | **11,446.00 ms** (11.45 s) | **11,177.49 ms** (11.18 s) | **10,691.97 ms** (10.69 s) | **11,105.15 ms (11.11 s)** |
| **Startup / Weight Loading Time** | **59.35 s** | **59.92 s** | **59.47 s** | **59.58 s** |
| **Graphs Reused** | 47 / 47 (100%) | 47 / 47 (100%) | 47 / 47 (100%) | **100%** |
| **Phone Process RAM (RPC0)** | **2,331 MiB** (2,101 model, 128 ctx, 102 compute) | **2,331 MiB** | **2,331 MiB** | **2,331 MiB** |
| **Host Process RAM** | **720 MiB** (+ 1,602 MiB repack) | **720 MiB** (+ 1,602 MiB repack) | **720 MiB** (+ 1,602 MiB repack) | **720 MiB (+ 1.6 GB)** |
| **Phone Battery & Thermals** | 46% / 37.5°C | 45% / 37.5°C | 43% / 38.8°C | Safe (< 42°C threshold) |
| **Exit Code** | 0 | 0 | 0 | **100% Success** |

### 4.2 Device-Side Execution Evidence
- **Host Execution:** Evaluates embedding projection and transformer layers 0–15 on CPU.
- **Inter-Device Transfer:** 
  - Forward activation: FP32 tensor `[4096, 1]` passed over ADB forward tunnel (`tcp:50052`) via `SET_TENSOR` (309 bytes envelope + activation payload).
  - Backward logit: FP32 tensor `result_output` `[32768, 1]` (128.00 KiB) retrieved via `GET_TENSOR`.
- **Phone Execution:**
  - Evaluates transformer layers 16–31 and output projection layer natively on Snapdragon 8 Elite CPU via `ggml-rpc-server`.
  - Operations per run: 3 `GRAPH_COMPUTE` + 47 `GRAPH_RECOMPUTE` + 545 `SET_TENSOR` + 50 `GET_TENSOR`.
- **Zero Mocking / Simulation:** Every token is generated autoregressively by distributed tensor evaluations over the physical USB bus.

---

## 5. Regression Verification

- **1B Baseline Regression:** Executed `./scripts/deploy_and_run.sh --run 8 -m /media/pirate/Shared/models/Llama-3.2-1B-Instruct-Q4_K_M.gguf -c 2048`
  - Prompt eval: **85.5 tok/s**
  - Generation: **17.4 tok/s**
  - Exit code: **0**
- **Existing Implementations:** `Llama-3.2-1B-Instruct-Q4_K_M.gguf` (771 MB) and `Llama-3.2-3B-Instruct-Q4_K_M.gguf` (1.9 GB) in `/media/pirate/Shared/models/` remain unmodified and fully operational.
- **Test Suite:** 142/142 Rust workspace tests pass.

---

## 6. Verdict

**PASS ✅**
