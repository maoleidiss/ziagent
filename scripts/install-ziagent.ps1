param(
    [string]$ConfigPath,
    [switch]$Offline,
    [switch]$Development,
    [switch]$Serve,
    [switch]$Desktop,
    [switch]$DesktopOnly,
    [switch]$SkipDesktopBuild,
    [string]$DesktopWorkspace,
    [switch]$NoDesktopShortcut,
    [switch]$Relaunch,
    [switch]$Stage,
    [string]$Instance
)

$ErrorActionPreference = 'Stop'
if ($DesktopOnly -and $Serve) {
    Write-Warning '-DesktopOnly skips the daemon build entirely (the -Serve switch is ignored with it). Drop -DesktopOnly when the daemon binary must be rebuilt and staged.'
}
$projectRoot = Split-Path -Parent $PSScriptRoot
$buildProfile = if ($Development) { 'debug' } else { 'release' }
# AppData may be redirected in packaged desktop apps; keep product home under USERPROFILE.
$productHome = if ($env:ZIAGENT_HOME) { $env:ZIAGENT_HOME } else { Join-Path $env:USERPROFILE '.ziagent' }
$sanitizedInstance = if ($Instance) { ($Instance -replace '[^a-zA-Z0-9_-]', '') } else { '' }
if ($sanitizedInstance -in @('prod', 'default')) { $sanitizedInstance = '' }
$instanceLocalDir = if ($env:ZIAGENT_LOCAL_DIR) {
    $env:ZIAGENT_LOCAL_DIR
} elseif ($sanitizedInstance) {
    Join-Path $productHome "instances/$sanitizedInstance/local"
} else {
    Join-Path $productHome 'local'
}
$instanceLogsDir = if ($env:ZIAGENT_LOGS_DIR) {
    $env:ZIAGENT_LOGS_DIR
} elseif ($sanitizedInstance) {
    Join-Path $productHome "instances/$sanitizedInstance/logs"
} else {
    Join-Path $productHome 'logs'
}

function Publish-File([string]$Path, [scriptblock]$Write, [string]$Extension = '.tmp') {
    $parent = Split-Path -Parent $Path
    if ($parent) { [void][IO.Directory]::CreateDirectory($parent) }
    $temporary = $Path + '.' + [Guid]::NewGuid().ToString('N') + $Extension
    $backup = $temporary + '.backup'
    try {
        & $Write $temporary
        if (Test-Path -LiteralPath $Path) { [IO.File]::Replace($temporary, $Path, $backup) }
        else { [IO.File]::Move($temporary, $Path) }
    } finally {
        if (Test-Path -LiteralPath $temporary) { Remove-Item -LiteralPath $temporary }
        if (Test-Path -LiteralPath $backup) { Remove-Item -LiteralPath $backup }
    }
}

$userConfiguration = Join-Path $productHome 'config.json'
$legacyConfiguration = Join-Path $env:APPDATA 'ZiAgent/config.json'
$configurationSource = if ($ConfigPath) {
    (Resolve-Path -LiteralPath $ConfigPath).Path
} elseif (-not (Test-Path -LiteralPath $userConfiguration) -and (Test-Path -LiteralPath $legacyConfiguration)) {
    $legacyConfiguration
}
if ($configurationSource) {
    [void][IO.Directory]::CreateDirectory($productHome)
    $configuration = [IO.File]::ReadAllText($configurationSource)
    $parsed = $configuration | ConvertFrom-Json
    if ($parsed.PSObject.Properties.Name -contains 'api_key') { throw 'Do not store inline api_key in config.json; use ZIAGENT_API_KEY, .env, or Desktop Settings' }
    if (Test-Path -LiteralPath $userConfiguration) {
        if ([IO.File]::ReadAllText($userConfiguration).Trim() -ne $configuration.Trim()) { throw 'Existing user config differs and was preserved' }
    } else {
        [IO.File]::WriteAllText($userConfiguration, $configuration, [Text.UTF8Encoding]::new($false))
    }
}

