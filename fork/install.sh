#!/usr/bin/env sh
# rtk FORK installer - https://github.com/cnnnr/rtk
# Usage: curl -fsSL https://raw.githubusercontent.com/cnnnr/rtk/refs/heads/develop/fork/install.sh | sh
#
# Installs the fork build from the rolling `fork-latest` release, then writes the fork pipeline
# (path-fold) into rtk's config directory and registers the Claude Code hooks with `rtk init`.
# RTK_SKIP_SETUP=1 installs the binary only. RTK_VERSION=<tag> pins another release.

set -e

REPO="cnnnr/rtk"
BINARY_NAME="rtk"
ASSET_PREFIX="rtk"
INSTALL_DIR="${RTK_INSTALL_DIR:-$HOME/.local/bin}"

# Colors
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
NC='\033[0m' # No Color

info() {
    printf "${GREEN}[INFO]${NC} %s\n" "$1"
}

warn() {
    printf "${YELLOW}[WARN]${NC} %s\n" "$1"
}

error() {
    printf "${RED}[ERROR]${NC} %s\n" "$1"
    exit 1
}

# Detect OS
detect_os() {
    case "$(uname -s)" in
        Linux*)               OS="linux";;
        Darwin*)              OS="darwin";;
        CYGWIN*|MINGW*|MSYS*) OS="windows";;
        *)                    error "Unsupported operating system: $(uname -s)";;
    esac
}

# Detect architecture
detect_arch() {
    case "$(uname -m)" in
        x86_64|amd64)  ARCH="x86_64";;
        arm64|aarch64) ARCH="aarch64";;
        *)             error "Unsupported architecture: $(uname -m)";;
    esac
}

# Get latest release version
# Primary: parse the 302 redirect on /releases/latest (no API call, no rate limit).
# Fallback: the GitHub REST API (subject to 60 req/hour anonymous limit).
get_latest_version() {
    # Try the web redirect first — does not count against the API rate limit.
    VERSION=$(curl -sI "https://github.com/${REPO}/releases/latest" \
        | grep -i '^location:' \
        | sed -E 's|.*/tag/([^[:space:]]+).*|\1|' \
        | tr -d '\r')

    # Fallback to the REST API if the redirect didn't yield a tag.
    if [ -z "$VERSION" ]; then
        warn "Redirect lookup failed, falling back to GitHub API..."
        VERSION=$(curl -fsSL "https://api.github.com/repos/${REPO}/releases/latest" \
            | grep '"tag_name":' \
            | sed -E 's/.*"([^"]+)".*/\1/')
    fi

    if [ -z "$VERSION" ]; then
        error "Failed to get latest version (GitHub API may be rate-limited; set RTK_VERSION=vX.Y.Z to pin)"
    fi
}

# Build target triple
get_target() {
    FALLBACK_TARGET=""
    case "$OS" in
        linux)
            case "$ARCH" in
                x86_64)  TARGET="x86_64-unknown-linux-musl";;
                aarch64) TARGET="aarch64-unknown-linux-musl"; FALLBACK_TARGET="aarch64-unknown-linux-gnu";;
            esac
            ;;
        darwin)
            TARGET="${ARCH}-apple-darwin"
            ;;
        windows)
            case "$ARCH" in
                x86_64) TARGET="x86_64-pc-windows-msvc";;
                *)      error "Unsupported architecture for Windows: $ARCH";;
            esac
            ;;
    esac

    # Windows releases ship as .zip with an .exe binary
    if [ "$OS" = "windows" ]; then
        ARCHIVE_EXT="zip"
        BINARY_FILE="${BINARY_NAME}.exe"
    else
        ARCHIVE_EXT="tar.gz"
        BINARY_FILE="${BINARY_NAME}"
    fi
}

