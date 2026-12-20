import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/painting.dart';
import 'package:flutter/services.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart' show ZiSteppedClock;

import '../services/desktop_logger.dart';

class ClipboardMediaPayload {
  const ClipboardMediaPayload({this.pngBytes, this.bmpBytes, this.filePaths = const []});

  final Uint8List? pngBytes;
  final Uint8List? bmpBytes;
  final List<String> filePaths;

  bool get isEmpty => pngBytes == null && bmpBytes == null && filePaths.isEmpty;
}

class ZiLaunchConfig {
  const ZiLaunchConfig({
    this.isNewWindow = false,
    this.fresh = false,
    this.gpuPreview = false,
    this.attachSessionId,
    this.openSavedName,
    this.workspace,
    this.sessionDir,
    this.openGroupId,
    this.openBotKey,
    this.openBotTopic,
    this.openAgentSessionId,
    this.openAgentId,
    this.openPreviewKind,
    this.previewSessionId,
    this.previewSpecPath,
    this.title,
    this.instanceName,
    this.localDir,
  });

  final bool isNewWindow, fresh, gpuPreview;
  final String? attachSessionId, openSavedName, workspace, sessionDir;
  final String? openGroupId, openBotKey, openBotTopic, openAgentSessionId, openAgentId;
  final String? openPreviewKind, previewSessionId, previewSpecPath, title, instanceName, localDir;

  bool get isWebPreviewWindow => isNewWindow && (openPreviewKind == 'browser' || openPreviewKind == 'game');

  bool get hasExplicitTarget =>
      fresh ||
      attachSessionId != null ||
      openSavedName != null ||
      openGroupId != null ||
      openBotKey != null ||
      (openAgentSessionId != null && openAgentId != null) ||
      openPreviewKind != null ||
      previewSpecPath != null;

  static ZiLaunchConfig parse(List<String> args) {
    bool isNewWindow = false, fresh = false, gpuPreview = false;
    String? attachSid, savedName, ws, sDir, gid, bKey, bTopic, aSid, aId, prevKind, prevSid, prevSpec, title, inst, localDir;
    String? val(String arg, String prefix) => arg.startsWith(prefix) ? arg.substring(prefix.length) : null;
    for (var i = 0; i < args.length; i++) {
      final raw = args[i];
      if (raw == '--new-window') {
        isNewWindow = true;
      } else if (raw == '--gpu-preview') {
        gpuPreview = true;
      } else if (raw == '--fresh') {
        fresh = true;
      } else if (val(raw, '--attach-session=') case final v? when v.isNotEmpty) {
        attachSid = v;
      } else if (val(raw, '--open-saved=') case final v? when v.isNotEmpty) {
        savedName = v;
      } else if (val(raw, '--workspace=') case final v? when v.isNotEmpty) {
        ws = v;
      } else if (val(raw, '--session-dir=') case final v? when v.isNotEmpty) {
        sDir = v;
      } else if (val(raw, '--open-group=') case final v? when v.isNotEmpty) {
        gid = v;
      } else if (val(raw, '--open-bot=') case final v? when v.isNotEmpty) {
        bKey = v;
      } else if (val(raw, '--bot-topic=') case final v? when v.isNotEmpty) {
        bTopic = v;
      } else if (val(raw, '--open-agent=') case final v? when v.contains(':')) {
        final idx = v.indexOf(':');
        aSid = v.substring(0, idx);
        aId = v.substring(idx + 1);
      } else if (val(raw, '--open-preview=') case final v? when v.isNotEmpty) {
        prevKind = v;
      } else if (val(raw, '--session=') case final v? when v.isNotEmpty) {
        prevSid = v;
      } else if (val(raw, '--preview-spec=') case final v? when v.isNotEmpty) {
        prevSpec = v;
      } else if (val(raw, '--title=') case final v? when v.isNotEmpty) {
        title = v;
      } else if (val(raw, '--instance=') case final v? when v.isNotEmpty) {
        inst = v;
      } else if (raw == '--instance' && i + 1 < args.length) {
        inst = args[++i];
      } else if (val(raw, '--local-dir=') case final v? when v.isNotEmpty) {
        localDir = v;
      } else if (raw == '--local-dir' && i + 1 < args.length) {
        localDir = args[++i];
      }
    }
    return ZiLaunchConfig(
      isNewWindow: isNewWindow,
      fresh: fresh,
      gpuPreview: gpuPreview && isNewWindow && (prevKind == 'browser' || prevKind == 'game'),
      attachSessionId: attachSid,
      openSavedName: savedName,
      workspace: ws,
      sessionDir: sDir,
      openGroupId: gid,
      openBotKey: bKey,
      openBotTopic: bTopic,
      openAgentSessionId: aSid,
      openAgentId: aId,
      openPreviewKind: prevKind,
      previewSessionId: prevSid,
      previewSpecPath: prevSpec,
      title: title,
      instanceName: DesktopLogger.sanitizeInstanceName(inst),
      localDir: localDir,
    );
  }
}

class DesktopBackdropPayload {
  const DesktopBackdropPayload({required this.pngBytes, this.rect});

  final Uint8List pngBytes;
  final List<double>? rect;
}

class CrossTabHoverEvent {
  const CrossTabHoverEvent({required this.x, required this.y, required this.payload});

