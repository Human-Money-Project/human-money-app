#!/usr/bin/env bash
# Interactive convenience wrapper around scripts/sign-release-offline.sh.
# Prompts silently for passphrases upfront (and verifies them before downloading),
# downloads GitHub Draft Release assets in parallel via curl -4 (IPv4 default,
# with fallback to gh release download), signs the APK (if unsigned) and release
# manifest offline, uploads the signed assets back to the draft, removes obsolete
# draft/unsigned assets, and publishes the release live.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"

REPO="Human-Money-Project/human-money-app"
KEYS_DIR="${HUMOCO_KEYS_DIR:-$HOME/humoco-keys}"
MANIFEST_KEY=""
KEYSTORE=""
KS_ALIAS="${HUMOCO_ANDROID_KEY_ALIAS:-humoco-release}"
KEEP_DIR=""
AUTO_PUBLISH=1
FORCE_IPV4=1
MAX_JOBS=6
TAG=""

usage() {
    cat <<'EOF'
Usage: publish-release.sh [tag] [options]

Arguments:
  [tag]                    GitHub release tag (default: v<version> from package.json)

Options:
  --repo <owner/name>      GitHub repository (default: Human-Money-Project/human-money-app)
  --keys-dir <dir>         Directory holding private release keys (default: $HUMOCO_KEYS_DIR or ~/humoco-keys)
  --manifest-key <path>    Encrypted Ed25519 manifest key JSON (default: <keys-dir>/release-v1.key.json)
  --keystore <path>        Android release keystore (default: <keys-dir>/humoco-release.keystore)
  --ks-alias <alias>       Android keystore key alias (default: $HUMOCO_ANDROID_KEY_ALIAS or humoco-release)
  --keep-dir <dir>         Keep downloaded and signed artifacts in <dir> instead of deleting temp dir
  --jobs <n>               Max parallel asset downloads (default: 6)
  --no-ipv4                Do not force IPv4 (curl -4) during asset downloads
  --no-publish             Keep the release as a signed draft instead of publishing automatically
  -h, --help               Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --repo)
            REPO="${2:-}"
            shift 2
            ;;
        --keys-dir)
            KEYS_DIR="${2:-}"
            shift 2
            ;;
        --manifest-key)
            MANIFEST_KEY="${2:-}"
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
        --keep-dir)
            KEEP_DIR="${2:-}"
            shift 2
            ;;
        --jobs)
            MAX_JOBS="${2:-}"
            if ! [[ "$MAX_JOBS" =~ ^[1-9][0-9]*$ ]]; then
                echo "ERROR: --jobs must be a positive integer, got '${MAX_JOBS}'." >&2
                exit 1
            fi
            shift 2
            ;;
        --no-ipv4)
            FORCE_IPV4=0
            shift
            ;;
        --no-publish)
            AUTO_PUBLISH=0
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        --*)
            echo "ERROR: Unknown option: $1" >&2
            usage >&2
            exit 1
            ;;
        *)
            if [[ -n "$TAG" ]]; then
                echo "ERROR: Unexpected positional argument: $1" >&2
                usage >&2
                exit 1
            fi
            TAG="$1"
            shift
            ;;
    esac
done

if [[ -z "$MANIFEST_KEY" ]]; then
    MANIFEST_KEY="${KEYS_DIR}/release-v1.key.json"
fi
if [[ -z "$KEYSTORE" ]]; then
    KEYSTORE="${KEYS_DIR}/humoco-release.keystore"
fi

# Pre-flight checks.
for cmd in gh node; do
    if ! command -v "$cmd" >/dev/null 2>&1; then
        echo "ERROR: Required command '${cmd}' not found in PATH." >&2
        exit 1
    fi
done

if [[ -z "$TAG" ]]; then
    VERSION="$(node -p "require('${APP_DIR}/package.json').version")"
    TAG="v${VERSION}"
fi

if ! gh auth status >/dev/null 2>&1; then
    echo "ERROR: Not authenticated with GitHub CLI. Run 'gh auth login' first." >&2
    exit 1
fi

if [[ ! -f "$MANIFEST_KEY" ]]; then
    echo "ERROR: Manifest key file not found: ${MANIFEST_KEY}" >&2
    exit 1
fi

RELEASE_JSON="$(gh release view "$TAG" --repo "$REPO" --json isDraft,assets 2>/dev/null || true)"
if [[ -z "$RELEASE_JSON" ]]; then
    echo "ERROR: Draft release '${TAG}' not found in '${REPO}'." >&2
    exit 1
fi

IS_DRAFT="$(printf '%s' "$RELEASE_JSON" | node -e "
  const fs = require('node:fs');
  const data = JSON.parse(fs.readFileSync(0, 'utf8'));
  console.log(String(data.isDraft));
