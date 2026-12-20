import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';

import '../services/desktop_logger.dart';
import '../version.dart';
import 'ipc_client.dart';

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
      if (decoded is! Map || decoded['packages'] is! Map) return null;
      final pkgs = <String, WslBackendPackageEntry>{};
      (decoded['packages'] as Map).forEach((k, v) {
        if (v is Map) {
          pkgs[k] = WslBackendPackageEntry(
            file: v['file'] as String? ?? '',
            sha256: (v['sha256'] as String? ?? '').toLowerCase(),
            size: v['size'] as int? ?? 0,
          );
        }
      });
      if (pkgs.isEmpty) return null;
      return WslBackendIndex(
        version: decoded['version'] as String,
        baseline: decoded['baseline'] as String? ?? '2.35',
        packages: pkgs,
      );
    } catch (_) {
      return null;
    }
  }
}

class WslInstallResult {
  const WslInstallResult({required this.ok, required this.message});

  final bool ok;
  final String message;
}

/// 从 certutil 输出里解析 SHA256（兼容旧版调用方）。
String? parseCertutilSha256(String output) {
  final m = RegExp(r'[0-9a-fA-F]{64}').firstMatch(output);
  return m?.group(0)?.toLowerCase();
}

/// 发行包 zip 文件名约定（与 scripts/build-wsl-backend.ps1 一致）。
String wslBackendZipFileName(String version, String arch) => 'ziagent-wsl-backend-$version-$arch.zip';

const wslBackendReleaseIndex = 'https://github.com/maoleidiss/ziagent/releases/download/v$ziDesktopVersion/index.json';

Uri wslBackendIndexUri([String? override]) {
  final url = override?.trim() ?? '';
  final uri = Uri.tryParse(url.isEmpty ? wslBackendReleaseIndex : url);
  if (uri == null || !_trustedTransport(uri)) {
    throw ZiIpcException('WSL 下载源地址无效，请将 ZIAGENT_WSL_BACKEND_URL 设为 HTTPS 索引或目录地址。');
  }
  if (uri.path.toLowerCase().endsWith('/index.json')) return uri;
  return uri.replace(path: '${uri.path.replaceFirst(RegExp(r'/+$'), '')}/index.json');
}

bool _trustedTransport(Uri uri) => uri.host.isNotEmpty && uri.userInfo.isEmpty &&
    (uri.scheme == 'https' || (uri.scheme == 'http' && InternetAddress.tryParse(uri.host)?.isLoopback == true));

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

/// 本地目录 → 程序旁 wsl-backends → 指定镜像或当前版本 GitHub Release。
/// 网络缓存只读回索引和 zip，每次都重新校验；从不信任旧版裸二进制缓存。
class WslBackendInstaller {
  WslBackendInstaller._();

  static const _maxIndex = 256 * 1024;
  static const _maxZip = 128 * 1024 * 1024;
  static const _maxBinary = 256 * 1024 * 1024;

  static String backendCacheDirPath() {
    final home = DesktopLogger.resolveZiHomeDir() ?? Directory.systemTemp;
    return Directory.fromUri(home.uri.resolve('cache/wsl-backends/$ziDesktopVersion/')).path;
  }

  static Future<String> _digest(File file) async => (await sha256.bind(file.openRead()).single).toString();

  static Future<WslBackendPackageEntry> _readIndex(File file, String arch, {required bool official}) async {
    if (await file.length() > _maxIndex) throw ZiIpcException('WSL 发行包索引过大。');
    final index = WslBackendIndex.tryParse(await file.readAsString());
    if (index == null) throw ZiIpcException('WSL 发行包索引 index.json 格式错误。');
    // 手动源兼容旧脚本生成的同版本 +build 后缀；官方发布必须与标签完全一致。
    final version = official ? index.version : index.version.replaceFirst(RegExp(r'\+\d+$'), '');
    if (version != ziDesktopVersion || index.baseline != '2.35') {
      throw ZiIpcException('WSL 发行包版本不匹配，需要 v$ziDesktopVersion（glibc 2.35）。');
    }
    final entry = index.packages[arch];
    if (entry == null) throw ZiIpcException('WSL v$ziDesktopVersion 未提供 $arch 发行包。');
    if (entry.file != wslBackendZipFileName(index.version, arch) || entry.size <= 0 || entry.size > _maxZip ||
        !RegExp(r'^[0-9a-f]{64}$').hasMatch(entry.sha256)) {
      throw ZiIpcException('WSL $arch 发行包索引中的文件名、大小或 SHA-256 无效。');
    }
    return entry;
  }

