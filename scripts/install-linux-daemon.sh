#!/usr/bin/env bash
# ZiAgent native-Linux daemon builder + installer.
#
# Compatibility contract: ONE binary for every mainstream glibc system from
# Ubuntu 22.04 (glibc 2.35) onward — Ubuntu 22.04 / 24.04 / 26.04, Debian 12+,
# Fedora 39+ all run the same artifact, because glibc only ever requires
# symbols <= the version it provides. We therefore build against the OLDEST
# baseline we intend to support (default glibc 2.35) instead of building
# per-distro. No per-release downloads: the build host needs neither a
# 24.04 nor a 26.04 system image.
#
# Build routes:
#   zigbuild (default)  cargo-zigbuild + zig, pinned --target glibc baseline.
#                       One-time tool downloads (zig ~45MB, cargo-zigbuild
#                       from crates.io), cached under ~/.local / ~/.cargo.
#   docker              Ubuntu 22.04 container (scripts/linux/Dockerfile.
#                       ubuntu22-build). Reference route for CI machines
#                       with registry access; see --docker help below.
#   native              Plain cargo build on this host. Fast, but inherits
#                       the host glibc (e.g. 2.39 on Ubuntu 24.04) and will
#                       FAIL the baseline gate for 22.04 targets. Only use
#                       when this host IS the oldest target.
#
# Every route ends with the glibc gate (scripts/linux/check-glibc-baseline.sh
# asserts max(required GLIBC) <= baseline). A binary that references e.g.
# GLIBC_2.39 (pidfd_spawnp) cannot start on 22.04 at all — verified.
#
# Usage:
#   scripts/install-linux-daemon.sh [--install] [--with-systemd]
#                                   [--copy-windows-config]
#                                   [--binary <path>] [--mode zigbuild|docker|native]
#                                   [--baseline 2.35] [--target-dir <dir>]
#   --install               copy artifact to ~/.ziagent/bin/ziagent-daemon
#                           (previous binary backed up as .bak-<timestamp>)
#   --with-systemd          also install the user service unit (needs --install)
#   --copy-windows-config   in WSL only: copy config.json + provider secrets
#                           from the Windows home when missing here (the
#                           "identical config" step; never overwrites)
#   --binary <path>         skip building, gate + optionally install <path>
#
# Environment knobs: GLIBC_BASELINE (2.35), ZIG_VERSION (0.15.1), ZIG (path),
# CARGO_TARGET_DIR, CARGO_BUILD_JOBS.
set -euo pipefail

cd "$(dirname "$0")/.."
REPO="$PWD"
BASELINE="${GLIBC_BASELINE:-2.35}"
ZIG_VERSION="${ZIG_VERSION:-0.15.1}"
MODE="zigbuild"
DO_INSTALL=0
WITH_SYSTEMD=0
COPY_WIN_CONFIG=0
BINARY=""
TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/ziagent-linux-target}"

while [ $# -gt 0 ]; do
  case "$1" in
    --install) DO_INSTALL=1 ;;
    --with-systemd) WITH_SYSTEMD=1 ;;
    --copy-windows-config) COPY_WIN_CONFIG=1 ;;
    --binary) BINARY="${2:?--binary needs a path}"; shift ;;
    --mode) MODE="${2:?--mode needs zigbuild|docker|native}"; shift ;;
    --baseline) BASELINE="${2:?--baseline needs a glibc version}"; shift ;;
    --target-dir) TARGET_DIR="${2:?--target-dir needs a path}"; shift ;;
    -h|--help) sed -n '2,40p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1 (try --help)" >&2; exit 2 ;;
  esac
  shift
done

log() { printf '[linux-daemon] %s\n' "$*" >&2; }
die() { printf '[linux-daemon] ERROR: %s\n' "$*" >&2; exit 1; }

command -v cargo >/dev/null 2>&1 || die "cargo not found; install Rust via https://rustup.rs"
mkdir -p "$TARGET_DIR"

