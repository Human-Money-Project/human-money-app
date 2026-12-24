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
POSTBOX_REPO="Human-Money-Project/human-money-postbox"
KEYS_DIR="${HUMOCO_KEYS_DIR:-$HOME/humoco-keys}"
MANIFEST_KEY=""
KEYSTORE=""
KS_ALIAS="${HUMOCO_ANDROID_KEY_ALIAS:-humoco-release}"
SYNC_PHP_ZIP_SHA256=""
SYNC_PHP_ZIP=""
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
  --postbox-repo <o/r>     Postbox GitHub repository for sync.php_zip_sha256 lookup (default: Human-Money-Project/human-money-postbox)
  --sync-php-zip-sha256 <hex> Override sync.php_zip_sha256 explicitly (64 hex chars)
  --sync-php-zip <path>    Override sync.php_zip_sha256 by hashing this local PHP zip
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
        --postbox-repo)
            POSTBOX_REPO="${2:-}"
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

RELEASE_JSON="$(gh release view "$TAG" --repo "$REPO" --json isDraft,targetCommitish,assets 2>/dev/null || true)"
if [[ -z "$RELEASE_JSON" ]]; then
    echo "ERROR: Draft release '${TAG}' not found in '${REPO}'." >&2
    exit 1
fi

IS_DRAFT="$(printf '%s' "$RELEASE_JSON" | node -e "
  const fs = require('node:fs');
  const data = JSON.parse(fs.readFileSync(0, 'utf8'));
  console.log(String(data.isDraft));
")"
TARGET_COMMITISH="$(printf '%s' "$RELEASE_JSON" | node -e "
  const fs = require('node:fs');
  const data = JSON.parse(fs.readFileSync(0, 'utf8'));
  console.log(String(data.targetCommitish || '').trim());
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

MISSING_PROVENANCE="$(printf '%s' "$RELEASE_JSON" | node -e "
  const fs = require('node:fs');
  const data = JSON.parse(fs.readFileSync(0, 'utf8'));
  const names = new Set((data.assets || []).map((a) => String(a.name || '')));
  const required = ['build-info.json', 'SHA256SUMS.ci.txt', 'humoco-release-manifest.draft.json'];
  console.log(required.filter((n) => !names.has(n)).join(', '));
")"
if [[ -n "$MISSING_PROVENANCE" ]]; then
    echo "ERROR: Draft '${TAG}' is missing required CI provenance/draft asset(s): ${MISSING_PROVENANCE}" >&2
    exit 1
fi

EXPECTED_COMMIT=""
if [[ "$TARGET_COMMITISH" =~ ^[0-9a-fA-F]{40}$ ]]; then
    EXPECTED_COMMIT="$(printf '%s' "$TARGET_COMMITISH" | tr '[:upper:]' '[:lower:]')"
fi
LOCAL_TAG_COMMIT="$(git -C "$APP_DIR" rev-parse --verify --quiet "refs/tags/${TAG}^{commit}" 2>/dev/null || true)"
if [[ -n "$LOCAL_TAG_COMMIT" && -n "$EXPECTED_COMMIT" && "${LOCAL_TAG_COMMIT,,}" != "$EXPECTED_COMMIT" ]]; then
    echo "ERROR: Local tag '${TAG}' points to ${LOCAL_TAG_COMMIT}, but GitHub draft targetCommitish is ${EXPECTED_COMMIT}." >&2
    exit 1
fi
if [[ -z "$EXPECTED_COMMIT" && "$LOCAL_TAG_COMMIT" =~ ^[0-9a-fA-F]{40}$ ]]; then
    EXPECTED_COMMIT="$(printf '%s' "$LOCAL_TAG_COMMIT" | tr '[:upper:]' '[:lower:]')"
fi

