<#
.SYNOPSIS
隔离热开发启动脚本：在不中断宿主生产 ZiAgent (~/.ziagent/desktop/current) 的前提下，
启动独立实例 (--instance dev，或自定义 -Instance) 进行 Flutter UI 热重载 (`flutter run`) 或隔离构建测试。
#>
param(
    [ValidateSet('hot', 'desktop', 'daemon', 'stop')]
    [string]$Mode = 'hot',
    [string]$Instance = 'dev',
    [string]$Workspace,
    [switch]$Offline,
    [switch]$Release,
    [switch]$SkipDaemonBuild
)

$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
$cleanInst = ($Instance -replace '[^a-zA-Z0-9_-]', '')
if (-not $cleanInst -or $cleanInst -in @('prod', 'default')) {
    throw "dev-ziagent.ps1 requires a non-production -Instance name (default: 'dev')"
}

$ziHome = if ($env:ZIAGENT_HOME) { $env:ZIAGENT_HOME } else { Join-Path $env:USERPROFILE '.ziagent' }
$instRoot = Join-Path $ziHome "instances/$cleanInst"
$instLocal = if ($env:ZIAGENT_LOCAL_DIR) { $env:ZIAGENT_LOCAL_DIR } else { Join-Path $instRoot 'local' }
$instLogs = if ($env:ZIAGENT_LOGS_DIR) { $env:ZIAGENT_LOGS_DIR } else { Join-Path $instRoot 'logs' }
$buildProfile = if ($Release) { 'release' } else { 'debug' }
$daemonExe = Join-Path $projectRoot "target/$buildProfile/ziagent-daemon.exe"

function Stop-IsolatedInstance {
    $stopped = 0
    $discFile = Join-Path $instLocal 'daemon.json'
    if (Test-Path -LiteralPath $discFile) {
        try {
            $disc = Get-Content -LiteralPath $discFile -Raw | ConvertFrom-Json
            if ($disc.pid -and ([int]$disc.pid -gt 0)) {
                $dp = Get-Process -Id ([int]$disc.pid) -ErrorAction SilentlyContinue
                if ($dp -and $dp.ProcessName -eq 'ziagent-daemon') {
                    Stop-Process -Id $dp.Id -Force -ErrorAction SilentlyContinue
                    Wait-Process -Id $dp.Id -Timeout 5 -ErrorAction SilentlyContinue
                    $stopped++
                }
            }
        } catch {}
        Remove-Item -LiteralPath $discFile -Force -ErrorAction SilentlyContinue
    }
    $debugDir = (Join-Path $projectRoot 'apps/desktop/build/windows/x64/runner/Debug').TrimEnd('\')
    $relDir = (Join-Path $projectRoot 'apps/desktop/build/windows/x64/runner/Release').TrimEnd('\')
    $slotDir = (Join-Path $ziHome "desktop/current-$cleanInst").TrimEnd('\')
    foreach ($p in (Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -in @('ziagent_desktop', 'ziagent-daemon') })) {
        try {
            if ($p.Path) {
                $dir = (Split-Path -Parent $p.Path).TrimEnd('\')
                if ($dir -in @($debugDir, $relDir, $slotDir)) {
                    Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
                    Wait-Process -Id $p.Id -Timeout 5 -ErrorAction SilentlyContinue
                    $stopped++
                }
            }
        } catch {}
    }
    if (Test-Path -LiteralPath $instLocal) {
        Get-ChildItem -LiteralPath $instLocal -Filter '*.sock' -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue
    }
    Write-Host "Stopped $stopped isolated process(es) for instance '$cleanInst'."
}

if ($Mode -eq 'stop') {
    Stop-IsolatedInstance
    return
}

[void][IO.Directory]::CreateDirectory($instLocal)
[void][IO.Directory]::CreateDirectory($instLogs)
$env:ZIAGENT_INSTANCE = $cleanInst
$env:ZIAGENT_LOCAL_DIR = $instLocal
$env:ZIAGENT_LOGS_DIR = $instLogs

if (-not $SkipDaemonBuild) {
    $daemonArgs = @('build', '--locked', '-p', 'ziagent-server', '--bin', 'ziagent-daemon', '--features', 'serve', '--manifest-path', (Join-Path $projectRoot 'Cargo.toml'))
    if ($Release) { $daemonArgs += '--release' }
    if ($Offline) { $daemonArgs += '--offline' }
    & cargo @daemonArgs
    if ($LASTEXITCODE -ne 0) { throw 'ziagent-daemon build failed' }
}

if (-not (Test-Path -LiteralPath $daemonExe)) {
    throw "Missing daemon binary: $daemonExe"
}

$wsArg = if ($Workspace) { @('--workspace', (Resolve-Path -LiteralPath $Workspace).Path) } else { @() }

if ($Mode -eq 'daemon') {
    Write-Host "Running isolated ziagent-daemon (--instance $cleanInst, local=$instLocal)..."
    & $daemonExe --instance $cleanInst @wsArg
    exit $LASTEXITCODE
}

if ($Mode -eq 'desktop') {
    $installScript = Join-Path $PSScriptRoot 'install-ziagent.ps1'
    $params = @{
        Instance = $cleanInst
        Development = (-not $Release)
        Offline = $Offline
        NoDesktopShortcut = $true
        Relaunch = $true
    }
    if ($Workspace) { $params.DesktopWorkspace = $Workspace }
    & $installScript @params
    return
}

# Mode = 'hot': Flutter Desktop 热重载模式（r 热重载 / R 热重启），并绑定隔离 dev 守护进程。
$flutterCmd = Get-Command flutter -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty Source
if (-not $flutterCmd -and $env:FLUTTER_HOME) {
    $cand = Join-Path $env:FLUTTER_HOME 'bin/flutter.bat'
    if (Test-Path -LiteralPath $cand) { $flutterCmd = $cand }
}
if (-not $flutterCmd -and $env:FLUTTER_ROOT) {
    $cand = Join-Path $env:FLUTTER_ROOT 'bin/flutter.bat'
    if (Test-Path -LiteralPath $cand) { $flutterCmd = $cand }
}
if (-not $flutterCmd) { throw 'Flutter SDK not found in PATH, FLUTTER_HOME, or FLUTTER_ROOT' }

Write-Host "Starting Flutter hot-reload session for isolated instance '$cleanInst' (r=hot reload, R=hot restart, q=quit)..."
Write-Host "Host production ZiAgent processes and ~/.ziagent/local remain untouched."
$desktopDir = Join-Path $projectRoot 'apps/desktop'
$savedPath = $env:PATH
if (Get-Command powershell.exe -ErrorAction SilentlyContinue) {
    $env:PATH = ($env:PATH -split ';' | Where-Object { $_ -and ($_ -notmatch 'WindowsApps') }) -join ';'
}
Push-Location $desktopDir
try {
    $dartArgs = @('run', '-d', 'windows')
    if ($Offline -and (Test-Path -LiteralPath (Join-Path $desktopDir '.dart_tool/package_config.json'))) {
        $dartArgs += '--no-pub'
    }
    $dartArgs += @('--', "--instance=$cleanInst", "--local-dir=$instLocal")
    if ($Workspace) { $dartArgs += "--workspace=$($Workspace)" }
    & $flutterCmd @dartArgs
    exit $LASTEXITCODE
} finally {
    $env:PATH = $savedPath
    Pop-Location
}
