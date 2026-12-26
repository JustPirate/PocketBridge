# Wire Protocol Specification (`protocol_version = 1..=2`)

Source of truth: [`host/pocketbridge-core/src/protocol/framing.rs`](../host/pocketbridge-core/src/protocol/framing.rs), [`envelope.rs`](../host/pocketbridge-core/src/protocol/envelope.rs), and [`messages.rs`](../host/pocketbridge-core/src/protocol/messages.rs).

---

## 1. Framing Format

All control envelopes transmitted across USB AOA 2.0 (`StreamMux`) or authenticated LAN TCP (`:9876`, or optional ADB forward) use a **4-byte big-endian length prefix** followed by a UTF-8 JSON payload:

```text
+-----------------------+-----------------------------------------------+
|  Length (u32 BE, 4B)  |  UTF-8 JSON Envelope (Length bytes, <= 4 MB)  |
+-----------------------+-----------------------------------------------+
```

- **Maximum envelope size (`MAX_ENVELOPE_SIZE`):** `4 * 1024 * 1024` bytes (4 MB). Larger frames are rejected with `MessageTooLarge`.
- Bulk binary payloads (job inputs/outputs, plugin bundles, tunneled RPC streams) are chunked via dedicated stream messages rather than embedded as single giant envelopes.

---

## 2. Envelope Schema

```json
{
  "protocol_version": 2,
  "message_id": "c1f7b02e-4b68-45d2-a7f4-8848d1e2e92c",
  "session_id": "s-8f3e1a0b",
  "kind": "SUBMIT_JOB",
  "sent_at_unix_ms": 1728834920150,
  "priority": 1,
  "payload": { }
}
```

| Field | Type | Notes |
|---|---|---|
| `protocol_version` | `u32` | `1` for baseline envelopes, `2` for mutual auth / security extensions (`HelloPayload` advertises `protocol_version_min: 1`, `protocol_version_max: 2`). |
| `message_id` | `string` | UUID v4 message identifier. |
| `session_id` | `string` | Active session identifier (empty before session establishment). |
| `kind` | `string` | `SCREAMING_SNAKE_CASE` variant of `MessageKind`. |
| `sent_at_unix_ms` | `u64` | Sender Unix timestamp in milliseconds. |
| `priority` | `u8` (optional) | Omitted when `None`. |
| `payload` | `object` | Kind-specific JSON payload. |

---

## 3. Message Kinds (`MessageKind`)

### Connection Lifecycle & Mutual Authentication
- `HELLO` — Negotiates agent role (`host`/`worker`), supported protocol versions (`1..=2`), hardware serial, and callable adapters.
- `AUTH_CHALLENGE` (`v2`) — Initiates mutual HMAC-SHA256 challenge-response handshake (`AuthChallengePayload`).
- `AUTH_PROOF` (`v2`) — Proves possession of the pairing code or persisted `paired_token` (`AuthProofPayload`).
- `AUTH_RESULT` (`v2`) — Confirms authentication and paired token issuance or rejects unauthorized peers (`AuthResultPayload`).
- `CAPABILITIES` — Reports installed, callable compute engines and hardware limits.
- `HEARTBEAT` — Periodic liveness + live battery %, charging state, temperature (°C), thermal status, CPU/RAM usage, and uptime.
- `GOODBYE` — Graceful session termination.

### Job Orchestration & Streaming
- `SUBMIT_JOB` — Submits a job for a named `adapter_id` with structured JSON parameters and resource bounds.
- `JOB_ACCEPTED` / `JOB_REJECTED` — Worker accepts with attempt tracking or rejects (unauthenticated, paused, unsupported adapter, low battery, severe thermal, insufficient RAM).
- `INPUT_CHUNK` / `INPUT_COMPLETE` — Chunked job input streaming.
- `JOB_STARTED` — Worker confirms execution start.
- `JOB_PROGRESS` — Fractional progress (`0.0..=1.0`) and elapsed compute duration.
- `RESULT_MANIFEST` — Final metadata, output byte size, record count, duration, and SHA-256 digest.
- `RESULT_CHUNK` / `RESULT_COMPLETE` — Chunked job output streaming.
- `CANCEL_JOB` / `CANCELLED` — Host cancellation and worker cleanup acknowledgement.
- `JOB_ERROR` — Structured execution or validation failure.

### Link Benchmarking
- `BENCHMARK_ECHO` / `BENCHMARK_ECHO_REPLY` — Round-trip latency and throughput echo sweep.

### Release-Safe Plugin Synchronization (No `adb run-as`)
- `PLUGIN_SYNC_BEGIN` (`PluginSyncBeginPayload`) — Begins authenticated plugin transfer with manifest metadata and expected SHA-256.
- `PLUGIN_SYNC_CHUNK` — Streams plugin payload chunks.
- `PLUGIN_SYNC_COMPLETE` — Finalizes transfer and triggers checksum verification on worker.
- `PLUGIN_SYNC_ACK` — Worker confirms verified install or returns failure reason.
- `PLUGIN_REMOVE` — Removes an installed plugin from the worker.

### In-Band GGML RPC Tunneling (`llm-llama`)
- `RPC_CONTROL` (`RpcControlRequestPayload` / `RpcControlResponsePayload`) — Starts, queries, or stops the bundled `libggml_rpc_server.so` on the worker.
- `RPC_TUNNEL_OPEN` / `RPC_TUNNEL_DATA` / `RPC_TUNNEL_CLOSE` — Multiplexes raw `llama-cli --rpc` byte streams over the authenticated AOA 2.0 or LAN link without `adb forward`.

---

## 4. Built-in & Bundled Workload Adapters

| Adapter ID | Source | Purpose |
|---|---|---|
| `chunk_transform.v1` | Built-in | Deterministic SIMD calibration transform |
| `distributed_rendering.v1` | Built-in | Spatial tile / temporal frame rendering and stitching |
| `image_batch.v1` | Plugin (`image-batch`) | Parallel grayscale invert, box blur, and downscale |
| `data_analytics.v1` | Plugin (`data-analytics`) | Structured CSV/TSV filtering and reduction |
| `llm_pipeline.v1` | Plugin (`llm-llama`) | Distributed transformer inference via `llama-cli --rpc` |
| `ai_whisper.v1` | Plugin (`ai-whisper`) | 16 kHz PCM + 80-band log-mel / Whisper transcription |
| `browser_cdp.v1` | Plugin (`browser-cdp`) | WebSocket CDP / Android `WebView` headless rendering |
| `media_ffmpeg.v1` | Plugin (`media-ffmpeg`) | FFmpeg / Android `MediaCodec` H.264/HEVC slice transcoding |
| `phone_cluster.v1` | Plugin (`phone-cluster`) | Multi-device leased chunk orchestration |
