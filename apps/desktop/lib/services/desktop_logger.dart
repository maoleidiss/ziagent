import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/scheduler.dart';

/// 轻量持久化桌面日志记录器（写入 `~/.ziagent/logs/desktop-app.log`，单文件上限 2 MB 自动轮转）。
/// 在 `flutter test` 下自动静默，不污染宿主用户目录。
class DesktopLogger {
  DesktopLogger._();

  static bool _hooksInstalled = false;
  static bool _rotatedChecked = false;
  static File? _logFile;
  static String? _instanceOverride;
  static String? _localDirOverride;
  static String? _logsDirOverride;
  static String _activeBackendId = 'local';
  static Future<void> _writeChain = Future<void>.value();
  static DateTime _lastSlowFrameLog = DateTime.fromMillisecondsSinceEpoch(0);

  static String get activeBackendId => _activeBackendId;

  static String sanitizeBackendKey(String? raw) {
    final clean = (raw ?? '').trim();
    if (clean.isEmpty || clean == 'local') return 'local';
    if (clean.startsWith('wsl:')) {
      final distro = clean.substring(4).trim();
      if (distro.isEmpty) return 'local';
      return 'wsl:$distro';
    }
    return 'local';
  }

  static void setActiveBackendId(String? backendId) {
    _activeBackendId = sanitizeBackendKey(backendId);
  }

  static String loadSavedBackendId() {
    if (_isTestEnv) return 'local';
    final localDir = resolveLocalDir();
    if (localDir == null) return 'local';
    final f = File('${localDir.path}${Platform.pathSeparator}backend.json');
    if (!f.existsSync()) return 'local';
    try {
      final raw = jsonDecode(f.readAsStringSync());
      if (raw is Map) {
        return sanitizeBackendKey(raw['backend_id']?.toString());
      }
    } catch (_) {}
    return 'local';
  }

  static Future<void> saveBackendId(String backendId) async {
    final clean = sanitizeBackendKey(backendId);
    _activeBackendId = clean;
    if (_isTestEnv) return;
    final localDir = resolveLocalDir();
    if (localDir == null) return;
    final f = File('${localDir.path}${Platform.pathSeparator}backend.json');
    try {
      await localDir.create(recursive: true);
      await f.writeAsString(jsonEncode({'backend_id': clean}), flush: true);
    } catch (_) {}
  }

  static bool get _isTestEnv =>
      Platform.environment.containsKey('FLUTTER_TEST') ||
      Platform.script.path.contains('flutter_test');

  static String? sanitizeInstanceName(String? raw) {
    if (raw == null) return null;
    final clean = raw.trim().replaceAll(RegExp(r'[^a-zA-Z0-9_-]'), '');
    if (clean.isEmpty || clean == 'prod' || clean == 'default') return null;
    return clean;
  }

  static void configureInstancePaths({String? instance, String? localDir, String? logsDir}) {
    final nextInst = sanitizeInstanceName(instance);
    final nextLocal = (localDir != null && localDir.trim().isNotEmpty) ? localDir.trim() : null;
    final nextLogs = (logsDir != null && logsDir.trim().isNotEmpty) ? logsDir.trim() : null;
    if (nextInst != _instanceOverride || nextLocal != _localDirOverride || nextLogs != _logsDirOverride) {
      _instanceOverride = nextInst;
      _localDirOverride = nextLocal;
      _logsDirOverride = nextLogs;
      _logFile = null;
      _rotatedChecked = false;
    }
  }

  static Directory? resolveZiHomeDir() {
    final explicitHome = Platform.environment['ZIAGENT_HOME'];
    if (explicitHome != null && explicitHome.trim().isNotEmpty) {
      return Directory(explicitHome.trim());
    }
    final home = Platform.environment['USERPROFILE'] ?? Platform.environment['HOME'];
    if (home == null || home.isEmpty) return null;
    return Directory('$home${Platform.pathSeparator}.ziagent');
  }

  static Directory? resolveLocalDir() {
    final explicit = _localDirOverride ?? Platform.environment['ZIAGENT_LOCAL_DIR'];
    if (explicit != null && explicit.trim().isNotEmpty) return Directory(explicit.trim());
    final ziHome = resolveZiHomeDir();
    if (ziHome == null) return null;
    final sep = Platform.pathSeparator;
    final inst = _instanceOverride ?? sanitizeInstanceName(Platform.environment['ZIAGENT_INSTANCE']);
    if (inst != null) {
      return Directory('${ziHome.path}${sep}instances$sep$inst${sep}local');
    }
    return Directory('${ziHome.path}${sep}local');
  }

  /// 返回当前活跃后端（本机 `local` 或 `wsl:<distro>`）的独立状态目录：
  /// 本机继续直接复用 `local/` 保持 100% 向后兼容；WSL 后端隔离存储在 `local/backends/wsl_<distro>/`。
  static Directory? resolveBackendLocalDir([String? backendIdOverride]) {
    final localDir = resolveLocalDir();
    if (localDir == null) return null;
    final id = sanitizeBackendKey(backendIdOverride ?? _activeBackendId);
    if (id == 'local') return localDir;
    final safeFolder = id.replaceAll(':', '_').replaceAll(RegExp(r'[^a-zA-Z0-9._-]'), '_');
    final sep = Platform.pathSeparator;
    return Directory('${localDir.path}${sep}backends$sep$safeFolder');
  }

