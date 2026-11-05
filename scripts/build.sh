#!/usr/bin/env bash
#
# Drafftink Whiteboard - Linux installer build (Tauri v2, WebKitGTK 4.1)
#
# MUST run on a Linux host. Windows cannot produce Linux packages; WSL (Debian 12)
# is the natural home. Build on the OLDEST supported base (Debian 12) to avoid the
# GLIBC version gap; the dpkg-shlibdeps step below is the safety net + assertion.
#
# Usage:
#   ./build.sh [VERSION]
#     VERSION  optional. Default: read from src-tauri/tauri.conf.json.
#
# What it does:
#   1. Build the frontend (Vue) and run `cargo tauri build --bundles deb,rpm`.
#      (Tauri also runs the frontend via beforeBuildCommand; the pre-build is
#       insurance and is harmless.)
#   2. Insurance for the GLIBC trap: Tauri's deb packager does NOT run
#      dpkg-shlibdeps, so it never declares a versioned libc6 -> package installs
#      but crashes at launch with "GLIBC_2.xx not found". We scan the ELF with
#      dpkg-shlibdeps, fold the versioned libc6 back into Depends, repackage, and
#      assert it landed.
#   3. Produce a green/portable tar.gz (no-admin install; delete dir = rollback)
#      for the Chongde-building external host.
#   4. Emit scripts/out/manifest-linux-<VERSION>.txt with SHA256 + libc6 + date + pickup.
#
# After setup, verify with:  cargo tauri info
#
set -euo pipefail

cd "$(dirname "$0")/.."            # repo root
ROOT="$(pwd)"

VERSION="${1:-}"
if [ -z "$VERSION" ]; then
  VERSION=$(grep -m1 '"version"' src-tauri/tauri.conf.json | sed -E 's/.*"version"[[:space:]]*:[[:space:]]*"([^"]+)".*/\1/')
fi
[ -z "$VERSION" ] && VERSION="0.1.0"

echo "=== Building Linux installers: Drafftink Whiteboard $VERSION ==="
echo "    host: $(uname -sr)  glibc: $(ldd --version 2>&1 | head -n1 | grep -oE '2\.[0-9]+' | head -n1)"

