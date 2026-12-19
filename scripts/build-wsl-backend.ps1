# ZiAgent WSL Linux backend package builder.
#
# Builds ziagent-daemon for BOTH x86_64 and aarch64 Linux (glibc 2.35 baseline)
# inside a WSL distro via cargo-zigbuild, gates both artifacts, then packs
# per-arch zips + index.json into dist\wsl-backend\ for publishing.
#
# These packages are deliberately NOT bundled into the Windows installer:
# the desktop app fetches the matching package on demand (see
# ZIAGENT_WSL_BACKEND_URL in wsl_backend_installer.dart) and caches it locally.
# Publish the whole dist\wsl-backend directory to any static host and point
# ZIAGENT_WSL_BACKEND_URL at its index.json.
#
# Usage:
#   scripts/build-wsl-backend.ps1                  # build (guest) + gate + pack
#   scripts/build-wsl-backend.ps1 -SkipBuild       # pack existing dist artifacts only
#   scripts/build-wsl-backend.ps1 -Distro Debian   # build inside a specific WSL distro
[CmdletBinding()]
param(
    [string]$Distro = '',
    [string]$OutDir = '',
    [switch]$SkipBuild
)
$ErrorActionPreference = 'Stop'
$Repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
if (-not $OutDir) { $OutDir = Join-Path $Repo 'dist\wsl-backend' }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$pubspec = Join-Path $Repo 'apps\desktop\pubspec.yaml'
$Version = (Select-String -Path $pubspec -Pattern '^version:\s*(\S+)').Matches[0].Groups[1].Value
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
$guestRepoRaw = ((& wsl.exe -d $Distro -- wslpath -a $repoFwd 2>$null) | Out-String).Trim()
$guestRepo = (@($guestRepoRaw -split "`r?`n" | Where-Object { $_ -match '^/' }) | Select-Object -Last 1)
if (-not $guestRepo) { throw 'failed to resolve repo path inside guest' }

if (-not $SkipBuild) {
    $guestScriptWin = Join-Path $OutDir '.build-guest.sh'
    $guestScript = @'
#!/usr/bin/env bash
set -euo pipefail
REPO="$1"
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:$PATH"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/.cache/ziagent-linux-target}"
cd "$REPO"
command -v cargo >/dev/null 2>&1 || { echo "cargo not found in guest ($HOME/.cargo/bin missing?)"; exit 1; }
ZIG=""
for d in "$HOME"/.local/zig-x86_64-linux-*/zig "$HOME"/.local/zig-linux-x86_64-*/zig; do
  if [ -x "$d" ]; then ZIG="$d"; break; fi
done
if [ -z "$ZIG" ] && command -v zig >/dev/null 2>&1; then ZIG="$(command -v zig)"; fi
if [ -z "$ZIG" ]; then
  echo "zig not found; downloading zig 0.15.1 once into ~/.local"
  mkdir -p "$HOME/.local"
  curl -fL -C - -o /tmp/zig-x86_64-linux-0.15.1.tar.xz "https://ziglang.org/download/0.15.1/zig-x86_64-linux-0.15.1.tar.xz"
  tar -xJf /tmp/zig-x86_64-linux-0.15.1.tar.xz -C "$HOME/.local"
  for d in "$HOME"/.local/zig-x86_64-linux-*/zig "$HOME"/.local/zig-linux-x86_64-*/zig; do
    if [ -x "$d" ]; then ZIG="$d"; break; fi
  done
fi
[ -n "$ZIG" ] || { echo "zig unavailable"; exit 1; }
export PATH="$(dirname "$ZIG"):$HOME/.cargo/bin:$PATH"
command -v cargo-zigbuild >/dev/null 2>&1 || cargo install cargo-zigbuild --locked
rustup target add aarch64-unknown-linux-gnu >/dev/null 2>&1 || true
for T in x86_64-unknown-linux-gnu.2.35 aarch64-unknown-linux-gnu.2.35; do
  echo "== zigbuild $T =="
  cargo zigbuild --target "$T" --release --locked -p ziagent-server --bin ziagent-daemon
  OUT="$CARGO_TARGET_DIR/${T%%.*}/release/ziagent-daemon"
  scripts/linux/check-glibc-baseline.sh "$OUT" 2.35
  ARCH="${T%%-*}"
  mkdir -p "dist/wsl-backend/$ARCH"
  cp "$OUT" "dist/wsl-backend/$ARCH/ziagent-daemon"
  echo "staged dist/wsl-backend/$ARCH/ziagent-daemon"
done
'@
    $lfScript = $guestScript -replace "`r`n", "`n"
    [System.IO.File]::WriteAllText($guestScriptWin, $lfScript, [System.Text.Encoding]::ASCII)
    $guestScriptFwd = $guestScriptWin -replace '\\', '/'
    $guestScriptRaw = ((& wsl.exe -d $Distro -- wslpath -a $guestScriptFwd 2>$null) | Out-String).Trim()
    $guestScriptPath = (@($guestScriptRaw -split "`r?`n" | Where-Object { $_ -match '^/' }) | Select-Object -Last 1)
    Write-Host "building inside guest..."
    & wsl.exe -d $Distro -- bash $guestScriptPath $guestRepo
    if ($LASTEXITCODE -ne 0) { throw "guest build failed (exit $LASTEXITCODE)" }
    Remove-Item $guestScriptWin -Force -ErrorAction SilentlyContinue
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
Write-Host "done. Publish $OutDir and point ZIAGENT_WSL_BACKEND_URL at its index.json."
