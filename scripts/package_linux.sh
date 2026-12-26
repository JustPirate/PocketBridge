#!/usr/bin/env bash
set -euo pipefail

# PocketBridge Linux Release Packager
# Produces:
#   - dist/pocketbridge-v1.0.0-linux-x86_64.tar.gz
#   - dist/pocketbridge_1.0.0_amd64.deb
#   - dist/llama-rpc-linux-x86_64.tar.gz (when host llama.cpp binaries are available)
#   - dist/pocketbridge-worker-v1.0.0-release.apk (when signed APK is built)
#   - dist/SHA256SUMS

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

VERSION="${POCKETBRIDGE_VERSION:-1.0.0}"
ARCH_UNAME="$(uname -m)"
if [[ "$ARCH_UNAME" == "x86_64" ]]; then
    TAR_ARCH="x86_64"
    DEB_ARCH="amd64"
elif [[ "$ARCH_UNAME" == "aarch64" || "$ARCH_UNAME" == "arm64" ]]; then
    TAR_ARCH="aarch64"
    DEB_ARCH="arm64"
else
    TAR_ARCH="$ARCH_UNAME"
    DEB_ARCH="$ARCH_UNAME"
fi

DIST_DIR="${DIST_DIR:-$PROJECT_ROOT/dist}"
SKIP_BUILD=0

while [[ $# -gt 0 ]]; do
    case "$1" in
        --skip-build)
            SKIP_BUILD=1
            shift
            ;;
        --dist-dir)
            if [[ $# -lt 2 ]]; then echo "ERROR: --dist-dir requires a path" >&2; exit 1; fi
            DIST_DIR="$2"
            shift 2
            ;;
        -h|--help)
            cat << 'EOF'
Usage: ./scripts/package_linux.sh [--skip-build] [--dist-dir PATH]
EOF
            exit 0
            ;;
        *)
            echo "ERROR: Unknown option '$1'" >&2
            exit 1
            ;;
    esac
done

HOST_BIN="$PROJECT_ROOT/host/target/release/pocketbridge"
if [[ "$SKIP_BUILD" -eq 0 ]] || [[ ! -x "$HOST_BIN" ]]; then
    echo "[1/5] Building pocketbridge release binary..."
    export RUSTFLAGS=""
    cargo build --manifest-path "$PROJECT_ROOT/host/Cargo.toml" --release --workspace
else
    echo "[1/5] Using existing release binary: $HOST_BIN"
fi

if [[ ! -x "$HOST_BIN" ]]; then
    echo "ERROR: Release binary not found at $HOST_BIN" >&2
    exit 1
fi

rm -rf "$DIST_DIR"
mkdir -p "$DIST_DIR"

WORK_TMP="$(mktemp -d)"
cleanup() {
    rm -rf "$WORK_TMP"
}
trap cleanup EXIT

# ------------------------------------------------------------------------------
# 1. Tarball: dist/pocketbridge-v<VERSION>-linux-<TAR_ARCH>.tar.gz
# ------------------------------------------------------------------------------
TAR_NAME="pocketbridge-v${VERSION}-linux-${TAR_ARCH}.tar.gz"
TAR_STAGE="$WORK_TMP/tar-stage"
mkdir -p \
    "$TAR_STAGE/bin" \
    "$TAR_STAGE/share/pocketbridge/plugins" \
    "$TAR_STAGE/udev" \
    "$TAR_STAGE/share/applications"

install -m 755 "$HOST_BIN" "$TAR_STAGE/bin/pocketbridge"
cp -a "$PROJECT_ROOT/plugins/." "$TAR_STAGE/share/pocketbridge/plugins/"
install -m 644 "$PROJECT_ROOT/packaging/linux/99-pocketbridge-aoa.rules" \
    "$TAR_STAGE/udev/99-pocketbridge-aoa.rules"
install -m 644 "$PROJECT_ROOT/packaging/linux/pocketbridge.desktop" \
    "$TAR_STAGE/share/applications/pocketbridge.desktop"
install -m 755 "$PROJECT_ROOT/scripts/install.sh" "$TAR_STAGE/install.sh"
install -m 755 "$PROJECT_ROOT/scripts/uninstall.sh" "$TAR_STAGE/uninstall.sh"

echo "[2/5] Packaging $TAR_NAME..."
tar -C "$TAR_STAGE" -czf "$DIST_DIR/$TAR_NAME" .

# ------------------------------------------------------------------------------
# 2. Debian Package: dist/pocketbridge_<VERSION>_<DEB_ARCH>.deb
# ------------------------------------------------------------------------------
DEB_NAME="pocketbridge_${VERSION}_${DEB_ARCH}.deb"
DEB_STAGE="$WORK_TMP/deb-stage"
mkdir -p \
    "$DEB_STAGE/DEBIAN" \
    "$DEB_STAGE/usr/bin" \
    "$DEB_STAGE/usr/share/pocketbridge/plugins" \
    "$DEB_STAGE/lib/udev/rules.d" \
    "$DEB_STAGE/usr/share/applications"

install -m 755 "$HOST_BIN" "$DEB_STAGE/usr/bin/pocketbridge"
cp -a "$PROJECT_ROOT/plugins/." "$DEB_STAGE/usr/share/pocketbridge/plugins/"
install -m 644 "$PROJECT_ROOT/packaging/linux/99-pocketbridge-aoa.rules" \
    "$DEB_STAGE/lib/udev/rules.d/99-pocketbridge-aoa.rules"
