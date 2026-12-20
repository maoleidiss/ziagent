#requires -Version 5.1
# Compile Setup.cs with two release fixtures and one unsafe payload, all in a temp folder.
# No real binaries are launched; --no-shortcuts also suppresses HKCU registration.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression.FileSystem
$root = Join-Path ([IO.Path]::GetTempPath()) ('ziagent-setup-test-' + [guid]::NewGuid().ToString('N'))
$source = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'Setup.cs'))
$csc = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
$target = Join-Path $root 'test install'
$marker = Join-Path $target '.ziagent-setup.json'
$manifest = Join-Path $target '.ziagent-installed-files'
$desktop = Join-Path $target 'ziagent_desktop.exe'
$workspace = Join-Path $target 'Workspaces\example\user.txt'
$foreign = Join-Path $target 'empty user dir'
$junction = Join-Path $target 'data'
$outside = Join-Path $root 'outside'

function Put([string]$path, [string]$value) {
    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($path))
    [IO.File]::WriteAllText($path, $value)
}
function Assert([bool]$ok, [string]$message) { if (-not $ok) { throw $message } }
function Build-Stub([string]$version, [string]$extra) {
    $payload = Join-Path $root $version
    Put "$payload\ziagent_desktop.exe" "fake $version"
    Put "$payload\data\assets\test.bin" "test $version"
    Put "$payload\$extra" $version
    Put "$payload.cs" ($source.Replace('__VERSION__', $version).Replace('__APPID__', 'ZiAgent.Test').Replace('__DEFAULTDIR__', $root.Replace('\','\\')))
    $flags = @('/nologo', '/target:winexe', '/platform:anycpu', '/optimize+', '/codepage:65001', '/utf8output',
        '/r:System.Windows.Forms.dll', '/r:System.Drawing.dll', '/r:System.IO.Compression.dll', '/r:System.IO.Compression.FileSystem.dll')
    $allowed = @('ziagent_desktop.exe', 'data\assets\test.bin', $extra, 'Uninstall-ZiAgent.exe') -join '", @"'
    Put "$payload-uninstall.cs" ([IO.File]::ReadAllText("$payload.cs").Replace('__UNINSTALL_PATHS__', $allowed))
    & $csc @flags /define:UNINSTALLER "/out:$payload\Uninstall-ZiAgent.exe" "$payload-uninstall.cs" | Out-Host
    Assert ($LASTEXITCODE -eq 0) 'Uninstaller compilation failed'
    $helper = [Reflection.Assembly]::Load([IO.File]::ReadAllBytes("$payload\Uninstall-ZiAgent.exe"))
    Assert ($helper.GetManifestResourceNames().Length -eq 0) 'Uninstaller must not embed any resources'
    [IO.Compression.ZipFile]::CreateFromDirectory($payload, "$payload.zip")
    & $csc @flags "/out:$payload.exe" "/resource:$payload.zip,ZiAgentPayload.zip" "$payload.cs" | Out-Host
    Assert ($LASTEXITCODE -eq 0) 'Setup fixture compilation failed'
    return "$payload.exe"
}
function Run-Stub([string]$setup, [switch]$Uninstall, [switch]$ExpectFailure, [string]$Dir = $target) {
    $arguments = '--silent --no-shortcuts --no-launch --dir="' + $Dir + '"'
    if ($Uninstall) { $arguments += ' --uninstall' }
    $info = [Diagnostics.ProcessStartInfo]::new($setup, $arguments)
    $info.UseShellExecute = $false
    $info.RedirectStandardError = $true
    $process = [Diagnostics.Process]::Start($info)
    try {
        if (!$process.WaitForExit(30000)) { $process.Kill(); throw "Timeout: $arguments" }
        $expected = if ($ExpectFailure) { 1 } else { 0 }
        Assert ($process.ExitCode -eq $expected) "Expected $expected, got $($process.ExitCode): $arguments $($process.StandardError.ReadToEnd())"
    } finally { $process.Dispose() }
}

try {
    $v1 = Build-Stub '1.0.0' 'old.dll'
    $v2 = Build-Stub '1.1.0' 'new.dll'
    $unsafe = Build-Stub '1.2.0' 'Workspaces\example\user.txt'
    Run-Stub $v1 -Dir (Join-Path $root '%ZIAGENT_TEST_UNSET_DIR%\app') -ExpectFailure
    $unicodeDir = Join-Path $root ([string][char]0x65b0 + [char]0x673a + ' app')
    Run-Stub $v1 -Dir $unicodeDir
    Assert (Test-Path (Join-Path $unicodeDir 'ziagent_desktop.exe')) 'Unicode destination failed'
    Run-Stub $v1 -Dir $unicodeDir -Uninstall
    Write-Host 'PASS: Unicode destination and missing environment variable'
    Run-Stub $unsafe -ExpectFailure
    Assert (!(Test-Path $workspace) -and !(Test-Path $marker)) 'Unsafe payload was accepted'
    Put $desktop 'unowned'
    Run-Stub $v1 -ExpectFailure
    Run-Stub $v1 -ExpectFailure
    Assert (([IO.File]::ReadAllText($desktop) -eq 'unowned') -and !(Test-Path $marker)) 'Unmarked folder was claimed'
    [IO.File]::Delete($desktop)
    Run-Stub $v1
    Assert ((Test-Path $manifest) -and ([IO.File]::ReadAllText($desktop) -eq 'fake 1.0.0')) 'Fresh installation failed'
    Put $workspace 'workspace'
    Put "$target\personal.txt" 'personal'
    [void][IO.Directory]::CreateDirectory($foreign)
    Put "$target\new.dll" 'mine'
    Run-Stub $v2 -ExpectFailure
    Assert (([IO.File]::ReadAllText("$target\new.dll") -eq 'mine') -and ([IO.File]::ReadAllText($desktop) -eq 'fake 1.0.0')) 'Upgrade overwrote an unowned file'
    [IO.File]::Delete("$target\new.dll")
    Run-Stub $v2
    Assert (([IO.File]::ReadAllText($desktop) -eq 'fake 1.1.0') -and !(Test-Path "$target\old.dll") -and (Test-Path "$target\new.dll")) 'Upgrade failed'
    Write-Host 'PASS: compiled, installed, upgraded, refused foreign collisions, removed obsolete files'

    $original = [IO.File]::ReadAllText($manifest)
    [IO.File]::Delete($manifest)
    Run-Stub $v2 -Uninstall -ExpectFailure
    Assert ((Test-Path $marker) -and (Test-Path $desktop)) 'Missing modern manifest treated as a legacy install'
    foreach ($bad in 'personal.txt', 'WORKSPACES/example/user.txt', '..\outside\note.txt', $workspace, 'data\..\personal.txt') {
        Put $manifest ($original + $bad + "`r`n")
        Run-Stub $v2 -Uninstall -ExpectFailure
        Assert ((Test-Path $desktop) -and (Test-Path $workspace) -and (Test-Path "$target\personal.txt")) "Unsafe manifest entry: $bad"
    }
    Put $manifest $original
    [IO.Directory]::Move($junction, $outside)
    [void](New-Item -ItemType Junction -Path $junction -Target $outside)
    try {
        Run-Stub $v1 -ExpectFailure
        Run-Stub $v2 -Uninstall -ExpectFailure
        Run-Stub $v1 -Dir "$junction\nested" -ExpectFailure
        Assert (([IO.File]::ReadAllText("$outside\assets\test.bin") -eq 'test 1.1.0') -and !(Test-Path "$outside\nested")) 'Junction was followed'
    } finally { [IO.Directory]::Delete($junction, $false) }
    [IO.Directory]::Move($outside, $junction)
    Write-Host 'PASS: protected workspaces and rejected traversal, absolute paths and junctions'

    foreach ($locked in $desktop, $marker, $manifest) {
        $lock = [IO.File]::Open($locked, 'Open', 'Read', 'None')
        try { Run-Stub $v2 -Uninstall -ExpectFailure } finally { $lock.Dispose() }
        Assert ((Test-Path $marker) -and (Test-Path $manifest) -and (Test-Path $desktop)) 'Lock destroyed retry metadata'
    }
    [void][IO.Directory]::CreateDirectory("$outside\empty")
    $unknown = Join-Path $target 'user junction'
    [void](New-Item -ItemType Junction -Path $unknown -Target $outside)
    try {
        Run-Stub $v2 -Uninstall
        Assert ((Test-Path "$outside\empty") -and (Test-Path $unknown)) 'Unknown junction was traversed or removed'
    } finally { [IO.Directory]::Delete($unknown, $false) }
    Assert (!(Test-Path $marker) -and !(Test-Path $manifest) -and !(Test-Path $desktop) -and !(Test-Path $junction)) 'Uninstall left application files'
    Assert (([IO.File]::ReadAllText($workspace) -eq 'workspace') -and ([IO.File]::ReadAllText("$target\personal.txt") -eq 'personal') -and (Test-Path $foreign)) 'Uninstall removed user data'
    Write-Host 'PASS: lock retry, manifest-only cleanup, workspace and unknown directory retention'

    $legacy = Join-Path $root 'legacy'
    foreach ($action in 'upgrade', 'uninstall') {
        Run-Stub $v1 -Dir $legacy
        [IO.File]::Delete("$legacy\.ziagent-installed-files")
        [IO.File]::Delete("$legacy\Uninstall-ZiAgent.exe")
        Put "$legacy\.ziagent-setup.json" '{"version":"1.0.0","installed_at":"2025-01-01T00:00:00"}'
        Put "$legacy\Workspaces\test.txt" 'keep'
        if ($action -eq 'upgrade') {
            Run-Stub $v2 -Dir $legacy
            Assert ((Test-Path "$legacy\.ziagent-installed-files") -and ([IO.File]::ReadAllText("$legacy\ziagent_desktop.exe") -eq 'fake 1.1.0')) 'Legacy upgrade failed'
            Run-Stub $v2 -Dir $legacy -Uninstall
        } else { Run-Stub $v1 -Dir $legacy -Uninstall }
        Assert (!(Test-Path "$legacy\ziagent_desktop.exe") -and (Test-Path "$legacy\Workspaces\test.txt")) 'Legacy removal failed'
        $legacy = Join-Path $root 'legacy-direct'
    }
    Write-Host 'PASS: marker-only legacy upgrade and removal'

    $standalone = Join-Path $root "offline & user's app"
    Run-Stub $v2 -Dir $standalone
    $helper = Join-Path $standalone 'Uninstall-ZiAgent.exe'
    Put "$standalone\personal.txt" 'keep'
    $list = Join-Path $standalone '.ziagent-installed-files'
    $clean = [IO.File]::ReadAllText($list)
    $paths = @([IO.File]::ReadAllLines($list) | Select-Object -Skip 1) + 'personal.txt'
    $sha = [Security.Cryptography.SHA256]::Create()
    try { $digest = [Convert]::ToBase64String($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes(($paths -join "`n")))) }
    finally { $sha.Dispose() }
    Put $list ("sha256:$digest`r`n" + ($paths -join "`r`n"))
    Run-Stub $v2 -Uninstall -Dir $standalone -ExpectFailure
    [IO.File]::Delete($v2)
    Run-Stub $helper -Uninstall -Dir $standalone -ExpectFailure
    Assert ((Test-Path $helper) -and (Test-Path "$standalone\personal.txt")) 'Forged list accepted'
    Put $list $clean
    $linked = Join-Path $standalone 'data'
    $other = Join-Path $root 'other'
    [IO.Directory]::Move($linked, $other)
    [void](New-Item -ItemType Junction -Path $linked -Target $other)
    try {
        Run-Stub $helper -Uninstall -Dir $standalone -ExpectFailure
        Assert ((Test-Path $helper) -and (Test-Path "$other\assets\test.bin")) 'Standalone uninstaller followed a junction'
    } finally { [IO.Directory]::Delete($linked, $false) }
    [IO.Directory]::Move($other, $linked)
    $lock = [IO.File]::Open("$standalone\new.dll", 'Open', 'Read', 'None')
    try { Run-Stub $helper -Uninstall -Dir $standalone -ExpectFailure } finally { $lock.Dispose() }
    Assert ((Test-Path $helper) -and (Test-Path $list)) 'Locked file removed standalone uninstall entry'
    Run-Stub $helper -Uninstall -Dir $standalone
    for ($i=0; $i -lt 100 -and (Get-ChildItem -LiteralPath $standalone -Filter '.ziagent-*.tmp'); $i++) { Start-Sleep -Milliseconds 100 }
    Assert (([IO.File]::ReadAllText("$standalone\personal.txt") -eq 'keep') -and (@(Get-ChildItem -LiteralPath $standalone -Force).Count -eq 1)) 'Standalone uninstall did not remove only its own files'
    Write-Host 'PASS: standalone uninstaller, forged manifest rejected, self-cleanup after deleting setup'
} finally {
    if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