  final double x;
  final double y;
  final Map<String, dynamic> payload;
}

class CrossTabDropEvent {
  const CrossTabDropEvent({
    required this.dragId,
    required this.sourceHwnd,
    required this.x,
    required this.y,
    required this.payload,
  });

  final String dragId;
  final int sourceHwnd;
  final double x;
  final double y;
  final Map<String, dynamic> payload;
}

class CrossTabAckEvent {
  const CrossTabAckEvent({required this.dragId, required this.ok});

  final String dragId;
  final bool ok;
}

class ZiWindowBridge {
  ZiWindowBridge._();

  static const _channel = MethodChannel('ziagent/window');
  // PDF 原生延迟回信到不了 Dart（实测）：改为按 requestId 的推送关联应答。
  static int _pdfRequestSeq = 0;
  static final Map<int, Completer<Map<Object?, Object?>>> _pdfInfoPending = {};
  static final Map<int, Completer<Map<Object?, Object?>>> _pdfRenderPending = {};
  static const int primaryActiveSkiaCacheBytes = 10 * 1024 * 1024;
  static const int secondaryActiveSkiaCacheBytes = 8 * 1024 * 1024;
  static const int primaryUnfocusedSkiaCacheBytes = 2 * 1024 * 1024;
  static const int secondaryUnfocusedSkiaCacheBytes = 1 * 1024 * 1024;
  static final _maximizedController = StreamController<bool>.broadcast();
  static final _visibilityController = StreamController<bool>.broadcast();
  static final _focusController = StreamController<bool>.broadcast();
  static final _remoteKeyboardCharController = StreamController<String>.broadcast();
  static final _trayActionController = StreamController<String>.broadcast();
  static final _desktopRectController = StreamController<List<double>>.broadcast();
  static final _desktopBackdropController = StreamController<DesktopBackdropPayload>.broadcast();
  static final _crossTabHoverController = StreamController<CrossTabHoverEvent>.broadcast();
  static final _crossTabLeaveController = StreamController<void>.broadcast();
  static final _crossTabDropController = StreamController<CrossTabDropEvent>.broadcast();
  static final _crossTabAckController = StreamController<CrossTabAckEvent>.broadcast();
  static final _crossTabCaptureLostController = StreamController<void>.broadcast();
  static bool _initialized = false;
  static bool _isMaximized = false;
  static bool _isVisible = true;
  static bool _isFocused = true;
  static bool _isSecondaryWindow = false;
  static List<String> _launchArgs = const [];
  static bool _preventSleepActive = false;
static bool _autoStartActive = false;
  static int _lastSkiaBytes = -1;
  static Timer? _unfocusedPurgeTimer;
  static List<double>? _lastDesktopRect;
  static ZiLaunchConfig launchConfig = const ZiLaunchConfig();

  static Future<void> Function()? beforeSecondaryClose;

  static bool get isMaximized => _isMaximized;
  static bool get isVisible => _isVisible;
  static bool get isFocused => _isFocused;
  static bool get isSecondaryWindow => _isSecondaryWindow || launchConfig.isNewWindow;
  static bool get isGpuPreviewWindow => launchConfig.gpuPreview;
  static int get activeSkiaCacheBytes =>
      isSecondaryWindow ? secondaryActiveSkiaCacheBytes : primaryActiveSkiaCacheBytes;
  static int get unfocusedSkiaCacheBytes =>
      isSecondaryWindow ? secondaryUnfocusedSkiaCacheBytes : primaryUnfocusedSkiaCacheBytes;
  static List<double>? get lastDesktopRect => _lastDesktopRect;
  static Stream<bool> get onMaximizedChanged => _maximizedController.stream;
  static Stream<bool> get onVisibilityChanged => _visibilityController.stream;
  static Stream<bool> get onFocusChanged => _focusController.stream;
  static Stream<String> get onRemoteKeyboardChar => _remoteKeyboardCharController.stream;
  static Stream<String> get onTrayAction => _trayActionController.stream;
  static Stream<List<double>> get onDesktopRectChanged => _desktopRectController.stream;
  static Stream<DesktopBackdropPayload> get onDesktopBackdropUpdated => _desktopBackdropController.stream;
  static Stream<CrossTabHoverEvent> get onCrossTabHover => _crossTabHoverController.stream;
  static Stream<void> get onCrossTabLeave => _crossTabLeaveController.stream;
  static Stream<CrossTabDropEvent> get onCrossTabDrop => _crossTabDropController.stream;
  static Stream<CrossTabAckEvent> get onCrossTabAck => _crossTabAckController.stream;
  static Stream<void> get onCrossTabCaptureLost => _crossTabCaptureLostController.stream;

  static void _applyImageCacheBudget() {
    PaintingBinding.instance.imageCache.maximumSizeBytes =
        isSecondaryWindow ? 6 * 1024 * 1024 : 8 * 1024 * 1024;
    PaintingBinding.instance.imageCache.maximumSize = isSecondaryWindow ? 24 : 32;
  }

  static void trimActiveImageCache() {
    if (PaintingBinding.instance.imageCache.currentSizeBytes > 4 * 1024 * 1024) {
      PaintingBinding.instance.imageCache.clearLiveImages();
    }
  }

