import 'dart:convert';
import 'dart:io';

import 'ipc_client.dart';
import '../services/desktop_logger.dart';

/// WSL Linux 后端发行包索引（index.json）中单个架构的包信息。
class WslBackendPackageEntry {
  const WslBackendPackageEntry({required this.file, required this.sha256, this.size = 0});

  final String file;
  final String sha256;
  final int size;
}

/// 按需下载的一键部署发行包索引：`{version, baseline, packages:{arch:{file,sha256,size}}}`。
class WslBackendIndex {
  const WslBackendIndex({required this.version, required this.baseline, required this.packages});

  final String version;
  final String baseline;
  final Map<String, WslBackendPackageEntry> packages;

  static WslBackendIndex? tryParse(String text) {
    try {
      final decoded = jsonDecode(text);
      if (decoded is! Map) return null;
      final pkgsRaw = decoded['packages'];
      if (pkgsRaw is! Map) return null;
      final pkgs = <String, WslBackendPackageEntry>{};
      pkgsRaw.forEach((k, v) {
        if (v is Map) {
          pkgs[k.toString()] = WslBackendPackageEntry(
            file: (v['file'] ?? '').toString(),
            sha256: (v['sha256'] ?? '').toString().toLowerCase(),
            size: (v['size'] as num?)?.toInt() ?? 0,
          );
        }
      });
      if (pkgs.isEmpty) return null;
      return WslBackendIndex(
        version: (decoded['version'] ?? '').toString(),
        baseline: (decoded['baseline'] ?? '2.35').toString(),
        packages: pkgs,
      );
    } catch (_) {
      return null;
    }
  }
}

class WslInstallResult {
  const WslInstallResult({required this.ok, required this.message, this.configSynced = false});

  final bool ok;
  final String message;
  final bool configSynced;
}

/// 从 certutil 输出里解析 SHA256（纯函数，供单测）。
String? parseCertutilSha256(String output) {
  final m = RegExp(r'[0-9a-fA-F]{64}').firstMatch(output);
  return m?.group(0)?.toLowerCase();
}

/// 发行包 zip 文件名约定（与 scripts/build-wsl-backend.ps1 一致）。
String wslBackendZipFileName(String version, String arch) => 'ziagent-wsl-backend-$version-$arch.zip';

const _kSystemdUnit = '''[Unit]
Description=ZiAgent daemon (WSL Linux backend)
After=default.target

[Service]
Type=simple
ExecStart=%h/.ziagent/bin/ziagent-daemon
Environment=ZIAGENT_HOME=%h/.ziagent
Restart=on-failure
RestartSec=3
KillMode=control-group
TimeoutStopSec=15

[Install]
WantedBy=default.target
''';

/// WSL Linux 后端一键部署：按需解析发行包（本地目录 / 缓存 / 下载），拷进发行版并自检。
///
/// 发行包不内置在 Windows 安装包内：优先本地目录（环境变量
/// `ZIAGENT_WSL_BACKEND_DIR` 指向的目录，其下放 zip 或 `<arch>/ziagent-daemon`）、
/// 可执行文件同目录 `wsl-backends/`；都没有时按环境变量
/// `ZIAGENT_WSL_BACKEND_URL`（index.json 地址）下载并校验 sha256 后缓存复用。
class WslBackendInstaller {
  WslBackendInstaller._();

  static String backendCacheDirPath() {
    final home = DesktopLogger.resolveZiHomeDir();
    final root = home?.path ?? Directory.systemTemp.path;
    return '$root${Platform.pathSeparator}cache${Platform.pathSeparator}wsl-backends';
  }

  static Future<String> _certutilSha256(File f) async {
    try {
      final res = await Process.run('certutil.exe', ['-hashfile', f.path, 'SHA256']).timeout(const Duration(minutes: 2));
      return parseCertutilSha256(res.stdout.toString()) ?? '';
    } catch (_) {
      return '';
    }
  }

  static String _joinUrl(String base, String file) {
    var b = base;
    while (b.endsWith('/')) {
      b = b.substring(0, b.length - 1);
    }
    return '$b/$file';
  }

  static String _urlDir(String url) {
    final i = url.lastIndexOf('/');
    return i < 0 ? url : url.substring(0, i + 1);
  }

