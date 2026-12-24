#!/usr/bin/env bash
# Offline release signing helper for Human Money App.
# 0. Verifies CI provenance (build-info.json + SHA256SUMS.ci.txt) against all downloaded artifacts
#    before touching any unsigned APK or signing the release manifest.
# 1. If an *-unsigned.apk is present in --artifacts-dir, aligns it to 16 KB page boundaries
#    (Android 15+), signs it with apksigner, verifies alignment & signature, and removes the
#    unsigned APK so it cannot be hashed into SHA256SUMS.txt.
# 2. Signs humoco-release-manifest.json and writes SHA256SUMS.txt via scripts/release-manifest.mjs.
# 3. Verifies the freshly signed manifest using the public key stored in --manifest-key.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

ARTIFACTS_DIR=""
MANIFEST_KEY=""
DRAFT_JSON=""
MANIFEST_PW_ENV="HUMOCO_RELEASE_KEY_PASSPHRASE"
KEYSTORE=""
KS_ALIAS="${HUMOCO_ANDROID_KEY_ALIAS:-}"
KS_PASS_ENV="HUMOCO_ANDROID_KEYSTORE_PASSWORD"
KEY_PASS_ENV="HUMOCO_ANDROID_KEY_PASSWORD"
SYNC_PHP_ZIP_SHA256=""
SYNC_PHP_ZIP=""
EXPECTED_TAG=""
EXPECTED_VERSION=""
EXPECTED_COMMIT=""
EXPECTED_WORKFLOW=""

usage() {
    cat <<'EOF'
Usage: sign-release-offline.sh --artifacts-dir <dir> --manifest-key <key.json> [options]

Required:
  --artifacts-dir <dir>           Directory containing downloaded release artifacts
  --manifest-key <key.json>       Encrypted Ed25519 key JSON (from release-manifest.mjs generate-key)

Options:
  --draft <draft.json>            Manifest draft path (default: <artifacts-dir>/humoco-release-manifest.draft.json)
  --manifest-passphrase-env <ENV> Env var holding manifest key passphrase (default: HUMOCO_RELEASE_KEY_PASSPHRASE)
  --sync-php-zip-sha256 <hex>     Explicit 64-char SHA-256 for sync.php_zip_sha256 (keeps PHP zip out of SHA256SUMS.txt)
  --sync-php-zip <path>           External human-money-postbox-php.zip to hash for sync.php_zip_sha256
  --keystore <path>               Android release keystore (required if *-unsigned.apk is present)
  --ks-alias <alias>              Android keystore key alias (default: $HUMOCO_ANDROID_KEY_ALIAS)
  --ks-pass-env <ENV>             Env var holding Android keystore password (default: HUMOCO_ANDROID_KEYSTORE_PASSWORD)
  --key-pass-env <ENV>            Env var holding Android key password (default: HUMOCO_ANDROID_KEY_PASSWORD)
  --expected-tag <tag>            Require build-info.json tag to match <tag>
  --expected-version <semver>     Require build-info.json version to match <semver>
  --expected-commit <40-hex>      Require build-info.json commit SHA to match <40-hex>
  --expected-workflow <name>      Require build-info.json workflow name (default: Release Tauri App)
  -h, --help                      Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --artifacts-dir)
            ARTIFACTS_DIR="${2:-}"
            shift 2
            ;;
        --manifest-key)
            MANIFEST_KEY="${2:-}"
            shift 2
            ;;
        --draft)
            DRAFT_JSON="${2:-}"
            shift 2
            ;;
        --manifest-passphrase-env)
            MANIFEST_PW_ENV="${2:-}"
            shift 2
            ;;
        --sync-php-zip-sha256)
            SYNC_PHP_ZIP_SHA256="${2:-}"
            shift 2
            ;;
        --sync-php-zip)
            SYNC_PHP_ZIP="${2:-}"
            shift 2
            ;;
        --keystore)
            KEYSTORE="${2:-}"
            shift 2
            ;;
        --ks-alias)
            KS_ALIAS="${2:-}"
            shift 2
            ;;
        --ks-pass-env)
            KS_PASS_ENV="${2:-}"
            shift 2
            ;;
        --key-pass-env)
            KEY_PASS_ENV="${2:-}"
            shift 2
            ;;
        --expected-tag)
            EXPECTED_TAG="${2:-}"
            shift 2
            ;;
        --expected-version)
            EXPECTED_VERSION="${2:-}"
            shift 2
            ;;
        --expected-commit)
            EXPECTED_COMMIT="${2:-}"
            shift 2
            ;;
        --expected-workflow)
            EXPECTED_WORKFLOW="${2:-}"
            shift 2
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "ERROR: Unknown argument: $1" >&2
            usage >&2
            exit 1
            ;;
    esac
done

