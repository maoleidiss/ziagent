#requires -Version 5.1
<#
.SYNOPSIS
  Build the one-click ZiAgent Desktop Setup executable (Windows), clean-check the payload, and
  emit a portable ZIP plus a machine-readable manifest.

.DESCRIPTION
  1. Optionally builds the desktop app + daemon through scripts/install-ziagent.ps1.
  2. Stages a strictly whitelisted payload (compiled app files, daemon binary, legal texts).
  3. Runs a clean gate: rejects personal paths/usernames, model configuration or keys, request
     data, session history, and stale backups; reports what matched before failing.
  4. Compiles a small WinForms installer executable ("Setup.exe") with the payload appended as a
     resource, plus a portable ZIP and manifest.

  Default install path offered by Setup: %LOCALAPPDATA%\Programs\ZiAgent
  Runtime user data lives in %USERPROFILE%\.ziagent and is never packaged or modified by Setup.

.EXAMPLE
  powershell -NoProfile -File scripts/package-setup.ps1 -SkipBuild
  powershell -NoProfile -File scripts/package-setup.ps1
#>
param(
    [switch]$SkipBuild,
    [switch]$Online,
    [string]$Version,
    [string]$OutputDir
)

$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
if ($projectRoot -notmatch '^[A-Za-z]:\\' -or $projectRoot -match '[^\x20-\x7E]') {
    throw "Setup packaging requires an ASCII project path; got: $projectRoot"
}

if (-not $SkipBuild) {
    $installScript = Join-Path $PSScriptRoot 'install-ziagent.ps1'
    $installArgs = @('-Desktop', '-Serve', '-Relaunch')
    if (-not $Online) { $installArgs += '-Offline' }
    & powershell -NoProfile -File $installScript @installArgs | Out-Host
    if ($LASTEXITCODE -ne 0) { throw 'Desktop/daemon build failed; cannot package Setup' }
}

$pubspec = Get-Content -LiteralPath (Join-Path $projectRoot 'apps/desktop/pubspec.yaml') -Raw
$m = [regex]::Match($pubspec, '(?m)^version:\s*([0-9]+\.[0-9]+\.[0-9]+)\+([0-9]+)\s*(?:#.*)?$')
if (-not $m.Success) { throw 'Cannot read version+build from apps/desktop/pubspec.yaml' }
$appVersion = $m.Groups[1].Value
if ($Version -and $Version -cne $appVersion) { throw "Requested version $Version does not match pubspec $appVersion" }
$desktopVersion = $appVersion + '+' + $m.Groups[2].Value

$releaseDir = Join-Path $projectRoot 'apps\desktop\build\windows\x64\runner\Release'
$daemonExe = Join-Path $projectRoot 'target\release\ziagent-daemon.exe'
$desktopExe = Join-Path $releaseDir 'ziagent_desktop.exe'
foreach ($required in @($desktopExe, (Join-Path $releaseDir 'flutter_windows.dll'), $daemonExe)) {
    if (-not (Test-Path -LiteralPath $required)) { throw "Missing release artifact: $required (build first or drop -SkipBuild)" }
}
$desktopInfo = [Diagnostics.FileVersionInfo]::GetVersionInfo($desktopExe)
if ($desktopInfo.ProductName -cne 'ZiAgent Desktop') { throw 'Release desktop binary is missing ZiAgent branding' }
if ($desktopInfo.ProductVersion -cne $desktopVersion) {
    throw "Release desktop version $($desktopInfo.ProductVersion) does not match pubspec $desktopVersion. Rebuild before packaging."
}