  static Future<List<int>> _httpGetBytes(String url) async {
    final client = HttpClient()..connectionTimeout = const Duration(seconds: 20);
    try {
      final req = await client.getUrl(Uri.parse(url)).timeout(const Duration(seconds: 30));
      req.headers.set(HttpHeaders.userAgentHeader, 'ZiAgent-WslBackend/1.0');
      final resp = await req.close().timeout(const Duration(seconds: 30));
      if (resp.statusCode < 200 || resp.statusCode >= 300) {
        throw ZiIpcException('下载发行包失败（HTTP ${resp.statusCode}）：$url');
      }
      final bytes = <int>[];
      await for (final chunk in resp.timeout(const Duration(minutes: 5))) {
        bytes.addAll(chunk);
      }
      return bytes;
    } finally {
      client.close(force: true);
    }
  }

  static Future<File?> _extractZip(File zip, String arch, Directory cacheRoot) async {
    final outDir = Directory('${cacheRoot.path}${Platform.pathSeparator}$arch');
    await outDir.create(recursive: true);
    final res = await Process.run('tar.exe', ['-xf', zip.path, '-C', outDir.path]).timeout(const Duration(minutes: 2));
    if (res.exitCode != 0) return null;
    final bin = File('${outDir.path}${Platform.pathSeparator}ziagent-daemon');
    return await bin.exists() ? bin : null;
  }

  static Future<File?> _findPackageInDir(Directory dir, String arch, Directory cacheRoot) async {
    if (!await dir.exists()) return null;
    final sep = Platform.pathSeparator;
    final raw = File('${dir.path}$sep$arch${sep}ziagent-daemon');
    if (await raw.exists()) return raw;
    WslBackendIndex? index;
    final idxFile = File('${dir.path}${sep}index.json');
    if (await idxFile.exists()) {
      try {
        index = WslBackendIndex.tryParse(await idxFile.readAsString());
      } catch (_) {}
    }
    final candidates = dir.listSync().whereType<File>().where((f) => f.path.toLowerCase().endsWith('-$arch.zip')).toList()
      ..sort((a, b) => b.path.compareTo(a.path));
    for (final zip in candidates) {
      final entry = index?.packages[arch];
      if (entry != null && entry.sha256.isNotEmpty && entry.file == zip.uri.pathSegments.last) {
        final actual = await _certutilSha256(zip);
        if (actual.isNotEmpty && actual != entry.sha256) {
          DesktopLogger.warn('wsl-install', 'Local package sha256 mismatch, skipped: ${zip.path}');
          continue;
        }
      }
      final hit = await _extractZip(zip, arch, cacheRoot);
      if (hit != null) return hit;
    }
    return null;
  }

  static Future<File?> _downloadPackage(String base, String arch, Directory cacheRoot) async {
    final indexUrl = base.toLowerCase().endsWith('index.json') ? base : _joinUrl(base, 'index.json');
    final indexBytes = await _httpGetBytes(indexUrl);
    final index = WslBackendIndex.tryParse(utf8.decode(indexBytes));
    final entry = index?.packages[arch];
    if (index == null || entry == null || entry.file.isEmpty) return null;
    final zipUrl = '${_urlDir(indexUrl)}${entry.file}';
    final bytes = await _httpGetBytes(zipUrl);
    if (entry.size > 0 && bytes.length != entry.size) {
      throw ZiIpcException('发行包大小不匹配（期望 ${entry.size} 字节，实际 ${bytes.length}），已放弃安装。');
    }
    await cacheRoot.create(recursive: true);
    final zipFile = File('${cacheRoot.path}${Platform.pathSeparator}$arch.zip');
    await zipFile.writeAsBytes(bytes, flush: true);
    if (entry.sha256.isNotEmpty) {
      final actual = await _certutilSha256(zipFile);
      if (actual.isNotEmpty && actual != entry.sha256.toLowerCase()) {
        try {
          await zipFile.delete();
        } catch (_) {}
        throw ZiIpcException('发行包校验失败（sha256 不一致），已放弃安装，请检查下载源后重试。');
      }
    }
    return _extractZip(zipFile, arch, cacheRoot);
  }

