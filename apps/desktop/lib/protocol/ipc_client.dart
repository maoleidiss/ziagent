import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:isolate';
import 'dart:math';
import 'dart:typed_data';

import 'package:pro_mpack/pro_mpack.dart' as mp;

import '../services/desktop_logger.dart';
import 'models.dart';

dynamic _decodeMsgpackSync(Uint8List bytes) => mp.deserialize(bytes);

/// 常驻 MessagePack 后台解码 Worker Isolate：
/// 避免每个 >=96KB 帧反复 `Isolate.run` 启停导致桌面端 CPU 尖峰、GC 抖动与流式卡顿，
/// 并通过 `TransferableTypedData` 实现零额外拷贝跨 Isolate 传递。
void _msgpackWorkerEntry(SendPort mainPort) {
  final port = ReceivePort();
  mainPort.send(port.sendPort);
  port.listen((message) {
    if (message == null) {
      port.close();
      return;
    }
    final req = message as List<Object?>;
    final id = req[0] as int;
    final payload = req[1] as TransferableTypedData;
    try {
      final bytes = payload.materialize().asUint8List();
      final decoded = _decodeMsgpackSync(bytes);
      mainPort.send(<Object?>[id, true, decoded]);
    } catch (e) {
      mainPort.send(<Object?>[id, false, e.toString()]);
    }
  });
}

class _PersistentMsgpackDecoder {
  Isolate? _isolate;
  ReceivePort? _rx;
  SendPort? _tx;
  Future<SendPort>? _starting;
  final Map<int, Completer<dynamic>> _pending = <int, Completer<dynamic>>{};
  int _nextId = 1;
  bool _disposed = false;

  Future<SendPort> _ensureStarted() {
    if (_tx != null) return Future<SendPort>.value(_tx!);
    final inFlight = _starting;
    if (inFlight != null) return inFlight;
    final completer = Completer<SendPort>();
    final rx = ReceivePort();
    _rx = rx;
    rx.listen((msg) {
      if (msg is SendPort) {
        _tx = msg;
        if (!completer.isCompleted) completer.complete(msg);
        return;
      }
      if (msg is List && msg.length >= 3) {
        final id = msg[0] as int;
        final ok = msg[1] as bool;
        final c = _pending.remove(id);
        if (c != null && !c.isCompleted) {
          if (ok) {
            c.complete(msg[2]);
          } else {
            c.completeError(StateError('Msgpack decode error: ${msg[2]}'));
          }
        }
      }
    });
    _starting = Isolate.spawn(_msgpackWorkerEntry, rx.sendPort, debugName: 'ziagent-msgpack-decoder')
        .then((iso) {
          if (_disposed) {
            iso.kill(priority: Isolate.immediate);
            rx.close();
            throw StateError('Decoder disposed');
          }
          _isolate = iso;
          return completer.future;
        })
        .catchError((Object e, StackTrace st) {
          _starting = null;
          _rx?.close();
          _rx = null;
          if (!completer.isCompleted) completer.completeError(e, st);
          throw e;
        });
    return _starting!;
  }

  Future<dynamic> decode(Uint8List bytes) async {
    if (_disposed) throw StateError('Decoder disposed');
    final port = await _ensureStarted();
    final id = _nextId++;
    final c = Completer<dynamic>();
    _pending[id] = c;
    port.send(<Object?>[id, TransferableTypedData.fromList([bytes])]);
    return c.future;
  }

  void dispose() {
    if (_disposed) return;
    _disposed = true;
    for (final c in _pending.values) {
      if (!c.isCompleted) c.completeError(StateError('Decoder disposed'));
    }
    _pending.clear();
    try {
      _tx?.send(null);
    } catch (_) {}
    _tx = null;
    _starting = null;
    _rx?.close();
    _rx = null;
    _isolate?.kill(priority: Isolate.immediate);
    _isolate = null;
  }
}

class ZiBackendProfile {
  const ZiBackendProfile({
    required this.id,
    required this.kind,
    this.distro,
    this.isDefaultWsl = false,
    this.wslState = '',
    this.wslVersion = 2,
    this.daemonReady = false,
    this.daemonBin,
    this.remoteHome,
    this.arch = '',
    this.osLabel = '',
    this.glibcVersion = '',
    this.systemdReady = false,
    this.systemdService = '',
    this.unsupportedReason = '',
  });

  final String id; // 'local' | 'wsl:<distro>'
  final String kind; // 'local' | 'wsl'
  final String? distro;
  final bool isDefaultWsl;
  final String wslState;
  final int wslVersion;
  final bool daemonReady;
  final String? daemonBin;
  final String? remoteHome;
  final String arch; // 归一架构：'x86_64' | 'aarch64' | 原样小写 | '' 未知
  final String osLabel; // 发行版可读名，如 'Ubuntu 24.04'
  final String glibcVersion; // 如 '2.39'；musl/未知为空
  final bool systemdReady; // 发行版 1 号进程是否为 systemd
  final String systemdService; // systemctl --user is-enabled 结果（enabled/disabled/not-found/''）
  final String unsupportedReason; // 非空 = 该发行版不受支持（连接/部署时给出原因）

  bool get isWsl => kind == 'wsl';
  bool get unsupported => unsupportedReason.isNotEmpty;

  bool get isRunning => !isWsl || wslState.toLowerCase() == 'running';

  String displayLabel(String lang) {
    if (!isWsl) return lang == 'en' ? 'Windows (Local)' : 'Windows 本机';
    final d = distro ?? 'WSL';
    final a = arch.isEmpty ? '' : ' · $arch';
    return 'WSL · $d$a';
  }
}

class ZiRemoteDirEntry {
  const ZiRemoteDirEntry({
    required this.name,
    required this.path,
    required this.isDir,
    this.sizeBytes = 0,
    this.modifiedMs,
  });

  final String name;
  final String path;
  final bool isDir;
  final int sizeBytes;
  final int? modifiedMs;

  factory ZiRemoteDirEntry.fromMap(Map<Object?, Object?> m) => ZiRemoteDirEntry(
        name: (m['name'] ?? '').toString(),
        path: (m['path'] ?? '').toString(),
        isDir: m['is_dir'] == true,
        sizeBytes: (m['size_bytes'] as num?)?.toInt() ?? 0,
        modifiedMs: (m['modified_ms'] as num?)?.toInt(),
      );
}

/// 跨 Windows ↔ WSL2 路径双向映射工具：
/// - `\\wsl.localhost\<distro>\...` / `\\wsl$\<distro>\...` ↔ `/...`
/// - `<DRIVE>:\...` ↔ `/mnt/<drive>/...`
/// - 支持 WinRT 原生 PDF 渲染 / Explorer 定位所需 UNC 路径映射
abstract final class ZiBackendPath {
  static bool isPosixAbs(String path) => path.startsWith('/') && !path.startsWith('//');

  static bool isWindowsAbs(String path) =>
      RegExp(r'^[a-zA-Z]:[\\/]').hasMatch(path) || path.startsWith(r'\\');