$desktopRoot = Join-Path $projectRoot 'apps/desktop'
$flutterProfile = if ($Development) { 'Debug' } else { 'Release' }
if (-not $SkipDesktopBuild) {
    # CargoKit builds native Flutter plugins in a separate cargo process. Remap those
    # paths too, not just the daemon. Encoded arguments preserve spaces in paths.
    $savedEncoded = $env:CARGO_ENCODED_RUSTFLAGS
    $flags = @()
    if ($savedEncoded) { $flags += $savedEncoded }
    elseif ($env:RUSTFLAGS) { $flags += $env:RUSTFLAGS.Trim() -split '\s+' }
    if ($env:USERPROFILE) { $flags += "--remap-path-prefix=$($env:USERPROFILE)=<home>" }
    if ($env:CARGO_HOME) { $flags += "--remap-path-prefix=$($env:CARGO_HOME)=<cargo>" }
    $flags += "--remap-path-prefix=$projectRoot=<workspace>"
    if (-not $DesktopOnly) {
        $daemonArgs = @('build', '--locked', '-p', 'ziagent-server', '--bin', 'ziagent-daemon', '--features', 'serve', '--manifest-path', (Join-Path $projectRoot 'Cargo.toml'))
        if (-not $Development) { $daemonArgs += '--release' }
        if ($Offline) { $daemonArgs += '--offline' }
        $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
        $savedCFlags = $env:CFLAGS_x86_64_pc_windows_msvc
        $savedEscape = $env:CC_SHELL_ESCAPED_FLAGS
        try {
            if (-not $Development) {
                # Rust remapping does not cover C assertions in QuickJS. Keep
                # assertions enabled and map the source location at compile time.
                $env:CC_SHELL_ESCAPED_FLAGS = '1'
                $env:CFLAGS_x86_64_pc_windows_msvc = "$savedCFlags /experimental:deterministic `"/pathmap:$projectRoot=src`""
            }
            & cargo @daemonArgs
        } finally {
            $env:CFLAGS_x86_64_pc_windows_msvc = $savedCFlags
            $env:CC_SHELL_ESCAPED_FLAGS = $savedEscape
            $env:CARGO_ENCODED_RUSTFLAGS = $savedEncoded
        }
        if ($LASTEXITCODE -ne 0) { throw 'ziagent-daemon build failed' }
    }

    $flutterCmd = Get-Command flutter -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty Source
    if (-not $flutterCmd) {
        $candidates = @()
        if ($env:FLUTTER_HOME) { $candidates += (Join-Path $env:FLUTTER_HOME 'bin/flutter.bat') }
        if ($env:FLUTTER_ROOT) { $candidates += (Join-Path $env:FLUTTER_ROOT 'bin/flutter.bat') }
        foreach ($candidate in $candidates) {
            if (Test-Path -LiteralPath $candidate) { $flutterCmd = $candidate; break }
        }
    }
    if (-not $flutterCmd) { throw 'Flutter SDK not found in PATH, FLUTTER_HOME, or FLUTTER_ROOT' }
    $flutterMode = if ($Development) { '--debug' } else { '--release' }
    $flutterArgs = @('build', 'windows', $flutterMode)
    if ($Development -and $Offline -and (Test-Path -LiteralPath (Join-Path $desktopRoot '.dart_tool/package_config.json'))) { $flutterArgs += '--no-pub' }
    # Bypass WindowsApps\pwsh.exe app-exec alias that fails with os error 5 in restricted child processes.
    $savedPath = $env:PATH
    if (Get-Command powershell.exe -ErrorAction SilentlyContinue) {
        $env:PATH = ($env:PATH -split ';' | Where-Object { $_ -and ($_ -notmatch 'WindowsApps') }) -join ';'
    }
    Push-Location $desktopRoot
    try {
        if ($Development) {
            & $flutterCmd @flutterArgs
            if ($LASTEXITCODE -ne 0) { throw 'ZiAgent Desktop Flutter build failed' }
        } else {
            $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
            $pub = @('pub', 'get')
            if ($Offline) { $pub += '--offline' }
            & $flutterCmd @pub
            if ($LASTEXITCODE -ne 0) { throw 'Desktop dependency resolution failed' }
            . (Join-Path $PSScriptRoot 'flutter-release.ps1')
            Invoke-ReleaseFlutter $flutterCmd $flutterArgs
            $aot = Join-Path $desktopRoot 'build/windows/x64/runner/Release/data/app.so'
            Assert-ReleaseBytes ([IO.File]::ReadAllBytes($aot)) 'app.so' $projectRoot
        }
    } finally {
        $env:CARGO_ENCODED_RUSTFLAGS = $savedEncoded
        $env:PATH = $savedPath
        Pop-Location
    }
}

$desktopBuildDir = Join-Path $desktopRoot "build/windows/x64/runner/$flutterProfile"
$desktopSourceExe = Join-Path $desktopBuildDir 'ziagent_desktop.exe'
$daemonSourceExe = Join-Path $projectRoot "target/$buildProfile/ziagent-daemon.exe"
$desktopIconSource = Join-Path $desktopRoot 'windows/runner/resources/app_icon.ico'

$desktopActiveSlot = if ($sanitizedInstance) { "current-$sanitizedInstance" } elseif ($Development) { 'current-dev' } else { 'current' }
$desktopHome = Join-Path $productHome 'desktop'
[void][IO.Directory]::CreateDirectory($desktopHome)
$pendingDir = if (-not $sanitizedInstance -and -not $Development) { Join-Path $desktopHome 'pending' } else { $null }
$pendingDaemonExe = if ($pendingDir) { Join-Path $pendingDir 'ziagent-daemon.exe' } else { $null }
# Install to fixed path (~/.ziagent/desktop/current) to avoid repeated Windows Firewall prompts on hash change.
$desktopInstallDir = Join-Path $desktopHome $desktopActiveSlot
$installedDesktopExe = Join-Path $desktopInstallDir 'ziagent_desktop.exe'
$installedDaemonExe = Join-Path $desktopInstallDir 'ziagent-daemon.exe'
$installedDesktopIcon = Join-Path $desktopInstallDir 'ziagent.ico'
$installedManifest = Join-Path $desktopInstallDir '.ziagent-version.json'

if ($DesktopOnly) {
    # Preserve a newer staged pending daemon update when only the Flutter desktop UI is rebuilt.
    if ($pendingDaemonExe -and (Test-Path -LiteralPath $pendingDaemonExe)) {
        $daemonSourceExe = $pendingDaemonExe
    } elseif (Test-Path -LiteralPath $installedDaemonExe) {
        $daemonSourceExe = $installedDaemonExe
    }
}
foreach ($required in @($desktopSourceExe, $daemonSourceExe, $desktopIconSource)) {
    if (-not (Test-Path -LiteralPath $required)) { throw "Missing desktop artifact: $required" }
}

$desktopInfo = [Diagnostics.FileVersionInfo]::GetVersionInfo($desktopSourceExe)
if ($desktopInfo.OriginalFilename -cne 'ziagent_desktop.exe' -or $desktopInfo.ProductName -cne 'ZiAgent Desktop' -or $desktopInfo.FileDescription -cne 'ZiAgent Desktop') {
    throw 'Built ZiAgent Desktop binary is missing its Windows branding'
}
if (-not $DesktopOnly) {
    & $daemonSourceExe --help | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'Built ziagent-daemon binary failed to start' }
}

$desktopExeHash = (Get-FileHash -LiteralPath $desktopSourceExe -Algorithm SHA256).Hash.ToLowerInvariant()
$daemonExeHash = (Get-FileHash -LiteralPath $daemonSourceExe -Algorithm SHA256).Hash.ToLowerInvariant()
$iconHash = (Get-FileHash -LiteralPath $desktopIconSource -Algorithm SHA256).Hash.ToLowerInvariant()
$appSoPath = Join-Path $desktopBuildDir 'data/app.so'
$kernelBlobPath = Join-Path $desktopBuildDir 'data/flutter_assets/kernel_blob.bin'
$bundlePayloadHash = if (Test-Path -LiteralPath $appSoPath) {
    (Get-FileHash -LiteralPath $appSoPath -Algorithm SHA256).Hash.ToLowerInvariant()
} elseif (Test-Path -LiteralPath $kernelBlobPath) {
    (Get-FileHash -LiteralPath $kernelBlobPath -Algorithm SHA256).Hash.ToLowerInvariant()
} else {
    'none'
}
$combinedBytes = [Text.Encoding]::ASCII.GetBytes("$desktopExeHash`:$daemonExeHash`:$bundlePayloadHash")
$sha = [Security.Cryptography.SHA256]::Create()
try { $combinedHash = -join ($sha.ComputeHash($combinedBytes) | ForEach-Object { $_.ToString('x2') }) } finally { $sha.Dispose() }
$desktopVersionName = $(if ($Development) { 'desktop-dev-' } else { 'desktop-release-' }) + $combinedHash.Substring(0, 12)

function Get-ScopedManagedProcesses([string]$InstallDir, [string]$LocalDir, [switch]$UiOnly) {
    $normDir = $InstallDir.TrimEnd('\', '/')
    $names = if ($UiOnly) { @('ziagent_desktop') } else { @('ziagent_desktop', 'ziagent-daemon', 'ziagent-doctor') }
    $procs = Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -in $names }
    $discPid = 0
    if (-not $UiOnly -and $LocalDir) {
        $discPath = Join-Path $LocalDir 'daemon.json'
        if (Test-Path -LiteralPath $discPath) {
            try { $discPid = [int]((Get-Content -LiteralPath $discPath -Raw | ConvertFrom-Json).pid) } catch {}
        }
    }
    $matched = @()
    foreach ($p in $procs) {
        $hit = $false
        if ($discPid -gt 0 -and $p.Id -eq $discPid) { $hit = $true }
        if (-not $hit) {
            try {
                if ($p.Path -and (Split-Path -Parent $p.Path).TrimEnd('\', '/') -ieq $normDir) { $hit = $true }
            } catch {}
        }
        if ($hit) { $matched += $p }
    }
    return $matched
}

function Stop-ZiAgentManagedProcesses([string]$InstallDir, [string]$LocalDir, [switch]$UiOnly) {
    $targets = Get-ScopedManagedProcesses -InstallDir $InstallDir -LocalDir $LocalDir -UiOnly:$UiOnly
    foreach ($proc in $targets) {
        try {
            if ($proc.ProcessName -eq 'ziagent-daemon') {
                # Try graceful termination first; force-kill if unresponsive.
                Stop-Process -Id $proc.Id -ErrorAction SilentlyContinue
                Wait-Process -Id $proc.Id -Timeout 3 -ErrorAction SilentlyContinue
            }
            if (-not $proc.HasExited) {
                Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
                Wait-Process -Id $proc.Id -Timeout 5 -ErrorAction SilentlyContinue
            }
        } catch {}
    }
    if (-not $UiOnly -and $LocalDir -and (Test-Path -LiteralPath $LocalDir)) {
        $discPath = Join-Path $LocalDir 'daemon.json'
        if (Test-Path -LiteralPath $discPath) {
            try {
                $discObj = Get-Content -LiteralPath $discPath -Raw | ConvertFrom-Json
                if ($discObj.unix_socket -and (Test-Path -LiteralPath $discObj.unix_socket)) {
                    Remove-Item -LiteralPath $discObj.unix_socket -Force -ErrorAction SilentlyContinue
                }
            } catch {}
            Remove-Item -LiteralPath $discPath -Force -ErrorAction SilentlyContinue
        }
        Get-ChildItem -LiteralPath $LocalDir -Filter '*.sock' -ErrorAction SilentlyContinue |
            Remove-Item -Force -ErrorAction SilentlyContinue
    }
}

function Test-DesktopDirLocked([string]$DirPath, [switch]$UiOnly) {
    return (Get-ScopedManagedProcesses -InstallDir $DirPath -LocalDir $instanceLocalDir -UiOnly:$UiOnly).Count -gt 0
}

function Test-AncestorOwnsTargetProcesses([string]$InstallDir, [string]$LocalDir, [switch]$UiOnly) {
    $targets = Get-ScopedManagedProcesses -InstallDir $InstallDir -LocalDir $LocalDir -UiOnly:$UiOnly
    if ($targets.Count -eq 0) { return $false }
    $targetIds = @($targets | ForEach-Object { [int]$_.Id })
    $parentMap = @{}
    try {
        foreach ($row in (Get-CimInstance -ClassName Win32_Process -Property ProcessId, ParentProcessId -ErrorAction Stop)) {
            $parentMap[[int]$row.ProcessId] = [int]$row.ParentProcessId
        }
    } catch { return $false }
    $cur = [int]$PID
    for ($depth = 0; $depth -lt 24; $depth++) {
        if ($targetIds -contains $cur) { return $true }
        if (-not $parentMap.ContainsKey($cur)) { break }
        $nxt = $parentMap[$cur]
        if ($nxt -le 0 -or $nxt -eq $cur) { break }
        $cur = $nxt
    }
    return $false
}

$needsInstall = $true
if ((Test-Path -LiteralPath $desktopInstallDir) -and (Test-Path -LiteralPath $installedManifest)) {
    try {
        $manifestObj = Get-Content -LiteralPath $installedManifest -Raw | ConvertFrom-Json
        $daemonMatches = $DesktopOnly -or (
            (Test-Path -LiteralPath $installedDaemonExe) -and
            (Get-FileHash -LiteralPath $installedDaemonExe -Algorithm SHA256).Hash.ToLowerInvariant() -eq $daemonExeHash
        )
        if ($manifestObj.version -eq $desktopVersionName -and
            $daemonMatches -and
            (Test-Path -LiteralPath $installedDesktopExe) -and
            (Test-Path -LiteralPath $installedDesktopIcon) -and
            (Get-FileHash -LiteralPath $installedDesktopExe -Algorithm SHA256).Hash.ToLowerInvariant() -eq $desktopExeHash -and
            (Get-FileHash -LiteralPath $installedDesktopIcon -Algorithm SHA256).Hash.ToLowerInvariant() -eq $iconHash) {
            $needsInstall = $false
        }
    } catch {}
}

$resolvedWorkspace = if ($DesktopWorkspace) { (Resolve-Path -LiteralPath $DesktopWorkspace).Path } else { $env:USERPROFILE }
$launchArgs = if ($sanitizedInstance) { @("--instance=$sanitizedInstance") } else { @() }

$processesStopped = $false
$deferredBreakaway = $false
$stagedPending = $false
if (-not $needsInstall -and $pendingDir -and (Test-Path -LiteralPath $pendingDir)) {
    $keepPendingDaemon = $DesktopOnly -and $pendingDaemonExe -and (Test-Path -LiteralPath $pendingDaemonExe)
    if (-not $keepPendingDaemon) {
        try { Remove-Item -LiteralPath $pendingDir -Recurse -Force -ErrorAction SilentlyContinue } catch {}
    }
}
$shortcutHelperCode = @'
function Sync-ZiAgentShortcuts([string]$DesktopHome, [string]$ExePath, [string]$Workspace) {
    if (-not (Test-Path -LiteralPath $ExePath)) { return $null }
    $wsh = New-Object -ComObject WScript.Shell
    $deskDir = [Environment]::GetFolderPath([Environment+SpecialFolder]::Desktop)
    $progDir = [Environment]::GetFolderPath([Environment+SpecialFolder]::Programs)
    $deskSc = Join-Path $deskDir 'ZiAgent.lnk'
    $desc = 'ZiAgent Desktop (managed by ZiAgent)'
    $homePrefix = $DesktopHome.TrimEnd('\', '/') + '\'
    $stale = Join-Path $progDir 'ZiAgent (2).lnk'
    if ((Test-Path -LiteralPath $stale) -and $wsh.CreateShortcut($stale).Description -eq $desc) { Remove-Item -LiteralPath $stale -Force -ErrorAction SilentlyContinue }
    $scList = [Collections.Generic.List[string]]@($deskSc, (Join-Path $progDir 'ZiAgent Desktop.lnk'))
    Get-ChildItem -LiteralPath $deskDir -Filter '*.lnk' -ErrorAction SilentlyContinue | Where-Object { $_.FullName -ine $deskSc } | ForEach-Object {
        try {
            $cur = $wsh.CreateShortcut($_.FullName)
            if ($cur.Description -eq $desc -or $_.BaseName -ieq 'ZiAgent Desktop' -or ($cur.TargetPath -and $cur.TargetPath.StartsWith($homePrefix, [StringComparison]::OrdinalIgnoreCase))) { [void]$scList.Add($_.FullName) }
        } catch {}
    }
    $hasPub = [bool](Get-Command Publish-File -ErrorAction SilentlyContinue)
    foreach ($scPath in ($scList | Select-Object -Unique)) {
        try {
            $cur = if (Test-Path -LiteralPath $scPath) { $wsh.CreateShortcut($scPath) } else { $null }
            $shouldWrite = (-not $cur) -or ($cur.Description -eq $desc) -or
                ($cur.TargetPath -and $cur.TargetPath.StartsWith($homePrefix, [StringComparison]::OrdinalIgnoreCase)) -or
                ((Split-Path -Leaf $scPath) -match '^ZiAgent' -and (-not $cur.TargetPath -or -not (Test-Path -LiteralPath $cur.TargetPath)))
            if ($shouldWrite) {
                $writeLnk = { param($p); $sc = $wsh.CreateShortcut($p); $sc.TargetPath = $ExePath; $sc.Arguments = ''; $sc.WorkingDirectory = $Workspace; $sc.IconLocation = "$ExePath,0"; $sc.Description = $desc; $sc.Save() }
                if ($hasPub) { try { Publish-File $scPath $writeLnk '.lnk' } catch { & $writeLnk $scPath } } else { & $writeLnk $scPath }
            } elseif ($hasPub) { Write-Warning "Existing Desktop shortcut was preserved: $scPath" }
        } catch {}
    }
    try {
        if (-not ('ZiAgent.ShellNotify' -as [type])) { Add-Type -TypeDefinition 'using System; using System.Runtime.InteropServices; namespace ZiAgent { public static class ShellNotify { [DllImport("shell32.dll")] public static extern void SHChangeNotify(int e, uint f, IntPtr a, IntPtr b); } }' }
        [ZiAgent.ShellNotify]::SHChangeNotify(0x08000000, 0, [IntPtr]::Zero, [IntPtr]::Zero)
    } catch {}
    return $deskSc
}
'@
. ([scriptblock]::Create($shortcutHelperCode))

if ($needsInstall) {
    $stagingDir = Join-Path $desktopHome ($desktopActiveSlot + '.staging-' + [Guid]::NewGuid().ToString('N'))
    $backupDir = Join-Path $desktopHome ($desktopActiveSlot + '.old-' + [Guid]::NewGuid().ToString('N'))
    [void][IO.Directory]::CreateDirectory($stagingDir)
    Copy-Item -Path (Join-Path $desktopBuildDir '*') -Destination $stagingDir -Recurse -Force
    if (-not $DesktopOnly) {
        Copy-Item -LiteralPath $daemonSourceExe -Destination (Join-Path $stagingDir 'ziagent-daemon.exe') -Force
    }
    Copy-Item -LiteralPath $desktopIconSource -Destination (Join-Path $stagingDir 'ziagent.ico') -Force
    $manifestJson = [ordered]@{
        version = $desktopVersionName
        sha256 = $desktopExeHash
        daemon_sha256 = $daemonExeHash
        icon_sha256 = $iconHash
        bundle_sha256 = $bundlePayloadHash
    } | ConvertTo-Json -Depth 3
    [IO.File]::WriteAllText((Join-Path $stagingDir '.ziagent-version.json'), $manifestJson, [Text.UTF8Encoding]::new($false))

    $autoStageLocked = (-not $Relaunch -and -not $sanitizedInstance -and -not $Development -and (Test-DesktopDirLocked $desktopInstallDir -UiOnly:$DesktopOnly))
    if (($Stage -or $autoStageLocked) -and $pendingDir) {
        if (-not (Test-Path -LiteralPath (Join-Path $stagingDir 'ziagent-daemon.exe'))) {
            $fallbackDaemon = if (Test-Path -LiteralPath $daemonSourceExe) { $daemonSourceExe } elseif ($pendingDaemonExe -and (Test-Path -LiteralPath $pendingDaemonExe)) { $pendingDaemonExe } else { $installedDaemonExe }
            if ($fallbackDaemon -and (Test-Path -LiteralPath $fallbackDaemon)) {
                Copy-Item -LiteralPath $fallbackDaemon -Destination (Join-Path $stagingDir 'ziagent-daemon.exe') -Force
            }
        }
        $applyScript = "param([int]`$WaitPid = 0, [string]`$CurrentDir, [string]`$PendingDir, [string]`$LogFile, [string]`$LocalDir)`n" + $shortcutHelperCode + "`n" + @'
$ErrorActionPreference = 'Stop'
function Log([string]$m) { if ($LogFile) { [void][IO.Directory]::CreateDirectory((Split-Path -Parent $LogFile)); Add-Content -LiteralPath $LogFile -Value "$(Get-Date -Format o) $m" -Encoding UTF8 } }
$mtx = [Threading.Mutex]::new($false, 'Local\ZiAgentDesktopPendingApply_v1'); $hasMtx = $false
$backupDir = "$CurrentDir.old-" + [Guid]::NewGuid().ToString('N'); $desktopHome = Split-Path -Parent $CurrentDir
$activeFile = Join-Path $desktopHome 'active-desktop.json'; $launchWs = $env:USERPROFILE
try {
    $hasMtx = $mtx.WaitOne(5000)
    if (Test-Path -LiteralPath $activeFile) {
        try { $oldWs = [string](Get-Content -LiteralPath $activeFile -Raw | ConvertFrom-Json).workspace; if ($oldWs -and (Test-Path -LiteralPath $oldWs)) { $launchWs = $oldWs } } catch {}
    } elseif ($env:ZIAGENT_LAUNCH_CWD -and (Test-Path -LiteralPath $env:ZIAGENT_LAUNCH_CWD)) { $launchWs = $env:ZIAGENT_LAUNCH_CWD }
    $pendingExe = Join-Path $PendingDir 'ziagent_desktop.exe'
    if (-not (Test-Path -LiteralPath $pendingExe)) {
        Log "Pending apply skipped: $pendingExe missing"
        $curExe = Join-Path $CurrentDir 'ziagent_desktop.exe'
        if (Test-Path -LiteralPath $curExe) { Start-Process -FilePath $curExe -ArgumentList @('--pending-applied') -WorkingDirectory $launchWs | Out-Null }
        exit 0
    }
    Log "Pending apply started (wait_pid=$WaitPid)"
    if ($WaitPid -gt 0) { for ($i = 0; $i -lt 50; $i++) { if (-not (Get-Process -Id $WaitPid -ErrorAction SilentlyContinue)) { break }; Start-Sleep -Milliseconds 100 } }
    $normDir = $CurrentDir.TrimEnd('\', '/')
    foreach ($pname in @('ziagent_desktop', 'ziagent-daemon', 'ziagent-doctor')) {
        foreach ($p in (Get-Process -Name $pname -ErrorAction SilentlyContinue)) {
            try { if ($p.Path -and (Split-Path -Parent $p.Path).TrimEnd('\', '/') -ieq $normDir) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue; Wait-Process -Id $p.Id -Timeout 5 -ErrorAction SilentlyContinue } } catch {}
        }
    }
    if ($LocalDir -and (Test-Path -LiteralPath $LocalDir)) {
        Remove-Item -LiteralPath (Join-Path $LocalDir 'daemon.json') -Force -ErrorAction SilentlyContinue
        Get-ChildItem -LiteralPath $LocalDir -Filter '*.sock' -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue
    }
    if (Test-Path -LiteralPath $CurrentDir) {
        for ($attempt = 0; $attempt -lt 12; $attempt++) { try { [IO.Directory]::Move($CurrentDir, $backupDir); break } catch { if ($attempt -eq 11) { throw }; Start-Sleep -Milliseconds 250 } }
    }
    for ($attempt = 0; $attempt -lt 12; $attempt++) { try { [IO.Directory]::Move($PendingDir, $CurrentDir); break } catch { if ($attempt -eq 11) { throw }; Start-Sleep -Milliseconds 250 } }
    if (Test-Path -LiteralPath $backupDir) { Remove-Item -LiteralPath $backupDir -Recurse -Force -ErrorAction SilentlyContinue }
    Remove-Item -LiteralPath (Join-Path $CurrentDir 'apply-pending.ps1') -Force -ErrorAction SilentlyContinue
    $exe = Join-Path $CurrentDir 'ziagent_desktop.exe'
    $deskSc = Sync-ZiAgentShortcuts -DesktopHome $desktopHome -ExePath $exe -Workspace $launchWs
    try {
        $verObj = Get-Content -LiteralPath (Join-Path $CurrentDir '.ziagent-version.json') -Raw | ConvertFrom-Json
        $rec = [ordered]@{ version = $verObj.version; install_dir = $CurrentDir; binary = $exe; daemon = (Join-Path $CurrentDir 'ziagent-daemon.exe'); icon = (Join-Path $CurrentDir 'ziagent.ico'); shortcut = $deskSc; workspace = $launchWs; sha256 = $verObj.sha256; daemon_sha256 = $verObj.daemon_sha256; profile = 'release'; installed_at = (Get-Date).ToString('o') } | ConvertTo-Json -Depth 5
        [IO.File]::WriteAllText($activeFile, $rec, [Text.UTF8Encoding]::new($false))
    } catch {}
    Start-Process -FilePath $exe -ArgumentList @('--pending-applied') -WorkingDirectory $launchWs | Out-Null
    Log "Pending apply completed and relaunched $exe"
} catch {
    Log "Pending apply ERROR: $_"
    if (-not (Test-Path -LiteralPath $CurrentDir) -and (Test-Path -LiteralPath $backupDir)) { try { [IO.Directory]::Move($backupDir, $CurrentDir) } catch {} }
    $fallbackExe = Join-Path $CurrentDir 'ziagent_desktop.exe'
    if (Test-Path -LiteralPath $fallbackExe) { Start-Process -FilePath $fallbackExe -ArgumentList @('--pending-applied') -WorkingDirectory $launchWs | Out-Null }
    exit 1
} finally { if ($hasMtx) { try { $mtx.ReleaseMutex() } catch {} }; $mtx.Dispose() }
'@
        [IO.File]::WriteAllText((Join-Path $stagingDir 'apply-pending.ps1'), $applyScript, [Text.UTF8Encoding]::new($false))
        $pendingOld = Join-Path $desktopHome ('pending.old-' + [Guid]::NewGuid().ToString('N'))
        if (Test-Path -LiteralPath $pendingDir) { [IO.Directory]::Move($pendingDir, $pendingOld) }
        [IO.Directory]::Move($stagingDir, $pendingDir)
        if (Test-Path -LiteralPath $pendingOld) { Remove-Item -LiteralPath $pendingOld -Recurse -Force -ErrorAction SilentlyContinue }
        $stagedPending = $true
        Write-Host "Staged pending update ($desktopVersionName) at $pendingDir (will auto-apply on next restart)."
    } elseif ($Relaunch -and (Test-AncestorOwnsTargetProcesses -InstallDir $desktopInstallDir -LocalDir $instanceLocalDir -UiOnly:$DesktopOnly)) {
        # Self-update bootstrap: running target is an ancestor in same ProcessJob; break away asynchronously.
        [void][IO.Directory]::CreateDirectory($instanceLogsDir)
        $updaterPath = Join-Path $instanceLogsDir 'self-update.ps1'
        $updaterLog = Join-Path $instanceLogsDir 'updater.log'
        $uiOnlyInt = if ($DesktopOnly) { 1 } else { 0 }
        $launchArgStr = if ($sanitizedInstance) { "`"--instance=$sanitizedInstance`"" } else { '' }
        $updaterBody = @"
`$ErrorActionPreference = 'Stop'
`$log = '$($updaterLog -replace "'","''")'
function Log([string]`$m) { Add-Content -LiteralPath `$log -Value "`$(Get-Date -Format o) `$m" -Encoding UTF8 }
try {
    Log "Self-updater started (pid=`$PID, uiOnly=$uiOnlyInt)"
    Start-Sleep -Milliseconds 350
    `$installDir = '$($desktopInstallDir -replace "'","''")'
    `$stagingDir = '$($stagingDir -replace "'","''")'
    `$backupDir = '$($backupDir -replace "'","''")'
    `$localDir = '$($instanceLocalDir -replace "'","''")'
    `$normDir = `$installDir.TrimEnd('\', '/')
    `$names = if ($uiOnlyInt -eq 1) { @('ziagent_desktop') } else { @('ziagent_desktop', 'ziagent-daemon', 'ziagent-doctor') }
    foreach (`$pname in `$names) {
        foreach (`$p in (Get-Process -Name `$pname -ErrorAction SilentlyContinue)) {
            try {
                if (`$p.Path -and (Split-Path -Parent `$p.Path).TrimEnd('\', '/') -ieq `$normDir) {
                    Stop-Process -Id `$p.Id -Force -ErrorAction SilentlyContinue
                    Wait-Process -Id `$p.Id -Timeout 5 -ErrorAction SilentlyContinue
                }
            } catch {}
        }
    }
    if ($uiOnlyInt -eq 0 -and (Test-Path -LiteralPath `$localDir)) {
        Remove-Item -LiteralPath (Join-Path `$localDir 'daemon.json') -Force -ErrorAction SilentlyContinue
        Get-ChildItem -LiteralPath `$localDir -Filter '*.sock' -ErrorAction SilentlyContinue | Remove-Item -Force -ErrorAction SilentlyContinue
    }
    if ($uiOnlyInt -eq 1 -and (Test-Path -LiteralPath `$installDir)) {
        Get-ChildItem -LiteralPath `$stagingDir -Force | ForEach-Object {
            Copy-Item -LiteralPath `$_.FullName -Destination (Join-Path `$installDir `$_.Name) -Recurse -Force
        }
        Remove-Item -LiteralPath `$stagingDir -Recurse -Force -ErrorAction SilentlyContinue
    } else {
        if (Test-Path -LiteralPath `$installDir) {
            for (`$attempt = 0; `$attempt -lt 8; `$attempt++) {
                try {
                    [IO.Directory]::Move(`$installDir, `$backupDir)
                    break
                } catch {
                    if (`$attempt -eq 7) { throw }
                    Start-Sleep -Milliseconds 250
                }
            }
        }
        [IO.Directory]::Move(`$stagingDir, `$installDir)
        if (Test-Path -LiteralPath `$backupDir) { Remove-Item -LiteralPath `$backupDir -Recurse -Force -ErrorAction SilentlyContinue }
    }
    `$exe = Join-Path `$installDir 'ziagent_desktop.exe'
    `$ws = '$($resolvedWorkspace -replace "'","''")'
    `$argList = '$launchArgStr'
    if (`$argList) { Start-Process -FilePath `$exe -ArgumentList `$argList -WorkingDirectory `$ws | Out-Null }
    else { Start-Process -FilePath `$exe -WorkingDirectory `$ws | Out-Null }
    Log "Self-updater launched `$exe"
} catch {
    Log "Self-updater ERROR: `$_"
    exit 1
}
"@
        [IO.File]::WriteAllText($updaterPath, $updaterBody, [Text.UTF8Encoding]::new($false))
        $psExe = Join-Path $env:WINDIR 'System32\WindowsPowerShell\v1.0\powershell.exe'
        $cmdLine = "`"$psExe`" -NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$updaterPath`""
        $res = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{ CommandLine = $cmdLine }
        if ($res.ReturnValue -ne 0) { throw "Win32_Process.Create updater failed: $($res.ReturnValue)" }
        $deferredBreakaway = $true
        Write-Host "Spawned breakaway self-updater (pid=$($res.ProcessId), log=$updaterLog)"
    } else {
        try {
            if ($Relaunch) {
                Stop-ZiAgentManagedProcesses -InstallDir $desktopInstallDir -LocalDir $instanceLocalDir -UiOnly:$DesktopOnly
                $processesStopped = $true
            }
            if (Test-DesktopDirLocked $desktopInstallDir -UiOnly:$DesktopOnly) {
                if ($Relaunch) {
                    for ($attempt = 0; $attempt -lt 10; $attempt++) {
                        Start-Sleep -Milliseconds 200
                        if (-not (Test-DesktopDirLocked $desktopInstallDir -UiOnly:$DesktopOnly)) { break }
                    }
                }
                if (Test-DesktopDirLocked $desktopInstallDir -UiOnly:$DesktopOnly) {
                    throw "Existing ZiAgent process is locking $desktopInstallDir; close ZiAgent or pass -Relaunch"
                }
            }
            if ($DesktopOnly -and (Test-Path -LiteralPath $desktopInstallDir)) {
                Get-ChildItem -LiteralPath $stagingDir -Force | ForEach-Object {
                    Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $desktopInstallDir $_.Name) -Recurse -Force
                }
                Remove-Item -LiteralPath $stagingDir -Recurse -Force -ErrorAction SilentlyContinue
            } else {
                if (Test-Path -LiteralPath $desktopInstallDir) {
                    $movedOld = $false
                    for ($attempt = 0; $attempt -lt 6; $attempt++) {
                        try {
                            [IO.Directory]::Move($desktopInstallDir, $backupDir)
                            $movedOld = $true
                            break
                        } catch {
                            if ($attempt -eq 5) { throw }
                            Start-Sleep -Milliseconds 200
                        }
                    }
                    if (-not $movedOld) { throw "Failed to stage replacement for $desktopInstallDir" }
                }
                [IO.Directory]::Move($stagingDir, $desktopInstallDir)
                if (Test-Path -LiteralPath $backupDir) {
                    try { Remove-Item -LiteralPath $backupDir -Recurse -Force -ErrorAction SilentlyContinue } catch {}
                }
            }
        } finally {
            if (-not $deferredBreakaway -and (Test-Path -LiteralPath $stagingDir)) {
                try { Remove-Item -LiteralPath $stagingDir -Recurse -Force -ErrorAction SilentlyContinue } catch {}
            }
        }
    }
    if (-not $stagedPending -and $pendingDir -and (Test-Path -LiteralPath $pendingDir)) {
        try { Remove-Item -LiteralPath $pendingDir -Recurse -Force -ErrorAction SilentlyContinue } catch {}
    }
}