  static Future<void> setSkiaCacheBytes(int bytes) async {
    if (_lastSkiaBytes == bytes) return;
    _lastSkiaBytes = bytes;
    try {
      await SystemChannels.skia.invokeMethod<void>('Skia.setResourceCacheMaxBytes', bytes);
    } catch (_) {}
  }

  static Future<void> purgeMemory({bool deep = true}) async {
    PaintingBinding.instance.imageCache.clear();
    PaintingBinding.instance.imageCache.clearLiveImages();
    await setSkiaCacheBytes(deep ? 0 : unfocusedSkiaCacheBytes);
    await trimMemory();
  }

  static Future<void> refreshFocusFromNative() async {
    // 原生 windowFocus 事件经 InvokeMethod 在本运行器到不了 Dart（与 PDF 回信同一问题），
    // 焦点状态可能停留在窗口启动时的查询结果；需要时主动回查原生再同步。
    try {
      final foc = await _channel.invokeMethod<bool>('isFocused');
      if (foc != null && foc != _isFocused) {
        _isFocused = foc;
        _focusController.add(foc);
        if (foc && !_isVisible) {
          _isVisible = true;
          _visibilityController.add(true);
        }
      }
    } catch (_) {}
  }

  static void markFocused() {
    if (!_isVisible) {
      _isVisible = true;
      _visibilityController.add(true);
    }
    ZiSteppedClock.setActive(true);
    if (!_isFocused) {
      _isFocused = true;
      _focusController.add(true);
    }
    unawaited(restoreActiveMemoryBudget());
  }

  static Future<void> restoreActiveMemoryBudget() async {
    _unfocusedPurgeTimer?.cancel();
    _unfocusedPurgeTimer = null;
    _applyImageCacheBudget();
    await setSkiaCacheBytes(activeSkiaCacheBytes);
  }

  static void _scheduleUnfocusedPurge() {
    _unfocusedPurgeTimer?.cancel();
    final delay = Duration(seconds: isSecondaryWindow ? 10 : 18);
    _unfocusedPurgeTimer = Timer(delay, () {
      if (!_isFocused) unawaited(purgeMemory(deep: !_isVisible));
    });
  }

  static List<double>? _parseRect(Object? raw) {
    if (raw is! List || raw.length < 4) return null;
    final out = <double>[];
    for (var i = 0; i < 4; i++) {
      final v = raw[i];
      if (v is num) {
        out.add(v.toDouble());
      } else {
        return null;
      }
    }
    return out;
  }

  static DesktopBackdropPayload? _parseBackdropPayload(Object? raw) {
    if (raw is! Map) return null;
    final png = raw['png'];
    if (png is! Uint8List || png.isEmpty) return null;
    final rect = _parseRect(raw['rect']);
    if (rect != null) _lastDesktopRect = rect;
    return DesktopBackdropPayload(pngBytes: png, rect: rect);
  }

  static Future<void> setDesktopBackdropEnabled(bool enabled) async {
    if (!Platform.isWindows) return;
    try {
      await _channel.invokeMethod<void>('setDesktopBackdropEnabled', enabled);
    } catch (_) {}
  }

  static Future<DesktopBackdropPayload?> getDesktopBackdrop() async {
    if (!Platform.isWindows) return null;
    try {
      final res = await _channel.invokeMethod<Object?>('getDesktopBackdrop');
      return _parseBackdropPayload(res);
    } catch (_) {
      return null;
    }
  }

