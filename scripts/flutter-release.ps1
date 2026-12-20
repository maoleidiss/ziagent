# Flutter embeds the generated registrant URI in the AOT image. Give it a
# package URI during compilation; never rewrite an AOT image or a signed APK.
function Invoke-ReleaseFlutter([string]$Flutter, [string[]]$BuildArgs) {
    $pc = (Resolve-Path -LiteralPath '.dart_tool/package_config.json').Path
    $original = [IO.File]::ReadAllBytes($pc)
    $config = [Text.Encoding]::UTF8.GetString($original) | ConvertFrom-Json
    $name = 'ziagent_generated_plugins'
    if ($config.configVersion -ne 2 -or $config.packages.name -contains $name) {
        throw 'Unexpected package map or concurrent release build. Run flutter pub get and retry.'
    }
    $config.packages += [pscustomobject]@{name=$name; rootUri='flutter_build/'; packageUri=''; languageVersion='3.14'}
    $mapped = [Text.Encoding]::UTF8.GetBytes(($config | ConvertTo-Json -Depth 12))
    $tmp = $pc + '.' + [guid]::NewGuid().ToString('N')
    $backup = $tmp + '.original'
    try {
        [IO.File]::WriteAllBytes($tmp, $mapped)
        [IO.File]::Replace($tmp, $pc, $backup)
        try {
            if (![Linq.Enumerable]::SequenceEqual([IO.File]::ReadAllBytes($backup), $original)) { throw 'Package map changed during preparation' }
            # Change the build key too: Gradle may reuse the previous, path-bearing snapshot.
            & $Flutter @BuildArgs --no-pub --dart-define=ZIAGENT_RELEASE_PATHS=package
            if ($LASTEXITCODE -ne 0) { throw 'Flutter release build failed' }
        } finally {
            if (![Linq.Enumerable]::SequenceEqual([IO.File]::ReadAllBytes($pc), $mapped)) {
                throw 'Package map changed independently; kept new file and original backup. Run flutter pub get.'
            }
            [IO.File]::Replace($backup, $pc, $tmp)
        }
    } finally {
        if (Test-Path -LiteralPath $tmp) { Remove-Item -LiteralPath $tmp -Force }
    }
}

function Assert-ReleaseBytes([byte[]]$Bytes, [string]$Name, [string]$Root) {
    $text = [Text.Encoding]::UTF8.GetString($Bytes)
    $wide = [Text.Encoding]::Unicode.GetString($Bytes)
    foreach ($marker in @($env:USERNAME, $env:COMPUTERNAME, $env:USERPROFILE, $Root)) {
        if (!$marker -or $marker.Length -lt 3) { continue }
        foreach ($value in @($marker, $marker.Replace('\','/'))) {
            if ($text.IndexOf($value, [StringComparison]::OrdinalIgnoreCase) -ge 0 -or $wide.IndexOf($value, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                throw "Personal build marker in $Name"
            }
        }
    }
    if ($Name -match '(^|[\\/])(lib)?app\.so$' -and $text -match 'file:///[^\x00\r\n]*dart_plugin_registrant\.dart') {
        throw "Absolute Flutter registrant URI in $Name"
    }
}

function Assert-ReleaseApk([string]$Path, [string]$Root) {
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::OpenRead($Path)
    try {
        $found = $false
        foreach ($entry in $zip.Entries) {
            if ($entry.Name -match '^(key\.properties|local\.properties|\.env|config\.json)$|\.(jks|keystore|p12|jsonl)$') { throw 'Private file in APK' }
            if ($entry.FullName -match '^lib/[^/]+/libapp\.so$') { $found = $true }
            $stream = $entry.Open()
            $buffer = New-Object IO.MemoryStream
            try {
                $stream.CopyTo($buffer)
                Assert-ReleaseBytes $buffer.ToArray() $entry.FullName $Root
            } finally { $buffer.Dispose(); $stream.Dispose() }
        }
        if (!$found) { throw 'Missing AOT library in APK' }
    } finally { $zip.Dispose() }
}