  static String? toWindowsUnc(String path, {String? wslDistro}) {
    final clean = path.trim();
    if (clean.isEmpty) return null;
    if (isWindowsAbs(clean)) return clean.replaceAll('/', r'\');
    final mnt = RegExp(r'^/mnt/([a-zA-Z])(?:/(.*))?$').firstMatch(clean);
    if (mnt != null) {
      final drive = mnt.group(1)!.toUpperCase();
      final rest = (mnt.group(2) ?? '').replaceAll('/', r'\');
      return rest.isEmpty ? '$drive:\\' : '$drive:\\$rest';
    }
    if (wslDistro != null && wslDistro.isNotEmpty && clean.startsWith('/')) {
      final rel = clean.replaceFirst(RegExp(r'^/+'), '').replaceAll('/', r'\');
      return rel.isEmpty ? '\\\\wsl.localhost\\$wslDistro' : '\\\\wsl.localhost\\$wslDistro\\$rel';
    }
    return null;
  }

  static String toBackendPath(String path, {required bool targetIsWsl, String? wslDistro}) {
    final clean = path.trim();
    if (clean.isEmpty) return clean;
    if (!targetIsWsl) {
      return toWindowsUnc(clean, wslDistro: wslDistro) ?? clean;
    }
    final unc = RegExp(r'^\\\\(?:wsl\.localhost|wsl\$)\\([^\\]+)(?:\\(.*))?$', caseSensitive: false).firstMatch(clean);
    if (unc != null) {
      final rest = (unc.group(2) ?? '').replaceAll(r'\', '/');
      return rest.isEmpty ? '/' : '/$rest';
    }
    final drv = RegExp(r'^([a-zA-Z]):[\\/]?(.*)$').firstMatch(clean);
    if (drv != null) {
      final drive = drv.group(1)!.toLowerCase();
      final rest = (drv.group(2) ?? '').replaceAll(r'\', '/');
      return rest.isEmpty ? '/mnt/$drive' : '/mnt/$drive/$rest';
    }
    return clean.replaceAll(r'\', '/');
  }
}

class DaemonDiscovery {
  const DaemonDiscovery({
    required this.protocolVersion,
    required this.pid,
    required this.token,
    required this.unixSocket,
    this.instanceId = '',
  });

  final int protocolVersion, pid;
  final String token, unixSocket;

  /// daemon.json 中的守护实例身份（新守护写入；老守护缺失为空串 = 未知）。
  final String instanceId;

  static Future<DaemonDiscovery?> readDefault() async {
    final localDir = DesktopLogger.resolveLocalDir();
    if (localDir == null) return null;
    final sep = Platform.pathSeparator;
    final file = File('${localDir.path}${sep}daemon.json');
    if (!await file.exists()) return null;
    try {
      final raw = jsonDecode(await file.readAsString()) as Map<String, dynamic>;
      final token = (raw['token'] ?? '').toString();
      final unixSocket = (raw['unix_socket'] ?? '').toString();
      if (token.isEmpty || unixSocket.isEmpty) return null;
      return DaemonDiscovery(
        protocolVersion: (raw['protocol_version'] as num?)?.toInt() ?? 1,
        pid: (raw['pid'] as num?)?.toInt() ?? 0,
        token: token,
        unixSocket: unixSocket,
        instanceId: (raw['instance_id'] ?? '').toString(),
      );
    } catch (_) {
      return null;
    }
  }

  static String _decodeWslCliBytes(List<int> bytes) {
    if (bytes.isEmpty) return '';
    // `wsl.exe -l -v` 在部分 Windows 区域配置下输出 UTF-16LE（含 BOM 或交错 NUL 字节）。
    final hasNulls = bytes.length >= 2 && bytes.take(32).any((b) => b == 0);
    if (hasNulls) {
      final start = (bytes.length >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE) ? 2 : 0;
      final units = <int>[];
      for (var i = start; i + 1 < bytes.length; i += 2) {
        final code = bytes[i] | (bytes[i + 1] << 8);
        if (code != 0) units.add(code);
      }
      return String.fromCharCodes(units);
    }
    return utf8.decode(bytes, allowMalformed: true);
  }

  static bool _isUtilityWslDistro(String name) {
    final low = name.trim().toLowerCase();
    return low.isEmpty ||
        low == 'docker-desktop' ||
        low == 'docker-desktop-data' ||
        low == 'rancher-desktop' ||
        low == 'rancher-desktop-data';
  }

  /// 把发行版内架构名归一为发行包目录名（其余原样小写返回，由调用方判不支持）。
  static String normalizeWslArch(String raw) {
    final a = raw.trim().toLowerCase();
    return switch (a) {
      'x86_64' || 'amd64' => 'x86_64',
      'aarch64' || 'arm64' => 'aarch64',
      _ => a,
    };
  }

  /// 解析预检的 KEY=VALUE 输出（纯函数，供单测）。
  static ({String? home, String arch, String bin, String osId, String osVersion, String osPretty, String glibcVersion, String glibcRaw, String pid1, String svc}) parseWslProbeOutput(String raw) {
    final kv = <String, String>{};
    String? firstLine;
    for (final line in raw.split(RegExp(r'\r?\n'))) {
      final t = line.trim();
      if (t.isEmpty) continue;
      firstLine ??= t;
      final m = RegExp(r'^([A-Z][A-Z0-9_]*)=(.*)$').firstMatch(t);
      if (m != null) kv[m.group(1)!] = m.group(2)!.trim();
    }
    var glibcRaw = kv['GLIBC'] ?? '';
    if (glibcRaw.isEmpty) {
      for (final line in raw.split(RegExp(r'\r?\n'))) {
        final t = line.trim();
        if (t.startsWith('ldd ') || t.startsWith('musl libc')) {
          glibcRaw = t;
          break;
        }
      }
    }
    String unq(String s) => (s.length >= 2 && s.startsWith('"') && s.endsWith('"')) ? s.substring(1, s.length - 1) : s;
    final osId = unq(kv['OS_ID'] ?? kv['ID'] ?? '');
    final osVersion = unq(kv['OS_VERSION'] ?? kv['VERSION_ID'] ?? '');
    final osPretty = unq(kv['OS_PRETTY'] ?? kv['PRETTY_NAME'] ?? '');
    var glibcVersion = '';
    if (!glibcRaw.toLowerCase().contains('musl')) {
      final gm = RegExp(r'(\d+)\.(\d+)').firstMatch(glibcRaw);
      if (gm != null) glibcVersion = '${gm.group(1)}.${gm.group(2)}';
    }
    return (
      home: kv['HOME_DIR'] ?? firstLine,
      arch: normalizeWslArch(kv['ARCH'] ?? ''),
      bin: kv['BIN'] ?? '',
      osId: osId,
      osVersion: osVersion,
      osPretty: osPretty,
      glibcVersion: glibcVersion,
      glibcRaw: glibcRaw,
      pid1: kv['PID1'] ?? '',
      svc: (kv['SVC'] ?? '').toLowerCase(),
    );
  }

  /// 发行版是否不受支持：musl/Alpine、未知架构、glibc < 2.35。返回非空原因文案。
  static String wslUnsupportedReason({required String arch, required String osId, required String glibcRaw, required String glibcVersion}) {
    if (osId.trim().toLowerCase() == 'alpine' || glibcRaw.toLowerCase().contains('musl')) {
      return 'Alpine/musl 发行版暂不受支持，请改用 Ubuntu / Debian / Fedora 等 glibc 发行版。';
    }
    if (arch.isNotEmpty && arch != 'x86_64' && arch != 'aarch64') {
      return '不支持的处理器架构：$arch（仅支持 x86_64 与 aarch64）。';
    }
    final m = RegExp(r'^(\d+)\.(\d+)').firstMatch(glibcVersion);
    if (m != null) {
      final major = int.parse(m.group(1)!);
      final minor = int.parse(m.group(2)!);
      if (major < 2 || (major == 2 && minor < 35)) {
        return 'glibc 版本过低（$glibcVersion，需要 ≥2.35），请使用 Ubuntu 22.04 / Debian 12 或更新的发行版。';
      }
    }
    return '';
  }

  /// 廉价预检：一次往返确认二进制与家目录，并取回架构/发行版/glibc/systemd 状态，不建立 IPC 连接。
  /// 真正的探活权威在 connectWslStdio 的连接后握手（元数据帧核验实例身份/协议下限 + ping 探活），
  /// 预检通过不等于连到的守护实例可信，见 ZiIpcClient._verifyDaemonHandshake。
  static Future<({bool ready, String? daemonBin, String? home, String arch, String osLabel, String glibcVersion, bool systemdReady, String systemdService, String unsupportedReason})> probeWslDistro(String distro) async {
    const empty = (ready: false, daemonBin: null, home: null, arch: '', osLabel: '', glibcVersion: '', systemdReady: false, systemdService: '', unsupportedReason: '');
    if (!Platform.isWindows || distro.trim().isEmpty) return empty;
    try {
      final res = await Process.run(
        'wsl.exe',
        [
          '-d',
          distro,
          '--',
          'sh',
          '-c',
          'echo HOME_DIR=\$HOME; '
              'echo ARCH=\$(uname -m); '
              'cat /etc/os-release 2>/dev/null; '
              'ldd --version 2>/dev/null; '
              'echo PID1=\$(cat /proc/1/comm 2>/dev/null); '
              'systemctl --user is-enabled ziagent-daemon.service 2>/dev/null | sed "s/^/SVC=/"; '
              'if test -x \$HOME/.ziagent/bin/ziagent-daemon; then echo BIN=\$(readlink -f \$HOME/.ziagent/bin/ziagent-daemon); '
              'elif test -x \$HOME/.local/bin/ziagent-daemon; then echo BIN=\$(readlink -f \$HOME/.local/bin/ziagent-daemon); '
              'else echo BIN=\$(command -v ziagent-daemon 2>/dev/null); fi',
        ],
        stdoutEncoding: null,
        stderrEncoding: null,
      ).timeout(const Duration(seconds: 10));
      if (res.exitCode != 0) return empty;
      final p = parseWslProbeOutput(_decodeWslCliBytes((res.stdout as List<int>?) ?? const []));
      final osLabel = p.osPretty.isNotEmpty ? p.osPretty : [p.osId, p.osVersion].where((s) => s.isNotEmpty).join(' ');
      final bin = p.bin.isEmpty ? null : p.bin;
      return (
        ready: bin != null,
        daemonBin: bin,
        home: p.home,
        arch: p.arch,
        osLabel: osLabel,
        glibcVersion: p.glibcVersion,
        systemdReady: p.pid1 == 'systemd',
        systemdService: p.svc,
        unsupportedReason: wslUnsupportedReason(arch: p.arch, osId: p.osId, glibcRaw: p.glibcRaw, glibcVersion: p.glibcVersion),
      );
    } catch (_) {
      return empty;
    }
  }

  static Future<List<ZiBackendProfile>> discoverBackends({bool probeWslDaemons = true}) async {
    final out = <ZiBackendProfile>[
      ZiBackendProfile(
        id: 'local',
        kind: 'local',
        daemonReady: true,
        remoteHome: Platform.environment['USERPROFILE'] ?? Platform.environment['HOME'],
      ),
    ];
    if (!Platform.isWindows) return out;
    try {
      final res = await Process.run(
        'wsl.exe',
        ['-l', '-v'],
        environment: const {'WSL_UTF8': '1'},
        stdoutEncoding: null,
        stderrEncoding: null,
      ).timeout(const Duration(seconds: 3));
      if (res.exitCode != 0) return out;
      final text = _decodeWslCliBytes((res.stdout as List<int>?) ?? const []);
      final distros = <({String name, bool isDef, String state, int ver})>[];
      final lineRe = RegExp(r'^(\*?)\s*(.+?)\s{2,}(Running|Stopped|Installing|Converting)\s+(\d+)\s*$', caseSensitive: false);
      for (final rawLine in text.split(RegExp(r'\r?\n'))) {
        final line = rawLine.trim();
        if (line.isEmpty || line.toUpperCase().startsWith('NAME')) continue;
        final m = lineRe.firstMatch(line);
        if (m == null) continue;
        final name = m.group(2)!.trim();
        if (_isUtilityWslDistro(name)) continue;
        distros.add((
          name: name,
          isDef: m.group(1) == '*',
          state: m.group(3)!.trim(),
          ver: int.tryParse(m.group(4)!) ?? 2,
        ));
      }
      if (distros.isEmpty) return out;
      final probes = probeWslDaemons
          ? await Future.wait([for (final d in distros) probeWslDistro(d.name)])
          : [
              for (final _ in distros)
                (ready: false, daemonBin: null, home: null, arch: '', osLabel: '', glibcVersion: '', systemdReady: false, systemdService: '', unsupportedReason: '')
            ];
      for (var i = 0; i < distros.length; i++) {
        final d = distros[i];
        final pr = probes[i];
        out.add(ZiBackendProfile(
          id: 'wsl:${d.name}',
          kind: 'wsl',
          distro: d.name,
          isDefaultWsl: d.isDef,
          wslState: d.state,
          wslVersion: d.ver,
          daemonReady: pr.ready,
          daemonBin: pr.daemonBin,
          remoteHome: pr.home,
          arch: pr.arch,
          osLabel: pr.osLabel,
          glibcVersion: pr.glibcVersion,
          systemdReady: pr.systemdReady,
          systemdService: pr.systemdService,
          unsupportedReason: pr.unsupportedReason,
        ));
      }
    } catch (_) {}
    return out;
  }
}

class ZiIpcException implements Exception {
  ZiIpcException(this.message);
  final String message;
  @override
  String toString() => message;
}

/// 探活握手三态判定结果（见 ZiIpcClient.evaluateHandshakeMeta）：
/// matched = 元数据在场且实例/协议与期望一致；mismatched = 元数据在场但不一致（拒绝连接）；
/// missing = 无元数据（老守护）或身份未知（自定义目录守护），警告放行。
enum HandshakeMetaVerdict { matched, mismatched, missing }

class ZiIpcPatchEvent {
  ZiIpcPatchEvent({required this.sessionId, required this.patch});
  final String sessionId;
  final Map<Object?, Object?> patch;
}

class ZiTermRun {
  const ZiTermRun({required this.start, required this.fg, required this.bg, required this.attrs});
  final int start;
  final int fg;
  final int bg;
  final int attrs;

  factory ZiTermRun.fromMap(Map<Object?, Object?> m) => ZiTermRun(
        start: (m['start'] as num?)?.toInt() ?? 0,
        fg: (m['fg'] as num?)?.toInt() ?? 0,
        bg: (m['bg'] as num?)?.toInt() ?? 0,
        attrs: (m['attrs'] as num?)?.toInt() ?? 0,
      );
}

class ZiTermLine {
  const ZiTermLine({
    required this.text,
    this.wideCols = const [],
    this.runs = const [],
    this.wrapped = false,
  });

  final String text;
  final List<int> wideCols;
  final List<ZiTermRun> runs;
  final bool wrapped;

  factory ZiTermLine.fromMap(Map<Object?, Object?> m) => ZiTermLine(
        text: (m['text'] ?? '').toString(),
        wideCols: ((m['wide_cols'] as List?) ?? const []).map((x) => (x as num).toInt()).toList(),
        runs: ((m['runs'] as List?) ?? const []).whereType<Map>().map(ZiTermRun.fromMap).toList(),
        wrapped: m['wrapped'] == true,
      );
}

class ZiTermScreen {
  const ZiTermScreen({
    required this.cols,
    required this.rows,
    required this.cursorRow,
    required this.cursorCol,
    required this.cursorVisible,
    required this.cursorShape,
    this.cursorBlink,
    required this.altScreen,
    required this.appCursor,
    required this.appKeypad,
    required this.bracketedPaste,
    required this.focusEvents,
    required this.mouseMode,
    required this.mouseSgr,
    this.title = '',
    this.cwd = '',
    this.clipboard,
    this.bell = false,
    this.historyReset = false,
    this.appendedHistory = const [],
    required this.lines,
  });

  final int cols;
  final int rows;
  final int cursorRow;
  final int cursorCol;
  final bool cursorVisible;
  final String cursorShape;
  final bool? cursorBlink;
  final bool altScreen;
  final bool appCursor;
  final bool appKeypad;
  final bool bracketedPaste;
  final bool focusEvents;
  final String mouseMode;
  final bool mouseSgr;
  final String title;
  final String cwd;
  final String? clipboard;
  final bool bell;
  final bool historyReset;
  final List<ZiTermLine> appendedHistory;
  final List<ZiTermLine> lines;

  factory ZiTermScreen.fromMap(Map<Object?, Object?> m) => ZiTermScreen(
        cols: (m['cols'] as num?)?.toInt() ?? 96,
        rows: (m['rows'] as num?)?.toInt() ?? 28,
        cursorRow: (m['cursor_row'] as num?)?.toInt() ?? 0,
        cursorCol: (m['cursor_col'] as num?)?.toInt() ?? 0,
        cursorVisible: m['cursor_visible'] != false,
        cursorShape: (m['cursor_shape'] ?? 'block').toString(),
        cursorBlink: m['cursor_blink'] is bool ? m['cursor_blink'] as bool : null,
        altScreen: m['alt_screen'] == true,
        appCursor: m['app_cursor'] == true,
        appKeypad: m['app_keypad'] == true,
        bracketedPaste: m['bracketed_paste'] == true,
        focusEvents: m['focus_events'] == true,
        mouseMode: (m['mouse_mode'] ?? 'none').toString(),
        mouseSgr: m['mouse_sgr'] == true,
        title: (m['title'] ?? '').toString(),
        cwd: (m['cwd'] ?? '').toString(),
        clipboard: m['clipboard']?.toString(),
        bell: m['bell'] == true,
        historyReset: m['history_reset'] == true,
        appendedHistory: ((m['appended_history'] as List?) ?? const []).whereType<Map>().map(ZiTermLine.fromMap).toList(),
        lines: ((m['lines'] as List?) ?? const []).whereType<Map>().map(ZiTermLine.fromMap).toList(),
      );
}

class ZiIpcPtyEvent {
  ZiIpcPtyEvent({required this.ptyId, this.data, this.screen, this.exited = false, this.exitCode});
  final String ptyId;
  final Uint8List? data;
  final ZiTermScreen? screen;
  final bool exited;
  final int? exitCode;
}

class ZiModelCatalogChangedEvent {
  ZiModelCatalogChangedEvent({
    required this.defaultModel,
    required this.modelCatalog,
    required this.configuredProviders,
    required this.admin,
  });

  final String defaultModel;
  final List<ModelCatalogEntry> modelCatalog;
  final List<ProviderCatalogEntry> configuredProviders;
  final ModelAdminSnapshotView admin;
}

/// Rust `ziagent-daemon` 本地纯 `AF_UNIX` / UDS 或 `wsl.exe --stdio-bridge` 二进制连接客户端。
/// 基于 `RawSocket`（本机）或 `Process` 标准流隧道（WSL2）承载 `8B ZIMP + MessagePack` 请求多路复用与实时事件推送。
class ZiIpcClient {
  ZiIpcClient._(
    this._socket,
    this._bridgeProcess, {
    required this.transportName,
    this.backendId = 'local',
    this.wslDistro,
    this.remoteHome = '',
    this.remotePlatform = '',
  });

  static const int protocolVersion = 1;
  static const int _maxFrameBytes = 32 * 1024 * 1024;
  static const int _rxInitCap = 32 * 1024;
  static const int _isolateDecodeThreshold = 96 * 1024;
  static const List<int> _magic = [0x5A, 0x49, 0x4D, 0x50]; // "ZIMP"

  final RawSocket? _socket;
  final Process? _bridgeProcess;
  final String transportName;
  final String backendId;
  final String? wslDistro;
  String remoteHome;
  String remotePlatform;

  bool get isWslBackend => backendId.startsWith('wsl:') && (wslDistro?.isNotEmpty ?? false);

  static final RegExp _mntDriveRe = RegExp(r'^/mnt/[a-zA-Z](/|$)');

  /// 后端隔离过滤：会话历史是按后端归属的。WSL 守护进程会扫到同一块盘
  /// 上的 Windows 工作区（/mnt/<盘符>/…，如仓库 .ziagent/sessions 里由
  /// Windows 守护进程创建的会话），那些会话在 Windows 后端名下，不得混进
  /// WSL 后端的历史列表；本机后端同理不得混入 Linux 原生路径会话。
  /// 只过滤 saved 历史，open 是当前连接守护进程的内存态、天然不跨后端。
  SessionCatalog _scopedCatalog(SessionCatalog cat) => scopedCatalogForBackend(cat, backendId);

  /// 纯函数版后端隔离过滤（供单测直接验证）：WSL 后端只保留 Linux 原生
  /// 工作区会话，排除 /mnt/<盘符>/ 的 Windows 侧会话；本机后端反之。
  static bool savedEntryBelongsToBackend(SavedSessionEntry e, String backendId) {
    final probe = e.workspace.isNotEmpty ? e.workspace : e.sessionDir;
    if (probe.isEmpty) return true;
    if (backendId.startsWith('wsl:')) {
      return ZiBackendPath.isPosixAbs(probe) && !_mntDriveRe.hasMatch(probe);
    }
    return !ZiBackendPath.isPosixAbs(probe);
  }

  static SessionCatalog scopedCatalogForBackend(SessionCatalog cat, String backendId) {
    final saved = cat.saved.where((e) => savedEntryBelongsToBackend(e, backendId)).toList();
    if (saved.length == cat.saved.length) return cat;
    return cat.copyWith(saved: saved);
  }

  /// 探活握手三态判定（纯函数，供单测）：
  /// - meta 为 null（老守护未发元数据帧）：missing，警告放行，绝不硬失败；
  /// - meta 在场但协议版本低于下限、或下限高于本端协议：mismatched（拒绝）；
  /// - meta 在场、实例身份在场且与期望不等：mismatched（拒绝，防误连旧/错实例守护）；
  /// - meta 在场但实例身份为空（自定义 local 目录的守护，身份未知）或期望为空：missing（警告放行）；
  /// - 其余（身份一致）：matched。
  static HandshakeMetaVerdict evaluateHandshakeMeta({
    required Map<Object?, Object?>? meta,
    required String expectedInstance,
  }) {
    if (meta == null) return HandshakeMetaVerdict.missing;
    final proto = (meta['protocol_version'] as num?)?.toInt();
    if (proto != null && proto < protocolVersion) return HandshakeMetaVerdict.mismatched;
    final minProto = (meta['min_protocol_version'] as num?)?.toInt();
    if (minProto != null && protocolVersion < minProto) return HandshakeMetaVerdict.mismatched;
    final reported = (meta['instance_id'] ?? '').toString().trim();
    final expected = expectedInstance.trim();
    if (reported.isEmpty || expected.isEmpty) return HandshakeMetaVerdict.missing;
    return reported == expected ? HandshakeMetaVerdict.matched : HandshakeMetaVerdict.mismatched;
  }

  /// list_sessions 响应体解析（纯函数，供单测）：
  /// 新守护分页响应为 Json 体 {catalog, next_cursor}（body.data.*），旧守护/全量响应为 Catalog 体
  /// （body.catalog，无 next_cursor）；next_cursor 缺失或空串统一归一为 null（表示到底）。
  static ({Map<Object?, Object?> catalog, String? nextCursor}) parseListSessionsBody(
    Map<Object?, Object?> body,
  ) {
    String? normNext(Object? v) {
      final s = v?.toString().trim() ?? '';
      return s.isEmpty ? null : s;
    }

    final data = body['data'];
    if (data is Map && data['catalog'] is Map) {
      return (
        catalog: Map<Object?, Object?>.from(data['catalog'] as Map),
        nextCursor: normNext(data['next_cursor']),
      );
    }
    final cat = body['catalog'] is Map ? body['catalog'] as Map : const <dynamic, dynamic>{};
    return (catalog: Map<Object?, Object?>.from(cat), nextCursor: normNext(body['next_cursor']));
  }

  final _patches = StreamController<ZiIpcPatchEvent>.broadcast();
  final _catalogUpdates = StreamController<SessionCatalog>.broadcast();
  final _modelCatalogUpdates = StreamController<ZiModelCatalogChangedEvent>.broadcast();
  final _ptyEvents = StreamController<ZiIpcPtyEvent>.broadcast();
  final _groupEvents = StreamController<Map<Object?, Object?>>.broadcast();
  final _botEvents = StreamController<Map<Object?, Object?>>.broadcast();
  final _scheduleEvents = StreamController<Map<Object?, Object?>>.broadcast();
  final _gatewayEvents = StreamController<Map<Object?, Object?>>.broadcast();
  final _unexpectedDisconnects = StreamController<String>.broadcast();
  final _pendingRpc = <String, Completer<Map<Object?, Object?>>>{};
  // 在途只读请求合并表：同一目标（目录/打开/订阅）的并发重复调用复用同一未来，根治快速连点把请求洪泛到守护进程。
  final _inflightShared = <String, ({int? tailLimit, Future<Map<Object?, Object?>> op})>{};
  final _pendingPongs = <int, Completer<int>>{};
  Completer<Map<Object?, Object?>>? _helloCompleter;
  Uint8List _rxBuf = Uint8List(_rxInitCap);
  int _rxRead = 0;
  int _rxWrite = 0;
  // 插入有序：以本次请求的 Completer 为键，超时时可直接移除尚未写入的帧。
  final _txQueue = <Object, Uint8List>{};
  int _txQueuedBytes = 0;
  int _txOffset = 0;
  StreamSubscription<RawSocketEvent>? _sub;
  StreamSubscription<List<int>>? _procStdoutSub;
  StreamSubscription<String>? _procStderrSub;
  int _nextId = 1;
  bool _closed = false;
  bool _intentionalClose = false;
  Future<void>? _closeFuture;

  int daemonPid = 0;

  /// HelloAck 前收到的探活握手元数据帧（kind=daemon_hello_meta），老守护恒为 null。
  Map<Object?, Object?>? helloMeta;

  /// 最近一次 list_sessions 的 next_cursor（null = 已到底）；仅分页请求时由新守护下发。
  String? lastSessionsNextCursor;

  SessionCatalog? initialCatalog;
  String initialDefaultModel = '';
  List<ModelCatalogEntry> initialModelCatalog = const [];
  List<ProviderCatalogEntry> initialConfiguredProviders = const [];

  Stream<ZiIpcPatchEvent> get patches => _patches.stream;
  Stream<SessionCatalog> get catalogUpdates => _catalogUpdates.stream;
  Stream<ZiModelCatalogChangedEvent> get modelCatalogUpdates => _modelCatalogUpdates.stream;
  Stream<ZiIpcPtyEvent> get ptyEvents => _ptyEvents.stream;
  Stream<Map<Object?, Object?>> get groupEvents => _groupEvents.stream;
  Stream<Map<Object?, Object?>> get botEvents => _botEvents.stream;
  Stream<Map<Object?, Object?>> get scheduleEvents => _scheduleEvents.stream;
  Stream<Map<Object?, Object?>> get gatewayEvents => _gatewayEvents.stream;
  Stream<String> get unexpectedDisconnects => _unexpectedDisconnects.stream;
  bool get isClosed => _closed;

  /// 供纯内存单测注入自定义 `RawSocket`，零进程测试 ZIMP 帧分包、粘包与异常头截断。
  static ZiIpcClient attachSocketForTest(RawSocket socket) =>
      ZiIpcClient._(socket, null, transportName: 'af_unix').._startReadingSocket();

  static Future<ZiIpcClient> connect(DaemonDiscovery discovery) async {
    if (discovery.unixSocket.isEmpty) {
      throw ZiIpcException('daemon.json 缺少有效的 AF_UNIX 套接字路径');
    }
    final socket = await RawSocket.connect(
      InternetAddress(discovery.unixSocket, type: InternetAddressType.unix),
      0,
      timeout: const Duration(seconds: 5),
    );
    socket.writeEventsEnabled = false;

    final client = ZiIpcClient._(
      socket,
      null,
      transportName: 'af_unix',
      backendId: 'local',
      remoteHome: Platform.environment['USERPROFILE'] ?? Platform.environment['HOME'] ?? '',
      remotePlatform: Platform.operatingSystem,
    );
    client._startReadingSocket();
    late final Map<Object?, Object?> ack;
    try {
      ack = await client._handshake(discovery.token);
    } catch (_) {
      await client.close();
      rethrow;
    }
    client._applyHelloAck(ack);
    try {
      await client._verifyDaemonHandshake(expectedInstance: discovery.instanceId, ack: ack);
    } catch (_) {
      await client.close();
      rethrow;
    }
    DesktopLogger.info('ipc', 'Connected via af_unix (${discovery.unixSocket}) to daemon pid=${client.daemonPid}');
    return client;
  }

  static Future<ZiIpcClient> connectWslStdio({
    required String distro,
    String? daemonBin,
    String? workspace,
    String? instanceName,
  }) async {
    var resolvedBin = (daemonBin ?? '').trim();
    var probedHome = '';
    if (resolvedBin.isEmpty) {
      final probe = await DaemonDiscovery.probeWslDistro(distro);
      resolvedBin = probe.daemonBin ?? '';
      probedHome = probe.home ?? '';
    }
    if (resolvedBin.isEmpty) {
      throw ZiIpcException(
        'WSL ($distro) 中未找到 ziagent-daemon。请打开「设置 → 运行后端」点该发行版的「安装后端」一键部署，或在 WSL 内手动安装：scripts/install-linux-daemon.sh --install',
      );
    }
    final args = <String>[
      '-d',
      distro,
      '--',
      resolvedBin,
      '--stdio-bridge',
      if (workspace != null && workspace.trim().isNotEmpty && ZiBackendPath.isPosixAbs(workspace.trim())) ...[
        '--workspace',
        workspace.trim(),
      ],
      if (instanceName != null && instanceName.trim().isNotEmpty) ...['--instance', instanceName.trim()],
    ];
    DesktopLogger.info('ipc', 'Connecting via wsl.exe ${args.join(' ')}');
    final proc = await Process.start('wsl.exe', args);

    final bannerCompleter = Completer<({Map<String, dynamic> banner, Uint8List trailing})>();
    final bannerBytes = BytesBuilder(copy: false);
    final stderrBuf = StringBuffer();
    var bannerParsed = false;

    late ZiIpcClient client;
    late StreamSubscription<List<int>> stdoutSub;
    late StreamSubscription<String> stderrSub;

    stderrSub = proc.stderr.transform(utf8.decoder).listen((chunk) {
      if (stderrBuf.length < 2048) stderrBuf.write(chunk);
      final trimmed = chunk.trim();
      if (trimmed.isNotEmpty) DesktopLogger.warn('wsl-bridge-stderr', trimmed);
    });

    stdoutSub = proc.stdout.listen(
      (chunk) {
        if (chunk.isEmpty) return;
        final u8 = chunk is Uint8List ? chunk : Uint8List.fromList(chunk);
        if (!bannerParsed) {
          final nl = u8.indexOf(0x0A);
          if (nl < 0) {
            if (bannerBytes.length + u8.length > 64 * 1024) {
              if (!bannerCompleter.isCompleted) {
                bannerCompleter.completeError(ZiIpcException('WSL 桥接握手头过长'));
              }
              return;
            }
            bannerBytes.add(u8);
            return;
          }
          bannerParsed = true;
          if (nl > 0) bannerBytes.add(Uint8List.sublistView(u8, 0, nl));
          final trailing = nl + 1 < u8.length
              ? Uint8List.fromList(Uint8List.sublistView(u8, nl + 1))
              : Uint8List(0);
          try {
            final line = utf8.decode(bannerBytes.takeBytes()).trim();
            final decoded = jsonDecode(line);
            if (decoded is! Map<String, dynamic>) {
              throw FormatException('Invalid banner JSON');
            }
            if (!bannerCompleter.isCompleted) {
              bannerCompleter.complete((banner: decoded, trailing: trailing));
            }
          } catch (e) {
            if (!bannerCompleter.isCompleted) {
              bannerCompleter.completeError(ZiIpcException('解析 WSL 桥接握手头失败：$e'));
            }
          }
          return;
        }
        client._onRxBytes(u8);
      },
      onError: (Object err) {
        if (!bannerCompleter.isCompleted) {
          bannerCompleter.completeError(ZiIpcException('WSL 桥接通道读取错误：$err'));
        } else {
          DesktopLogger.error('ipc', 'WSL stdio read error', err);
          client._failAll('WSL IPC 通道读取错误：$err');
        }
      },
      onDone: () {
        if (!bannerCompleter.isCompleted) {
          final errDetail = stderrBuf.toString().trim();
          bannerCompleter.completeError(ZiIpcException(
            errDetail.isNotEmpty ? 'WSL 守护进程启动失败：$errDetail' : 'WSL 桥接通道提前关闭',
          ));
        } else {
          DesktopLogger.warn('ipc', 'WSL stdio bridge closed');
          client._failAll('WSL IPC 连接已关闭');
        }
      },
      cancelOnError: true,
    );

    unawaited(proc.exitCode.then((code) {
      if (!bannerCompleter.isCompleted) {
        final errDetail = stderrBuf.toString().trim();
        bannerCompleter.completeError(ZiIpcException(
          errDetail.isNotEmpty ? 'WSL 守护进程退出 ($code)：$errDetail' : 'WSL 桥接进程退出 ($code)',
        ));
      } else {
        client._failAll('WSL 桥接进程已退出 ($code)');
      }
    }));

    late final ({Map<String, dynamic> banner, Uint8List trailing}) info;
    try {
      info = await bannerCompleter.future.timeout(const Duration(seconds: 12));
    } catch (_) {
      await stdoutSub.cancel();
      await stderrSub.cancel();
      proc.kill();
      rethrow;
    }

    final token = (info.banner['token'] ?? '').toString();
    if (token.isEmpty) {
      await stdoutSub.cancel();
      await stderrSub.cancel();
      proc.kill();
      throw ZiIpcException('WSL 桥接返回空认证令牌');
    }
    final bannerProto = (info.banner['protocol_version'] as num?)?.toInt();
    if (bannerProto != null && bannerProto < protocolVersion) {
      await stdoutSub.cancel();
      await stderrSub.cancel();
      proc.kill();
      throw ZiIpcException('WSL 守护协议版本过低：$bannerProto < 下限 $protocolVersion，已拒绝连接');
    }
    final home = (info.banner['home'] ?? probedHome).toString();
    final platform = (info.banner['platform'] ?? 'linux').toString();

    client = ZiIpcClient._(
      null,
      proc,
      transportName: 'wsl_stdio',
      backendId: 'wsl:$distro',
      wslDistro: distro,
      remoteHome: home,
      remotePlatform: platform,
    );
    client._procStdoutSub = stdoutSub;
    client._procStderrSub = stderrSub;
    client.daemonPid = (info.banner['pid'] as num?)?.toInt() ?? 0;
    if (info.trailing.isNotEmpty) {
      client._onRxBytes(info.trailing);
    }

    late final Map<Object?, Object?> ack;
    try {
      // WSL 桥冷启动时守护进程先要扫目录再回 HelloAck，3 秒太紧（曾导致
      // 首次切换必然超时、断开态模型目录为空）；给桥接通道放宽到 15 秒。
      ack = await client._handshake(token, timeout: const Duration(seconds: 15));
    } catch (_) {
      await client.close();
      rethrow;
    }
    client._applyHelloAck(ack);
    // 探活握手验实例：未显式指定 instance 时桥连到的必是默认实例守护，期望恒为 'default'
    // （与服务端由 local_root 派生的实例身份同口径）；元数据缺失时在校验函数内警告放行。
    try {
      await client._verifyDaemonHandshake(
        expectedInstance: (instanceName != null && instanceName.trim().isNotEmpty)
            ? instanceName.trim()
            : 'default',
        ack: ack,
      );
    } catch (_) {
      await client.close();
      rethrow;
    }
    DesktopLogger.info(
      'ipc',
      'Connected via wsl_stdio (distro=$distro, home=$home) to daemon pid=${client.daemonPid}',
    );
    return client;
  }

  void _applyHelloAck(Map<Object?, Object?> ack) {
    final ackPid = (ack['daemon_pid'] as num?)?.toInt() ?? 0;
    if (ackPid > 0) daemonPid = ackPid;
    if (ack['catalog'] is Map) initialCatalog = _scopedCatalog(SessionCatalog.fromMap(ack['catalog'] as Map));
    initialDefaultModel = (ack['default_model'] ?? '').toString();
    initialModelCatalog = ((ack['model_catalog'] as List?) ?? const [])
        .whereType<Map>()
        .map(ModelCatalogEntry.fromMap)
        .toList();
    initialConfiguredProviders = ((ack['configured_providers'] as List?) ?? const [])
        .whereType<Map>()
        .map(ProviderCatalogEntry.fromMap)
        .toList();
  }

  /// 连接建立后的探活握手校验（合同 B）：核验 HelloAck 前元数据帧的实例身份与协议版本下限，
  /// 再发既有 ping 连通性命令探活（pong 由 _dispatchMessage 分发）。
  /// - 元数据在场且实例/协议不符：抛 ZiIpcException 拒绝连接（调用方负责 close），防误连旧/错实例守护；
  /// - 元数据缺失（老守护）或身份未知：仅警告并记录后放行——WSL 路径下守护可能尚未升级，
  ///   不因缺失字段硬失败；但探活 ping 失败仍判假活拒绝。
  Future<void> _verifyDaemonHandshake({
    required String expectedInstance,
    required Map<Object?, Object?> ack,
  }) async {
    final verdict = evaluateHandshakeMeta(meta: helloMeta, expectedInstance: expectedInstance);
    final ackProto = (ack['protocol_version'] as num?)?.toInt();
    final reportedInstance = (helloMeta?['instance_id'] ?? '').toString().trim();
    if (verdict == HandshakeMetaVerdict.mismatched ||
        (ackProto != null && ackProto < protocolVersion)) {
      throw ZiIpcException(
        '守护实例校验失败：期望实例「${expectedInstance.trim()}」，守护自报实例'
        '「${reportedInstance.isEmpty ? '缺失' : reportedInstance}」'
        '${ackProto != null ? '，ack 协议版本 $ackProto（下限 $protocolVersion）' : ''}；'
        '拒绝连接以防误连到旧守护，请确认该后端已启动期望的 daemon 实例后重试',
      );
    }
    if (verdict == HandshakeMetaVerdict.missing) {
      DesktopLogger.warn(
        'ipc',
        '守护握手元数据缺失或身份未知（旧守护/自定义 local 目录），警告放行：'
        'expected=${expectedInstance.trim()} reported=${reportedInstance.isEmpty ? '(空)' : reportedInstance}',
      );
    }
    try {
      await ping(DateTime.now().millisecondsSinceEpoch);
    } catch (e) {
      throw ZiIpcException('守护探活失败（ping 未在超时内得到 pong）：$e');
    }
  }

  void _onRxBytes(Uint8List chunk) {
    if (_closed || chunk.isEmpty) return;
    if (_rxRead == _rxWrite &&
        chunk.length >= 8 &&
        chunk[0] == _magic[0] &&
        chunk[1] == _magic[1] &&
        chunk[2] == _magic[2] &&
        chunk[3] == _magic[3]) {
      final len = ByteData.sublistView(chunk, 4, 8).getUint32(0, Endian.little);
      if (len > 0 && len <= _maxFrameBytes && chunk.length == 8 + len) {
        _handleWirePayload(Uint8List.sublistView(chunk, 8, 8 + len), len);
        return;
      }
    }
    _appendRx(chunk);
    if (!_closed) _drainFrames();
  }

  void _startReadingSocket() {
    final sock = _socket;
    if (sock == null) return;
    _sub = sock.listen(
      (event) {
        switch (event) {
          case RawSocketEvent.read:
            final chunk = sock.read();
            if (chunk != null && chunk.isNotEmpty) {
              _onRxBytes(chunk);
            }
          case RawSocketEvent.write:
            _flushTx();
          case RawSocketEvent.readClosed:
          case RawSocketEvent.closed:
            DesktopLogger.warn('ipc', 'Socket closed by daemon ($event)');
            _failAll('IPC 连接已关闭');
        }
      },
      onError: (Object err) {
        DesktopLogger.error('ipc', 'Socket read error', err);
        _failAll('IPC 通道读取错误：$err');
      },
      onDone: () {
        DesktopLogger.warn('ipc', 'Socket stream closed');
        _failAll('IPC 连接已关闭');
      },
      cancelOnError: true,
    );
  }

  void _appendRx(Uint8List chunk) {
    final need = chunk.length;
    if (_rxBuf.length - _rxWrite < need) {
      if (_rxRead > 0) {
        final rem = _rxWrite - _rxRead;
        if (rem > 0) _rxBuf.setRange(0, rem, _rxBuf, _rxRead);
        _rxRead = 0;
        _rxWrite = rem;
      }
      if (_rxBuf.length - _rxWrite < need) {
        var cap = _rxBuf.length;
        final requiredCap = _rxWrite + need;
        while (cap < requiredCap) {
          cap <<= 1;
        }
        final next = Uint8List(cap);
        if (_rxWrite > 0) next.setRange(0, _rxWrite, _rxBuf, 0);
        _rxBuf = next;
      }
    }
    _rxBuf.setRange(_rxWrite, _rxWrite + need, chunk);
    _rxWrite += need;
  }

  void _drainFrames() {
    final bd = ByteData.sublistView(_rxBuf);
    while (!_closed && _rxWrite - _rxRead >= 8) {
      if (_rxBuf[_rxRead] != _magic[0] ||
          _rxBuf[_rxRead + 1] != _magic[1] ||
          _rxBuf[_rxRead + 2] != _magic[2] ||
          _rxBuf[_rxRead + 3] != _magic[3]) {
        _failAll('收到非法 ZIMP 帧头');
        return;
      }
      final len = bd.getUint32(_rxRead + 4, Endian.little);
      if (len == 0 || len > _maxFrameBytes) {
        _failAll('收到非法 ZIMP 帧长度：$len');
        return;
      }
      if (_rxWrite - _rxRead < 8 + len) break;
      final payloadView = Uint8List.sublistView(_rxBuf, _rxRead + 8, _rxRead + 8 + len);
      _rxRead += 8 + len;
      _handleWirePayload(payloadView, len);
    }
    if (_rxRead == _rxWrite) {
      _rxRead = 0;
      _rxWrite = 0;
      if (_rxBuf.length > 262144) _rxBuf = Uint8List(_rxInitCap);
    } else if (_rxRead >= _rxBuf.length ~/ 2) {
      final rem = _rxWrite - _rxRead;
      _rxBuf.setRange(0, rem, _rxBuf, _rxRead);
      _rxRead = 0;
      _rxWrite = rem;
    }
  }

  void _flushTx() {
    if (_closed) return;
    final sock = _socket;
    if (sock == null) return;
    try {
      while (_txQueue.isNotEmpty) {
        final waiter = _txQueue.keys.first;
        final head = _txQueue[waiter]!;
        final written = sock.write(head, _txOffset, head.length - _txOffset);
        if (written <= 0) {
          sock.writeEventsEnabled = true;
          return;
        }
        _txOffset += written;
        if (_txOffset >= head.length) {
          _txQueue.remove(waiter);
          _txQueuedBytes -= head.length;
          _txOffset = 0;
        }
      }
      sock.writeEventsEnabled = false;
    } catch (e) {
      DesktopLogger.error('ipc', 'Socket write error', e);
      _failAll('IPC 通道写入错误：$e');
    }
  }

  Future<void> _decodeChain = Future<void>.value();
  int _pendingAsyncDecodes = 0;
  final _PersistentMsgpackDecoder _msgpackDecoder = _PersistentMsgpackDecoder();

  void _handleWirePayload(Uint8List payloadView, int len) {
    if (len >= _isolateDecodeThreshold) {
      _decodeLargeFrameAsync(payloadView);
      return;
    }
    final decoded = mp.deserialize(payloadView);
    if (_pendingAsyncDecodes > 0) {
      _decodeChain = _decodeChain.then((_) {
        if (!_closed) _dispatchMessage(decoded);
      });
    } else {
      _dispatchMessage(decoded);
    }
  }

  void _decodeLargeFrameAsync(Uint8List payloadView) {
    final copy = Uint8List.fromList(payloadView);
    _pendingAsyncDecodes++;
    _decodeChain = _decodeChain.then((_) async {
      try {
        if (_closed) return;
        final decoded = await _msgpackDecoder.decode(copy);
        if (!_closed) _dispatchMessage(decoded);
      } catch (e, st) {
        if (!_closed) DesktopLogger.warn('ipc', 'Isolate decode error: $e\n$st');
      } finally {
        _pendingAsyncDecodes--;
      }
    });
  }

  void _dispatchMessage(dynamic decoded) {
    if (decoded is! Map) return;
    switch (decoded['type']?.toString()) {
      case 'hello_ack':
        _helloCompleter?.complete(decoded);
        _helloCompleter = null;
      case 'pong':
        final ts = (decoded['ts_ms'] as num?)?.toInt() ?? 0;
        _pendingPongs.remove(ts)?.complete(ts);
      case 'response':
        final id = decoded['id']?.toString();
        if (id == '__daemon_hello_meta__') {
          // 服务端在 HelloAck 之前先发的探活握手元数据帧（借既有 Response+Json 体以魔数 id 承载，
          // 见服务端 ipc/mod.rs 的 HELLO_META_RPC_ID）：同连接帧序保证它先于 ack 存入 helloMeta。
          final body = decoded['body'];
          final data = body is Map ? body['data'] : null;
          if (data is Map && data['kind'] == 'daemon_hello_meta') {
            helloMeta = Map<Object?, Object?>.from(data);
          }
        } else if (id != null) {
          _pendingRpc.remove(id)?.complete(decoded);
        }
      case 'patch':
        final sid = decoded['session_id']?.toString() ?? '', patch = decoded['patch'];
        if (sid.isNotEmpty && patch is Map) {
          _patches.add(ZiIpcPatchEvent(sessionId: sid, patch: decoded['stable_history'] == true
              ? {...patch, 'stable_history': true} : patch));
        }
      case 'catalog_changed':
        if (decoded['catalog'] is Map) _catalogUpdates.add(_scopedCatalog(SessionCatalog.fromMap(decoded['catalog'] as Map)));
      case 'model_catalog_changed':
        final adminMap = decoded['admin'] is Map ? (decoded['admin'] as Map) : const <Object?, Object?>{};
        _modelCatalogUpdates.add(ZiModelCatalogChangedEvent(
          defaultModel: (decoded['default_model'] ?? '').toString(),
          modelCatalog: ((decoded['model_catalog'] as List?) ?? const [])
              .whereType<Map>()
              .map(ModelCatalogEntry.fromMap)
              .toList(),
          configuredProviders: ((decoded['configured_providers'] as List?) ?? const [])
              .whereType<Map>()
              .map(ProviderCatalogEntry.fromMap)
              .toList(),
          admin: ModelAdminSnapshotView.fromMap(adminMap),
        ));
      case 'group_event':
        if (decoded['event'] is Map) _groupEvents.add(decoded['event'] as Map);
      case 'bot_event':
        if (decoded['event'] is Map) _botEvents.add(decoded['event'] as Map);
      case 'schedule_event':
        if (decoded['event'] is Map) _scheduleEvents.add(decoded['event'] as Map);
      case 'gateway_event':
        if (decoded['snapshot'] is Map) _gatewayEvents.add(decoded['snapshot'] as Map);
      case 'pty_output':
        final pid = decoded['pty_id']?.toString() ?? '', raw = decoded['data'];
        if (pid.isNotEmpty) {
          final bytes = raw is Uint8List ? raw : (raw is List ? Uint8List.fromList(raw.cast<int>()) : Uint8List(0));
          _ptyEvents.add(ZiIpcPtyEvent(ptyId: pid, data: bytes));
        }
      case 'pty_screen':
        final pid = decoded['pty_id']?.toString() ?? '', rawScreen = decoded['screen'];
        if (pid.isNotEmpty && rawScreen is Map) {
          _ptyEvents.add(ZiIpcPtyEvent(ptyId: pid, screen: ZiTermScreen.fromMap(rawScreen)));
        }
      case 'pty_exit':
        final pid = decoded['pty_id']?.toString() ?? '';
        if (pid.isNotEmpty) _ptyEvents.add(ZiIpcPtyEvent(ptyId: pid, exited: true, exitCode: (decoded['code'] as num?)?.toInt()));
      case 'error':
        final msg = (decoded['message'] ?? 'IPC 错误').toString();
        if (_helloCompleter != null) {
          _helloCompleter!.completeError(ZiIpcException(msg));
          _helloCompleter = null;
        } else {
          DesktopLogger.warn('ipc', 'Daemon error push: $msg');
        }
    }
  }

  void _discardUnsent(Object waiter) {
    // 已写过帧头或部分载荷就必须写完，不能破坏下一帧边界。
    if (_txOffset != 0 && identical(_txQueue.keys.first, waiter)) return;
    _txQueuedBytes -= _txQueue.remove(waiter)?.length ?? 0;
  }

  void _sendFrame(Map<String, Object?> payload, Object waiter) {
    if (_closed) throw ZiIpcException('IPC 客户端已关闭');
    if (_txQueue.length >= 256) throw ZiIpcException('IPC 发送队列已满');
    final body = mp.serialize(payload);
    if (body.length > _maxFrameBytes) throw ZiIpcException('IPC 请求超出单帧上限');
    if (_txQueuedBytes + body.length > _maxFrameBytes) throw ZiIpcException('IPC 发送队列已满');
    final frame = Uint8List(8 + body.length)..setRange(0, 4, _magic);
    ByteData.sublistView(frame, 4, 8).setUint32(0, body.length, Endian.little);
    frame.setRange(8, frame.length, body);
    final proc = _bridgeProcess;
    if (proc != null) {
      try {
        proc.stdin.add(frame);
      } catch (e) {
        DesktopLogger.error('ipc', 'WSL stdio write error', e);
        _failAll('WSL IPC 通道写入错误：$e');
      }
      return;
    }
    final sock = _socket!;
    try {
      if (_txQueue.isEmpty) {
        final written = sock.write(frame);
        if (written >= frame.length) return;
        _txOffset = written > 0 ? written : 0;
      }
      _txQueue[waiter] = frame;
      _txQueuedBytes += frame.length;
      sock.writeEventsEnabled = true;
    } catch (e) {
      // 调用方仍会 await waiter；重复抛出会让 completeError 无人接收。
      DesktopLogger.error('ipc', 'Socket write error', e);
      _failAll('IPC 通道写入错误：$e');
    }
  }

  // 本地冷启动握手要等后端先扫完会话目录再回 HelloAck（WSL 桥已放宽到 15 秒同理），默认 8 秒防慢目录误杀首连。
  Future<Map<Object?, Object?>> _handshake(String token, {Duration timeout = const Duration(seconds: 8)}) {
    final c = Completer<Map<Object?, Object?>>();
    _helloCompleter = c;
    _sendFrame({'type': 'hello', 'protocol_version': protocolVersion, 'token': token, 'client_name': 'ziagent-desktop'}, c);
    return c.future.timeout(timeout);
  }

  Future<Map<Object?, Object?>> _rpc(Map<String, Object?> req, {Duration timeout = const Duration(seconds: 25)}) async {
    final id = 'rpc_${_nextId++}';
    final c = Completer<Map<Object?, Object?>>();
    _pendingRpc[id] = c;
    req['id'] = id;
    try {
      _sendFrame(req, c);
      final resp = await c.future.timeout(timeout);
      if (resp['ok'] != true) {
        final err = (resp['error'] ?? '请求失败').toString();
        DesktopLogger.warn('ipc', 'RPC ${req['type']} failed: $err');
        throw ZiIpcException(err);
      }
      return (resp['body'] as Map?) ?? const {};
    } finally {
      // 超时/发送抛错时按身份摘表项，防等待表随超时次数无界增长；响应已由分发处摘除时为 no-op，
      // 身份校验防误删同 id 的后续请求（id 单调递增下实际不会复用，仍守约）。
      if (identical(_pendingRpc[id], c)) {
        _pendingRpc.remove(id);
        _discardUnsent(c);
      }
    }
  }

  /// 只读/打开类请求的在途合并：键相同且尚未完成时直接复用，不再重复发往守护进程。
  Future<Map<Object?, Object?>> _rpcShared(String key, Map<String, Object?> req, {Duration timeout = const Duration(seconds: 25)}) {
    final existing = _inflightShared[key];
    final tailLimit = req['tail_limit'] as int?;
    if (existing != null && existing.tailLimit == tailLimit) return existing.op;
    late final Future<Map<Object?, Object?>> op;
    op = _rpc(req, timeout: timeout).whenComplete(() {
      if (identical(_inflightShared[key]?.op, op)) _inflightShared.remove(key);
    });
    _inflightShared[key] = (tailLimit: tailLimit, op: op);
    return op;
  }

  Future<void> ping(int ts) async {
    final c = Completer<int>();
    _pendingPongs[ts] = c;
    try {
      _sendFrame({'type': 'ping', 'ts_ms': ts}, c);
      await c.future.timeout(const Duration(seconds: 2));
    } finally {
      if (identical(_pendingPongs[ts], c)) _pendingPongs.remove(ts);
      _discardUnsent(c);
    }
  }

  /// 会话目录列表：`after`/`limit` 为可选游标分页参数透传（不传 = 旧全量行为，现有 UI 调用方不变）；
  /// 分页请求的 next_cursor 写入 [lastSessionsNextCursor]（null = 已到底）。
  /// 老守护不识别 after/limit 未知键、直接返回全量 Catalog 体，此时 nextCursor 为 null。
  Future<SessionCatalog> listSessions({String? workspace, String? after, int? limit}) async {
    final body = await _rpcShared('list:${workspace ?? ''}|${after ?? ''}|${limit ?? ''}', {
      'type': 'list_sessions',
      'workspace': ?workspace,
      if (after != null && after.isNotEmpty) 'after': after,
      'limit': ?limit,
    }, timeout: const Duration(seconds: 15));
    final parsed = parseListSessionsBody(body);
    lastSessionsNextCursor = parsed.nextCursor;
    return _scopedCatalog(SessionCatalog.fromMap(parsed.catalog));
  }

  Future<SessionSummary> openSession({String? workspace, String? name, String? resume, String? sessionDir, bool visualComponents = false}) async {
    // 冷恢复大会话（整段日志重放）在守护进程侧可能超过默认 25 秒：打开类给足窗口，且同目标并发打开合并。
    final body = await _rpcShared('open:${workspace ?? ''}|${name ?? ''}|${resume ?? ''}|${sessionDir ?? ''}|$visualComponents', {
      'type': 'open_session',
      'params': {
        'workspace': ?workspace,
        'name': ?name,
        'resume': ?resume,
        'session_dir': ?sessionDir,
        'client': {'kind': 'desktop', 'interactive': true, 'supports_images': true, 'sidebar_preview': true, 'visual_components': visualComponents},
      },
    }, timeout: const Duration(seconds: 45));
    return SessionSummary.fromMap((body['summary'] as Map?) ?? const {});
  }

  Future<SessionSummary> forkSession({
    String? sessionId,
    String? workspace,
    String? name,
    String? sessionDir,
    String? title,
    bool visualComponents = false,
  }) async {
    final body = await _rpc({
      'type': 'fork_session',
      'params': {
        ...ziSessionRefBody(sessionId: sessionId, workspace: workspace, name: name, sessionDir: sessionDir, title: title),
        'client': {'kind': 'desktop', 'interactive': true, 'supports_images': true, 'sidebar_preview': true, 'visual_components': visualComponents},
      },
    });
    return SessionSummary.fromMap((body['summary'] as Map?) ?? const {});
  }

  Future<void> subscribe(String sessionId, {int? tailLimit = 60, Duration timeout = const Duration(seconds: 12)}) async {
    // 一个会话只有一条推送流。切换窗口后再切回也必须重新订阅，不能复用旧 ACK。
    await _rpcShared('sub:$sessionId', {
      'type': 'subscribe',
      'session_id': sessionId,
      if (tailLimit != null && tailLimit > 0) 'tail_limit': tailLimit,
    }, timeout: timeout);
  }

  Future<({int itemsOffset, int totalItems, List<DisplayItem> items})> loadHistoryBefore(
    String sessionId, {
    required int beforeIndex,
    int limit = 60,
  }) async {
    final body = await _rpc({
      'type': 'load_history_before',
      'session_id': sessionId,
      'before_index': beforeIndex,
      'limit': limit,
    });
    final raw = (body['items'] as List?) ?? const [];
    return (
      itemsOffset: (body['items_offset'] as num?)?.toInt() ?? 0,
      totalItems: (body['total_items'] as num?)?.toInt() ?? 0,
      items: [for (final el in raw) if (el is Map) DisplayItem.fromMap(el)],
    );
  }

  Future<void> preconnect({String? sessionId, String? modelReference}) async {
    await _rpc({
      'type': 'preconnect',
      if (sessionId != null && sessionId.isNotEmpty) 'session_id': sessionId,
      if (modelReference != null && modelReference.isNotEmpty) 'model_reference': modelReference,
    });
  }
  Future<void> unsubscribe(String sessionId) async {
    _inflightShared.remove('sub:$sessionId');
    await _rpc({'type': 'unsubscribe', 'session_id': sessionId});
  }
  Future<void> closeSession(String sessionId) async {
    _inflightShared.remove('sub:$sessionId');
    await _rpc({'type': 'close_session', 'session_id': sessionId});
  }
  Future<void> shutdownDaemon() async {
    await _rpc({'type': 'shutdown_daemon'});
  }
  Future<void> deleteSession(String sessionId) async {
    _inflightShared.remove('sub:$sessionId');
    await _rpcData({'type': 'delete_session', 'session_id': sessionId});
  }
  Future<void> deleteSavedSession({String? workspace, String? name, String? sessionDir}) async {
    await _rpcData({
      'type': 'delete_saved_session',
      if (workspace != null && workspace.isNotEmpty) 'workspace': workspace,
      if (name != null && name.isNotEmpty) 'name': name,
      if (sessionDir != null && sessionDir.isNotEmpty) 'session_dir': sessionDir,
    });
  }

  // 外层 RPC 关联号（rpc_<n>）只用于请求/响应配对，与命令意图 ID 无关：
  // 变更类命令默认 request_id 改用 Random.secure 生成的随机 128 位 hex，
  // 同一次 sendCommand 调用内生成一次并固定，不再借用 _nextId 计数器。
  String _newCommandRequestId() {
    final rng = Random.secure();
    final buf = StringBuffer();
    for (var i = 0; i < 16; i++) {
      buf.write(rng.nextInt(256).toRadixString(16).padLeft(2, '0'));
    }
    return buf.toString();
  }

  Future<Map<Object?, Object?>> sendCommand(String sessionId, Map<String, Object?> command, {String? requestId}) {
    final effectiveRequestId = requestId ?? _newCommandRequestId();
    return _rpc({'type': 'command', 'session_id': sessionId, 'request': {'request_id': effectiveRequestId, 'command': command}});
  }

  Future<Uint8List> readArtifact(String sessionId, ArtifactRef ref) async {
    final data = (await _rpc({'type': 'read_artifact', 'session_id': sessionId, 'reference': ref.toMap()}))['data'];
    if (data is Uint8List) return data;
    if (data is List) return Uint8List.fromList(data.cast<int>());
    return Uint8List(0);
  }

  Future<Map<Object?, Object?>> _rpcData(Map<String, Object?> req) async => ((await _rpc(req))['data'] as Map?) ?? const {};

  Future<Map<Object?, Object?>> gatewayStatus() => _rpcData({'type': 'gateway_status'});
  Future<Map<Object?, Object?>> gatewayConnect({
    required String platform,
    required String mode,
    required Map<String, String> fields,
    bool qrLogin = false,
  }) =>
      _rpcData({
        'type': 'gateway_connect',
        'platform': platform,
        'config': {'mode': mode, 'fields': fields, if (qrLogin) 'qr_login': true},
      });
  Future<Map<Object?, Object?>> gatewayDisconnect(String platform, {bool onlyIfPairing = false}) =>
      _rpcData({
        'type': 'gateway_disconnect',
        'platform': platform,
        if (onlyIfPairing) 'only_if_pairing': true,
      });

  Future<Map<Object?, Object?>> mobilePairStart({String? mode, String? endpoint}) => _rpcData({
        'type': 'mobile_pair_start',
        'mode': ?mode,
        if (endpoint != null && endpoint.isNotEmpty) 'endpoint': endpoint,
      });

  Future<void> mobilePairCancel() async {
    await _rpc({'type': 'mobile_pair_cancel'});
  }
  Future<bool> mobileDeviceRevoke(String deviceId) async => (await _rpcData({'type': 'mobile_device_revoke', 'device_id': deviceId}))['revoked'] == true;

  Future<Map<Object?, Object?>> peerMeshList() => _rpcData({'type': 'peer_mesh_list'});

  Future<Map<Object?, Object?>> peerMeshPair(String qrPayload) => _rpcData({
        'type': 'peer_mesh_pair',
        'qr_payload': qrPayload,
      });

  Future<bool> peerMeshRemove(String peer) async =>
      (await _rpcData({'type': 'peer_mesh_remove', 'peer': peer}))['removed'] == true;

  Future<Map<Object?, Object?>> peerMeshSyncPersonal(String peer) =>
      _rpcData({'type': 'peer_mesh_sync_personal', 'peer': peer});

  Future<SessionCatalog> peerMeshRemoteSessions(String peer) async =>
      SessionCatalog.fromMap(await _rpcData({'type': 'peer_mesh_remote_sessions', 'peer': peer}));

  Future<Map<Object?, Object?>> peerMeshRemoteCommand({
    required String peer,
    String? sessionId,
    String? workspace,
    required String message,
  }) =>
      _rpcData({
        'type': 'peer_mesh_remote_command',
        'peer': peer,
        if (sessionId != null && sessionId.isNotEmpty) 'session_id': sessionId,
        if (workspace != null && workspace.isNotEmpty) 'workspace': workspace,
        'message': message,
      });

  Future<({String ptyId, String shell})> ptyOpen({String? cwd, int cols = 96, int rows = 28, String? shell, String? key, bool forceNew = false}) async {
    final data = await _rpcData({'type': 'pty_open', if (cwd != null && cwd.isNotEmpty) 'cwd': cwd, 'cols': cols, 'rows': rows, if (shell != null && shell.isNotEmpty) 'shell': shell, if (key != null && key.isNotEmpty) 'key': key, if (forceNew) 'force_new': true});
    return (ptyId: (data['pty_id'] ?? '').toString(), shell: (data['shell'] ?? 'Shell').toString());
  }

  Future<void> ptyWrite(String ptyId, Uint8List data) async {
    await _rpc({'type': 'pty_write', 'pty_id': ptyId, 'data': data});
  }
  Future<void> ptyResize(String ptyId, int cols, int rows) async {
    await _rpc({'type': 'pty_resize', 'pty_id': ptyId, 'cols': cols, 'rows': rows});
  }
  Future<void> ptyClose(String ptyId) async {
    await _rpc({'type': 'pty_close', 'pty_id': ptyId});
  }

  Future<({String baseUrl, String root})> previewServeStart(String root) async {
    final data = await _rpcData({'type': 'preview_serve_start', 'root': root});
    return (baseUrl: (data['base_url'] ?? '').toString(), root: (data['root'] ?? root).toString());
  }

  Future<void> previewServeStop([String? root]) async {
    await _rpc({'type': 'preview_serve_stop', if (root != null && root.isNotEmpty) 'root': root});
  }

  Future<({String format, String text})> readDocumentPreview(String path) async {
    final data = await _rpcData({'type': 'read_document_preview', 'path': path});
    return (format: (data['format'] ?? '').toString(), text: (data['text'] ?? '').toString());
  }

  Future<List<({String title, int level, int page})>> readPdfOutline(String path) async {
    final data = await _rpcData({'type': 'read_pdf_outline', 'path': path});
    final list = data['items'];
    if (list is! List) return const [];
    return [
      for (final el in list)
        if (el is Map)
          (
            title: (el['title'] ?? '').toString(),
            level: (el['level'] as num?)?.toInt() ?? 0,
            page: (el['page'] as num?)?.toInt() ?? 0,
          ),
    ];
  }

  Future<Map<Object?, Object?>> readTablePreview(
    String path, {
    int? sheet,
    int? rowOffset,
    int? rowLimit,
  }) =>
      _rpcData({
        'type': 'read_table_preview',
        'path': path,
        'sheet': ?sheet,
        'row_offset': ?rowOffset,
        'row_limit': ?rowLimit,
      });

  Future<({int totalBytes, int offset, Uint8List bytes})> readFileChunk(
    String path, {
    int offset = 0,
    int length = 65536,
  }) async {
    final data = await _rpcData({
      'type': 'read_file_chunk',
      'path': path,
      'offset': offset,
      'length': length,
    });
    final b64 = (data['base64'] ?? '').toString();
    return (
      totalBytes: (data['total_bytes'] as num?)?.toInt() ?? 0,
      offset: (data['offset'] as num?)?.toInt() ?? offset,
      bytes: b64.isEmpty ? Uint8List(0) : base64Decode(b64),
    );
  }

  Future<({bool exists, bool isFile, bool isDir, int sizeBytes, int? modifiedMs})> statPath(String path) async {
    final data = await _rpcData({'type': 'stat_path', 'path': path});
    return (
      exists: data['exists'] == true,
      isFile: data['is_file'] == true,
      isDir: data['is_dir'] == true,
      sizeBytes: (data['size_bytes'] as num?)?.toInt() ?? 0,
      modifiedMs: (data['modified_ms'] as num?)?.toInt(),
    );
  }

  Future<({bool conflict, int? modifiedMs})> writeTextFile(
    String path,
    String content, {
    int? expectedModifiedMs,
    bool force = false,
  }) async {
    final data = await _rpcData({
      'type': 'write_text_file',
      'path': path,
      'content': content,
      'expected_modified_ms': ?expectedModifiedMs,
      'force': force,
    });
    return (
      conflict: data['conflict'] == true,
      modifiedMs: (data['modified_ms'] as num?)?.toInt(),
    );
  }

  Future<({bool exists, bool hasGit, bool hasAgentsMd, int savedSessions, List<String> stacks})> probeWorkspace(
    String path,
  ) async {
    final data = await _rpcData({'type': 'probe_workspace', 'path': path});
    return (
      exists: data['exists'] == true,
      hasGit: data['has_git'] == true,
      hasAgentsMd: data['has_agents_md'] == true,
      savedSessions: (data['saved_sessions'] as num?)?.toInt() ?? 0,
      stacks: [for (final s in (data['stacks'] as List?) ?? const []) s.toString()],
    );
  }

  Future<({String workspace, String name, bool custom})> createOrOpenProject({
    required String path,
    bool createNew = false,
    bool initGit = false,
    bool createAgentsMd = false,
  }) async {
    final data = await _rpcData({
      'type': 'create_or_open_project',
      'path': path,
      'create_new': createNew,
      'init_git': initGit,
      'create_agents_md': createAgentsMd,
    });
    return (
      workspace: (data['workspace'] ?? path).toString(),
      name: (data['name'] ?? '').toString(),
      custom: data['custom'] != false,
    );
  }

  Future<({String path, String? parent, List<ZiRemoteDirEntry> entries})> listDirectory([String? path]) async {
    final data = await _rpcData({
      'type': 'list_directory',
      if (path != null && path.trim().isNotEmpty) 'path': path.trim(),
    });
    return (
      path: (data['path'] ?? '').toString(),
      parent: data['parent']?.toString(),
      entries: [
        for (final e in (data['entries'] as List?) ?? const [])
          if (e is Map) ZiRemoteDirEntry.fromMap(e),
      ],
    );
  }

  Future<List<T>> _rpcList<T>(Map<String, Object?> req, String key, T Function(Map<Object?, Object?>) fromMap) async =>
      ((await _rpcData(req))[key] as List? ?? const []).whereType<Map>().map(fromMap).toList();

  Future<ModelAdminSnapshotView> _rpcAdminSnap(Map<String, Object?> req) async =>
      ModelAdminSnapshotView.fromMap(((await _rpcData(req))['snapshot'] as Map?) ?? const {});

  Future<List<BotSummaryView>> listBots({String? scope}) => _rpcList({'type': 'list_bots', 'scope': ?scope}, 'bots', BotSummaryView.fromMap);

  Future<BotSummaryView> upsertBot(BotSummaryView bot) async {
    final data = await _rpcData({'type': 'upsert_bot', 'bot': bot.toUpsertMap()});
    return BotSummaryView.fromMap((data['bot'] as Map?) ?? const {});
  }

  Future<bool> deleteBot({required String scope, required String name}) async =>
      (await _rpcData({'type': 'delete_bot', 'scope': scope, 'name': name}))['deleted'] == true;

  Future<BotGlobalSettingsView> getBotSettings() async => BotGlobalSettingsView.fromMap(await _rpcData({'type': 'get_bot_settings'}));

  Future<BotGlobalSettingsView> updateBotSettings({String? defaultWorkspace, int? defaultGroupRoundLimit, bool? isolateGroupWorktrees}) async =>
      BotGlobalSettingsView.fromMap(await _rpcData({
        'type': 'update_bot_settings',
        'settings': {'default_workspace': ?defaultWorkspace, 'default_group_round_limit': ?defaultGroupRoundLimit, 'isolate_group_worktrees': ?isolateGroupWorktrees},
      }));

  Future<({SessionSummary summary, BotSummaryView bot})> openBotSession({required String scope, required String name, bool newTopic = false, String? topic}) async {
    final data = await _rpcData({'type': 'open_bot_session', 'scope': scope, 'name': name, 'new_topic': newTopic, 'topic': ?topic});
    return (summary: SessionSummary.fromMap((data['summary'] as Map?) ?? const {}), bot: BotSummaryView.fromMap((data['bot'] as Map?) ?? const {}));
  }

  Future<List<BotSessionEntryView>> listBotSessions({required String scope, required String name, bool includeArchived = true}) =>
      _rpcList({'type': 'list_bot_sessions', 'scope': scope, 'name': name, 'include_archived': includeArchived}, 'sessions', BotSessionEntryView.fromMap);

  Future<List<BotSessionEntryView>> renameBotSession({required String scope, required String name, required String topic, required String title}) =>
      _rpcList({'type': 'rename_bot_session', 'scope': scope, 'name': name, 'topic': topic, 'title': title}, 'sessions', BotSessionEntryView.fromMap);

  Future<List<BotSessionEntryView>> archiveBotSession({required String scope, required String name, required String topic, required bool archived}) =>
      _rpcList({'type': 'archive_bot_session', 'scope': scope, 'name': name, 'topic': topic, 'archived': archived}, 'sessions', BotSessionEntryView.fromMap);

  Future<bool> deleteBotSession({required String scope, required String name, required String topic}) async =>
      (await _rpcData({'type': 'delete_bot_session', 'scope': scope, 'name': name, 'topic': topic}))['deleted'] == true;

  Future<List<GroupSummaryView>> listGroups() => _rpcList({'type': 'list_groups'}, 'groups', GroupSummaryView.fromMap);

  Future<GroupViewState> _rpcGroupView(String type, Map<String, Object?> fields) async =>
      GroupViewState.fromMap(((await _rpcData({'type': type, ...fields}))['view'] as Map?) ?? const {});

  Future<GroupViewState> createGroup({required String name, required List<BotRefView> members, required BotRefView coordinator, int? autoRoundLimit}) =>
      _rpcGroupView('create_group', {'req': {'name': name, 'members': [for (final m in members) m.toMap()], 'coordinator': coordinator.toMap(), 'auto_round_limit': ?autoRoundLimit}});

  Future<GroupViewState> updateGroup({required String groupId, String? name, List<BotRefView>? members, BotRefView? coordinator, int? autoRoundLimit}) =>
      _rpcGroupView('update_group', {
        'group_id': groupId,
        'patch': {'name': ?name, if (members != null) 'members': [for (final m in members) m.toMap()], if (coordinator != null) 'coordinator': coordinator.toMap(), 'auto_round_limit': ?autoRoundLimit},
      });

  Future<bool> deleteGroup(String groupId) async => (await _rpcData({'type': 'delete_group', 'group_id': groupId}))['deleted'] == true;
  Future<GroupViewState> subscribeGroup(String groupId) => _rpcGroupView('subscribe_group', {'group_id': groupId});
  Future<void> unsubscribeGroup(String groupId) async {
    await _rpc({'type': 'unsubscribe_group', 'group_id': groupId});
  }

  Future<GroupViewState> sendGroupMessage({required String groupId, required String text, List<BotRefView> mentions = const [], String? replyToId}) =>
      _rpcGroupView('send_group_message', {'group_id': groupId, 'text': text, 'mentions': [for (final m in mentions) m.toMap()], 'reply_to_id': ?replyToId});

  Future<GroupViewState> setGroupPaused(String groupId, bool paused) => _rpcGroupView('set_group_paused', {'group_id': groupId, 'paused': paused});
  Future<GroupViewState> continueGroupRounds(String groupId, {int? newLimit}) => _rpcGroupView('continue_group_rounds', {'group_id': groupId, 'new_limit': ?newLimit});
  Future<GroupViewState> stopGroupMember(String groupId, String botKey) => _rpcGroupView('stop_group_member', {'group_id': groupId, 'bot_key': botKey});
  Future<GroupViewState> clearGroupHistory(String groupId) => _rpcGroupView('clear_group_history', {'group_id': groupId});

  Future<Map<Object?, Object?>> relayGroupMessage({required String fromGroupId, required String toGroupId, required String text}) =>
      _rpcData({'type': 'relay_group_message', 'from_group_id': fromGroupId, 'to_group_id': toGroupId, 'text': text});

  Future<({String workspace, bool custom})> setDefaultWorkspace(String? workspace) async {
    final data = await _rpcData({'type': 'set_default_workspace', 'workspace': workspace});
    return (workspace: (data['workspace'] ?? '').toString(), custom: data['custom'] == true);
  }

  Future<String> setDefaultModel(String model) async => ((await _rpcData({'type': 'set_default_model', 'model': model}))['model'] ?? model).toString();

  Future<ModelAdminSnapshotView> getModelAdminState() async =>
      ModelAdminSnapshotView.fromMap(await _rpcData({'type': 'get_model_admin_state'}));

  Future<({String providerId, ModelAdminSnapshotView snapshot})> saveModelProvider({
    String? id,
    required String name,
    required String baseUrl,
    required String protocol,
    String? apiKey,
    bool clearApiKey = false,
    bool? enabled,
  }) async {
    final data = await _rpcData({
      'type': 'save_model_provider',
      'req': {
        'id': ?id,
        'name': name,
        'base_url': baseUrl,
        'protocol': protocol,
        'api_key': ?apiKey,
        'clear_api_key': clearApiKey,
        'enabled': ?enabled,
      },
    });
    return (
      providerId: (data['provider_id'] ?? id ?? '').toString(),
      snapshot: ModelAdminSnapshotView.fromMap((data['snapshot'] as Map?) ?? const {}),
    );
  }

  Future<ModelAdminSnapshotView> deleteModelProvider(String providerId) =>
      _rpcAdminSnap({'type': 'delete_model_provider', 'provider_id': providerId});

  Future<FetchProviderModelsResultView> fetchProviderModels({
    required String providerId,
    String? name,
    String? baseUrl,
    String? protocol,
    String? apiKey,
  }) async =>
      FetchProviderModelsResultView.fromMap(await _rpcData({
        'type': 'fetch_provider_models',
        'req': {'provider_id': providerId, 'name': ?name, 'base_url': ?baseUrl, 'protocol': ?protocol, 'api_key': ?apiKey},
      }));

  Future<DetectProviderProtocolResultView> detectProviderProtocol({
    String? providerId,
    required String baseUrl,
    String? apiKey,
  }) async =>
      DetectProviderProtocolResultView.fromMap(await _rpcData({
        'type': 'detect_provider_protocol',
        'req': {
          'provider_id': ?providerId,
          'base_url': baseUrl,
          'api_key': ?apiKey,
        },
      }));

  Future<ModelAdminSnapshotView> upsertProviderModel({
    required String providerId,
    String? modelId,
    required String requestId,
    String? displayName,
    int? contextLength,
    int? maxOutputTokens,
    bool? imageInput,
    bool? audioInput,
    bool? videoInput,
    bool? pdfInput,
    Map<String, Object?>? pricing,
    bool clearPricing = false,
    bool resetOverrides = false,
  }) =>
      _rpcAdminSnap({
        'type': 'upsert_provider_model',
        'req': {
          'provider_id': providerId,
          'model_id': ?modelId,
          'request_id': requestId,
          'display_name': displayName,
          'context_length': contextLength,
          'max_output_tokens': maxOutputTokens,
          'image_input': imageInput,
          'audio_input': audioInput,
          'video_input': videoInput,
          'pdf_input': pdfInput,
          'pricing': ?pricing,
          if (clearPricing) 'clear_pricing': true,
          if (resetOverrides) 'reset_overrides': true,
        },
      });

  Future<({int count, bool cached, ModelAdminSnapshotView snapshot})> syncModelsDev() async {
    final data = await _rpcData({'type': 'sync_models_dev'});
    final meta = data['meta'] is Map ? data['meta'] as Map : const {};
    return (
      count: (meta['count'] as num?)?.toInt() ?? 0,
      cached: meta['cached'] == true,
      snapshot: ModelAdminSnapshotView.fromMap((data['snapshot'] as Map?) ?? const {}),
    );
  }

  Future<ModelAdminSnapshotView> deleteProviderModel({required String providerId, required String modelId}) =>
      _rpcAdminSnap({'type': 'delete_provider_model', 'provider_id': providerId, 'model_id': modelId});

  Future<({int added, ModelAdminSnapshotView snapshot})> addFetchedModels({
    required String providerId,
    required List<String> requestIds,
  }) async {
    final data = await _rpcData({'type': 'add_fetched_models', 'provider_id': providerId, 'request_ids': requestIds});
    return (added: (data['added'] as num?)?.toInt() ?? 0, snapshot: ModelAdminSnapshotView.fromMap((data['snapshot'] as Map?) ?? const {}));
  }

  Future<ModelAdminSnapshotView> updateModelPolicy({
    int? defaultContextWindow,
    bool resetContextWindow = false,
    int? compactionSummaryPercent,
    int? compactionKeepPercent,
    String? globalEffort,
    String? imageModel,
  }) =>
      _rpcAdminSnap({
        'type': 'update_model_policy',
        'req': {
          'default_context_window': ?defaultContextWindow, 'reset_context_window': resetContextWindow,
          'compaction_summary_percent': ?compactionSummaryPercent, 'compaction_keep_percent': ?compactionKeepPercent,
          'global_effort': ?globalEffort, 'image_model': ?imageModel,
        },
      });

  Future<UsageReportView> getUsageStats({int? days, String? workspace, String sort = 'tokens_desc', bool forceRefresh = false}) async =>
      UsageReportView.fromMap(await _rpcData({
        'type': 'get_usage_stats',
        'query': {'days': ?days, 'workspace': ?workspace, 'sort': sort, 'force_refresh': forceRefresh},
      }));

  Future<List<ModelPricingRuleView>> listModelPricing() => _rpcList({'type': 'list_model_pricing'}, 'rules', ModelPricingRuleView.fromMap);
  Future<List<ModelPricingRuleView>> upsertModelPricing(ModelPricingRuleView rule) => _rpcList({'type': 'upsert_model_pricing', 'rule': rule.toMap()}, 'rules', ModelPricingRuleView.fromMap);
  Future<List<ModelPricingRuleView>> deleteModelPricing(String pattern, {String? provider}) => _rpcList({'type': 'delete_model_pricing', 'pattern': pattern, 'provider': ?provider}, 'rules', ModelPricingRuleView.fromMap);
  Future<List<ScheduledJobView>> listSchedules() => _rpcList({'type': 'list_schedules'}, 'jobs', ScheduledJobView.fromMap);

  Future<ScheduleTimelineView> getScheduleTimeline({required int rangeStartMs, required int rangeEndMs, String? project, String? status}) async =>
      ScheduleTimelineView.fromMap(await _rpcData({
        'type': 'get_schedule_timeline', 'range_start_ms': rangeStartMs, 'range_end_ms': rangeEndMs, 'project': ?project, 'status': ?status,
      }));

  Future<ScheduledJobView> upsertSchedule(Map<String, Object?> req) async =>
      ScheduledJobView.fromMap(((await _rpcData({'type': 'upsert_schedule', 'req': req}))['job'] as Map?) ?? const {});

  Future<bool> deleteSchedule(String jobId) async => (await _rpcData({'type': 'delete_schedule', 'job_id': jobId}))['deleted'] == true;

  Future<ScheduledJobView> toggleSchedule(String jobId, bool enabled) async =>
      ScheduledJobView.fromMap(((await _rpcData({'type': 'toggle_schedule', 'job_id': jobId, 'enabled': enabled}))['job'] as Map?) ?? const {});

  Future<ScheduledRunView> runScheduleNow(String jobId) async =>
      ScheduledRunView.fromMap(((await _rpcData({'type': 'run_schedule_now', 'job_id': jobId}))['run'] as Map?) ?? const {});

  Future<List<ScheduledRunView>> getScheduleRuns(String jobId, {int limit = 50}) =>
      _rpcList({'type': 'get_schedule_runs', 'job_id': jobId, 'limit': limit}, 'runs', ScheduledRunView.fromMap);

  Future<List<SessionSummary>> listArchivedSessions() => _rpcList({'type': 'list_archived_sessions'}, 'archived', SessionSummary.fromMap);

  Future<SessionSummary> archiveSession({
    String? sessionId,
    String? workspace,
    String? name,
    String? sessionDir,
    String? title,
  }) async {
    final data = await _rpcData({
      'type': 'archive_session',
      ...ziSessionRefBody(sessionId: sessionId, workspace: workspace, name: name, sessionDir: sessionDir, title: title),
    });
    return SessionSummary.fromMap((data['record'] as Map?) ?? const {});
  }

  Future<void> restoreArchivedSession({String? uniqueKey, String? sessionDir, String? sessionId}) async {
    await _rpc({
      'type': 'restore_archived_session',
      if (uniqueKey != null && uniqueKey.isNotEmpty) 'unique_key': uniqueKey,
      if (sessionDir != null && sessionDir.isNotEmpty) 'session_dir': sessionDir,
      if (sessionId != null && sessionId.isNotEmpty) 'session_id': sessionId,
    });
  }

  Future<void> deleteArchivedSession({
    String? uniqueKey,
    String? workspace,
    String? name,
    String? sessionDir,
    String? sessionId,
  }) =>
      _rpc({
        'type': 'delete_archived_session',
        if (uniqueKey != null && uniqueKey.isNotEmpty) 'unique_key': uniqueKey,
        ...ziSessionRefBody(sessionId: sessionId, workspace: workspace, name: name, sessionDir: sessionDir),
      });

  void _failAll(String reason) {
    if (_closed) return;
    _closed = true;
    DesktopLogger.warn('ipc', 'IPC failAll: $reason');
    final err = ZiIpcException(reason);
    if (_helloCompleter != null && !_helloCompleter!.isCompleted) {
      _helloCompleter!.completeError(err);
    }
    _helloCompleter = null;
    for (final c in _pendingRpc.values) {
      if (!c.isCompleted) c.completeError(err);
    }
    _pendingRpc.clear();
    _txQueue.clear();
    _txQueuedBytes = 0;
    _txOffset = 0;
    for (final c in _pendingPongs.values) {
      if (!c.isCompleted) c.completeError(err);
    }
    _pendingPongs.clear();
    if (!_intentionalClose && !_unexpectedDisconnects.isClosed) {
      _unexpectedDisconnects.add(reason);
    }
  }

  Future<void> close() => _closeFuture ??= _doClose();

  Future<void> _doClose() async {
    _intentionalClose = true;
    _failAll('已主动断开连接');
    await _sub?.cancel();
    await _procStdoutSub?.cancel();
    await _procStderrSub?.cancel();
    _msgpackDecoder.dispose();
    await _socket?.close();
    final proc = _bridgeProcess;
    if (proc != null) {
      try {
        await proc.stdin.close().timeout(const Duration(milliseconds: 300));
      } catch (_) {}
      proc.kill();
    }
    await _patches.close();
    await _catalogUpdates.close();
    await _modelCatalogUpdates.close();
    await _ptyEvents.close();
    await _groupEvents.close();
    await _botEvents.close();
    await _scheduleEvents.close();
    await _gatewayEvents.close();
    await _unexpectedDisconnects.close();
  }
}