  /// 解析目标架构的发行包二进制（本地目录 → 同目录 → 缓存 → 按需下载）。
  static Future<File> resolvePackageBinary(String arch) async {
    final sep = Platform.pathSeparator;
    final cacheRoot = Directory(backendCacheDirPath());
    final cached = File('${cacheRoot.path}$sep$arch${sep}ziagent-daemon');
    if (await cached.exists()) return cached;

    final envDir = Platform.environment['ZIAGENT_WSL_BACKEND_DIR']?.trim() ?? '';
    if (envDir.isNotEmpty) {
      final hit = await _findPackageInDir(Directory(envDir), arch, cacheRoot);
      if (hit != null) return hit;
    }
    final exeDir = File(Platform.resolvedExecutable).parent;
    final sidecar = await _findPackageInDir(Directory('${exeDir.path}${sep}wsl-backends'), arch, cacheRoot);
    if (sidecar != null) return sidecar;

    final base = Platform.environment['ZIAGENT_WSL_BACKEND_URL']?.trim() ?? '';
    if (base.isNotEmpty) {
      final hit = await _downloadPackage(base, arch, cacheRoot);
      if (hit != null) return hit;
    }
    throw ZiIpcException(
      '未找到 $arch 架构的 Linux 发行包。可把发行包放到 ${cached.path}，'
      '或用环境变量 ZIAGENT_WSL_BACKEND_DIR 指定本地发行包目录，'
      '或设置 ZIAGENT_WSL_BACKEND_URL 为发行包索引（index.json）地址按需下载，'
      '也可以在 WSL 内手动安装：scripts/install-linux-daemon.sh --install',
    );
  }

  static Future<bool> _copyIfMissing(File src, String? destUnc) async {
    if (destUnc == null || destUnc.isEmpty) return false;
    if (!await src.exists()) return false;
    final dest = File(destUnc);
    if (await dest.exists()) return false;
    await dest.parent.create(recursive: true);
    await src.copy(dest.path);
    return true;
  }

  static Future<ProcessResult> _guestSh(String distro, String script) {
    return Process.run(
      'wsl.exe',
      ['-d', distro, '--', 'sh', '-c', script],
      stdoutEncoding: utf8,
      stderrEncoding: utf8,
    ).timeout(const Duration(seconds: 60));
  }

  /// 一键安装：选包 → 拷入发行版 → 同步缺失的本机配置 → 发行版内自检。
  static Future<WslInstallResult> installToDistro(ZiBackendProfile profile) async {
    try {
      final distro = profile.distro ?? '';
      if (distro.isEmpty) {
        return const WslInstallResult(ok: false, message: '未选择 WSL 发行版。');
      }
      if (profile.unsupported) {
        return WslInstallResult(ok: false, message: profile.unsupportedReason);
      }
      var arch = profile.arch;
      var home = profile.remoteHome;
      if (arch.isEmpty || home == null || home.isEmpty) {
        final probe = await DaemonDiscovery.probeWslDistro(distro);
        if (probe.unsupportedReason.isNotEmpty) {
          return WslInstallResult(ok: false, message: probe.unsupportedReason);
        }
        arch = probe.arch;
        home = probe.home;
      }
      if (arch != 'x86_64' && arch != 'aarch64') {
        return WslInstallResult(ok: false, message: '无法识别发行版架构（${arch.isEmpty ? '未知' : arch}），仅支持 x86_64 / aarch64。');
      }
      if (home == null || home.isEmpty) {
        return const WslInstallResult(ok: false, message: '无法确定发行版内的用户主目录，请先确认该发行版可正常进入。');
      }
      DesktopLogger.info('wsl-install', 'Installing $arch backend into $distro (home=$home)');
      final bin = await resolvePackageBinary(arch);

      final uncDir = ZiBackendPath.toWindowsUnc('$home/.ziagent/bin', wslDistro: distro);
      if (uncDir == null) {
        return const WslInstallResult(ok: false, message: '无法换算发行版内的安装路径。');
      }
      await Directory(uncDir).create(recursive: true);
      final destNew = File('$uncDir\\ziagent-daemon.new');
      final dest = File('$uncDir\\ziagent-daemon');
      await bin.copy(destNew.path);
      if (await dest.exists()) await dest.delete();
      await destNew.rename(dest.path);

      var synced = false;
      final ziHome = DesktopLogger.resolveZiHomeDir();
      if (ziHome != null) {
        final sep = Platform.pathSeparator;
        synced |= await _copyIfMissing(
          File('${ziHome.path}${sep}config.json'),
          ZiBackendPath.toWindowsUnc('$home/.ziagent/config.json', wslDistro: distro),
        );
        synced |= await _copyIfMissing(
          File('${ziHome.path}${sep}local${sep}provider_secrets.json'),
          ZiBackendPath.toWindowsUnc('$home/.ziagent/local/provider_secrets.json', wslDistro: distro),
        );
      }

      final srcHash = await _certutilSha256(bin);
      final res = await _guestSh(
        distro,
        r'chmod 755 ~/.ziagent/bin/ziagent-daemon; '
        r'chmod 600 ~/.ziagent/config.json ~/.ziagent/local/provider_secrets.json 2>/dev/null; '
        r'sha256sum ~/.ziagent/bin/ziagent-daemon 2>/dev/null | cut -d" " -f1; '
        r'~/.ziagent/bin/ziagent-daemon --help >/dev/null 2>&1 && echo ZIAGENT_SMOKE_OK',
      );
      final out = res.stdout.toString();
      if (!out.contains('ZIAGENT_SMOKE_OK')) {
        final err = res.stderr.toString().trim();
        return WslInstallResult(
          ok: false,
          message: '发行包已拷贝但自检未通过（退出码 ${res.exitCode}）${err.isEmpty ? '' : '：${err.length > 300 ? err.substring(0, 300) : err}'}',
        );
      }
      final guestHash = parseCertutilSha256(out);
      if (guestHash != null && srcHash.isNotEmpty && guestHash != srcHash) {
        return const WslInstallResult(ok: false, message: '拷贝后校验不一致，发行包可能损坏，已停止。请重新安装。');
      }
      DesktopLogger.info('wsl-install', 'Installed $arch backend into $distro');
      return WslInstallResult(
        ok: true,
        message: 'Linux 后端已安装到 WSL · $distro（$arch）${synced ? '，并已同步本机模型配置（仅缺失时）' : ''}。现在可以切换过去使用。',
        configSynced: synced,
      );
    } catch (e, st) {
      DesktopLogger.error('wsl-install', 'installToDistro failed', e, st);
      return WslInstallResult(ok: false, message: '安装失败：$e');
    }
  }