Get-ChildItem -LiteralPath $desktopHome -Directory -ErrorAction SilentlyContinue | Where-Object {
    $_.Name -match '^(desktop-(release|dev)-[0-9a-f]{12}|current(-[a-zA-Z0-9_-]+)?\.(old|staging)-.+|pending\.old-.+)$' -and
    -not ($deferredBreakaway -and $_.FullName -ieq $stagingDir) -and
    -not (Test-DesktopDirLocked $_.FullName)
} | ForEach-Object {
    try { Remove-Item -LiteralPath $_.FullName -Recurse -Force -ErrorAction SilentlyContinue } catch {}
}

$desktopShortcutPath = if (-not $NoDesktopShortcut -and -not $sanitizedInstance) {
    Sync-ZiAgentShortcuts -DesktopHome $desktopHome -ExePath $installedDesktopExe -Workspace $resolvedWorkspace
} else { $null }

$activeDesktopFile = Join-Path $desktopHome 'active-desktop.json'
if (-not $sanitizedInstance -and -not $stagedPending) {
    $desktopRecord = [ordered]@{
        version = $desktopVersionName
        install_dir = $desktopInstallDir
        binary = $installedDesktopExe
        daemon = $installedDaemonExe
        icon = $installedDesktopIcon
        shortcut = $desktopShortcutPath
        workspace = $resolvedWorkspace
        sha256 = $desktopExeHash
        daemon_sha256 = $daemonExeHash
        profile = $buildProfile
        installed_at = (Get-Date).ToString('o')
    } | ConvertTo-Json -Depth 5
    Publish-File $activeDesktopFile { param($temporary) [IO.File]::WriteAllText($temporary, $desktopRecord, [Text.UTF8Encoding]::new($false)) }
}

