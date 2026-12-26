#!/usr/bin/env bash
set -euo pipefail

# PocketBridge Android Release Keystore Generator (idempotent unless --force)
# Generates worker-android/release.jks and worker-android/keystore.properties (both gitignored).

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
ANDROID_DIR="$PROJECT_ROOT/worker-android"

KEYSTORE_PATH="${POCKETBRIDGE_KEYSTORE_PATH:-$ANDROID_DIR/release.jks}"
PROPERTIES_PATH="${POCKETBRIDGE_KEYSTORE_PROPERTIES:-$ANDROID_DIR/keystore.properties}"
KEY_ALIAS="${POCKETBRIDGE_KEY_ALIAS:-pocketbridge-release}"
STORE_PASSWORD="${POCKETBRIDGE_KEYSTORE_PASSWORD:-}"
KEY_PASSWORD="${POCKETBRIDGE_KEY_PASSWORD:-}"
DNAME="${POCKETBRIDGE_KEY_DNAME:-CN=PocketBridge Worker, OU=Release, O=PocketBridge, L=Linux, ST=NA, C=US}"
VALIDITY_DAYS="${POCKETBRIDGE_KEY_VALIDITY_DAYS:-3650}"
FORCE=0

show_help() {
    cat << 'EOF'
PocketBridge Android Release Keystore Generator

Usage:
  ./scripts/generate_release_keystore.sh [OPTIONS]

Options:
  --force                  Overwrite existing keystore & keystore.properties
  --keystore PATH          Output keystore path (default: worker-android/release.jks)
  --properties PATH        Output properties path (default: worker-android/keystore.properties)
  --alias NAME             Key alias (default: pocketbridge-release)
  --store-password PASS    Keystore password (or env POCKETBRIDGE_KEYSTORE_PASSWORD)
  --key-password PASS      Key password (or env POCKETBRIDGE_KEY_PASSWORD)
  --dname DNAME            X.509 distinguished name
  --validity DAYS          Validity in days (default: 3650)
  -h, --help               Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --force)
            FORCE=1
            shift
            ;;
        --keystore)
            KEYSTORE_PATH="$2"
            shift 2
            ;;
        --properties)
            PROPERTIES_PATH="$2"
            shift 2
            ;;
        --alias)
            KEY_ALIAS="$2"
            shift 2
            ;;
        --store-password)
            STORE_PASSWORD="$2"
            shift 2
            ;;
        --key-password)
            KEY_PASSWORD="$2"
            shift 2
            ;;
        --dname)
            DNAME="$2"
            shift 2
            ;;
        --validity)
            VALIDITY_DAYS="$2"
            shift 2
            ;;
        -h|--help)
            show_help
            exit 0
            ;;
        *)
            echo "ERROR: Unknown option '$1'" >&2
            show_help >&2
            exit 1
            ;;
    esac
done

if ! command -v keytool >/dev/null 2>&1; then
    echo "ERROR: 'keytool' not found in PATH. Install JDK 17+." >&2
    exit 1
fi

if [[ -f "$KEYSTORE_PATH" && -f "$PROPERTIES_PATH" && "$FORCE" -eq 0 ]]; then
    echo "Release keystore and properties already exist (idempotent skip):"
    echo "  Keystore:   $KEYSTORE_PATH"
    echo "  Properties: $PROPERTIES_PATH"
    echo "Use --force to regenerate."
    exit 0
fi

if [[ "$FORCE" -eq 1 ]]; then
    rm -f "$KEYSTORE_PATH" "$PROPERTIES_PATH"
fi

generate_random_password() {
    if command -v openssl >/dev/null 2>&1; then
        openssl rand -hex 24
    else
        od -An -tx1 -N 24 /dev/urandom | tr -d ' \n'
    fi
}

if [[ -z "$STORE_PASSWORD" ]]; then
    STORE_PASSWORD="$(generate_random_password)"
fi
if [[ -z "$KEY_PASSWORD" ]]; then
    KEY_PASSWORD="$STORE_PASSWORD"
fi

mkdir -p "$(dirname "$KEYSTORE_PATH")" "$(dirname "$PROPERTIES_PATH")"

if [[ ! -f "$KEYSTORE_PATH" ]]; then
    keytool -genkeypair -v \
        -keystore "$KEYSTORE_PATH" \
        -storetype PKCS12 \
        -alias "$KEY_ALIAS" \
        -keyalg RSA \
        -keysize 2048 \
        -validity "$VALIDITY_DAYS" \
        -storepass "$STORE_PASSWORD" \
        -keypass "$KEY_PASSWORD" \
        -dname "$DNAME" >/dev/null
    chmod 0600 "$KEYSTORE_PATH"
fi

# Resolve storeFile relative to worker-android if inside it, else absolute
STORE_FILE_VALUE="$KEYSTORE_PATH"
if [[ "$KEYSTORE_PATH" == "$ANDROID_DIR/"* ]]; then
    STORE_FILE_VALUE="${KEYSTORE_PATH#"$ANDROID_DIR/"}"
fi

cat > "$PROPERTIES_PATH" << EOF
storeFile=${STORE_FILE_VALUE}
storePassword=${STORE_PASSWORD}
keyAlias=${KEY_ALIAS}
keyPassword=${KEY_PASSWORD}
EOF
chmod 0600 "$PROPERTIES_PATH"

echo "Generated release signing configuration:"
echo "  Keystore:   $KEYSTORE_PATH"
echo "  Properties: $PROPERTIES_PATH"
echo "  Key Alias:  $KEY_ALIAS"