# App-local redistribution: only the desktop x64 CRT from Visual Studio 18's Redist tree.
# Never harvest DLLs from System32, the IDE, onecore or debug_nonredist.
function Get-DesktopCrt {
    $roots = foreach ($base in @(${env:ProgramFiles(x86)}, $env:ProgramFiles)) {
        if ($base) { Join-Path $base 'Microsoft Visual Studio\18\*' }
    }
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    if (Test-Path -LiteralPath $vswhere) {
        $roots += @(& $vswhere -products '*' -version '[18.0,19.0)' -property installationPath)
    }
    $candidates = foreach ($root in ($roots | Select-Object -Unique)) {
        Get-ChildItem -Path (Join-Path $root 'VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT') -Directory -ErrorAction SilentlyContinue |
            Where-Object { $_.Parent.Parent.Name -match '^\d+\.\d+\.\d+(\.\d+)?$' }
    }
    $crt = $candidates | Sort-Object { [version]$_.Parent.Parent.Name } -Descending | Select-Object -First 1
    if (-not $crt) { throw 'Missing Visual Studio 18 VC Redist x64 desktop CRT' }
    $dlls = Get-ChildItem -LiteralPath $crt.FullName -Filter '*.dll' -File
    foreach ($required in 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll') {
        if ($dlls.Name -notcontains $required) { throw "Missing $required in $($crt.FullName)" }
    }
    return $dlls
}
$crtDlls = @(Get-DesktopCrt)

$stageRoot = Join-Path $env:TEMP ('ziagent-setup-stage-' + [Guid]::NewGuid().ToString('N'))
$payloadDir = Join-Path $stageRoot 'payload'
[void][IO.Directory]::CreateDirectory($payloadDir)

$blockedNames = @('config.json', '.env', '.env.*', 'provider_secrets.json', '*.key', '*.pem', '*.pfx',
    '*.p12', '*.prev.exe', '*.bak', '*.old', '*.tmp', '*.log', '*.jsonl', 'session.json', 'active-desktop.json',
    '.ziagent-installed-files', '.ziagent-setup.json', 'Uninstall-ZiAgent.exe')
$blockedPathParts = @('.ziagent', 'sessions', 'logs', 'blobs', 'instances', 'Workspaces')
function Test-BlockedPath([string]$rel) {
    $leaf = Split-Path -Leaf $rel
    foreach ($pat in $blockedNames) { if ($leaf -like $pat) { return $true } }
    foreach ($part in ($rel -split '[\\/]')) { if ($blockedPathParts -contains $part) { return $true } }
    return $false
}

# Keep this explicit: a dirty build directory is not a release manifest.
$allowed = @('ziagent_desktop.exe', 'flutter_windows.dll', 'desktop_drop_plugin.dll',
    'file_selector_windows_plugin.dll', 'irondash_engine_context_plugin.dll', 'native_assets.json',
    'super_native_extensions_plugin.dll', 'super_native_extensions.dll', 'url_launcher_windows_plugin.dll',
    'webview_windows_plugin.dll', 'WebView2Loader.dll', 'data\app.so', 'data\icudtl.dat',
    'data\flutter_assets\AssetManifest.bin', 'data\flutter_assets\FontManifest.json',
    'data\flutter_assets\NativeAssetsManifest.json', 'data\flutter_assets\NOTICES.Z',
    'data\flutter_assets\assets\images\c2.webp', 'data\flutter_assets\assets\images\ziagent-app.png',
    'data\flutter_assets\packages\material_ui\shaders\ink_sparkle.frag',
    'data\flutter_assets\shaders\aurora_desk.frag', 'data\flutter_assets\shaders\ink_sparkle.frag',
    'data\flutter_assets\shaders\stretch_effect.frag')
