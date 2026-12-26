# Security and Privacy (`v1.0.0`)

## 1. Threat Model

PocketBridge connects a user-owned Linux host to one or more user-owned Android phones over USB AOA 2.0 or an explicitly enabled local network (LAN) link. Key risks include unauthorized peers attempting to submit jobs, spoofed hosts/workers, tampered plugin payloads, path traversal, unbounded resource consumption, accidental disclosure of pairing secrets, and uncleaned partial artifacts on disconnect.

PocketBridge is designed for paired, user-owned devices on USB or trusted local networks — do not expose worker ports directly to the public internet.

---

## 2. Implemented Security Controls (`v1.0.0`)

### Mutual Authentication & Pairing (`protocol_version = 2`)
- **Explicit Pairing Flow:** First-time pairing requires a rotating **6-digit CSPRNG pairing code** displayed on the Android worker (or the full `pocketbridge://pair?...` URI) with a **New Code** rotation button.
- **Challenge-Response Auth:** Every session executes mutual HMAC-SHA256 authentication (`AUTH_CHALLENGE`, `AUTH_PROOF`, `AUTH_RESULT`) and derives a persistent 256-bit `paired_token`. Unauthenticated peers are rejected before job execution, plugin sync, or RPC tunneling.
- **Protected Credential Storage:**
  - Android stores pairing tokens using **`AndroidKeyStore` (`AES/GCM/NoPadding`)**.
  - Linux stores paired device credentials in **`~/.pocketbridge/paired_devices.json` with `0600` permissions**.

### Android Application Hardening
- `WorkerService` is configured with `android:exported="false"` so other Android apps cannot bind to or invoke the service via intents.
- `android:allowBackup="false"` prevents Android cloud/device backups from extracting pairing state.
- Release APKs are built with strict `lintRelease` enabled and non-debug signing (`scripts/generate_release_keystore.sh`; keystore and `keystore.properties` are gitignored).
- Users can **Pause / Resume Compute** or toggle **Allow Local Network (LAN)** at any time (LAN is opt-in and off by default until enabled).

### Linux Host & Transport Hardening
- **Rootless USB AOA 2.0:** `packaging/linux/99-pocketbridge-aoa.rules` grants `MODE="0660", TAG+="uaccess"` so PocketBridge does not run as `root`.
- **Loopback Services:** The Ollama-compatible gateway binds to `127.0.0.1:11434` (falling back to `11435..=11444` on conflict). The Rendering Dispatcher IPC socket (`~/.pocketbridge/render.sock`) is restricted to `0600`.
- **Bounded Framing & Validation:** Control envelopes are capped at `4 MB` (`MAX_ENVELOPE_SIZE`). Every plugin and runtime download is verified against its expected **SHA-256** digest before activation; path traversal IDs are rejected.
- **No Arbitrary Remote Shell Execution:** Protocol jobs target named adapters with structured parameters. `pocketbridge exec` explicitly rejects remote execution of arbitrary host ELF binaries.
- **Release-Safe Plugin Sync:** Plugins sync over the authenticated `PLUGIN_SYNC_*` protocol stream — no `adb push` or `run-as` required.

### Resource, Power & Thermal Safety
- The host scheduler enforces configurable battery cutoff, thermal throttling/cutoff gates, memory headroom checks, and speedup margins.
- `StorageGuard` performs destination-aware `statvfs` checks before large model or artifact writes.
- Android holds `PARTIAL_WAKE_LOCK` only while executing active jobs and releases it immediately on completion, pause, or cancellation.

---

## 3. Data Handling & Operational Guidance

- Never commit `worker-android/release.jks`, `worker-android/keystore.properties`, or `~/.pocketbridge/paired_devices.json`.
- Back up your release signing keystore securely offline to keep signing APK updates under the same identity.
- Treat worker results as untrusted until length, schema, and SHA-256 digest checks pass.
- Rotate or revoke pairing credentials whenever a phone is reassigned or no longer trusted.

---

## 4. Reporting Security Issues

See the root [SECURITY.md](../SECURITY.md) policy for private vulnerability reporting instructions.
