#!/usr/bin/env bash
# Interactive convenience wrapper around scripts/sign-release-offline.sh.
# Downloads a GitHub Draft Release via `gh`, prompts silently for passphrases,
# signs the APK (if unsigned) and release manifest offline, uploads the signed
# assets back to the draft, removes obsolete draft/unsigned assets, and asks
# for confirmation before publishing the release live.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"

REPO="Human-Money-Project/human-money-app"
KEYS_DIR="${HUMOCO_KEYS_DIR:-$HOME/humoco-keys}"
MANIFEST_KEY=""
KEYSTORE=""
KS_ALIAS="${HUMOCO_ANDROID_KEY_ALIAS:-humoco-release}"
KEEP_DIR=""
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

IS_DRAFT="$(gh release view "$TAG" --repo "$REPO" --json isDraft --jq '.isDraft' 2>/dev/null || true)"
if [[ "$IS_DRAFT" != "true" ]]; then
    if [[ "$IS_DRAFT" == "false" ]]; then
        echo "ERROR: Release '${TAG}' in '${REPO}' is already published (not a draft)." >&2
    else
        echo "ERROR: Draft release '${TAG}' not found in '${REPO}'." >&2
    fi
    exit 1
fi

WORK_DIR=""
REMOVE_WORK_DIR=0

cleanup() {
    unset HUMOCO_RELEASE_KEY_PASSPHRASE HUMOCO_ANDROID_KEYSTORE_PASSWORD HUMOCO_ANDROID_KEY_PASSWORD
    if [[ "$REMOVE_WORK_DIR" -eq 1 && -n "$WORK_DIR" && -d "$WORK_DIR" ]]; then
        rm -rf "$WORK_DIR"
    fi
}
trap cleanup EXIT

if [[ -n "$KEEP_DIR" ]]; then
    mkdir -p "$KEEP_DIR"
    WORK_DIR="$KEEP_DIR"
else
    WORK_DIR="$(mktemp -d -t humoco-release-XXXXXX)"
    REMOVE_WORK_DIR=1
fi

echo "==> 1/5 Lade Draft-Assets für ${TAG} (${REPO})..."
gh release download "$TAG" --repo "$REPO" --dir "$WORK_DIR" --clobber

shopt -s nullglob
UNSIGNED_APKS=("${WORK_DIR}"/*-unsigned.apk)
shopt -u nullglob

HAS_UNSIGNED_APK=0
UNSIGNED_APK_NAME=""
SIGNED_APK_PATH=""

if [[ "${#UNSIGNED_APKS[@]}" -gt 1 ]]; then
    echo "ERROR: Expected at most one *-unsigned.apk, found ${#UNSIGNED_APKS[@]}:" >&2
    printf '  %s\n' "${UNSIGNED_APKS[@]}" >&2
    exit 1
elif [[ "${#UNSIGNED_APKS[@]}" -eq 1 ]]; then
    HAS_UNSIGNED_APK=1
    UNSIGNED_APK_NAME="$(basename "${UNSIGNED_APKS[0]}")"
    SIGNED_APK_PATH="${UNSIGNED_APKS[0]%-unsigned.apk}.apk"
    if [[ ! -f "$KEYSTORE" ]]; then
        echo "ERROR: Found '${UNSIGNED_APK_NAME}', but Android keystore not found at: ${KEYSTORE}" >&2
        exit 1
    fi
fi

echo "==> 2/5 Passwörter eingeben (unsichtbar, werden nicht gespeichert)..."
if [[ -z "${HUMOCO_RELEASE_KEY_PASSPHRASE:-}" ]]; then
    read -r -s -p "Manifest-Passwort (release-v1): " HUMOCO_RELEASE_KEY_PASSPHRASE
    echo
    export HUMOCO_RELEASE_KEY_PASSPHRASE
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
echo "==> 5/5 Fertig signiert und hochgeladen!"
echo "  Release-Übersicht: https://github.com/${REPO}/releases"
if [[ "$REMOVE_WORK_DIR" -eq 0 ]]; then
    echo "  Lokale Dateien behalten in: ${WORK_DIR}"
fi
echo ""
read -r -p "Release ${TAG} jetzt auf GitHub live schalten? [j/N] " CONFIRM
if [[ "$CONFIRM" =~ ^[jJyY]([aA]|[eE][sS])?$ ]]; then
    gh release edit "$TAG" --draft=false --repo "$REPO"
    echo "Release ${TAG} ist jetzt LIVE: https://github.com/${REPO}/releases/tag/${TAG}"
else
    echo "Release ${TAG} bleibt als fertiges Draft auf GitHub gespeichert."
fi