$copied = New-Object System.Collections.Generic.List[object]
foreach ($rel in $allowed) {
    $source = Join-Path $releaseDir $rel
    if (!(Test-Path -LiteralPath $source -PathType Leaf) -or (Test-BlockedPath $rel)) { throw "Invalid or missing release file: $rel" }
    $node = Get-Item -LiteralPath $source
    while ($node) {
        if ($node.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw "Linked release file: $rel" }
        if ($node.FullName -eq $releaseDir) { break }
        $node = if ($node -is [IO.FileInfo]) { $node.Directory } else { $node.Parent }
    }
    if (!$node) { throw "Outside release directory: $rel" }
    $dest = Join-Path $payloadDir $rel
    [void][IO.Directory]::CreateDirectory((Split-Path -Parent $dest))
    Copy-Item -LiteralPath $source -Destination $dest -Force
    $copied.Add([pscustomobject]@{ path = $rel; sha256 = (Get-FileHash -LiteralPath $dest -Algorithm SHA256).Hash.ToLowerInvariant() })
}
foreach ($dll in $crtDlls) {
    $dest = Join-Path $payloadDir $dll.Name
    Copy-Item -LiteralPath $dll.FullName -Destination $dest
    $copied.Add([pscustomobject]@{ path = $dll.Name; sha256 = (Get-FileHash -LiteralPath $dest -Algorithm SHA256).Hash.ToLowerInvariant() })
}
if (Test-BlockedPath 'ziagent-daemon.exe') { throw 'Daemon artifact unexpectedly matches the blocklist' }
Copy-Item -LiteralPath $daemonExe -Destination (Join-Path $payloadDir 'ziagent-daemon.exe') -Force
$copied.Add([pscustomobject]@{ path = 'ziagent-daemon.exe'; sha256 = (Get-FileHash -LiteralPath (Join-Path $payloadDir 'ziagent-daemon.exe') -Algorithm SHA256).Hash.ToLowerInvariant() })
foreach ($legal in @('LICENSE.md', 'THIRD_PARTY_NOTICES.md')) {
    $src = Join-Path $projectRoot $legal
    if (Test-Path -LiteralPath $src) {
        Copy-Item -LiteralPath $src -Destination (Join-Path $payloadDir $legal) -Force
        $copied.Add([pscustomobject]@{ path = $legal; sha256 = (Get-FileHash -LiteralPath (Join-Path $payloadDir $legal) -Algorithm SHA256).Hash.ToLowerInvariant() })
    }
}

# Clean gate: only file-level exclusions and actual personal markers in binaries.
# (Literal filenames such as 'provider_secrets.json' appear in ordinary application strings;
# the file whitelist above already guarantees no such file can be packaged.)
$problems = New-Object System.Collections.Generic.List[string]
. (Join-Path $PSScriptRoot 'flutter-release.ps1')
foreach ($entry in $copied) {
    if (Test-BlockedPath $entry.path) { $problems.Add("blocked artifact: $($entry.path)"); continue }
    $full = Join-Path $payloadDir $entry.path
    try { Assert-ReleaseBytes ([IO.File]::ReadAllBytes($full)) $entry.path $projectRoot }
    catch { $problems.Add($_.Exception.Message) }
}
if ($problems.Count -gt 0) {
    Remove-Item -LiteralPath $stageRoot -Recurse -Force -ErrorAction SilentlyContinue
    throw ("Setup payload failed clean check (release binaries contain build-machine markers):`n  " + ($problems -join "`n  "))
}
if (-not ($copied.path -contains 'ziagent_desktop.exe')) { throw 'Payload is missing ziagent_desktop.exe' }

$manifest = [ordered]@{
    name = 'ZiAgent Desktop'
    version = $appVersion
    built_at = (Get-Date).ToString('o')
    files = @($copied | Sort-Object path)
} | ConvertTo-Json -Depth 5
[IO.File]::WriteAllText((Join-Path $stageRoot 'payload-manifest.json'), $manifest, [Text.UTF8Encoding]::new($false))
Write-Host "Payload clean: $($copied.Count) files"

if (-not $OutputDir) { $OutputDir = Join-Path $projectRoot 'artifacts\setup' }
[void][IO.Directory]::CreateDirectory($OutputDir)