  static Future<void> init([List<String> args = const []]) async {
    _launchArgs = List<String>.unmodifiable(args);
    if (args.isNotEmpty) {
      launchConfig = ZiLaunchConfig.parse(args);
      DesktopLogger.configureInstancePaths(
        instance: launchConfig.instanceName,
        localDir: launchConfig.localDir,
      );
    }
    _applyImageCacheBudget();
    unawaited(setSkiaCacheBytes(activeSkiaCacheBytes));
    if (_initialized || !Platform.isWindows) return;
    _initialized = true;
    _channel.setMethodCallHandler((call) async {
      switch (call.method) {
        case 'windowState' when call.arguments is bool:
          _isMaximized = call.arguments as bool;
          _maximizedController.add(_isMaximized);
        case 'windowVisibility' when call.arguments is bool:
          _isVisible = call.arguments as bool;
          _visibilityController.add(_isVisible);
          ZiSteppedClock.setActive(_isVisible);
          if (!_isVisible) {
            if (_isFocused) {
              _isFocused = false;
              _focusController.add(false);
            }
            _unfocusedPurgeTimer?.cancel();
            unawaited(purgeMemory(deep: true));
          } else {
            unawaited(restoreActiveMemoryBudget());
          }
        case 'remoteKeyboardChar' when call.arguments is String:
          final ch = call.arguments as String;
          if (ch.isNotEmpty) _remoteKeyboardCharController.add(ch);
        case 'windowFocus' when call.arguments is bool:
          _isFocused = call.arguments as bool;
          _focusController.add(_isFocused);
          if (_isFocused && !_isVisible) {
            _isVisible = true;
            _visibilityController.add(true);
          }
          ZiSteppedClock.setActive(_isVisible);
          if (_isFocused) {
            unawaited(restoreActiveMemoryBudget());
          } else {
            _scheduleUnfocusedPurge();
          }
        case 'trayAction' when call.arguments is String:
          _trayActionController.add(call.arguments as String);
        case 'secondaryCloseRequested':
          await close(); // 独立窗点叉：先注销登记+刷盘（close 内含 beforeSecondaryClose），再由原生销毁
        case 'windowDesktopRect':
          final rect = _parseRect(call.arguments);
          if (rect != null) {
            _lastDesktopRect = rect;
            _desktopRectController.add(rect);
          }
        case 'desktopBackdropUpdated':
          final payload = _parseBackdropPayload(call.arguments);
          if (payload != null) {
            _desktopBackdropController.add(payload);
          }
        case 'pdfInfoResult' when call.arguments is Map:
          final m = call.arguments as Map;
          final rid = (m['requestId'] as num?)?.toInt() ?? 0;
          _pdfInfoPending.remove(rid)?.complete(m);
        case 'pdfRenderResult' when call.arguments is Map:
          final m = call.arguments as Map;
          final rid = (m['requestId'] as num?)?.toInt() ?? 0;
          _pdfRenderPending.remove(rid)?.complete(m);
        case 'crossTabHover' when call.arguments is Map:
          final m = call.arguments as Map;
          final x = (m['x'] as num?)?.toDouble();
          final y = (m['y'] as num?)?.toDouble();
          final rawJson = m['payloadJson']?.toString();
          if (x != null && y != null && rawJson != null && rawJson.isNotEmpty) {
            try {
              final decoded = jsonDecode(rawJson);
              if (decoded is Map) {
                _crossTabHoverController.add(
                  CrossTabHoverEvent(x: x, y: y, payload: Map<String, dynamic>.from(decoded)),
                );
              }
            } catch (_) {}
          }
        case 'crossTabLeave':
          _crossTabLeaveController.add(null);
        case 'crossTabDrop' when call.arguments is Map:
          final m = call.arguments as Map;
          final x = (m['x'] as num?)?.toDouble();
          final y = (m['y'] as num?)?.toDouble();
          final dragId = (m['dragId'] ?? '').toString();
          final srcHwnd = (m['sourceHwnd'] as num?)?.toInt() ?? 0;
          final rawJson = m['payloadJson']?.toString();
          if (x != null && y != null && rawJson != null && rawJson.isNotEmpty) {
            try {
              final decoded = jsonDecode(rawJson);
              if (decoded is Map) {
                _crossTabDropController.add(
                  CrossTabDropEvent(
                    dragId: dragId,
                    sourceHwnd: srcHwnd,
                    x: x,
                    y: y,
                    payload: Map<String, dynamic>.from(decoded),
                  ),
                );
              }
            } catch (_) {}
          }
        case 'crossTabAck' when call.arguments is Map:
          final m = call.arguments as Map;
          _crossTabAckController.add(
            CrossTabAckEvent(
              dragId: (m['dragId'] ?? '').toString(),
              ok: m['ok'] == true,
            ),
          );
        case 'crossTabCaptureLost':
          _crossTabCaptureLostController.add(null);
      }
      return null;
    });
    try {
      final res = await _channel.invokeMethod<bool>('isMaximized');
      if (res != null) {
        _isMaximized = res;
        _maximizedController.add(res);
      }
      ZiSteppedClock.setActive(_isVisible);
      final foc = await _channel.invokeMethod<bool>('isFocused');
      if (foc != null) {
        _isFocused = foc;
        _focusController.add(foc);
      }
      final sec = await _channel.invokeMethod<bool>('isSecondaryWindow');
      if (sec != null) {
        _isSecondaryWindow = sec;
        _applyImageCacheBudget();
        unawaited(setSkiaCacheBytes(activeSkiaCacheBytes));
      }
      if (launchConfig.isWebPreviewWindow) {
        // 预览窗被拉起即应到前台：本进程自激活并同步焦点状态，否则窗在
        // 后台时网页视图按后台门控永不创建（原生焦点事件到不了 Dart）。
        unawaited(() async {
          for (final d in const [400, 1500, 3000]) {
            await Future<void>.delayed(Duration(milliseconds: d));
            await _invoke('restoreFromTray');
            await refreshFocusFromNative();
            if (_isFocused) break;
          }
        }());
      }
    } catch (e, st) {
      DesktopLogger.warn('bridge', 'window bridge init failed: $e');
      DesktopLogger.error('bridge', 'window bridge trace', e, st);
    }
  }

  static Future<void> _invoke(String method, [Object? args]) async {
    if (!Platform.isWindows) return;
    try {
      await _channel.invokeMethod<void>(method, args);
    } catch (_) {}
  }

  static Future<void> minimize() => _invoke('minimize');

  static Future<bool> toggleMaximize() async {
    if (!Platform.isWindows) return false;
    try {
      final res = await _channel.invokeMethod<bool>('toggleMaximize');
      if (res != null) {
        _isMaximized = res;
        _maximizedController.add(res);
        return res;
      }
    } catch (_) {}
    return _isMaximized;
  }

  static Future<void> close() async {
    if (isSecondaryWindow && beforeSecondaryClose != null) {
      try {
        await beforeSecondaryClose!().timeout(const Duration(milliseconds: 1200));
      } catch (_) {}
    }
    if (!Platform.isWindows) exit(0);
    await _invoke('close');
  }

