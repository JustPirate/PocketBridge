# Contributing to PocketBridge

Thank you for your interest in contributing to PocketBridge!

## Development Checks (Matching CI)

### Rust Host Workspace
```bash
cargo fmt --manifest-path host/Cargo.toml --all -- --check
cargo clippy --manifest-path host/Cargo.toml --workspace --all-targets -- -D warnings
cargo test --manifest-path host/Cargo.toml --workspace
```

### Android Worker (`worker-android/`)
```bash
cd worker-android
./gradlew testDebugUnitTest lintRelease --no-daemon
# With release keystore configured:
./gradlew assembleRelease --no-daemon
```

### Website (`website/`)
```bash
cd website
npm run verify
```

## Guidelines

1. **Measurement First:** Performance or acceleration claims must include reproducible benchmark results under `benchmarks/results/`.
2. **No Hardcoded Local Paths:** Never commit developer-specific paths (e.g., `/home/<user>/`, external mount names) into runtime code or end-user scripts.
3. **Fail-Safe & Authenticated:** Handle disconnections cleanly without hanging or leaking state, and require mutual authentication for all worker RPC, job, and plugin sync paths.
4. **Release Hygiene:** Do not commit `.log` files, `node_modules/`, `dist/`, `.jks`/`.keystore` files, or `keystore.properties`.

## Submitting Pull Requests

1. Fork [JustPirate/PocketBridge](https://github.com/JustPirate/PocketBridge) and create a descriptive branch.
2. Verify the relevant checks above pass locally.
3. Open a pull request describing the change, rationale, and verification output.