# --- 0) Sanity: under WSL, a Windows node/npm on PATH breaks the frontend build. ---
# Windows npm injects `C:\...` style .bin paths that WSL's /bin/sh cannot resolve,
# surfacing as "vue-tsc: command not found". Warn so the user switches to a
# Linux node/npm (nvm or apt) before continuing.
if grep -qi microsoft /proc/version 2>/dev/null; then
  NP=$(command -v npm 2>/dev/null); ND=$(command -v node 2>/dev/null)
  case "$NP:$ND" in
    /mnt/*|*/mnt/*)
      echo "[WARN] npm/node resolve to a Windows path ($NP / $ND)." >&2
      echo "        Use a Linux node/npm. Windows npm injects C:\\ paths that" >&2
      echo "        WSL's sh cannot run -> 'command not found'." >&2
      ;;
  esac
fi

# --- 0b) Pre-flight: Tauri v2 Linux system libraries. ---
# Missing libudev/gtk/webkit surface as cryptic cargo build-script panics
# (e.g. "Unable to find libudev"). Check the key .pc files up front and print
# the exact apt line so the user fixes the environment instead of guessing.
if command -v pkg-config >/dev/null 2>&1; then
  MISSING=""
  for pc in webkit2gtk-4.1 gtk+-3.0 ayatana-appindicator3-0.1 libudev librsvg-2.0 openssl; do
    pkg-config --exists "$pc" 2>/dev/null || MISSING="$MISSING $pc"
  done
  if [ -n "$MISSING" ]; then
    echo "[WARN] Missing system libraries (pkg-config could not find):$MISSING" >&2
    echo "        Install Tauri v2 Linux prerequisites, e.g. on Debian/Ubuntu/WSL:" >&2
    echo "          sudo apt update && sudo apt install -y libwebkit2gtk-4.1-dev \\" >&2
    echo "            build-essential curl wget file libxdo-dev libssl-dev \\" >&2
    echo "            libayatana-appindicator3-dev librsvg2-dev libudev-dev pkg-config" >&2
  fi
fi

# --- 1) Frontend + Tauri bundle (deb + rpm). No --target (no validation triggers). ---
# Bootstrap deps if they are Windows-installed (reused under WSL) or missing. A
# Windows install leaves .cmd launchers in .bin; re-installing under Linux
# regenerates proper launchers. (Tip: also enable drvfs metadata in
# /etc/wsl.conf so .bin files get the exec bit.)
(
  cd src-frontend
  if [ -f node_modules/.bin/vue-tsc.cmd ] || [ ! -x node_modules/.bin/vue-tsc ]; then
    echo "[INFO] frontend node_modules looks Windows-installed or launchers missing;"
    echo "        re-installing under the current (Linux) runtime ..."
    npm install
  fi
  npm run build
) || { echo "[ERROR] frontend build failed" >&2; exit 1; }
# Ensure the Tauri CLI is available. Prefer the cargo subcommand; fall back to
# the npm CLI (@tauri-apps/cli, a devDependency) so we don't force a long
# `cargo install tauri-cli` source compile when the npm one is already present.
if cargo tauri --version >/dev/null 2>&1; then
  TAURI_CMD="cargo tauri"
elif command -v tauri >/dev/null 2>&1; then
  TAURI_CMD="tauri"
elif [ -x src-frontend/node_modules/.bin/tauri ]; then
  TAURI_CMD="npm exec --prefix src-frontend -- tauri"
else
  echo "[ERROR] Tauri CLI not found." >&2
  echo "        Install it (one of):" >&2
  echo "          cargo install tauri-cli --version \"^2\"     # cargo subcommand" >&2
  echo "          npm install                                  # provides @tauri-apps/cli" >&2
  exit 1
fi
$TAURI_CMD build --bundles deb,rpm || { echo "[ERROR] tauri build failed" >&2; exit 1; }

shopt -s nullglob
DEBS=(src-tauri/target/release/bundle/deb/*.deb)
RPMS=(src-tauri/target/release/bundle/rpm/*.rpm)
shopt -u nullglob
DEB="${DEBS[0]:-}"
RPM="${RPMS[0]:-}"

if [ -z "$DEB" ]; then
  echo "[ERROR] No .deb produced. Check the build output above." >&2
  exit 1
fi

# --- 2) GLIBC safety net: fold versioned libc6 into the deb Depends. ---
if command -v dpkg-shlibdeps >/dev/null 2>&1 && command -v dpkg-deb >/dev/null 2>&1; then
  echo "=== Injecting versioned libc6 into deb Depends (dpkg-shlibdeps) ==="
  WORK=$(mktemp -d)
  dpkg-deb -x "$DEB" "$WORK/tree" >/dev/null
  dpkg-deb --control "$DEB" "$WORK/tree/DEBIAN" >/dev/null
  BIN=$(find "$WORK/tree" -type f -name 'drafftink-whiteboard' | head -n1)
  if [ -n "$BIN" ]; then
    SHLIBS=$(dpkg-shlibdeps -O "$BIN" 2>/dev/null | sed 's/^shlibs:Depends=//')
    if [ -n "$SHLIBS" ]; then
      CTRL="$WORK/tree/DEBIAN/control"
      CUR=$(sed -n 's/^Depends: //p' "$CTRL")
      MERGED=$(printf '%s,%s' "$CUR" "$SHLIBS" | tr ',' '\n' \
                | sed 's/^[[:space:]]*//;s/[[:space:]]*$//' | grep -v '^$' | sort -u | paste -sd ',' -)
      sed -i "s|^Depends:.*|Depends: $MERGED|" "$CTRL"
      dpkg-deb -b "$WORK/tree" "$DEB" >/dev/null
      echo "    updated Depends: $MERGED"
      if ! grep -qE 'libc6 \(>= *[0-9]' "$CTRL"; then
        echo "[ERROR] assertion failed: versioned libc6 not in Depends." >&2
        exit 1
      fi
    else
      echo "[WARN] dpkg-shlibdeps produced no output; skipping libc6 injection." >&2
    fi
  else
    echo "[WARN] main ELF not found in deb; skipping libc6 injection." >&2
  fi
  rm -rf "$WORK"