Add-Type -AssemblyName System.IO.Compression.FileSystem
$zipPath = Join-Path $OutputDir ("ZiAgent-" + $appVersion + "-windows-x64-portable.zip")
if (Test-Path -LiteralPath $zipPath) { Remove-Item -LiteralPath $zipPath -Force }
[IO.Compression.ZipFile]::CreateFromDirectory($payloadDir, $zipPath, [IO.Compression.CompressionLevel]::Optimal, $false)

$appId = 'ZiAgent.Desktop.{8E3C4E4E-6C2B-4B6A-9A5D-2E3C1D2F4A11}'
$defaultDir = '%LOCALAPPDATA%\Programs\ZiAgent'
$csPath = Join-Path $PSScriptRoot 'setup\Setup.cs'
if (-not (Test-Path -LiteralPath $csPath)) { throw "Setup source not found: $csPath" }
$cs = [IO.File]::ReadAllText($csPath, [Text.UTF8Encoding]::new($false))
$cs = $cs.Replace('__VERSION__', $appVersion).Replace('__APPID__', $appId).Replace('__DEFAULTDIR__', $defaultDir.Replace('\', '\\'))

$stubDir = Join-Path $stageRoot 'stub'
[void][IO.Directory]::CreateDirectory($stubDir)
$stagedCs = Join-Path $stubDir 'Setup.cs'
[IO.File]::WriteAllText($stagedCs, $cs, [Text.UTF8Encoding]::new($false))
$stubZip = Join-Path $stubDir 'payload.zip'
$stubExe = Join-Path $stubDir 'stub.exe'
$csc = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
if (-not (Test-Path -LiteralPath $csc)) { throw "C# compiler not found: $csc" }
$cscArgs = @('/nologo', '/target:winexe', '/platform:anycpu', '/optimize+', '/codepage:65001', '/utf8output',
    '/r:System.Windows.Forms.dll', '/r:System.Drawing.dll', '/r:System.IO.Compression.dll', '/r:System.IO.Compression.FileSystem.dll')
# The portable ZIP needs no uninstaller. The installed copy contains only the file
# allowlist and code, not a second copy of the application or the downloaded setup.
$uninstaller = Join-Path $payloadDir 'Uninstall-ZiAgent.exe'
$uninstallCs = Join-Path $stubDir 'Uninstall.cs'
$allowed = (@($copied.path) + 'Uninstall-ZiAgent.exe') -join '", @"'
[IO.File]::WriteAllText($uninstallCs, $cs.Replace('__UNINSTALL_PATHS__', $allowed), [Text.UTF8Encoding]::new($false))
& $csc @cscArgs /define:UNINSTALLER "/out:$uninstaller" $uninstallCs
if ($LASTEXITCODE -ne 0) { throw 'Uninstaller compilation failed' }
[IO.Compression.ZipFile]::CreateFromDirectory($payloadDir, $stubZip, [IO.Compression.CompressionLevel]::Optimal, $false)
& $csc @cscArgs "/out:$stubExe" "/resource:$stubZip,ZiAgentPayload.zip" $stagedCs
if ($LASTEXITCODE -ne 0) { throw 'Installer stub compilation failed' }

$setupPath = Join-Path $OutputDir ("ZiAgent-Setup-" + $appVersion + ".exe")
if (Test-Path -LiteralPath $setupPath) { Remove-Item -LiteralPath $setupPath -Force }
[IO.File]::Copy($stubExe, $setupPath, $true)
Copy-Item -LiteralPath (Join-Path $stageRoot 'payload-manifest.json') -Destination (Join-Path $OutputDir 'payload-manifest.json') -Force
Remove-Item -LiteralPath $stageRoot -Recurse -Force -ErrorAction SilentlyContinue

[pscustomobject]@{
    version = $appVersion
    setup = $setupPath
    setup_sha256 = (Get-FileHash -LiteralPath $setupPath -Algorithm SHA256).Hash.ToLowerInvariant()
    portable_zip = $zipPath
    portable_sha256 = (Get-FileHash -LiteralPath $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
    manifest = (Join-Path $OutputDir 'payload-manifest.json')
    files = $copied.Count
}