")"
if [[ "$IS_DRAFT" != "true" ]]; then
    if [[ "$IS_DRAFT" == "false" ]]; then
        echo "ERROR: Release '${TAG}' in '${REPO}' is already published (not a draft)." >&2
    else
        echo "ERROR: Draft release '${TAG}' not found in '${REPO}'." >&2
    fi
    exit 1
fi

mapfile -t ASSET_ROWS < <(printf '%s' "$RELEASE_JSON" | node -e "
  const fs = require('node:fs');
  const data = JSON.parse(fs.readFileSync(0, 'utf8'));
  for (const a of (data.assets || [])) {
    const name = String(a.name || '');
    const size = Number.isFinite(a.size) ? a.size : 0;
    const apiUrl = String(a.apiUrl || '');
    if (name) console.log(name + '\t' + size + '\t' + apiUrl);
  }
")

TOTAL_ASSETS="${#ASSET_ROWS[@]}"
if [[ "$TOTAL_ASSETS" -eq 0 ]]; then
    echo "ERROR: Draft release '${TAG}' contains no downloadable assets." >&2
    exit 1
fi

TOTAL_BYTES=0
for row in "${ASSET_ROWS[@]}"; do
    IFS=$'\t' read -r _row_name row_size _row_url <<< "$row"
    if [[ "$row_size" =~ ^[0-9]+$ ]]; then
        TOTAL_BYTES=$((TOTAL_BYTES + row_size))
    fi
done
TOTAL_MB="$(node -e "console.log((Number(process.argv[1]) / (1024 * 1024)).toFixed(1))" "$TOTAL_BYTES")"

UNSIGNED_ASSET_LIST="$(printf '%s' "$RELEASE_JSON" | node -e "
  const fs = require('node:fs');
  const data = JSON.parse(fs.readFileSync(0, 'utf8'));
  const names = (data.assets || []).map((a) => a.name).filter((n) => n.endsWith('-unsigned.apk'));
  for (const name of names) console.log(name);
")"

HAS_UNSIGNED_APK=0
UNSIGNED_ASSET_COUNT=0
UNSIGNED_APK_NAME=""
if [[ -n "$UNSIGNED_ASSET_LIST" ]]; then
    UNSIGNED_ASSET_COUNT="$(printf '%s\n' "$UNSIGNED_ASSET_LIST" | wc -l | tr -d '[:space:]')"
    if [[ "$UNSIGNED_ASSET_COUNT" -gt 1 ]]; then
        echo "ERROR: Expected at most one *-unsigned.apk asset in '${TAG}', found ${UNSIGNED_ASSET_COUNT}:" >&2
        printf '  %s\n' $UNSIGNED_ASSET_LIST >&2
        exit 1
    fi
    HAS_UNSIGNED_APK=1
    UNSIGNED_APK_NAME="$UNSIGNED_ASSET_LIST"
    if [[ ! -f "$KEYSTORE" ]]; then
        echo "ERROR: Draft '${TAG}' contains '${UNSIGNED_APK_NAME}', but Android keystore not found at: ${KEYSTORE}" >&2
        exit 1
    fi
fi

WORK_DIR=""
REMOVE_WORK_DIR=0
DOWNLOAD_PIDS=()

cleanup() {
    if [[ "${#DOWNLOAD_PIDS[@]}" -gt 0 ]]; then
        kill "${DOWNLOAD_PIDS[@]}" 2>/dev/null || true
    fi
    unset GH_AUTH_TOKEN HUMOCO_RELEASE_KEY_PASSPHRASE HUMOCO_ANDROID_KEYSTORE_PASSWORD HUMOCO_ANDROID_KEY_PASSWORD
    if [[ "$REMOVE_WORK_DIR" -eq 1 && -n "$WORK_DIR" && -d "$WORK_DIR" ]]; then
        rm -rf "$WORK_DIR"
    fi
}
trap cleanup EXIT

echo "==> 1/5 Passwörter eingeben und sofort prüfen (danach läuft alles automatisch)..."
if [[ -z "${HUMOCO_RELEASE_KEY_PASSPHRASE:-}" ]]; then
    read -r -s -p "Manifest-Passwort (release-v1): " HUMOCO_RELEASE_KEY_PASSPHRASE
    echo
    export HUMOCO_RELEASE_KEY_PASSPHRASE
fi

if ! node --input-type=module -e "
  import fs from 'node:fs';
  import { pathToFileURL } from 'node:url';
  const { decryptPrivateKey } = await import(pathToFileURL(process.argv[2]).href);
  const keyData = JSON.parse(fs.readFileSync(process.argv[3], 'utf8'));
  decryptPrivateKey(keyData, process.env.HUMOCO_RELEASE_KEY_PASSPHRASE || '');
" -- check "${SCRIPT_DIR}/release-manifest.mjs" "$MANIFEST_KEY" >/dev/null 2>&1; then
    echo "FEHLER: Falsches Manifest-Passwort oder unlesbare Schlüsseldatei: ${MANIFEST_KEY}" >&2
    exit 1
fi

if [[ "$HAS_UNSIGNED_APK" -eq 1 ]]; then
    if [[ -z "${HUMOCO_ANDROID_KEYSTORE_PASSWORD:-}" ]]; then
        read -r -s -p "Android-Keystore-Passwort: " HUMOCO_ANDROID_KEYSTORE_PASSWORD
        echo
        export HUMOCO_ANDROID_KEYSTORE_PASSWORD
    fi
    if [[ -z "${HUMOCO_ANDROID_KEY_PASSWORD:-}" ]]; then
        read -r -s -p "Android-Key-Passwort (Enter = gleich): " HUMOCO_ANDROID_KEY_PASSWORD
        echo
        HUMOCO_ANDROID_KEY_PASSWORD="${HUMOCO_ANDROID_KEY_PASSWORD:-$HUMOCO_ANDROID_KEYSTORE_PASSWORD}"
        export HUMOCO_ANDROID_KEY_PASSWORD
    fi
    if command -v keytool >/dev/null 2>&1; then
        if ! keytool -list -keystore "$KEYSTORE" -alias "$KS_ALIAS" -storepass:env HUMOCO_ANDROID_KEYSTORE_PASSWORD >/dev/null 2>&1; then
            echo "FEHLER: Falsches Android-Keystore-Passwort oder unbekannter Alias '${KS_ALIAS}' in ${KEYSTORE}" >&2
            exit 1
        fi
    fi
fi

if [[ -n "$KEEP_DIR" ]]; then
    mkdir -p "$KEEP_DIR"
    WORK_DIR="$KEEP_DIR"
else
    WORK_DIR="$(mktemp -d -t humoco-release-XXXXXX)"
    REMOVE_WORK_DIR=1
fi

format_size() {
    local bytes="$1"
    if [[ "$bytes" -ge 1048576 ]]; then
        node -e "console.log((Number(process.argv[1]) / (1024 * 1024)).toFixed(1) + ' MB')" "$bytes"
    elif [[ "$bytes" -ge 1024 ]]; then
        node -e "console.log((Number(process.argv[1]) / 1024).toFixed(1) + ' KB')" "$bytes"
    else
        printf '%s B' "$bytes"
    fi
}

download_asset() {
    local name="$1"
    local expected_size="$2"
    local api_url="$3"
    local out="${WORK_DIR}/${name}"

    if command -v curl >/dev/null 2>&1 && [[ -n "$api_url" && -n "${GH_AUTH_TOKEN:-}" ]]; then
        local curl_opts=(-fsSL --retry 3 --retry-delay 2)
        if [[ "$FORCE_IPV4" -eq 1 ]]; then
            curl_opts+=(-4)
        fi
        # Pass Authorization header via stdin so the token never appears in process argv.
        printf 'header = "Authorization: Bearer %s"\nheader = "Accept: application/octet-stream"\nheader = "X-GitHub-Api-Version: 2022-11-28"\n' "$GH_AUTH_TOKEN" \
            | curl "${curl_opts[@]}" --config - -o "$out" "$api_url"
    else
        gh release download "$TAG" --repo "$REPO" --dir "$WORK_DIR" --clobber -p "$name"
    fi

    if [[ ! -f "$out" ]]; then
        echo "ERROR: Downloaded asset missing: ${name}" >&2
        return 1
    fi

    local actual_size
    actual_size="$(wc -c < "$out" | tr -d '[:space:]')"
    if [[ "$expected_size" =~ ^[0-9]+$ && "$expected_size" -gt 0 && "$actual_size" -ne "$expected_size" ]]; then
        echo "ERROR: Size mismatch for '${name}' (expected ${expected_size} B, got ${actual_size} B)." >&2
        return 1
    fi

    echo "  ✓ ${name} ($(format_size "$actual_size"))"
}

DOWNLOAD_MODE="gh"
if command -v curl >/dev/null 2>&1; then
    if [[ "$FORCE_IPV4" -eq 1 ]]; then
        DOWNLOAD_MODE="curl -4"
    else
        DOWNLOAD_MODE="curl"
    fi
fi

echo "==> 2/5 Lade ${TOTAL_ASSETS} Draft-Assets (${TOTAL_MB} MB) parallel für ${TAG} (${DOWNLOAD_MODE}, bis ${MAX_JOBS} gleichzeitig)..."
GH_AUTH_TOKEN="$(gh auth token 2>/dev/null || true)"
export GH_AUTH_TOKEN

RUNNING=0
for row in "${ASSET_ROWS[@]}"; do
    IFS=$'\t' read -r asset_name asset_size asset_url <<< "$row"
    download_asset "$asset_name" "$asset_size" "$asset_url" &
    DOWNLOAD_PIDS+=("$!")
    RUNNING=$((RUNNING + 1))
    if [[ "$RUNNING" -ge "$MAX_JOBS" ]]; then
        wait -n || true
        RUNNING=$((RUNNING - 1))
    fi
done

DOWNLOAD_FAILED=0
for pid in "${DOWNLOAD_PIDS[@]}"; do
    if ! wait "$pid"; then
        DOWNLOAD_FAILED=1
    fi
done
DOWNLOAD_PIDS=()
unset GH_AUTH_TOKEN

if [[ "$DOWNLOAD_FAILED" -ne 0 ]]; then
    echo "ERROR: One or more asset downloads failed." >&2
    exit 1
fi

shopt -s nullglob
UNSIGNED_APKS=("${WORK_DIR}"/*-unsigned.apk)
shopt -u nullglob

SIGNED_APK_PATH=""
if [[ "$HAS_UNSIGNED_APK" -eq 1 ]]; then
    if [[ "${#UNSIGNED_APKS[@]}" -ne 1 || "$(basename "${UNSIGNED_APKS[0]}")" != "$UNSIGNED_APK_NAME" ]]; then
        echo "ERROR: Downloaded *-unsigned.apk mismatch (expected '${UNSIGNED_APK_NAME}', found ${#UNSIGNED_APKS[@]})." >&2
        exit 1
    fi
    SIGNED_APK_PATH="${UNSIGNED_APKS[0]%-unsigned.apk}.apk"
elif [[ "${#UNSIGNED_APKS[@]}" -ne 0 ]]; then
    echo "ERROR: Unexpected *-unsigned.apk appeared after download: ${UNSIGNED_APKS[0]}" >&2
    exit 1
fi

echo "==> 3/5 Signiere lokal via sign-release-offline.sh..."
SIGN_ARGS=(
    --artifacts-dir "$WORK_DIR"
    --manifest-key "$MANIFEST_KEY"
)
if [[ "$HAS_UNSIGNED_APK" -eq 1 ]]; then
    SIGN_ARGS+=(
        --keystore "$KEYSTORE"
        --ks-alias "$KS_ALIAS"
    )
fi
bash "${SCRIPT_DIR}/sign-release-offline.sh" "${SIGN_ARGS[@]}"

echo "==> 4/5 Lade signierte Dateien hoch und räume alte Draft-Dateien weg..."
UPLOAD_FILES=(
    "${WORK_DIR}/humoco-release-manifest.json"
    "${WORK_DIR}/SHA256SUMS.txt"
)
if [[ "$HAS_UNSIGNED_APK" -eq 1 ]]; then
    UPLOAD_FILES=("$SIGNED_APK_PATH" "${UPLOAD_FILES[@]}")
fi
gh release upload "$TAG" "${UPLOAD_FILES[@]}" --repo "$REPO" --clobber

if gh release delete-asset "$TAG" "humoco-release-manifest.draft.json" --repo "$REPO" --yes >/dev/null 2>&1; then
    echo "  Entfernt: humoco-release-manifest.draft.json"
fi
if [[ "$HAS_UNSIGNED_APK" -eq 1 && -n "$UNSIGNED_APK_NAME" ]]; then
    if gh release delete-asset "$TAG" "$UNSIGNED_APK_NAME" --repo "$REPO" --yes >/dev/null 2>&1; then
        echo "  Entfernt: ${UNSIGNED_APK_NAME}"
    fi
fi

echo ""
if [[ "$AUTO_PUBLISH" -eq 1 ]]; then
    echo "==> 5/5 Veröffentliche Release ${TAG} auf GitHub..."
    gh release edit "$TAG" --draft=false --repo "$REPO"
    echo "Release ${TAG} ist jetzt LIVE: https://github.com/${REPO}/releases/tag/${TAG}"
else
    echo "==> 5/5 Fertig signiert und hochgeladen (--no-publish gesetzt)."
    echo "  Release-Übersicht (Draft): https://github.com/${REPO}/releases"
fi
if [[ "$REMOVE_WORK_DIR" -eq 0 ]]; then
    echo "  Lokale Dateien behalten in: ${WORK_DIR}"
fi