TOTAL_BYTES=0
for row in "${ASSET_ROWS[@]}"; do
    IFS=$'\t' read -r _row_name row_size _row_url <<< "$row"
    if [[ "$row_size" =~ ^[0-9]+$ ]]; then
        TOTAL_BYTES=$((TOTAL_BYTES + row_size))
    fi
done
TOTAL_MB="$(node -e "console.log((Number(process.argv[1]) / (1024 * 1024)).toFixed(1))" "$TOTAL_BYTES")"

mapfile -t UNSIGNED_APK_NAMES < <(printf '%s' "$RELEASE_JSON" | node -e "
  const fs = require('node:fs');
  const data = JSON.parse(fs.readFileSync(0, 'utf8'));
  const names = (data.assets || []).map((a) => a.name).filter((n) => n.endsWith('-unsigned.apk')).sort();
  for (const name of names) console.log(name);
")

HAS_UNSIGNED_APK=0
if [[ "${#UNSIGNED_APK_NAMES[@]}" -gt 0 ]]; then
    HAS_UNSIGNED_APK=1
    if [[ ! -f "$KEYSTORE" ]]; then
        echo "ERROR: Draft '${TAG}' contains unsigned APK(s) (${UNSIGNED_APK_NAMES[*]}), but Android keystore not found at: ${KEYSTORE}" >&2
        exit 1
    fi
fi

WORK_DIR=""
POSTBOX_TMP_DIR=""
REMOVE_WORK_DIR=0
DOWNLOAD_PIDS=()

cleanup() {
    if [[ "${#DOWNLOAD_PIDS[@]}" -gt 0 ]]; then
        kill "${DOWNLOAD_PIDS[@]}" 2>/dev/null || true
    fi
    unset GH_AUTH_TOKEN HUMOCO_RELEASE_KEY_PASSPHRASE HUMOCO_ANDROID_KEYSTORE_PASSWORD HUMOCO_ANDROID_KEY_PASSWORD
    if [[ -n "$POSTBOX_TMP_DIR" && -d "$POSTBOX_TMP_DIR" ]]; then
        rm -rf "$POSTBOX_TMP_DIR"
    fi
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

SIGNED_APK_PATHS=()
if [[ "$HAS_UNSIGNED_APK" -eq 1 ]]; then
    if [[ "${#UNSIGNED_APKS[@]}" -ne "${#UNSIGNED_APK_NAMES[@]}" ]]; then
        echo "ERROR: Downloaded *-unsigned.apk count mismatch (expected ${#UNSIGNED_APK_NAMES[@]}, found ${#UNSIGNED_APKS[@]})." >&2
        exit 1
    fi
    for expected_name in "${UNSIGNED_APK_NAMES[@]}"; do
        if [[ ! -f "${WORK_DIR}/${expected_name}" ]]; then
            echo "ERROR: Expected downloaded unsigned APK missing: ${expected_name}" >&2
            exit 1
        fi
        SIGNED_APK_PATHS+=("${WORK_DIR}/${expected_name%-unsigned.apk}.apk")
    done
elif [[ "${#UNSIGNED_APKS[@]}" -ne 0 ]]; then
    echo "ERROR: Unexpected *-unsigned.apk appeared after download: ${UNSIGNED_APKS[0]}" >&2
    exit 1
fi

DRAFT_JSON_PATH="${WORK_DIR}/humoco-release-manifest.draft.json"
RESOLVED_SYNC_SHA="${SYNC_PHP_ZIP_SHA256}"
DRAFT_SYNC_INFO="$(node -e "
  const fs = require('node:fs');
  const p = JSON.parse(fs.readFileSync(process.argv[1], 'utf8'));
  const ver = String(p.sync?.latest_version || '').trim();
  const sha = String(p.sync?.php_zip_sha256 || '').trim().toLowerCase();
  console.log(ver + '\t' + sha);
" "$DRAFT_JSON_PATH")"
IFS=$'\t' read -r SYNC_VERSION DRAFT_SYNC_SHA <<< "$DRAFT_SYNC_INFO"

if [[ -z "$RESOLVED_SYNC_SHA" && -n "$SYNC_PHP_ZIP" ]]; then
    if [[ ! -f "$SYNC_PHP_ZIP" ]]; then
        echo "ERROR: --sync-php-zip file not found: ${SYNC_PHP_ZIP}" >&2
        exit 1
    fi
    RESOLVED_SYNC_SHA="$(node -e "
      const fs = require('node:fs');
      const crypto = require('node:crypto');
      console.log(crypto.createHash('sha256').update(fs.readFileSync(process.argv[1])).digest('hex'));
    " "$SYNC_PHP_ZIP")"
fi

if [[ -z "$RESOLVED_SYNC_SHA" && "$DRAFT_SYNC_SHA" =~ ^[0-9a-f]{64}$ && ! "$DRAFT_SYNC_SHA" =~ ^0+$ ]]; then
    RESOLVED_SYNC_SHA="$DRAFT_SYNC_SHA"
fi

if [[ -z "$RESOLVED_SYNC_SHA" && -n "$SYNC_VERSION" ]]; then
    POSTBOX_TAG="v${SYNC_VERSION}"
    POSTBOX_RELEASE_JSON="$(gh release view "$POSTBOX_TAG" --repo "$POSTBOX_REPO" --json isDraft,assets 2>/dev/null || true)"
    if [[ -n "$POSTBOX_RELEASE_JSON" ]]; then
        read -r POSTBOX_IS_DRAFT POSTBOX_ASSET_SHA POSTBOX_HAS_ZIP < <(printf '%s' "$POSTBOX_RELEASE_JSON" | node -e "
          const fs = require('node:fs');
          const data = JSON.parse(fs.readFileSync(0, 'utf8'));
          const asset = (data.assets || []).find((a) => a.name === 'human-money-postbox-php.zip');
          const rawDigest = asset && asset.digest ? String(asset.digest).replace(/^sha256:/i, '').toLowerCase() : '';
          const valid = /^[0-9a-f]{64}$/.test(rawDigest) && !/^0+$/.test(rawDigest) ? rawDigest : '';
          console.log(String(data.isDraft) + ' ' + (valid || '-') + ' ' + (asset ? '1' : '0'));
        ")
        if [[ "$POSTBOX_ASSET_SHA" != "-" ]]; then
            RESOLVED_SYNC_SHA="$POSTBOX_ASSET_SHA"
            echo "  Postbox PHP-ZIP SHA-256 aus ${POSTBOX_REPO}@${POSTBOX_TAG} übernommen."
        elif [[ "$POSTBOX_HAS_ZIP" == "1" ]]; then
            POSTBOX_TMP_DIR="$(mktemp -d -t humoco-postbox-zip-XXXXXX)"
            gh release download "$POSTBOX_TAG" --repo "$POSTBOX_REPO" --dir "$POSTBOX_TMP_DIR" --clobber -p "human-money-postbox-php.zip"
            RESOLVED_SYNC_SHA="$(node -e "
              const fs = require('node:fs');
              const crypto = require('node:crypto');
              console.log(crypto.createHash('sha256').update(fs.readFileSync(process.argv[1])).digest('hex'));
            " "${POSTBOX_TMP_DIR}/human-money-postbox-php.zip")"
            echo "  Postbox PHP-ZIP aus ${POSTBOX_REPO}@${POSTBOX_TAG} heruntergeladen und gehasht."
        fi
        if [[ "$POSTBOX_IS_DRAFT" == "true" ]]; then
            echo "  Hinweis: ${POSTBOX_REPO} ${POSTBOX_TAG} ist noch ein Entwurf – bitte ebenfalls veröffentlichen, damit die Download-URL erreichbar ist."
        fi
    fi

    if [[ -z "$RESOLVED_SYNC_SHA" ]]; then
        SIBLING_POSTBOX="${APP_DIR}/../human-money-postbox"
        if [[ -f "${SIBLING_POSTBOX}/scripts/build-php-release.sh" && -f "${SIBLING_POSTBOX}/php/sync.php" ]]; then
            LOCAL_POSTBOX_VER="$(sed -n "s/^define('HUMOCO_SYNC_SERVER_VERSION', '\([^']*\)');/\1/p" "${SIBLING_POSTBOX}/php/sync.php" | head -n 1)"
            if [[ "$LOCAL_POSTBOX_VER" == "$SYNC_VERSION" ]]; then
                POSTBOX_TMP_DIR="$(mktemp -d -t humoco-postbox-zip-XXXXXX)"
                bash "${SIBLING_POSTBOX}/scripts/build-php-release.sh" "${POSTBOX_TMP_DIR}/human-money-postbox-php.zip" >/dev/null
                RESOLVED_SYNC_SHA="$(node -e "
                  const fs = require('node:fs');
                  const crypto = require('node:crypto');
                  console.log(crypto.createHash('sha256').update(fs.readFileSync(process.argv[1])).digest('hex'));
                " "${POSTBOX_TMP_DIR}/human-money-postbox-php.zip")"
                echo "  Postbox PHP-ZIP lokal aus ${SIBLING_POSTBOX} (${SYNC_VERSION}) gebaut und gehasht."
                echo "  Hinweis: human-money-postbox ${POSTBOX_TAG} noch auf GitHub veröffentlichen, damit die Download-URL im Manifest erreichbar ist."
            else
                echo "  Warnung: Lokales human-money-postbox hat Version '${LOCAL_POSTBOX_VER}', erwartet wird '${SYNC_VERSION}'." >&2
            fi
        fi
    fi
fi

if [[ -z "$RESOLVED_SYNC_SHA" ]]; then
    echo "ERROR: Konnte sync.php_zip_sha256 für human-money-postbox v${SYNC_VERSION:-?} nicht automatisch ermitteln." >&2
    echo "  Möglichkeiten:" >&2
    echo "    1. Release v${SYNC_VERSION:-?} in ${POSTBOX_REPO} auf GitHub erstellen/bauen lassen" >&2
    echo "    2. Lokales Repo ../human-money-postbox auf Version ${SYNC_VERSION:-?} auschecken" >&2
    echo "    3. Explizit --sync-php-zip-sha256 <64-hex> oder --sync-php-zip <pfad> übergeben" >&2
    exit 1
fi

echo "==> 3/5 Prüfe CI-Herkunft und signiere lokal via sign-release-offline.sh..."
SIGN_ARGS=(
    --artifacts-dir "$WORK_DIR"
    --manifest-key "$MANIFEST_KEY"
    --sync-php-zip-sha256 "$RESOLVED_SYNC_SHA"
    --expected-tag "$TAG"
)
if [[ -n "$EXPECTED_COMMIT" ]]; then
    SIGN_ARGS+=(--expected-commit "$EXPECTED_COMMIT")
fi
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
    UPLOAD_FILES=("${SIGNED_APK_PATHS[@]}" "${UPLOAD_FILES[@]}")
fi
gh release upload "$TAG" "${UPLOAD_FILES[@]}" --repo "$REPO" --clobber

if gh release delete-asset "$TAG" "humoco-release-manifest.draft.json" --repo "$REPO" --yes >/dev/null 2>&1; then
    echo "  Entfernt: humoco-release-manifest.draft.json"
fi
if [[ "$HAS_UNSIGNED_APK" -eq 1 ]]; then
    for unsigned_name in "${UNSIGNED_APK_NAMES[@]}"; do
        if gh release delete-asset "$TAG" "$unsigned_name" --repo "$REPO" --yes >/dev/null 2>&1; then
            echo "  Entfernt: ${unsigned_name}"
        fi
    done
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