  static Future<void> _verifyZip(File zip, WslBackendPackageEntry entry) async {
    if (await zip.length() != entry.size) throw ZiIpcException('WSL 发行包大小不匹配，请重新下载。');
    if (await _digest(zip) != entry.sha256) throw ZiIpcException('WSL 发行包 SHA-256 不匹配，已停止安装。');
  }

  static Future<void> _download(Uri uri, File dest, int maxBytes) async {
    final client = HttpClient()..connectionTimeout = const Duration(seconds: 20);
    final deadline = Timer(const Duration(minutes: 5), () => client.close(force: true));
    try {
      for (var i = 0; i <= 5; i++) {
        if (!_trustedTransport(uri)) throw ZiIpcException('WSL 下载源重定向地址不安全。');
        final req = await client.getUrl(uri).timeout(const Duration(seconds: 30));
        req.followRedirects = false;
        req.headers.set(HttpHeaders.userAgentHeader, 'ZiAgent-WslBackend/$ziDesktopVersion');
        final resp = await req.close().timeout(const Duration(seconds: 30));
        final location = resp.headers.value(HttpHeaders.locationHeader);
        if (resp.isRedirect && location != null) {
          await resp.drain<void>().timeout(const Duration(seconds: 30));
          final next = uri.resolve(location);
          if (uri.scheme == 'https' && next.scheme != 'https') throw ZiIpcException('WSL 下载源不允许降级为 HTTP。');
          uri = next;
          continue;
        }
        if (resp.statusCode != HttpStatus.ok) {
          throw ZiIpcException('WSL v$ziDesktopVersion 下载失败（HTTP ${resp.statusCode}），请检查网络或该版本是否已发布。');
        }
        var received = 0;
        await resp.timeout(const Duration(seconds: 45)).map((chunk) {
          received += chunk.length;
          if (received > maxBytes) throw ZiIpcException('WSL 发行包或索引大小超限，已停止下载。');
          return chunk;
        }).pipe(dest.openWrite());
        return;
      }
      throw ZiIpcException('WSL 下载源重定向次数过多。');
    } on TimeoutException {
      throw ZiIpcException('下载 WSL v$ziDesktopVersion 超时，请检查网络或代理后重试。');
    } on IOException catch (e) {
      if (e is FileSystemException) rethrow;
      throw ZiIpcException('无法下载 WSL v$ziDesktopVersion，请检查网络、证书或代理后重试。');
    } finally {
      deadline.cancel();
      client.close(force: true);
    }
  }

  static Future<void> _checkElf(File bin, String arch) async {
    if (await bin.length() > _maxBinary) throw ZiIpcException('WSL 后端文件过大。');
    final f = await bin.open();
    try {
      final h = await f.read(20);
      if (h.length < 20 || h[0] != 0x7f || h[1] != 69 || h[2] != 76 || h[3] != 70 ||
          h[4] != 2 || h[5] != 1 || h[18] != (arch == 'x86_64' ? 62 : 183) || h[19] != 0) {
        throw ZiIpcException('WSL 发行包中没有有效的 $arch Linux 后端。');
      }
    } finally {
      await f.close();
    }
  }

  // 只从标准输出读取一个固定名称的文件，不让归档成员决定写入路径或创建链接。
  static Future<File> _extractZip(File zip, String arch, Directory work) async {
    final bin = File.fromUri(work.uri.resolve('ziagent-daemon'));
    final tar = Platform.isWindows ? '${Platform.environment['SystemRoot']}\\System32\\tar.exe' : 'tar';
    final proc = await Process.start(tar, ['-xOf', zip.absolute.path, 'ziagent-daemon']);
    try {
      var size = 0;
      await Future.wait([
        proc.stdin.close(),
        proc.stderr.drain<void>(),
        proc.stdout.map((chunk) {
          size += chunk.length;
          if (size > _maxBinary) throw ZiIpcException('WSL 发行包解压大小超限。');
          return chunk;
        }).pipe(bin.openWrite()),
      ], eagerError: true).timeout(const Duration(minutes: 2));
      if (await proc.exitCode != 0) throw ZiIpcException('WSL 发行包解压失败，请检查 zip 中的 ziagent-daemon。');
      await _checkElf(bin, arch);
      return bin;
    } finally {
      proc.kill();
    }
  }