  /// 把守护进程设为 systemd 用户服务常驻（发行版以 systemd 启动时可用）。
  static Future<WslInstallResult> enableSystemdService(ZiBackendProfile profile) async {
    try {
      final distro = profile.distro ?? '';
      if (distro.isEmpty) {
        return const WslInstallResult(ok: false, message: '未选择 WSL 发行版。');
      }
      if (!profile.systemdReady) {
        return const WslInstallResult(
          ok: false,
          message: '该发行版没有以 systemd 启动，无法设置常驻。可在发行版的 /etc/wsl.conf 的 [boot] 段设置 systemd=true 后重启发行版，或继续通过桌面端桥接使用。',
        );
      }
      var home = profile.remoteHome;
      if (home == null || home.isEmpty) {
        final probe = await DaemonDiscovery.probeWslDistro(distro);
        home = probe.home;
        if (!probe.systemdReady) {
          return const WslInstallResult(
            ok: false,
            message: '该发行版没有以 systemd 启动，无法设置常驻。可在发行版的 /etc/wsl.conf 的 [boot] 段设置 systemd=true 后重启发行版，或继续通过桌面端桥接使用。',
          );
        }
      }
      if (home == null || home.isEmpty) {
        return const WslInstallResult(ok: false, message: '无法确定发行版内的用户主目录。');
      }
      final uncDir = ZiBackendPath.toWindowsUnc('$home/.config/systemd/user', wslDistro: distro);
      if (uncDir == null) {
        return const WslInstallResult(ok: false, message: '无法换算发行版内的服务路径。');
      }
      await Directory(uncDir).create(recursive: true);
      await File('$uncDir\\ziagent-daemon.service').writeAsString(_kSystemdUnit, flush: true);
      final res = await _guestSh(
        distro,
        r'systemctl --user daemon-reload && systemctl --user enable --now ziagent-daemon.service && echo ZIAGENT_SVC_OK',
      );
      if (!res.stdout.toString().contains('ZIAGENT_SVC_OK')) {
        final err = res.stderr.toString().trim();
        return WslInstallResult(
          ok: false,
          message: '常驻服务启用失败（退出码 ${res.exitCode}）${err.isEmpty ? '' : '：${err.length > 300 ? err.substring(0, 300) : err}'}',
        );
      }
      return WslInstallResult(ok: true, message: '已设为常驻：WSL · $distro 内的 Linux 后端将随发行版启动，手机等远程端在桌面关闭时也可连接。');
    } catch (e, st) {
      DesktopLogger.error('wsl-install', 'enableSystemdService failed', e, st);
      return WslInstallResult(ok: false, message: '启用常驻失败：$e');
    }
  }
}