  static Future<void> hideToTray() => _invoke('hideToTray');
  static Future<void> restoreFromTray() => _invoke('restoreFromTray');
  static Future<void> trimMemory() => _invoke('trimMemory');

  /// 进程内存统计（私有工作集/私有提交/峰值），原生侧 GetProcessMemoryInfo。
  static Future<({int wsPriv, int privBytes, int peak})?> processMemoryStats() async {
    try {
      final res = await _channel.invokeMethod<Object?>('processMemoryStats');
      if (res is Map) {
        int v(Object? k) => (res[k] as num?)?.toInt() ?? 0;
        return (wsPriv: v('wspriv'), privBytes: v('priv'), peak: v('peak'));
      }
    } catch (_) {}
    return null;
  }
  static Future<void> trackDaemonPid(int pid) => _invoke('trackDaemonPid', pid);
  static Future<void> stopDaemon([int pid = 0]) => _invoke('stopDaemon', pid);

  static List<String> resolveLocalDaemonCandidates(String exeDir) {
    final sep = Platform.pathSeparator;
    final binaryName = Platform.isWindows ? 'ziagent-daemon.exe' : 'ziagent-daemon';
    final candidates = <String>[
      '$exeDir${sep}ziagent-daemon.exe',
      '$exeDir${sep}ziagent-daemon',
    ];
    final seenRoots = <String>{};
    for (final startPath in [exeDir, Directory.current.path]) {
      var dir = Directory(startPath).absolute;
      for (var depth = 0; depth < 8; depth++) {
        final norm = dir.path;
        if (seenRoots.add(norm) && File('$norm${sep}Cargo.toml').existsSync()) {
          candidates.add('$norm${sep}target${sep}release$sep$binaryName');
          candidates.add('$norm${sep}target${sep}debug$sep$binaryName');
        }
        final parent = dir.parent;
        if (parent.path == dir.path) break;
        dir = parent;
      }
    }
    return candidates;
  }

  /// 将 `install-ziagent.ps1 -Stage` 暂存的最新 `ziagent-daemon` 在重启守护进程时自动晋升生效。
  static Future<bool> promotePendingDaemonIfPresent({
    Directory? desktopHomeOverride,
    bool forceDefaultProd = false,
  }) async {
    if (!forceDefaultProd) {
      final inst = DesktopLogger.sanitizeInstanceName(
        launchConfig.instanceName ?? Platform.environment['ZIAGENT_INSTANCE'],
      );
      final localDir = (launchConfig.localDir ?? Platform.environment['ZIAGENT_LOCAL_DIR'] ?? '').trim();
      if (inst != null || localDir.isNotEmpty) return false;
    }
    final sep = Platform.pathSeparator;
    final Directory? desktopHome = desktopHomeOverride ?? (() {
      final ziHome = DesktopLogger.resolveZiHomeDir();
      if (ziHome == null) return null;
      return Directory('${ziHome.path}${sep}desktop');
    })();
    if (desktopHome == null) return false;
    final pendingDir = Directory('${desktopHome.path}${sep}pending');
    final currentDir = Directory('${desktopHome.path}${sep}current');
    final daemonName = Platform.isWindows ? 'ziagent-daemon.exe' : 'ziagent-daemon';
    final pendingDaemon = File('${pendingDir.path}$sep$daemonName');
    final currentDaemon = File('${currentDir.path}$sep$daemonName');
    final pendingManifest = File('${pendingDir.path}$sep.ziagent-version.json');
    if (!pendingDir.existsSync() || !pendingDaemon.existsSync() || !currentDir.existsSync()) return false;
    try {
      Map<String, dynamic> pMeta = {};
      Map<String, dynamic> cMeta = {};
      if (pendingManifest.existsSync()) {
        pMeta = (jsonDecode(pendingManifest.readAsStringSync()) as Map).cast<String, dynamic>();
      }
      final currentManifest = File('${currentDir.path}$sep.ziagent-version.json');
      if (currentManifest.existsSync()) {
        cMeta = (jsonDecode(currentManifest.readAsStringSync()) as Map).cast<String, dynamic>();
      }
      final pDaemonHash = (pMeta['daemon_sha256'] ?? '').toString();
      final cDaemonHash = (cMeta['daemon_sha256'] ?? '').toString();
      var promoted = false;
      if (pDaemonHash.isEmpty || pDaemonHash != cDaemonHash || !currentDaemon.existsSync()) {
        final tmp = File('${currentDaemon.path}.tmp');
        pendingDaemon.copySync(tmp.path);
        tmp.renameSync(currentDaemon.path);
        promoted = true;
        if (cMeta.isNotEmpty && pDaemonHash.isNotEmpty) {
          cMeta['daemon_sha256'] = pDaemonHash;
          currentManifest.writeAsStringSync(const JsonEncoder.withIndent('  ').convert(cMeta));
        }
        DesktopLogger.info('daemon', 'Promoted staged ziagent-daemon from pending');
      }
      final sameUi = cMeta.isNotEmpty &&
          pMeta['sha256'] == cMeta['sha256'] &&
          pMeta['bundle_sha256'] == cMeta['bundle_sha256'] &&
          pMeta['icon_sha256'] == cMeta['icon_sha256'];
      if (sameUi) {
        pendingDir.deleteSync(recursive: true);
      }
      return promoted;
    } catch (e) {
      DesktopLogger.warn('daemon', 'promotePendingDaemonIfPresent skipped: $e');
      return false;
    }
  }