  static Future<File?> _local(Directory dir, String arch, Directory work) async {
    if (!await dir.exists()) return null;
    final idx = File.fromUri(dir.uri.resolve('index.json'));
    if (await idx.exists()) {
      final entry = await _readIndex(idx, arch, official: false);
      final zip = File.fromUri(dir.uri.resolve(entry.file));
      if (!await zip.exists()) throw ZiIpcException('WSL 本地目录缺少 ${entry.file}。');
      await _verifyZip(zip, entry);
      return _extractZip(zip, arch, work);
    }
    // 显式本地源允许只放裸文件或 zip；存在索引时不允许绕过校验。
    final raw = File.fromUri(dir.uri.resolve('$arch/ziagent-daemon'));
    if (await raw.exists()) {
      await _checkElf(raw, arch);
      return raw;
    }
    final zip = File.fromUri(dir.uri.resolve(wslBackendZipFileName(ziDesktopVersion, arch)));
    if (await zip.exists()) return _extractZip(zip, arch, work);
    final matches = await dir.list(followLinks: false).where((f) => f is File && f.path.toLowerCase().endsWith('-$arch.zip')).toList();
    if (matches.length > 1) throw ZiIpcException('本地目录有多个 $arch 发行包，请提供对应 index.json。');
    return matches.isEmpty ? null : _extractZip(matches.single as File, arch, work);
  }

  static Future<File> _remote(Uri uri, String arch, Directory cache, Directory work) async {
    final official = uri.toString() == wslBackendReleaseIndex;
    final source = official ? 'github' : sha256.convert(utf8.encode(uri.toString())).toString().substring(0, 24);
    final dir = await Directory.fromUri(cache.uri.resolve('$arch/$source/')).create(recursive: true);
    final cachedIndex = File.fromUri(dir.uri.resolve('index.json'));
    final cachedZip = File.fromUri(dir.uri.resolve('package.zip'));
    if (await cachedIndex.exists() && await cachedZip.exists()) {
      try {
        final entry = await _readIndex(cachedIndex, arch, official: official);
        await _verifyZip(cachedZip, entry);
        return await _extractZip(cachedZip, arch, work);
      } on ZiIpcException {
        // 失效缓存不能成为绕过校验的路径。仅重新获取同一来源、同一版本的包。
      } on FormatException {
        // 非 UTF-8 缓存按损坏处理。
      }
    }
    final idx = File.fromUri(work.uri.resolve('index.json'));
    await _download(uri, idx, _maxIndex);
    final entry = await _readIndex(idx, arch, official: official);
    final zip = File.fromUri(work.uri.resolve('package.zip'));
    await _download(uri.resolve(entry.file), zip, entry.size);
    await _verifyZip(zip, entry);
    final bin = await _extractZip(zip, arch, work);
    await zip.rename(cachedZip.path);
    await idx.rename(cachedIndex.path);
    return bin;
  }

  /// 为一次安装创建独立临时目录。缓存只持久化校验过的发行归档，不保存镜像 URL。
  static Future<T> withPackageBinary<T>(String arch, Future<T> Function(File) use, {
    Map<String, String>? environment,
    Directory? cacheRoot,
    Directory? sidecar,
  }) async {
    if (arch != 'x86_64' && arch != 'aarch64') throw ZiIpcException('仅支持 x86_64 / aarch64 的 WSL 发行版。');
    final env = environment ?? Platform.environment;
    final cache = cacheRoot == null ? Directory(backendCacheDirPath()) : Directory.fromUri(cacheRoot.uri.resolve('$ziDesktopVersion/'));
    await cache.create(recursive: true);
    final work = await cache.createTemp('install-');
    try {
      final manual = env['ZIAGENT_WSL_BACKEND_DIR']?.trim() ?? '';
      final local = manual.isNotEmpty ? Directory(manual) : sidecar ?? Directory.fromUri(File(Platform.resolvedExecutable).parent.uri.resolve('wsl-backends/'));
      final bin = await _local(local, arch, work);
      if (bin != null) return await use(bin);
      if (manual.isNotEmpty) throw ZiIpcException('ZIAGENT_WSL_BACKEND_DIR 中未找到可用的 $arch 后端，请检查本地目录。');
      final uri = wslBackendIndexUri(env['ZIAGENT_WSL_BACKEND_URL']);
      return await use(await _remote(uri, arch, cache, work));
    } finally {
      await work.delete(recursive: true);
    }
  }