else
  echo "[WARN] dpkg-shlibdeps/dpkg-deb not installed; skipping libc6 injection." >&2
  echo "        Install dpkg-dev on the build host (Debian/Ubuntu) and rebuild." >&2
fi

# --- 3) Green/portable tar.gz (no-admin; delete dir = rollback). ---
echo "=== Building green tar.gz (portable) ==="
BIN_RELEASE=$(find src-tauri/target/release -maxdepth 1 -type f -name 'drafftink-whiteboard' | head -n1)
GREEN="scripts/out/drafftink-whiteboard-$VERSION-linux"
rm -rf "$GREEN"
mkdir -p "$GREEN"
if [ -n "$BIN_RELEASE" ]; then cp "$BIN_RELEASE" "$GREEN/"; fi
cp README.md "$GREEN/" 2>/dev/null || true
cp -r src-tauri/icons "$GREEN/icons" 2>/dev/null || true
cat > "$GREEN/README-run.txt" <<'EOF'
Extract and run ./drafftink-whiteboard directly (no admin needed).
The host must have WebKitGTK 4.1 + GTK3 (libwebkit2gtk-4.1-0, libgtk-3-0).
Delete this directory to uninstall (rollback).
EOF
TARGZ="scripts/out/drafftink-whiteboard-$VERSION-linux.tar.gz"
mkdir -p scripts/out
tar -czf "$TARGZ" -C scripts/out "drafftink-whiteboard-$VERSION-linux"
rm -rf "$GREEN"
echo "    $TARGZ"

# --- 4) Manifest: SHA256 + libc6 + build date + pickup path. ---
OUT="scripts/out"
MANIFEST="$OUT/manifest-linux-$VERSION.txt"
LIBC6_VER=$(ldd --version 2>&1 | head -n1 | grep -oE '2\.[0-9]+' | head -n1)
DATE=$(date +%F)
PICKUP="${DRAFFTINK_PICKUP_BASE:-UNSET (set env DRAFFTINK_PICKUP_BASE to archive / Gitee Release URL)}"
sha256_of() { sha256sum "$1" | awk '{print $1}'; }

{
  echo "Drafftink Whiteboard linux installer manifest"
  echo "version     = $VERSION"
  echo "build_date  = $DATE"
  echo "libc6       = $LIBC6_VER (GLIBC on this build host; deb/rpm embed a versioned libc6 Depends)"
  echo "pickup_base = $PICKUP"
  echo
  echo "file    = $(basename "$DEB")"
  echo "sha256  = $(sha256_of "$DEB")"
  echo "local   = $DEB"
  echo
  if [ -n "$RPM" ]; then
    echo "file    = $(basename "$RPM")"
    echo "sha256  = $(sha256_of "$RPM")"
    echo "local   = $RPM"
    echo
  fi
  echo "file    = $(basename "$TARGZ")"
  echo "sha256  = $(sha256_of "$TARGZ")"
  echo "local   = $TARGZ"
} > "$MANIFEST"

echo "=== Done. Artifacts (DO NOT commit to Git; push to archive / Gitee Release) ==="
echo "  $DEB"
[ -n "$RPM" ] && echo "  $RPM"
echo "  $TARGZ"
echo "  $MANIFEST"