  // 新开与恢复预览窗均不隐式开启 GPU。仅独立网页/游戏窗可显式选择。
  static Future<bool> spawnNewWindow(List<String> args, {bool record = true}) async {
    bool ok;
    if (Platform.isWindows) {
      try {
        ok = (await _channel.invokeMethod<bool>('spawnNewWindow', args)) == true;
      } catch (e) {
        DesktopLogger.warn('bridge', 'spawnNewWindow failed: $e');
        return false;
      }
    } else {
      try {
        await Process.start(
          Platform.resolvedExecutable,
          ['--new-window', ...args],
          mode: ProcessStartMode.detached,
        );
        ok = true;
      } catch (_) {
        return false;
      }
    }
    if (ok && record) _recordSecondaryWindow(args);
    return ok;
  }

  // ── 独立窗口重启恢复登记表 ─────────────────────────────────────────────
  // 开窗时把启动参数写入 local/secondary_windows.json；独立窗口干净关闭时按自身
  // 启动参数注销；异常关闭/被杀进程不会注销，主窗口下次启动恢复时据此重新拉起。
  // 登记表只是"上次有哪些独立窗口"的线索，参数过期（spec 文件已删、sid 已重映射）
  // 时子窗自身会退化为空白窗，不会阻塞主窗口。
  static File? _secondaryRegistryFile() {
    final dir = DesktopLogger.resolveLocalDir();
    if (dir == null) return null;
    return File('${dir.path}${Platform.pathSeparator}secondary_windows.json');
  }

  static List<String> _normalizeSecondaryArgs(List<String> args) =>
      ['--new-window', ...args.where((a) => a != '--new-window' && a != '--gpu-preview')];

  static bool _sameWindowArgs(List<String> a, List<String> b) {
    final na = _normalizeSecondaryArgs(a), nb = _normalizeSecondaryArgs(b);
    if (na.length != nb.length) return false;
    for (var i = 0; i < na.length; i++) {
      if (na[i] != nb[i]) return false;
    }
    return true;
  }

  static List<List<String>> _readSecondaryRegistry() {
    try {
      final file = _secondaryRegistryFile();
      if (file == null || !file.existsSync()) return [];
      final decoded = jsonDecode(file.readAsStringSync());
      if (decoded is! List) return [];
      return [
        for (final e in decoded)
          if (e is List) [for (final a in e) a.toString()] else if (e is Map && e['args'] is List) [for (final a in e['args'] as List) a.toString()],
      ];
    } catch (_) {
      return [];
    }
  }

  static void _writeSecondaryRegistry(List<List<String>> entries) {
    try {
      final file = _secondaryRegistryFile();
      if (file == null) return;
      file.parent.createSync(recursive: true);
      file.writeAsStringSync(jsonEncode(entries), flush: true);
    } catch (e) {
      DesktopLogger.warn('bridge', 'Write secondary_windows registry failed: $e');
    }
  }

  static void _recordSecondaryWindow(List<String> args) {
    final entries = _readSecondaryRegistry()..add(_normalizeSecondaryArgs(args));
    _writeSecondaryRegistry(entries);
  }

  /// 独立窗口干净关闭时注销自己；主窗口/非 Windows 平台为空操作。
  static void unregisterSecondaryWindow() {
    if (!isSecondaryWindow || _launchArgs.isEmpty) return;
    final entries = _readSecondaryRegistry();
    final idx = entries.indexWhere((e) => _sameWindowArgs(e, _launchArgs));
    if (idx < 0) return;
    entries.removeAt(idx);
    _writeSecondaryRegistry(entries);
  }

  /// 主窗口启动恢复后按登记表重新拉起独立窗口（异常关闭的窗口在此复活）。
  /// 已成功拉起的条目继续留在登记表里，直到对应窗口干净关闭时自行注销。
  /// 同进程内只做一次：断线重连/切后端重复进入 _tryConnectClient 时不得重复拉起。
  static bool _secondaryRestoreDone = false;
  static Future<int> restoreSecondaryWindows() async {
    if (_secondaryRestoreDone) return 0;
    _secondaryRestoreDone = true;
    final seen = <String>{};
    final keep = <List<String>>[];
    var spawned = 0;
    for (final entry in _readSecondaryRegistry()) {
      // 规格文件已不存在 = 该预览窗早已关闭的旧登记，不再拉起空白窗，条目直接清理。
      if (entry.any((a) => a.startsWith('--preview-spec=') && !File(a.substring('--preview-spec='.length)).existsSync())) continue;
      final args = _normalizeSecondaryArgs(entry);
      if (args.length < 2 || !seen.add(args.toString())) continue;
      if (await spawnNewWindow(args, record: false)) { spawned++; keep.add(entry); }
    }
    _writeSecondaryRegistry(keep);
    if (spawned > 0) DesktopLogger.info('bridge', 'Restored $spawned secondary window(s)');
    return spawned;
  }

