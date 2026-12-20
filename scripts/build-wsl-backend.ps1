# ZiAgent WSL Linux backend package builder.
#
# Builds ziagent-daemon for BOTH x86_64 and aarch64 Linux (glibc 2.35 baseline)
# inside a WSL distro via cargo-zigbuild, gates both artifacts, then packs
# per-arch zips + index.json into dist\wsl-backend\ for publishing.
#
# These packages are deliberately NOT bundled into the Windows installer:
# the desktop app fetches index.json + its matching zip from GitHub Releases.
# Publish ONLY index.json and both versioned zips on the v<version> release.
# Mirrors can still override ZIAGENT_WSL_BACKEND_URL.
#
# Usage:
#   scripts/build-wsl-backend.ps1                  # build (guest) + gate + pack
#   scripts/build-wsl-backend.ps1 -Offline         # use preinstalled tools & cached crates
#   scripts/build-wsl-backend.ps1 -SkipBuild       # gate + pack existing dist artifacts only
#   scripts/build-wsl-backend.ps1 -Distro Debian   # build inside a specific WSL distro
[CmdletBinding()]
param(
    [string]$Distro = '',
    [string]$OutDir = '',
    [switch]$SkipBuild,
    [switch]$Offline
)
$ErrorActionPreference = 'Stop'
$Repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
if (-not $OutDir) { $OutDir = Join-Path $Repo 'dist\wsl-backend' }
$OutDir = (New-Item -ItemType Directory -Force -Path $OutDir).FullName

# Flutter's +build is not part of the GitHub tag or release asset names.
$pubspec = Join-Path $Repo 'apps\desktop\pubspec.yaml'
$match = Select-String -Path $pubspec -Pattern '^version:\s*(\d+\.\d+\.\d+)(?:\+\d+)?\s*$'
if (-not $match) { throw 'invalid desktop version in pubspec.yaml' }
$Version = $match.Matches[0].Groups[1].Value
$versionDart = Join-Path $Repo 'apps\desktop\lib\version.dart'
if (-not (Select-String -Path $versionDart -SimpleMatch "const ziDesktopVersion = '$Version';" -Quiet)) {
    throw 'ziDesktopVersion does not match desktop pubspec.yaml'
}
Write-Host "package version: $Version"

function Resolve-Distro {
    $raw = (& wsl.exe -l -v 2>$null | Out-String) -replace "`0", ''
    $fallback = ''
    foreach ($line in ($raw -split "`r?`n")) {
        $t = $line.Trim()
        if (-not $t -or $t.StartsWith('NAME')) { continue }
        if ($t -match '^(?:\*\s*)?(.+?)\s{2,}(Running|Stopped|Installing|Converting)\s+\d+\s*$') {
            $name = $Matches[1].Trim()
            if ($name -match '^(docker-desktop|rancher-desktop)') { continue }
            if ($t.StartsWith('*')) { return $name }
            if (-not $fallback) { $fallback = $name }
        }
    }
    return $fallback
}

if (-not $Distro) { $Distro = Resolve-Distro }
if (-not $Distro) { throw 'no usable WSL distro found (run wsl.exe -l -v to check)' }
Write-Host "build distro: $Distro"

$repoFwd = $Repo -replace '\\', '/'
$guestRepoRaw = ((& wsl.exe -d $Distro --exec wslpath -a $repoFwd 2>$null) | Out-String).Trim()
$guestRepo = (@($guestRepoRaw -split "`r?`n" | Where-Object { $_ -match '^/' }) | Select-Object -Last 1)
if (-not $guestRepo) { throw 'failed to resolve repo path inside guest' }

$guestScriptWin = Join-Path $OutDir '.build-guest.sh'
try {
    $guestScript = @'
#!/usr/bin/env bash
set -euo pipefail
REPO="$1"
STAGE="$(dirname "$0")"
OFFLINE="$2"
SKIP_BUILD="$3"
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/ziagent-linux-target}"
cd "$REPO"
export LC_ALL=C
if [ "$SKIP_BUILD" != 1 ]; then
  command -v cargo >/dev/null || { echo 'cargo not found in guest'; exit 1; }
  for d in "$HOME"/.local/zig-*-linux-*/zig "$HOME"/.local/zig-linux-*-*/zig; do
    if [ -x "$d" ]; then export PATH="$(dirname "$d"):$PATH"; break; fi
  done
  command -v zig >/dev/null || { echo 'install Zig (tested with 0.15.1) in guest first'; exit 1; }
  if [ "$OFFLINE" = 1 ]; then
    export CARGO_NET_OFFLINE=true
    command -v cargo-zigbuild >/dev/null || { echo 'install cargo-zigbuild in guest first'; exit 1; }
  else
    command -v cargo-zigbuild >/dev/null || cargo install cargo-zigbuild --locked
    rustup target add x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu
  fi

  # Rust panic locations and C/C++ __FILE__ can survive release stripping.
  # Encoded flags keep paths containing spaces intact. Last Rust match wins.
  sep=$'\x1f'
  flags="${CARGO_ENCODED_RUSTFLAGS:-${RUSTFLAGS:-}}"
  if [ -z "${CARGO_ENCODED_RUSTFLAGS:-}" ]; then flags="${flags// /$sep}"; fi
  for pair in "$HOME=<home>" "${CARGO_HOME:-$HOME/.cargo}=<cargo>" "$REPO=<workspace>" "$CARGO_TARGET_DIR=<target>"; do
    flags="${flags:+$flags$sep}--remap-path-prefix=$pair"
    export CFLAGS="${CFLAGS:-} -ffile-prefix-map=$pair"
    export CXXFLAGS="${CXXFLAGS:-} -ffile-prefix-map=$pair"
  done
  export CARGO_ENCODED_RUSTFLAGS="$flags"