# Download and install
install() {
    info "Detected: $OS $ARCH"
    info "Version: $VERSION"

    CHECKSUMS_URL="https://github.com/${REPO}/releases/download/${VERSION}/checksums.txt"
    TEMP_DIR=$(mktemp -d)
    ARCHIVE="${TEMP_DIR}/${BINARY_NAME}.${ARCHIVE_EXT}"
    CHECKSUMS="${TEMP_DIR}/checksums.txt"

    info "Downloading checksums..."
    if ! curl -fsSL "$CHECKSUMS_URL" -o "$CHECKSUMS"; then
        error "Failed to download checksums.txt — refusing to install unverified binary (set RTK_SKIP_CHECKSUM=1 to bypass at your own risk)"
    fi

    if [ -n "$FALLBACK_TARGET" ] && ! grep -q "[[:space:]]${ASSET_PREFIX}-${TARGET}.${ARCHIVE_EXT}\$" "$CHECKSUMS"; then
        warn "${VERSION} has no ${ASSET_PREFIX}-${TARGET}.${ARCHIVE_EXT}, falling back to ${FALLBACK_TARGET}"
        TARGET="$FALLBACK_TARGET"
    fi
    info "Target: $TARGET"
    ASSET_NAME="${ASSET_PREFIX}-${TARGET}.${ARCHIVE_EXT}"
    DOWNLOAD_URL="https://github.com/${REPO}/releases/download/${VERSION}/${ASSET_NAME}"

    info "Downloading from: $DOWNLOAD_URL"
    if ! curl -fsSL "$DOWNLOAD_URL" -o "$ARCHIVE"; then
        error "Failed to download binary"
    fi

    if [ "${RTK_SKIP_CHECKSUM:-0}" = "1" ]; then
        warn "RTK_SKIP_CHECKSUM=1 set — SKIPPING checksum verification (NOT RECOMMENDED)"
    else
        info "Verifying SHA-256 checksum..."
        EXPECTED=$(grep "[[:space:]]${ASSET_NAME}\$" "$CHECKSUMS" | awk '{print $1}')
        if [ -z "$EXPECTED" ]; then
            error "checksum for ${ASSET_NAME} not found in checksums.txt — refusing to install"
        fi
        # sha256sum (Linux GNU) vs shasum -a 256 (macOS) — prefer whichever is available.
        if command -v sha256sum >/dev/null 2>&1; then
            ACTUAL=$(sha256sum "$ARCHIVE" | awk '{print $1}')
        elif command -v shasum >/dev/null 2>&1; then
            ACTUAL=$(shasum -a 256 "$ARCHIVE" | awk '{print $1}')
        else
            error "Neither sha256sum nor shasum available — cannot verify checksum"
        fi
        if [ "$EXPECTED" != "$ACTUAL" ]; then
            error "checksum mismatch! expected=${EXPECTED} actual=${ACTUAL} — refusing to install"
        fi
        info "Checksum verified."
    fi

    info "Verifying archive contents..."

    LIST_CMD="tar -tzf"
    if [ "$ARCHIVE_EXT" = "zip" ]; then
        command -v unzip >/dev/null 2>&1 || error "unzip is required to install on Windows but was not found"
        LIST_CMD="unzip -Z1"
    fi

    # Verify archive contents before extraction (CWE-22 path traversal).
    # Reject any entry with an absolute path or a ".." component.
    if $LIST_CMD "$ARCHIVE" | grep -qE '^/|(^|/)\.\.(/|$)'; then
        error "Archive contains unsafe paths (absolute or directory traversal) — refusing to extract"
    fi

    info "Extracting..."
    if [ "$ARCHIVE_EXT" = "zip" ]; then
        unzip -q "$ARCHIVE" -d "$TEMP_DIR"
    else
        tar -xzf "$ARCHIVE" -C "$TEMP_DIR"
    fi

    mkdir -p "$INSTALL_DIR"
    mv "${TEMP_DIR}/${BINARY_FILE}" "${INSTALL_DIR}/"

    chmod +x "${INSTALL_DIR}/${BINARY_FILE}"

    # Cleanup
    rm -rf "$TEMP_DIR"

    info "Successfully installed ${BINARY_NAME} to ${INSTALL_DIR}/${BINARY_FILE}"
}

# Verify installation
verify() {
    INSTALLED_BIN="${INSTALL_DIR}/${BINARY_FILE}"
    if [ -x "$INSTALLED_BIN" ]; then
        "$INSTALLED_BIN" --version >/dev/null || error "${INSTALLED_BIN} was installed but does not run on this system (see the error above)"
        info "Verification: $("$INSTALLED_BIN" --version)"
    else
        error "Binary not found at expected location: $INSTALLED_BIN"
    fi
    if ! command -v "$BINARY_NAME" >/dev/null 2>&1; then
        warn "Binary installed but not in PATH. Add to your shell profile:"
        warn "  export PATH=\"\$HOME/.local/bin:\$PATH\""
    fi
}

PIPELINE_TOML_CONTENT='# Fork pipeline: path-fold only. Folds the directory prefix shared by a run of path-first lines
# (git ls-files, du -a, file lists, path:line<TAB>... tables) in any Bash output, including
# rtk own commands. Lossless. Does not extend rtk:posthook, so cap, dedup and the rest of the
# term chain stay off.
[pipeline]
name    = "path-fold-only"
extends = "rtk:default"

[[hook.after_tool.shell]]
name = "path-fold"
use  = ["path-fold"]
'

# Write the fork pipeline and register the hooks it needs (PreToolUse + PostToolUse).
setup_rtk() {
    if [ "${RTK_SKIP_SETUP:-0}" = "1" ]; then
        warn "RTK_SKIP_SETUP=1 set - skipping pipeline and hook setup"
        return
    fi
    BIN="${INSTALL_DIR}/${BINARY_FILE}"
    CONFIG_FILE=$("$BIN" config 2>/dev/null | sed -n 's/^Config: //p' | head -n 1 | tr -d '\r')
    [ -n "$CONFIG_FILE" ] || error "Could not find rtk's config directory ('$BIN config' printed no Config: line)"
    CONFIG_DIR=$(dirname "$CONFIG_FILE")
    mkdir -p "$CONFIG_DIR"
    PIPELINE_FILE="${CONFIG_DIR}/pipeline.toml"
    if [ -f "$PIPELINE_FILE" ] && ! grep -q 'path-fold' "$PIPELINE_FILE"; then
        warn "Existing $PIPELINE_FILE has no path-fold rule - leaving it alone."
        warn "Add the rule from fork/pipeline.toml yourself, then run: $BIN init -g --auto-patch"
        return
    fi
    printf '%s' "$PIPELINE_TOML_CONTENT" > "$PIPELINE_FILE"
    info "Wrote $PIPELINE_FILE"
    "$BIN" pipeline validate || error "The fork pipeline did not validate"
    "$BIN" init -g --auto-patch
    info "Hooks registered. Restart Claude Code to pick them up."
}

main() {
    info "Installing $ASSET_PREFIX (fork build)..."
    RTK_VERSION="${RTK_VERSION:-fork-latest}"

    detect_os
    detect_arch
    get_target
    if [ -n "$RTK_VERSION" ]; then
        VERSION="$RTK_VERSION"
        info "Using pinned version from RTK_VERSION: $VERSION"
    else
        get_latest_version
    fi
    install
    verify
    setup_rtk

    echo ""
    info "Installation complete! Run '$BINARY_NAME --help' to get started."
}

main