if [[ -z "$ARTIFACTS_DIR" || -z "$MANIFEST_KEY" ]]; then
    echo "ERROR: --artifacts-dir and --manifest-key are required." >&2
    usage >&2
    exit 1
fi

if [[ ! -d "$ARTIFACTS_DIR" ]]; then
    echo "ERROR: Artifacts directory not found: $ARTIFACTS_DIR" >&2
    exit 1
fi

if [[ ! -f "$MANIFEST_KEY" ]]; then
    echo "ERROR: Manifest key file not found: $MANIFEST_KEY" >&2
    exit 1
fi

if [[ -z "$DRAFT_JSON" ]]; then
    DRAFT_JSON="${ARTIFACTS_DIR}/humoco-release-manifest.draft.json"
fi

if [[ ! -f "$DRAFT_JSON" ]]; then
    echo "ERROR: Manifest draft JSON not found: $DRAFT_JSON" >&2
    exit 1
fi

if [[ -z "${!MANIFEST_PW_ENV:-}" ]]; then
    echo "ERROR: Environment variable '${MANIFEST_PW_ENV}' is empty or unset." >&2
    exit 1
fi

# Step 0: Verify CI provenance (build-info.json + SHA256SUMS.ci.txt) before signing anything.
PROVENANCE_ARGS=(
    --artifacts-dir "$ARTIFACTS_DIR"
    --draft "$DRAFT_JSON"
)
if [[ -n "$EXPECTED_TAG" ]]; then
    PROVENANCE_ARGS+=(--expected-tag "$EXPECTED_TAG")
fi
if [[ -n "$EXPECTED_VERSION" ]]; then
    PROVENANCE_ARGS+=(--expected-version "$EXPECTED_VERSION")
fi
if [[ -n "$EXPECTED_COMMIT" ]]; then
    PROVENANCE_ARGS+=(--expected-commit "$EXPECTED_COMMIT")
fi
if [[ -n "$EXPECTED_WORKFLOW" ]]; then
    PROVENANCE_ARGS+=(--expected-workflow "$EXPECTED_WORKFLOW")
fi
node "${SCRIPT_DIR}/release-manifest.mjs" verify-provenance "${PROVENANCE_ARGS[@]}"

