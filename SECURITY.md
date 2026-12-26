# Security Policy

## Reporting Security Issues

If you discover a security vulnerability in PocketBridge (such as authentication bypass, unauthorized `WorkerService` invocation, arbitrary remote code execution, secret leakage, or path traversal):

1. **Do not** report security vulnerabilities via public GitHub issues.
2. Open a Private Vulnerability Advisory on [JustPirate/PocketBridge](https://github.com/JustPirate/PocketBridge/security/advisories) or contact the maintainer directly.
3. Include reproduction steps, affected version/commit, and potential impact.

---

## Security Architecture Summary (`v1.0.0`)

- **Mutual Authentication (`protocol_version = 2`):** Paired sessions use mutual HMAC-SHA256 challenge-response authentication with a 256-bit `paired_token` stored in `AndroidKeyStore` (`AES/GCM/NoPadding`) on Android and `~/.pocketbridge/paired_devices.json` (`0600`) on Linux.
- **Localhost & Opt-In LAN:** Host gateway (`127.0.0.1:11434` / `11435..=11444`) and render IPC (`~/.pocketbridge/render.sock`, `0600`) stay local. Android `WorkerService` is `exported="false"` with `allowBackup="false"`, and LAN exposure requires explicit user opt-in.
- **No Arbitrary Remote Execution:** Jobs execute only named, allowlisted adapters and SHA-256-verified plugin bundles within resource, battery, and thermal limits.

See [docs/SECURITY.md](docs/SECURITY.md) for the full threat model and security controls.