# ---------------------------------------------------------------- zig route
find_zig() {
  if [ -n "${ZIG:-}" ] && [ -x "${ZIG:-}" ]; then echo "$ZIG"; return; fi
  if command -v zig >/dev/null 2>&1; then command -v zig; return; fi
  local d
  for d in "$HOME"/.local/zig-x86_64-linux-*/zig "$HOME"/.local/zig-linux-x86_64-*/zig; do
    [ -x "$d" ] && { echo "$d"; return; }
  done
  return 1
}

ensure_zig() {
  local z
  z="$(find_zig || true)"
  [ -n "$z" ] && { echo "$z"; return; }
  log "zig not found — downloading zig $ZIG_VERSION once into ~/.local (cached afterwards)"
  local url="https://ziglang.org/download/${ZIG_VERSION}/zig-x86_64-linux-${ZIG_VERSION}.tar.xz"
  local tarball="/tmp/zig-x86_64-linux-${ZIG_VERSION}.tar.xz"
  local i
  for i in 1 2 3 4 5; do
    curl -fL -C - -o "$tarball" "$url" && break
    log "download attempt $i failed, retrying…"; sleep 3
    [ "$i" = 5 ] && die "zig download failed; set ZIG=/path/to/zig or install zig manually"
  done
  tar -xJf "$tarball" -C "$HOME/.local"
  find_zig
}

ensure_cargo_zigbuild() {
  if command -v cargo-zigbuild >/dev/null 2>&1; then return; fi
  if [ -x "$HOME/.cargo/bin/cargo-zigbuild" ]; then return; fi
  log "cargo-zigbuild not found — installing once via cargo install"
  cargo install cargo-zigbuild --locked
}

build_zigbuild() {
  local zigbin; zigbin="$(ensure_zig)"
  [ -n "$zigbin" ] || die "zig unavailable"
  ensure_cargo_zigbuild
  export PATH="$(dirname "$zigbin"):$HOME/.cargo/bin:$PATH"
  log "zigbuild: target x86_64-unknown-linux-gnu.$BASELINE (zig: $zigbin)"
  (cd "$REPO" && CARGO_TARGET_DIR="$TARGET_DIR" \
    cargo zigbuild --target "x86_64-unknown-linux-gnu.$BASELINE" \
    --release --locked -p ziagent-server --bin ziagent-daemon)
  echo "$TARGET_DIR/x86_64-unknown-linux-gnu/release/ziagent-daemon"
}

# ------------------------------------------------------------- docker route
build_docker() {
  command -v docker >/dev/null 2>&1 || die "--mode docker needs docker on PATH"
  docker image inspect ubuntu:22.04 >/dev/null 2>&1 || \
    log "ubuntu:22.04 image not present locally — docker build will pull it (needs registry access)"
  mkdir -p "$TARGET_DIR/docker-cargo"
  log "docker: building in ubuntu:22.04 (glibc baseline $BASELINE)"
  docker build -f "$REPO/scripts/linux/Dockerfile.ubuntu22-build" \
    --build-arg http_proxy="${http_proxy:-}" --build-arg https_proxy="${https_proxy:-}" \
    -t ziagent-build:ubuntu22 "$REPO/scripts/linux" || die "docker image build failed (registry/apt access?) — see scripts/linux/Dockerfile.ubuntu22-build"
  docker run --rm --network host \
    -v "$REPO":/src:ro \
    -v "$HOME/.cargo/registry":/opt/cargo/registry:ro \
    -v "$TARGET_DIR":/build \
    -e CARGO_HOME=/opt/cargo -e CARGO_TARGET_DIR=/build \
    -e http_proxy="${http_proxy:-}" -e https_proxy="${https_proxy:-}" \
    ziagent-build:ubuntu22 || die "docker daemon build failed"
  echo "$TARGET_DIR/release/ziagent-daemon"
}