# Step 1: Align and sign all unsigned APKs if present (e.g. universal + fdroid).
shopt -s nullglob
UNSIGNED_APKS=("${ARTIFACTS_DIR}"/*-unsigned.apk)
shopt -u nullglob

SIGNED_APKS=()
if [[ "${#UNSIGNED_APKS[@]}" -gt 0 ]]; then
    if [[ -z "$KEYSTORE" || ! -f "$KEYSTORE" ]]; then
        echo "ERROR: Found ${#UNSIGNED_APKS[@]} *-unsigned.apk file(s) in '${ARTIFACTS_DIR}', so --keystore <existing-file> is required." >&2
        exit 1
    fi
    if [[ -z "$KS_ALIAS" ]]; then
        echo "ERROR: --ks-alias (or HUMOCO_ANDROID_KEY_ALIAS) is required to sign unsigned APKs." >&2
        exit 1
    fi
    if [[ -z "${!KS_PASS_ENV:-}" ]]; then
        echo "ERROR: Environment variable '${KS_PASS_ENV}' is empty or unset." >&2
        exit 1
    fi
    if [[ -z "${!KEY_PASS_ENV:-}" ]]; then
        echo "ERROR: Environment variable '${KEY_PASS_ENV}' is empty or unset." >&2
        exit 1
    fi

    SDK_ROOT="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Android/Sdk}}"
    BUILD_TOOLS_DIR="${SDK_ROOT}/build-tools"
    if [[ ! -d "$BUILD_TOOLS_DIR" ]]; then
        echo "ERROR: Android build-tools directory not found at '${BUILD_TOOLS_DIR}'. Set ANDROID_HOME or ANDROID_SDK_ROOT." >&2
        exit 1
    fi

    SELECTED_TOOLS=""
    while IFS= read -r candidate; do
        if [[ -x "${candidate}/zipalign" && -x "${candidate}/apksigner" ]]; then
            SELECTED_TOOLS="$candidate"
            break
        fi
    done < <(find "$BUILD_TOOLS_DIR" -mindepth 1 -maxdepth 1 -type d | sort -V -r)

    if [[ -z "$SELECTED_TOOLS" ]]; then
        echo "ERROR: No Android build-tools version under '${BUILD_TOOLS_DIR}' contains both zipalign and apksigner." >&2
        exit 1
    fi

    ZIPALIGN="${SELECTED_TOOLS}/zipalign"
    APKSIGNER="${SELECTED_TOOLS}/apksigner"

    TMP_DIR="$(mktemp -d)"
    trap 'rm -rf "$TMP_DIR"' EXIT

    for UNSIGNED_APK in "${UNSIGNED_APKS[@]}"; do
        SIGNED_APK="${UNSIGNED_APK%-unsigned.apk}.apk"
        ALIGNED_TMP="${TMP_DIR}/$(basename "$UNSIGNED_APK").aligned.apk"

        echo "Aligning APK (16 KB pages) with ${ZIPALIGN}: $(basename "$UNSIGNED_APK")..."
        "$ZIPALIGN" -P 16 -f 4 "$UNSIGNED_APK" "$ALIGNED_TMP"

        echo "Signing APK with ${APKSIGNER}: $(basename "$SIGNED_APK")..."
        "$APKSIGNER" sign \
            --ks "$KEYSTORE" \
            --ks-key-alias "$KS_ALIAS" \
            --ks-pass "env:${KS_PASS_ENV}" \
            --key-pass "env:${KEY_PASS_ENV}" \
            --v4-signing-enabled false \
            --out "$SIGNED_APK" \
            "$ALIGNED_TMP"

        echo "Verifying 16 KB page alignment and APK signature: $(basename "$SIGNED_APK")..."
        "$ZIPALIGN" -c -P 16 4 "$SIGNED_APK"
        "$APKSIGNER" verify --verbose --print-certs "$SIGNED_APK"

        rm -f "$UNSIGNED_APK" "${SIGNED_APK}.idsig" "$ALIGNED_TMP"
        SIGNED_APKS+=("$SIGNED_APK")
        echo "Signed APK verified and unsigned copy removed: ${SIGNED_APK}"
    done
fi

# Step 2: Sign manifest and generate SHA256SUMS.txt.
MANIFEST_OUT="${ARTIFACTS_DIR}/humoco-release-manifest.json"
SUMS_OUT="${ARTIFACTS_DIR}/SHA256SUMS.txt"

SIGN_MANIFEST_ARGS=(
    --key "$MANIFEST_KEY"
    --input "$DRAFT_JSON"
    --out "$MANIFEST_OUT"
    --artifacts-dir "$ARTIFACTS_DIR"
    --sums-out "$SUMS_OUT"
    --passphrase-env "$MANIFEST_PW_ENV"
)
if [[ -n "$SYNC_PHP_ZIP_SHA256" ]]; then
    SIGN_MANIFEST_ARGS+=(--sync-php-zip-sha256 "$SYNC_PHP_ZIP_SHA256")
elif [[ -n "$SYNC_PHP_ZIP" ]]; then
    SIGN_MANIFEST_ARGS+=(--sync-php-zip "$SYNC_PHP_ZIP")
fi

node "${SCRIPT_DIR}/release-manifest.mjs" sign-manifest "${SIGN_MANIFEST_ARGS[@]}"

# Step 3: Verify the freshly signed manifest against pinned public keys in release_keys.rs.
RELEASE_KEYS_RS="${SCRIPT_DIR}/../src-tauri/src/services/release_keys.rs"
read -r ACTIVE_PUBKEY BACKUP_PUBKEY < <(node -e '
  const fs = require("node:fs");
  const src = fs.readFileSync(process.argv[1], "utf8");
  const pick = (name) => {
    const m = src.match(new RegExp("pub\\s+const\\s+" + name + "\\s*:\\s*&str\\s*=\\s*\"([0-9a-fA-F]{64})\"\\s*;"));
    return m ? m[1].toLowerCase() : "";
  };
  console.log((pick("ACTIVE_RELEASE_PUBKEY_HEX") || "-") + " " + (pick("BACKUP_RELEASE_PUBKEY_HEX") || "-"));
' "$RELEASE_KEYS_RS")
if [[ "$ACTIVE_PUBKEY" == "-" || "$BACKUP_PUBKEY" == "-" || -z "$ACTIVE_PUBKEY" || -z "$BACKUP_PUBKEY" ]]; then
    echo "Error: Could not extract pinned release public keys from ${RELEASE_KEYS_RS}." >&2
    exit 1
fi
node "${SCRIPT_DIR}/release-manifest.mjs" verify-manifest \
    --manifest "$MANIFEST_OUT" \
    --pubkey "$ACTIVE_PUBKEY" \
    --backup-pubkey "$BACKUP_PUBKEY"

echo ""
echo "Offline release signing complete:"
if [[ "${#SIGNED_APKS[@]}" -gt 0 ]]; then
    for signed_apk in "${SIGNED_APKS[@]}"; do
        echo "  Signed APK:  ${signed_apk}"
    done
fi
echo "  Manifest:    ${MANIFEST_OUT}"
echo "  Checksums:   ${SUMS_OUT}"
echo ""
echo "Before publishing the GitHub Draft Release:"
echo "  - Remove any *-unsigned.apk and humoco-release-manifest.draft.json assets from the draft."
echo "  - Upload humoco-release-manifest.json, SHA256SUMS.txt, and (if signed offline) the signed .apk file(s)."
