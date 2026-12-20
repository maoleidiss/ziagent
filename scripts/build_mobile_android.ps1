<#
.SYNOPSIS
    构建 ZiAgent Android 17 (API 37) 正式包（单栈 Rust libziagent_net.so + Flutter AOT APK）。
.DESCRIPTION
    1. 校验 Open Design 移动端 Token 与着色器未漂移；
    2. 自动探测 Android SDK / JDK 21，使用 cargo-ndk 编译目标 ABI（默认仅编入 arm64-v8a 真机；需要模拟器时可传 -Abi arm64-v8a,x86_64）libziagent_net.so；
    3. 同步 local.properties 并调用 Flutter 构建 release / debug APK，校验产物大小与路径。
    4. 构建成功后由执行端（AI）经 QQ 通道（im_send）自动推送正式 APK 给用户，无需等用户提醒；细节见 apps/mobile/AGENTS.md「打包与推送」。
#>
param(
    [switch]$Debug,
    [switch]$Offline,
    [switch]$SplitPerAbi,
    [string]$Abi = "arm64-v8a"
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$MobileDir = Join-Path $RepoRoot "apps\mobile"
$AndroidDir = Join-Path $MobileDir "android"
$JniLibsDir = Join-Path $AndroidDir "app\src\main\jniLibs"

# 清理 WindowsApps 干扰，确保 flutter.bat / dart.bat 可正常执行
$env:PATH = (($env:PATH -split ";") | Where-Object { $_ -and $_ -notmatch "WindowsApps" }) -join ";"
$FlutterHome = $null
if ($env:FLUTTER_HOME -and (Test-Path (Join-Path $env:FLUTTER_HOME "bin\flutter.bat"))) {
    $FlutterHome = $env:FLUTTER_HOME
} elseif ($env:FLUTTER_ROOT -and (Test-Path (Join-Path $env:FLUTTER_ROOT "bin\flutter.bat"))) {
    $FlutterHome = $env:FLUTTER_ROOT
} else {
    $FlutterBin = Get-Command flutter -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty Source
    if ($FlutterBin) {
        $FlutterHome = Split-Path -Parent (Split-Path -Parent $FlutterBin)
    }
}
if (-not $FlutterHome -or -not (Test-Path (Join-Path $FlutterHome "bin"))) {
    throw "未找到 Flutter SDK，请将其加入 PATH 或设置 FLUTTER_HOME。"
}
if ($env:PATH -notlike "*$FlutterHome\bin*") {
    $env:PATH = "$FlutterHome\bin;" + $env:PATH
}

Write-Host "[1/4] 检查移动端主题、图标与 GLSL 着色器..."
if ($env:OPEN_DESIGN_MOBILE_DIR -or $env:ZIAGENT_MOBILE_DESIGN_DIR) {
    python -X utf8 (Join-Path $RepoRoot "scripts\sync_mobile_design.py") --check
    if ($LASTEXITCODE -ne 0) { throw "sync_mobile_design.py --check 失败" }
} else {
    Write-Host "未设置 OPEN_DESIGN_MOBILE_DIR，跳过外部 Open Design 源校验。"
}

Write-Host "[2/4] 检查 Android SDK / NDK / JDK 与 Rust cargo-ndk 工具链..."
$SdkCandidates = @(
    $env:ANDROID_HOME,
    $env:ANDROID_SDK_ROOT,
    "$env:LOCALAPPDATA\Android\Sdk",
    "$env:USERPROFILE\Android\Sdk"
) | Where-Object { $_ -and (Test-Path (Join-Path $_ "platforms")) }

$AndroidSdk = $SdkCandidates | Select-Object -First 1
if (-not $AndroidSdk) {
    throw "未找到有效 Android SDK（请安装 API 37 Platform / NDK 并设置 ANDROID_HOME）。"
}
$env:ANDROID_HOME = $AndroidSdk
$env:ANDROID_SDK_ROOT = $AndroidSdk

if (-not $env:JAVA_HOME -or -not (Test-Path (Join-Path $env:JAVA_HOME "bin\java.exe"))) {
    $JavaCmd = Get-Command java -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty Source
    if ($JavaCmd) {
        $CandidateJavaHome = Split-Path -Parent (Split-Path -Parent $JavaCmd)
        if (Test-Path (Join-Path $CandidateJavaHome "bin\java.exe")) {
            $env:JAVA_HOME = $CandidateJavaHome
        }
    }
}
if (-not $env:JAVA_HOME -or -not (Test-Path (Join-Path $env:JAVA_HOME "bin\java.exe"))) {
    $ProgFiles = @($env:ProgramFiles, $env:ProgramW6432) | Where-Object { $_ } | Select-Object -Unique
    $JavaCandidates = foreach ($pf in $ProgFiles) {
        @(
            (Join-Path $pf "Java\jdk-*"),
            (Join-Path $pf "Android\Android Studio\jbr"),
            (Join-Path $pf "Eclipse Adoptium\jdk-*"),
            (Join-Path $pf "Microsoft\jdk-*")
        ) | ForEach-Object { Get-Item $_ -ErrorAction SilentlyContinue } | Select-Object -ExpandProperty FullName
    }
    $JavaHome = $JavaCandidates | Where-Object { Test-Path (Join-Path $_ "bin\java.exe") } | Select-Object -First 1
    if ($JavaHome) {
        $env:JAVA_HOME = $JavaHome
    }
}
if (-not $env:JAVA_HOME -or -not (Test-Path (Join-Path $env:JAVA_HOME "bin\java.exe"))) {
    throw "未找到 JDK 17/21，请安装 JDK 并设置 JAVA_HOME。"
}

$LocalPropsPath = Join-Path $AndroidDir "local.properties"
$EscSdk = $AndroidSdk.Replace("\", "\\").Replace(":", "\:")
$EscFlutter = $FlutterHome.Replace("\", "\\").Replace(":", "\:")
Set-Content -LiteralPath $LocalPropsPath -Value @(
    "sdk.dir=$EscSdk"
    "flutter.sdk=$EscFlutter"
) -Encoding UTF8

$Abis = @($Abi -split "," | ForEach-Object { $_.Trim() } | Where-Object { $_ })
if ($Abis.Count -eq 0) { throw "ABI 列表不能为空（示例：arm64-v8a 或 arm64-v8a,x86_64）" }

$CargoNdk = Get-Command cargo-ndk -ErrorAction SilentlyContinue
if (-not $CargoNdk) {
    throw "未找到 cargo-ndk，请先运行: cargo install cargo-ndk 并添加 Android rustup target"
}

Write-Host "[3/4] 编译单栈 iroh Rust 内核 libziagent_net.so ($($Abis -join ', '))..."
if (Test-Path $JniLibsDir) {
    Remove-Item -LiteralPath $JniLibsDir -Recurse -Force
}
New-Item -ItemType Directory -Path $JniLibsDir -Force | Out-Null

$AbiTripleMap = @{
    "arm64-v8a"   = "aarch64-linux-android"
    "x86_64"      = "x86_64-linux-android"
    "armeabi-v7a" = "armv7-linux-androideabi"
}

Push-Location $RepoRoot
$prevEncoded = $env:CARGO_ENCODED_RUSTFLAGS
try {
    $ndkArgs = @("ndk")
    foreach ($a in $Abis) {
        $ndkArgs += @("-t", $a)
    }
    $ndkArgs += @("-o", $JniLibsDir, "build", "-p", "ziagent-mobile-net")
    if (-not $Debug) {
        $ndkArgs += @("--profile", "mobile-release")
        # Strip build-machine paths from panic locations as well as debug symbols.
        $flags = @()
        if ($prevEncoded) { $flags += $prevEncoded }
        elseif ($env:RUSTFLAGS) { $flags += $env:RUSTFLAGS.Trim() -split '\s+' }
        $flags += @('-C', 'link-arg=-Wl,--gc-sections', '-C', 'link-arg=-Wl,--icf=all')
        if ($env:USERPROFILE) { $flags += "--remap-path-prefix=$($env:USERPROFILE)=<home>" }
        if ($env:CARGO_HOME) { $flags += "--remap-path-prefix=$($env:CARGO_HOME)=<cargo>" }
        $flags += "--remap-path-prefix=$RepoRoot=<workspace>"
        $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
    }
    if ($Offline) { $ndkArgs += "--offline" }
    & cargo @ndkArgs
    if ($LASTEXITCODE -ne 0) { throw "cargo-ndk 编译 libziagent_net.so 失败" }

    foreach ($a in $Abis) {
        $triple = $AbiTripleMap[$a]
        $profileDir = if ($Debug) { "debug" } else { "mobile-release" }
        $builtSo = Join-Path $RepoRoot "target\$triple\$profileDir\libziagent_net.so"
        $destDir = Join-Path $JniLibsDir $a
        if (Test-Path $builtSo) {
            if (-not $Debug -and $env:USERPROFILE) {
                $image = [Text.Encoding]::UTF8.GetString([IO.File]::ReadAllBytes($builtSo))
                if ($image.IndexOf($env:USERPROFILE, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                    throw "Android release native library still contains a build-machine path ($a)"
                }
                $image = $null
            }
            New-Item -ItemType Directory -Path $destDir -Force | Out-Null
            Copy-Item -LiteralPath $builtSo -Destination (Join-Path $destDir "libziagent_net.so") -Force
        }
    }
    Get-ChildItem -Path $JniLibsDir -Recurse -Filter "*.so" -File |
        Where-Object { $_.Name -ne "libziagent_net.so" } |
        Remove-Item -Force
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $prevEncoded
    Pop-Location
}

Write-Host "[4/4] 构建 Flutter Android 17 (API 37) APK..."
Push-Location $MobileDir
try {
    $pubArgs = @("pub", "get")
    if ($Offline) { $pubArgs += "--offline" }
    & flutter @pubArgs
    if ($LASTEXITCODE -ne 0) { throw "flutter pub get 失败" }

    $targetPlats = @()
    foreach ($a in $Abis) {
        $targetPlats += switch ($a) {
            "arm64-v8a" { "android-arm64" }
            "x86_64" { "android-x64" }
            "armeabi-v7a" { "android-arm" }
            default { throw "不支持的 ABI: $a" }
        }
    }
    $apkArgs = @("build", "apk", "--target-platform", ($targetPlats -join ","))
    if ($SplitPerAbi) { $apkArgs += "--split-per-abi" }
    if ($Debug) {
        $apkArgs += "--debug"
    } else {
        $SymbolsDir = Join-Path $MobileDir "build\app\outputs\symbols"
        $apkArgs += @("--release", "--obfuscate", "--split-debug-info=$SymbolsDir")
    }
    if ($Debug) {
        & flutter @apkArgs --no-pub
        if ($LASTEXITCODE -ne 0) { throw "flutter build apk 失败" }
    } else {
        . (Join-Path $PSScriptRoot 'flutter-release.ps1')
        Invoke-ReleaseFlutter (Get-Command flutter).Source $apkArgs
    }
} finally {
    Pop-Location
}

$Mode = if ($Debug) { "debug" } else { "release" }
$ApkDir = Join-Path $MobileDir "build\app\outputs\flutter-apk"
$names = if ($SplitPerAbi) { foreach ($a in $Abis) { "app-$a-$Mode.apk" } } else { "app-$Mode.apk" }
foreach ($name in $names) {
    $apk = Get-Item -LiteralPath (Join-Path $ApkDir $name)
    if (!$Debug) { Assert-ReleaseApk $apk.FullName $RepoRoot }
    $SizeMb = [math]::Round($apk.Length / 1MB, 2)
    Write-Host "BUILD OK: $($apk.FullName) ($SizeMb MB)"
}