$desktopResult = [pscustomobject]@{
    version = $desktopVersionName
    instance = $(if ($sanitizedInstance) { $sanitizedInstance } else { 'prod' })
    install_dir = $desktopInstallDir
    binary = $installedDesktopExe
    daemon = $installedDaemonExe
    icon = $installedDesktopIcon
    shortcut = $desktopShortcutPath
    workspace = $resolvedWorkspace
    config = $userConfiguration
    profile = $buildProfile
    sha256 = $desktopExeHash
    breakaway_updater = $deferredBreakaway
    staged_pending = $stagedPending
    pending_dir = $(if ($stagedPending) { $pendingDir } else { $null })
}

if ($Relaunch -and -not $deferredBreakaway -and -not $stagedPending) {
    if (-not $processesStopped) {
        Stop-ZiAgentManagedProcesses -InstallDir $desktopInstallDir -LocalDir $instanceLocalDir -UiOnly:$DesktopOnly
    }
    $launchTarget = $desktopResult.binary
    $launchWorkspace = $desktopResult.workspace
    if ($launchTarget -and (Test-Path -LiteralPath $launchTarget)) {
        if ($launchArgs.Count -gt 0) {
            [void](Start-Process -FilePath $launchTarget -ArgumentList $launchArgs -WorkingDirectory $launchWorkspace -PassThru)
        } else {
            [void](Start-Process -FilePath $launchTarget -WorkingDirectory $launchWorkspace -PassThru)
        }
    }
}

$desktopResult