  static Future<void> forceExit([int daemonPid = 0]) async {
    if (!Platform.isWindows) exit(0);
    try {
      await _channel.invokeMethod<void>('forceExit', daemonPid);
    } catch (_) {
      exit(0);
    }
  }

  static Future<void> startDrag() => _invoke('startDrag');
  static Future<void> setTitle(String title) => _invoke('setTitle', title);
  static Future<void> setDarkMode(bool dark) => _invoke('setDarkMode', dark);

  static Future<bool> beginCrossWindowDrag({
    required String payloadJson,
    required String title,
    required bool dark,
    required bool en,
  }) async {
    if (!Platform.isWindows) return false;
    try {
      return (await _channel.invokeMethod<bool>('beginCrossWindowDrag', {
            'payloadJson': payloadJson,
            'title': title,
            'dark': dark,
            'en': en,
          })) ==
          true;
    } catch (_) {
      return false;
    }
  }

  static Future<({bool outside, bool overTarget})> updateCrossWindowDrag() async {
    if (!Platform.isWindows) return (outside: false, overTarget: false);
    try {
      final res = await _channel.invokeMethod<Object?>('updateCrossWindowDrag');
      if (res is Map) {
        return (outside: res['outside'] == true, overTarget: res['overTarget'] == true);
      }
    } catch (_) {}
    return (outside: false, overTarget: false);
  }

  static Future<({bool droppedOnTarget, bool outside})> endCrossWindowDrag({
    required bool commit,
    required String dragId,
  }) async {
    if (!Platform.isWindows) return (droppedOnTarget: false, outside: false);
    try {
      final res = await _channel.invokeMethod<Object?>('endCrossWindowDrag', {
        'commit': commit,
        'dragId': dragId,
      });
      if (res is Map) {
        return (
          droppedOnTarget: res['droppedOnTarget'] == true,
          outside: res['outside'] == true,
        );
      }
    } catch (_) {}
    return (droppedOnTarget: false, outside: false);
  }

  static Future<bool> ackCrossWindowDrop({
    required int targetHwnd,
    required String dragId,
    required bool ok,
  }) async {
    if (!Platform.isWindows || targetHwnd == 0) return false;
    try {
      return (await _channel.invokeMethod<bool>('ackCrossWindowDrop', {
            'targetHwnd': targetHwnd,
            'dragId': dragId,
            'ok': ok,
          })) ==
          true;
    } catch (_) {
      return false;
    }
  }
  static Future<void> showNotification(String title, String body) =>
      _invoke('showNotification', {'title': title, 'body': body});
  static Future<void> setPreventSleep(bool enabled) async {
    if (_preventSleepActive == enabled) return;
    _preventSleepActive = enabled;
    await _invoke('setPreventSleep', enabled);
  }

  /// 同步开机自启到原生层（Windows 写注册表 Run 键；其它平台无操作）。
  static Future<void> setAutoStart(bool enabled) async {
    if (!Platform.isWindows) return;
    if (_autoStartActive == enabled) return;
    _autoStartActive = enabled;
    await _invoke('setAutoStart', enabled);
  }

  /// 启动时对账：绕过进程内缓存强制重写，保证升级换路径后注册表仍指向当前 exe。
  static Future<void> syncAutoStart(bool enabled) async {
    if (!Platform.isWindows || launchConfig.instanceName != null || launchConfig.localDir != null ||
        Platform.environment.containsKey('FLUTTER_TEST') || Platform.environment.containsKey('ZIAGENT_INSTANCE')) {
      return;
    }
    _autoStartActive = !enabled;
    await setAutoStart(enabled);
  }

  static Future<ClipboardMediaPayload> readClipboardMedia() async {
    if (!Platform.isWindows) return const ClipboardMediaPayload();
    try {
      final raw = await _channel.invokeMethod<Object?>('readClipboardMedia');
      if (raw is Map) {
        final png = raw['png'];
        final bmp = raw['bmp'];
        final files = raw['files'];
        return ClipboardMediaPayload(
          pngBytes: png is Uint8List ? png : null,
          bmpBytes: bmp is Uint8List ? bmp : null,
          filePaths: files is List ? files.map((e) => e.toString()).toList() : const [],
        );
      }
    } catch (_) {}
    return const ClipboardMediaPayload();
  }

  static Future<bool> revealInFolder(String path) async {
    final clean = path.trim();
    if (clean.isEmpty) return false;
    if (Platform.isWindows) {
      try {
        final ok = await _channel.invokeMethod<bool>('revealInFolder', clean);
        if (ok == true) return true;
      } catch (_) {}
      try {
        final f = File(clean);
        if (f.existsSync()) {
          await Process.start('explorer.exe', ['/select,${f.path.replaceAll('/', '\\')}'], mode: ProcessStartMode.detached);
          return true;
        }
        final d = Directory(clean);
        if (d.existsSync()) {
          await Process.start('explorer.exe', [d.path.replaceAll('/', '\\')], mode: ProcessStartMode.detached);
          return true;
        }
      } catch (_) {}
      return false;
    }
    if (Platform.isMacOS) {
      try {
        await Process.start('open', ['-R', clean], mode: ProcessStartMode.detached);
        return true;
      } catch (_) {
        return false;
      }
    }
    try {
      final parent = Directory(clean).existsSync() ? clean : File(clean).parent.path;
      await Process.start('xdg-open', [parent], mode: ProcessStartMode.detached);
      return true;
    } catch (_) {
      return false;
    }
  }