build_native() {
  log "WARNING: native build inherits this host's glibc; the baseline gate will reject it for older targets"
  (cd "$REPO" && CARGO_TARGET_DIR="$TARGET_DIR" \
    cargo build --release --locked -p ziagent-server --bin ziagent-daemon)
  echo "$TARGET_DIR/release/ziagent-daemon"
}

# ------------------------------------------------------------------- build
if [ -z "$BINARY" ]; then
  case "$MODE" in
    zigbuild) BINARY="$(build_zigbuild)" ;;
    docker)   BINARY="$(build_docker)" ;;
    native)   BINARY="$(build_native)" ;;
    *) die "unknown --mode: $MODE (zigbuild|docker|native)" ;;
  esac
fi
[ -x "$BINARY" ] || die "artifact not executable: $BINARY"
log "artifact: $BINARY ($(du -h "$BINARY" | cut -f1))"

# -------------------------------------------------------------- glibc gate
"$REPO/scripts/linux/check-glibc-baseline.sh" "$BINARY" "$BASELINE" \
  || die "glibc baseline gate FAILED — this binary would not start on glibc $BASELINE systems (Ubuntu 22.04). Rebuild with --mode zigbuild (pinned) or --mode docker."

# ------------------------------------------------------------------ install
if [ "$DO_INSTALL" = 1 ]; then
  DEST_DIR="$HOME/.ziagent/bin"
  mkdir -p "$DEST_DIR"
  DEST="$DEST_DIR/ziagent-daemon"
  if [ -e "$DEST" ]; then
    BAK="$DEST.bak-$(date +%Y%m%d%H%M%S)"
    cp -a "$DEST" "$BAK"
    log "previous binary backed up: $BAK"
  fi
  install -m 0755 "$BINARY" "$DEST.tmp" && mv "$DEST.tmp" "$DEST"
  log "installed: $DEST"
  "$DEST" --help >/dev/null && log "smoke: $DEST --help OK"
fi

# ------------------------------------------------- WSL identical-config copy
if [ "$COPY_WIN_CONFIG" = 1 ] && grep -qi microsoft /proc/version 2>/dev/null; then
  for win_home in /mnt/c/Users/*/; do
    src_cfg="${win_home}.ziagent/config.json"
    src_sec="${win_home}.ziagent/local/provider_secrets.json"
    [ -f "$src_cfg" ] || continue
    mkdir -p "$HOME/.ziagent/local"
    if [ ! -f "$HOME/.ziagent/config.json" ]; then
      cp "$src_cfg" "$HOME/.ziagent/config.json" && chmod 600 "$HOME/.ziagent/config.json"
      log "copied identical config.json from ${src_cfg} (was missing here)"
    fi
    if [ -f "$src_sec" ] && [ ! -f "$HOME/.ziagent/local/provider_secrets.json" ]; then
      cp "$src_sec" "$HOME/.ziagent/local/provider_secrets.json"
      chmod 600 "$HOME/.ziagent/local/provider_secrets.json"
      log "copied identical provider_secrets.json from Windows side (was missing here)"
    fi
    break
  done
fi

# ------------------------------------------------------------------ systemd
if [ "$WITH_SYSTEMD" = 1 ]; then
  [ "$DO_INSTALL" = 1 ] || die "--with-systemd needs --install"
  if command -v systemctl >/dev/null 2>&1; then
    mkdir -p "$HOME/.config/systemd/user"
    cp "$REPO/scripts/linux/ziagent-daemon.service" "$HOME/.config/systemd/user/"
    systemctl --user daemon-reload
    systemctl --user enable --now ziagent-daemon.service
    log "systemd user service enabled: ziagent-daemon"
  else
    log "WARNING: systemctl not found — unit installed only if copied manually; skipping enable"
    mkdir -p "$HOME/.config/systemd/user"
    cp "$REPO/scripts/linux/ziagent-daemon.service" "$HOME/.config/systemd/user/"
  fi
fi

log "done. Supported systems: glibc >= $BASELINE (Ubuntu 22.04/24.04/26.04, Debian 12+, Fedora 39+)."
log "Artifact: $BINARY"