install -m 644 "$PROJECT_ROOT/packaging/linux/pocketbridge.desktop" \
    "$DEB_STAGE/usr/share/applications/pocketbridge.desktop"

INSTALLED_SIZE_KB="$(du -sk "$DEB_STAGE/usr" "$DEB_STAGE/lib" | awk '{sum += $1} END {print sum}')"

cat > "$DEB_STAGE/DEBIAN/control" << EOF
Package: pocketbridge
Version: ${VERSION}
Section: utils
Priority: optional
Architecture: ${DEB_ARCH}
Installed-Size: ${INSTALLED_SIZE_KB}
Maintainer: Vijaygovind Biju <https://github.com/JustPirate/PocketBridge>
Depends: libc6
Recommends: ffmpeg
Description: Zero-ADB wired USB AOA 2.0 and LAN compute offloading engine
 PocketBridge transforms connected Android devices into compute and LLM
 inference workers over rootless USB AOA 2.0 or authenticated LAN pairing.
EOF

cat > "$DEB_STAGE/DEBIAN/postinst" << 'EOF'
#!/bin/sh
set -e
if command -v udevadm >/dev/null 2>&1; then
    udevadm control --reload-rules >/dev/null 2>&1 || true
    udevadm trigger >/dev/null 2>&1 || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
fi
exit 0
EOF
chmod 0755 "$DEB_STAGE/DEBIAN/postinst"

echo "[3/5] Packaging $DEB_NAME..."
if command -v dpkg-deb >/dev/null 2>&1; then
    dpkg-deb --build --root-owner-group "$DEB_STAGE" "$DIST_DIR/$DEB_NAME"
else
    # Portable ar + tar .deb assembly
    DEB_TMP="$WORK_TMP/deb-build"
    mkdir -p "$DEB_TMP"
    printf '2.0\n' > "$DEB_TMP/debian-binary"
    tar --owner=0 --group=0 -C "$DEB_STAGE/DEBIAN" -czf "$DEB_TMP/control.tar.gz" .
    tar --owner=0 --group=0 --exclude='./DEBIAN' -C "$DEB_STAGE" -czf "$DEB_TMP/data.tar.gz" .
    (
        cd "$DEB_TMP"
        ar rc "$DIST_DIR/$DEB_NAME" debian-binary control.tar.gz data.tar.gz
    )
fi

# ------------------------------------------------------------------------------
# 3. Optional RPC-enabled llama.cpp bundle: dist/llama-rpc-linux-<TAR_ARCH>.tar.gz
# ------------------------------------------------------------------------------
LLAMA_BIN_DIR="${POCKETBRIDGE_LLAMA_BIN_DIR:-$PROJECT_ROOT/third_party/llama.cpp/build-host/bin}"
if [[ -d "$LLAMA_BIN_DIR" ]] && [[ -f "$LLAMA_BIN_DIR/llama-cli" ]] && [[ -f "$LLAMA_BIN_DIR/ggml-rpc-server" ]]; then
    LLAMA_TAR_NAME="llama-rpc-linux-${TAR_ARCH}.tar.gz"
    LLAMA_STAGE="$WORK_TMP/llama-stage"
    mkdir -p "$LLAMA_STAGE"
    cp -a "$LLAMA_BIN_DIR/llama-cli" "$LLAMA_STAGE/"
    cp -a "$LLAMA_BIN_DIR/ggml-rpc-server" "$LLAMA_STAGE/"
    for lib in "$LLAMA_BIN_DIR"/libllama*.so* "$LLAMA_BIN_DIR"/libggml*.so* "$LLAMA_BIN_DIR"/libmtmd*.so*; do
        if [[ -e "$lib" || -L "$lib" ]]; then
            cp -a "$lib" "$LLAMA_STAGE/"
        fi
    done
    echo "[4/5] Packaging $LLAMA_TAR_NAME from $LLAMA_BIN_DIR..."
    tar -C "$LLAMA_STAGE" -czf "$DIST_DIR/$LLAMA_TAR_NAME" .
else
    echo "[4/5] Skipping llama-rpc-linux-${TAR_ARCH}.tar.gz (binaries not found in $LLAMA_BIN_DIR)."
fi

# ------------------------------------------------------------------------------
# 4. Copy signed Android release APK if present
# ------------------------------------------------------------------------------
SIGNED_APK="$PROJECT_ROOT/worker-android/app/build/outputs/apk/release/app-release.apk"
if [[ -f "$SIGNED_APK" ]]; then
    cp -f "$SIGNED_APK" "$DIST_DIR/pocketbridge-worker-v${VERSION}-release.apk"
    echo "      Copied signed APK -> pocketbridge-worker-v${VERSION}-release.apk"
fi

# ------------------------------------------------------------------------------
# 5. Generate SHA256SUMS
# ------------------------------------------------------------------------------
echo "[5/5] Generating SHA256SUMS..."
(
    cd "$DIST_DIR"
    rm -f SHA256SUMS
    sha256sum -- * > SHA256SUMS
)

echo ""
echo "=========================================================="
echo "Linux release artifacts ready in $DIST_DIR:"
ls -lh "$DIST_DIR"
echo "=========================================================="