  static String _pdfTempLeaf(String kind, int requestId) => 'ziagent_pdf_${kind}_${pid}_$requestId';
  static File _pdfTempFile(String kind, int requestId, String ext) =>
      File('${Directory.systemTemp.path}${Platform.pathSeparator}${_pdfTempLeaf(kind, requestId)}.$ext');

  // 原生结果落盘轮询：通道回信/推送到不了 Dart（实测），以临时文件为信号。
  static Future<Map<Object?, Object?>?> _pollPdfJson(String kind, int requestId, Duration timeout) async {
    final file = _pdfTempFile(kind, requestId, 'json');
    DesktopLogger.info('pdf', 'poll start ${file.path}');
    final deadline = DateTime.now().add(timeout);
    while (DateTime.now().isBefore(deadline)) {
      try {
        if (await file.exists()) {
          DesktopLogger.info('pdf', 'poll found ${file.path}');
          final decoded = jsonDecode(await file.readAsString());
          if (decoded is Map) return Map<Object?, Object?>.from(decoded);
        }
      } catch (_) {}
      await Future.delayed(const Duration(milliseconds: 150));
    }
    return null;
  }

  static Future<({int pageCount, List<({double widthPt, double heightPt})> pages})?> getPdfInfo(
    String path,
  ) async {
    if (!Platform.isWindows) return null;
    final requestId = ++_pdfRequestSeq;
    final completer = Completer<Map<Object?, Object?>>();
    _pdfInfoPending[requestId] = completer;
    try {
      try {
        await _channel.invokeMethod<Object?>('getPdfInfo', {'path': path, 'requestId': requestId});
      } catch (_) {}
      unawaited(_pollPdfJson('info', requestId, const Duration(seconds: 60)).then((m) {
        if (m != null && !completer.isCompleted) completer.complete(m);
      }));
      final raw = await completer.future.timeout(const Duration(seconds: 60));
      if (raw['ok'] != true) {
        DesktopLogger.warn('pdf', 'getPdfInfo($path) native failed: ${raw['error']}');
        return null;
      }
      final rawPages = raw['pages'];
      final pages = <({double widthPt, double heightPt})>[
        if (rawPages is List)
          for (final item in rawPages)
            if (item is Map)
              (
                widthPt: ((item['w'] as num?)?.toDouble() ?? 595.0).clamp(72.0, 4000.0),
                heightPt: ((item['h'] as num?)?.toDouble() ?? 842.0).clamp(72.0, 4000.0),
              ),
      ];
      return (
        pageCount: (raw['pageCount'] as num?)?.toInt() ?? pages.length,
        pages: pages,
      );
    } catch (e) {
      DesktopLogger.warn('pdf', 'getPdfInfo($path) failed: $e');
      return null;
    } finally {
      _pdfInfoPending.remove(requestId);
      try { await _pdfTempFile('info', requestId, 'json').delete(); } catch (_) {}
    }
  }

  static Future<void> closePdfCache(String path) => _invoke('closePdfCache', path);

  static Future<({int pageCount, int page, Uint8List png})?> renderPdfPage(
    String path, {
    int page = 0,
    int width = 1280,
  }) async {
    if (!Platform.isWindows) return null;
    final requestId = ++_pdfRequestSeq;
    final completer = Completer<Map<Object?, Object?>>();
    _pdfRenderPending[requestId] = completer;
    try {
      try {
        await _channel.invokeMethod<Object?>('renderPdfPage', {'path': path, 'page': page, 'width': width, 'requestId': requestId});
      } catch (_) {}
      unawaited(_pollPdfJson('render', requestId, const Duration(seconds: 60)).then((m) async {
        if (m == null || completer.isCompleted) return;
        if (m['ok'] == true) {
          final pngFile = _pdfTempFile('render', requestId, 'png');
          final pngDeadline = DateTime.now().add(const Duration(seconds: 5));
          while (!await pngFile.exists() && DateTime.now().isBefore(pngDeadline)) {
            await Future.delayed(const Duration(milliseconds: 100));
          }
          try { m['png'] = await pngFile.readAsBytes(); } catch (_) {}
        }
        if (!completer.isCompleted) completer.complete(m);
      }));
      final raw = await completer.future.timeout(const Duration(seconds: 60));
      if (raw['ok'] != true) {
        DesktopLogger.warn('pdf', 'renderPdfPage($path, p=$page) native failed: ${raw['error']}');
        return null;
      }
      final png = raw['png'];
      if (png is Uint8List) {
        return (
          pageCount: (raw['pageCount'] as num?)?.toInt() ?? 1,
          page: (raw['page'] as num?)?.toInt() ?? page,
          png: png,
        );
      }
      return null;
    } catch (e) {
      DesktopLogger.warn('pdf', 'renderPdfPage($path, p=$page) failed: $e');
      return null;
    } finally {
      _pdfRenderPending.remove(requestId);
      try { await _pdfTempFile('render', requestId, 'json').delete(); } catch (_) {}
      try { await _pdfTempFile('render', requestId, 'png').delete(); } catch (_) {}
    }
  }
}