  static Future<ProcessResult> _guestSh(String distro, String script) {
    return Process.run(
      'wsl.exe',
      ['-d', distro, '--exec', 'sh', '-c', script],
      stdoutEncoding: utf8,
      stderrEncoding: utf8,
    ).timeout(const Duration(seconds: 60));
  }

  /// 只传输二进制；在发行版内同盘暂存，核对摘要、自检成功后才替换旧文件。
  static Future<void> _installBinary(String distro, File bin) async {
    final hash = await _digest(bin);
    const script = r'''
set -eu
umask 077
mkdir -p "$HOME/.ziagent/bin"
cd "$HOME/.ziagent/bin"
tmp=$(mktemp .ziagent-daemon.XXXXXXXX)
trap 'rm -f "$tmp"' EXIT
cat > "$tmp"
actual=$(sha256sum "$tmp") || exit 20
[ "${actual%% *}" = "$1" ] || exit 20
chmod 755 "$tmp"
"./$tmp" --help >/dev/null 2>&1 || exit 21
mv -fT "$tmp" ziagent-daemon
''';
    final proc = await Process.start('wsl.exe', ['-d', distro, '--exec', 'sh', '-c', script, 'sh', hash]);
    try {
      await Future.wait([
        bin.openRead().pipe(proc.stdin),
        proc.stdout.drain<void>(),
        proc.stderr.drain<void>(),
      ], eagerError: true).timeout(const Duration(minutes: 2));
      final code = await proc.exitCode;
      if (code == 20) throw ZiIpcException('拷贝后 SHA-256 校验失败，请检查发行版内的 sha256sum 后重试。');
      if (code == 21) throw ZiIpcException('WSL 后端自检未通过，请检查发行版架构和 glibc 版本。');
      if (code != 0) throw ZiIpcException('WSL 后端写入失败（退出码 $code），请检查发行版和主目录权限。');
    } finally {
      proc.kill();
    }
  }

  static Future<WslInstallResult> installToDistro(ZiBackendProfile profile) async {
    try {
      final distro = profile.distro ?? '';
      if (distro.isEmpty) return const WslInstallResult(ok: false, message: '未选择 WSL 发行版。');
      if (profile.unsupported) return WslInstallResult(ok: false, message: profile.unsupportedReason);
      var arch = profile.arch;
      if (arch.isEmpty) {
        final probe = await DaemonDiscovery.probeWslDistro(distro);
        if (probe.unsupportedReason.isNotEmpty) return WslInstallResult(ok: false, message: probe.unsupportedReason);
        arch = probe.arch;
      }
      await withPackageBinary(arch, (bin) => _installBinary(distro, bin));
      DesktopLogger.info('wsl-install', 'Installed $arch backend');
      return WslInstallResult(ok: true, message: 'Linux 后端已安装到 WSL · $distro（$arch）。模型与密钥需在 WSL 中单独配置。');
    } catch (e) {
      // 原始系统/网络错误可能包含本机路径、镜像令牌或临时签名 URL。
      final reason = switch (e) {
        ZiIpcException() => e.message,
        FileSystemException() => '无法读写后端文件，请检查磁盘空间及目录权限。',
        FormatException() => '发行包索引格式无效，请检查下载源。',
        TimeoutException() => 'WSL 解压或自检超时，请检查发行版后重试。',
        ProcessException() => '无法启动系统工具，请检查 Windows tar.exe 和 wsl.exe。',
        _ => '请检查发行版和下载源，或使用 ZIAGENT_WSL_BACKEND_DIR 指定本地包。',
      };
      DesktopLogger.warn('wsl-install', 'Install failed (${e.runtimeType}): $reason');
      return WslInstallResult(ok: false, message: '安装失败：$reason');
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