  static Directory? resolveLogsDir() {
    final explicit = _logsDirOverride ?? Platform.environment['ZIAGENT_LOGS_DIR'];
    if (explicit != null && explicit.trim().isNotEmpty) return Directory(explicit.trim());
    final ziHome = resolveZiHomeDir();
    if (ziHome == null) return null;
    final sep = Platform.pathSeparator;
    final inst = _instanceOverride ?? sanitizeInstanceName(Platform.environment['ZIAGENT_INSTANCE']);
    if (inst != null) {
      return Directory('${ziHome.path}${sep}instances$sep$inst${sep}logs');
    }
    return Directory('${ziHome.path}${sep}logs');
  }

  static File? _resolveLogFile() {
    if (_isTestEnv) return null;
    if (_logFile != null) return _logFile;
    final dir = resolveLogsDir();
    if (dir == null) return null;
    final file = File('${dir.path}${Platform.pathSeparator}desktop-app.log');
    _logFile = file;
    return file;
  }

  static void installGlobalHooks() {
    if (_hooksInstalled) return;
    _hooksInstalled = true;

    final prevOnError = FlutterError.onError;
    // 重复异常去重：布局期命中测试等高频错误若逐条同步写日志会阻塞主 isolate 并拖出残帧/灰雾。
    var lastErrSig = '';
    var lastErrMs = 0;
    bool isDuplicateErr(String sig) {
      final nowMs = DateTime.now().millisecondsSinceEpoch;
      if (sig == lastErrSig && nowMs - lastErrMs < 3000) return true;
      lastErrSig = sig;
      lastErrMs = nowMs;
      return false;
    }

    FlutterError.onError = (FlutterErrorDetails details) {
      if (isDuplicateErr(details.exceptionAsString())) return;
      error(
        'flutter',
        'FlutterError: ${details.exceptionAsString()} | ctx=${details.context?.toString() ?? '-'}',
        details.exception,
        details.stack,
      );
      if (prevOnError != null) {
        prevOnError(details);
      } else {
        FlutterError.presentError(details);
      }
    };

    PlatformDispatcher.instance.onError = (Object err, StackTrace st) {
      if (isDuplicateErr(err.toString())) return true;
      error('dart', 'Uncaught PlatformDispatcher error', err, st);
      return true;
    };

    if (!_isTestEnv) {
      SchedulerBinding.instance.addTimingsCallback((List<FrameTiming> timings) {
        var maxMs = 0.0;
        var maxBuildMs = 0.0;
        var maxRasterMs = 0.0;
        for (final t in timings) {
          final ms = t.totalSpan.inMicroseconds / 1000.0;
          if (ms > maxMs) {
            maxMs = ms;
            maxBuildMs = t.buildDuration.inMicroseconds / 1000.0;
            maxRasterMs = t.rasterDuration.inMicroseconds / 1000.0;
          }
        }
        if (maxMs > 120.0) {
          final now = DateTime.now();
          if (now.difference(_lastSlowFrameLog).inMilliseconds >= 2000) {
            _lastSlowFrameLog = now;
            warn(
              'perf',
              'Slow UI frame detected: ${maxMs.toStringAsFixed(1)} ms '
                  '(build=${maxBuildMs.toStringAsFixed(1)} ms, raster=${maxRasterMs.toStringAsFixed(1)} ms)',
            );
          }
        }
      });
    }

    info('app', 'DesktopLogger initialized (pid=$pid)');
  }

  static void info(String tag, String message) =>
      _enqueue('INFO', tag, message);

  static void warn(String tag, String message) =>
      _enqueue('WARN', tag, message);

  static void error(
    String tag,
    String message, [
    Object? err,
    StackTrace? stack,
  ]) {
    final buf = StringBuffer(message);
    if (err != null) buf.write(' | err=$err');
    if (stack != null) {
      final trace = stack.toString().split('\n').take(12).join(' \\n ');
      buf.write(' | stack=$trace');
    }
    _enqueue('ERROR', tag, buf.toString());
  }

  static void _enqueue(String level, String tag, String message) {
    final file = _resolveLogFile();
    if (file == null) return;
    final now = DateTime.now().toIso8601String();
    final safe = message.replaceAll('\r', '').replaceAll('\n', r'\n');
    final line = '$now [$level] [$tag] $safe\n';
    _writeChain = _writeChain.then((_) async {
      try {
        if (!await file.parent.exists()) {
          await file.parent.create(recursive: true);
        }
        if (!_rotatedChecked) {
          _rotatedChecked = true;
          if (await file.exists() && await file.length() > 2 * 1024 * 1024) {
            final backup = File('${file.path}.1');
            if (await backup.exists()) await backup.delete();
            await file.rename(backup.path);
          }
        }
        await file.writeAsString(line, mode: FileMode.append, flush: false);
      } catch (_) {}
    });
  }
}