fi
for T in x86_64-unknown-linux-gnu.2.35 aarch64-unknown-linux-gnu.2.35; do
  ARCH="${T%%-*}"
  OUT="$STAGE/$ARCH/ziagent-daemon"
  if [ "$SKIP_BUILD" != 1 ]; then
    echo "== zigbuild $T =="
    cargo zigbuild --target "$T" --release --locked -p ziagent-server --bin ziagent-daemon
    mkdir -p "$STAGE/$ARCH"
    cp "$CARGO_TARGET_DIR/${T%%.*}/release/ziagent-daemon" "$OUT"
  fi
  bash scripts/linux/check-glibc-baseline.sh "$OUT" 2.35
  case "$ARCH:$(readelf -h "$OUT" | grep 'Machine:')" in
    x86_64:*X86-64|aarch64:*AArch64) ;;
    *) echo "unexpected ELF architecture for $ARCH"; exit 1 ;;
  esac
  if grep -aFq -e "$HOME/" -e "${CARGO_HOME:-$HOME/.cargo}/" -e "$REPO/" -e "$CARGO_TARGET_DIR/" "$OUT" ||
     grep -aEq '/home/[^/[:space:]]+/\.(cargo|rustup|cache)/' "$OUT"; then
    echo "build paths remain in $ARCH binary; refusing to package"; exit 1
  fi
  echo "checked $ARCH/ziagent-daemon"
done
'@
    $lfScript = $guestScript -replace "`r`n", "`n"
    [System.IO.File]::WriteAllText($guestScriptWin, $lfScript, [System.Text.Encoding]::ASCII)
    $guestScriptFwd = $guestScriptWin -replace '\\', '/'
    $guestScriptRaw = ((& wsl.exe -d $Distro --exec wslpath -a $guestScriptFwd 2>$null) | Out-String).Trim()
    $guestScriptPath = (@($guestScriptRaw -split "`r?`n" | Where-Object { $_ -match '^/' }) | Select-Object -Last 1)
    if (-not $guestScriptPath) { throw 'failed to resolve staging path inside guest' }
    & wsl.exe -d $Distro --exec bash $guestScriptPath $guestRepo ([int]$Offline.IsPresent) ([int]$SkipBuild.IsPresent)
    if ($LASTEXITCODE -ne 0) { throw "guest build or gate failed (exit $LASTEXITCODE)" }
} finally {
    Remove-Item -LiteralPath $guestScriptWin -Force -ErrorAction SilentlyContinue
}

$packages = [ordered]@{}
foreach ($arch in @('x86_64', 'aarch64')) {
    $bin = Join-Path $OutDir "$arch\ziagent-daemon"
    if (-not (Test-Path $bin)) {
        throw "missing artifact: $bin (build failed, or -SkipBuild without staged artifacts)"
    }
    $binSize = (Get-Item $bin).Length
    $zipName = "ziagent-wsl-backend-$Version-$arch.zip"
    $zipPath = Join-Path $OutDir $zipName
    if (Test-Path $zipPath) { Remove-Item $zipPath -Force }
    Compress-Archive -Path $bin -DestinationPath $zipPath -CompressionLevel Optimal
    $zipHash = (Get-FileHash $zipPath -Algorithm SHA256).Hash.ToLower()
    $zipSize = (Get-Item $zipPath).Length
    $packages[$arch] = [ordered]@{ file = $zipName; sha256 = $zipHash; size = $zipSize }
    Write-Host "packaged $arch (bin $binSize B) -> $zipName (zip $zipSize B, sha256 $zipHash)"
}

$index = [ordered]@{ version = $Version; baseline = '2.35'; packages = $packages }
$index | ConvertTo-Json -Depth 4 | Set-Content -Path (Join-Path $OutDir 'index.json') -Encoding utf8
Write-Host "done. Publish index.json and the two ziagent-wsl-backend-$Version-*.zip files on GitHub release v$Version."
