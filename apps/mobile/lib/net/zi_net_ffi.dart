import 'dart:async';
import 'dart:convert';
import 'dart:ffi' as ffi;
import 'dart:io';
import 'dart:isolate';
import 'dart:typed_data';

import 'package:ffi/ffi.dart';
import 'package:path_provider/path_provider.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';

class ZiRpcResult {
  const ZiRpcResult({
    required this.status,
    required this.contentType,
    required this.body,
  });

  final int status;
  final String contentType;
  final Uint8List body;

  bool get isOk => status >= 200 && status < 300;

  Map<Object?, Object?> jsonMap() {
    if (body.isEmpty) return const {};
    final decoded = jsonDecode(utf8.decode(body));
    return decoded is Map ? decoded.cast<Object?, Object?>() : const {};
  }

  String textBody() => body.isEmpty ? '' : utf8.decode(body, allowMalformed: true);
}

class ZiLinkCredentials {
  const ZiLinkCredentials({
    required this.peerEndpointId,
    this.directAddrs = const [],
    required this.deviceToken,
    required this.deviceId,
    this.hostName = '',
    this.relayUrl = '',
  });

  final String peerEndpointId;
  final List<String> directAddrs;
  final String relayUrl;
  final String deviceToken;
  final String deviceId;
  final String hostName;

  String get hostId => peerEndpointId;
  String get displayName => hostName.trim().isNotEmpty
      ? hostName.trim()
      : (peerEndpointId.length > 10 ? peerEndpointId.substring(0, 10) : peerEndpointId);

  ZiLinkCredentials copyWith({
    List<String>? directAddrs,
    String? hostName,
    String? relayUrl,
  }) =>
      ZiLinkCredentials(
        peerEndpointId: peerEndpointId,
        directAddrs: directAddrs ?? this.directAddrs,
        deviceToken: deviceToken,
        deviceId: deviceId,
        hostName: hostName ?? this.hostName,
        relayUrl: relayUrl ?? this.relayUrl,
      );

  // 直连优先、中继兜底：relay_url 持久化保存并在重连时继续生效（旧存档无此键时为空）。
  factory ZiLinkCredentials.fromJson(Map<Object?, Object?> m) => ZiLinkCredentials(
        peerEndpointId: (m['peer_endpoint_id'] ?? '').toString(),
        directAddrs: [
          if (m['direct_addrs'] is List)
            for (final a in m['direct_addrs'] as List)
              if (a != null && a.toString().isNotEmpty) a.toString(),
        ],
        deviceToken: (m['device_token'] ?? '').toString(),
        deviceId: (m['device_id'] ?? '').toString(),
        hostName: (m['host_name'] ?? '').toString(),
        relayUrl: (m['relay_url'] ?? '').toString(),
      );

  Map<String, Object?> toJson({String? sessionId}) => {
        'peer_endpoint_id': peerEndpointId,
        'direct_addrs': directAddrs,
        'device_token': deviceToken,
        'device_id': deviceId,
        'host_name': hostName,
        if (relayUrl.isNotEmpty) 'relay_url': relayUrl,
        if (sessionId != null && sessionId.isNotEmpty) 'session_id': sessionId,
      };
}

/// 移动端/平板端多 PC 主机凭据库（向下兼容 v2 单主机 JSON 与 v3 多主机列表）。
/// 当仅配对 1 台 PC 时界面零冗余，与单连接路径完全同构。
class ZiHostVault {
  const ZiHostVault({
    this.hosts = const [],
    this.primaryHostId,
    this.activeHostId,
  });

  final List<ZiLinkCredentials> hosts;
  final String? primaryHostId;
  final String? activeHostId;

  bool get isEmpty => hosts.isEmpty;
  bool get isMulti => hosts.length >= 2;
  List<String> get hostIds => [for (final h in hosts) h.peerEndpointId];

  ZiLinkCredentials? findHost(String? id) {
    if (id == null || id.isEmpty) return null;
    for (final h in hosts) {
      if (h.peerEndpointId == id) return h;
    }
    return null;
  }

  ZiLinkCredentials? get activeHost =>
      findHost(activeHostId) ?? findHost(primaryHostId) ?? (hosts.isNotEmpty ? hosts.first : null);

  ZiLinkCredentials? get primaryHost =>
      findHost(primaryHostId) ?? (hosts.isNotEmpty ? hosts.first : null);

  ZiHostVault upsertHost(ZiLinkCredentials creds, {bool makeActive = true}) {
    final next = [
      for (final h in hosts)
        if (h.peerEndpointId != creds.peerEndpointId) h,
      creds,
    ];
    final nextPrimary = primaryHostId != null && next.any((h) => h.peerEndpointId == primaryHostId)
        ? primaryHostId
        : creds.peerEndpointId;
    final nextActive = makeActive
        ? creds.peerEndpointId
        : (activeHostId != null && next.any((h) => h.peerEndpointId == activeHostId)
            ? activeHostId
            : nextPrimary);
    return ZiHostVault(
      hosts: next,
      primaryHostId: nextPrimary,
      activeHostId: nextActive,
    );
  }

  ZiHostVault removeHost(String hostId) {
    final next = [
      for (final h in hosts)
        if (h.peerEndpointId != hostId) h,
    ];
    if (next.isEmpty) return const ZiHostVault();
    final nextPrimary = next.any((h) => h.peerEndpointId == primaryHostId)
        ? primaryHostId
        : next.first.peerEndpointId;
    final nextActive = next.any((h) => h.peerEndpointId == activeHostId)
        ? activeHostId
        : nextPrimary;
    return ZiHostVault(
      hosts: next,
      primaryHostId: nextPrimary,
      activeHostId: nextActive,
    );
  }

  ZiHostVault copyWith({
    List<ZiLinkCredentials>? hosts,
    String? primaryHostId,
    String? activeHostId,
  }) =>
      ZiHostVault(
        hosts: hosts ?? this.hosts,
        primaryHostId: primaryHostId ?? this.primaryHostId,
        activeHostId: activeHostId ?? this.activeHostId,
      );

  factory ZiHostVault.fromJson(Map<Object?, Object?> m) {
    if (m['hosts'] is List) {
      final list = <ZiLinkCredentials>[
        for (final item in m['hosts'] as List)
          if (item is Map) ZiLinkCredentials.fromJson(item),
      ].where((h) => h.peerEndpointId.isNotEmpty && h.deviceToken.isNotEmpty).toList();
      if (list.isEmpty) return const ZiHostVault();
      final rawPrimary = m['primary_host_id']?.toString();
      final rawActive = m['active_host_id']?.toString();
      return ZiHostVault(
        hosts: list,
        primaryHostId: list.any((h) => h.peerEndpointId == rawPrimary)
            ? rawPrimary
            : list.first.peerEndpointId,
        activeHostId: list.any((h) => h.peerEndpointId == rawActive)
            ? rawActive
            : (list.any((h) => h.peerEndpointId == rawPrimary)
                ? rawPrimary
                : list.first.peerEndpointId),
      );
    }
    final single = ZiLinkCredentials.fromJson(m);
    if (single.peerEndpointId.isEmpty || single.deviceToken.isEmpty) {
      return const ZiHostVault();
    }
    return ZiHostVault(
      hosts: [single],
      primaryHostId: single.peerEndpointId,
      activeHostId: single.peerEndpointId,
    );
  }

  Map<String, Object?> toJson({String? sessionId}) {
    final active = activeHost?.peerEndpointId;
    return {
      'v': 3,
      'primary_host_id': ?primaryHostId,
      'active_host_id': ?active,
      'hosts': [
        for (final h in hosts)
          h.toJson(sessionId: h.peerEndpointId == active ? sessionId : null),
      ],
    };
  }
}

/// 可测试的单栈 `iroh` QUIC 驱动抽象（生产环境直连 `libziagent_net.so`，测试可注入虚拟内存驱动）。
abstract class ZiNetDriver {
  Stream<Map<String, Object?>> get events;
  Future<ZiLinkCredentials> pairWithQr(String qrJson, String deviceName);
  Future<void> configure(ZiLinkCredentials creds, {String? sessionId});
  Future<void> configureMulti(ZiHostVault vault, {String? sessionId}) async {
    final active = vault.activeHost;
    if (active != null) {
      await configure(active, sessionId: sessionId);
    }
  }
  Future<void> switchHost(String hostId, {String? sessionId}) async {}
  Future<void> disconnect();
  Future<void> networkChanged();
  Future<void> subscribeSession(String? sessionId, {int? knownRev});
  Future<void> unsubscribeSession(String sessionId) async {}
  Future<void> subscribeGroup(String groupId) async {}
  Future<void> unsubscribeGroup(String groupId) async {}
  Future<void> setUiActive(bool active) async {}
  Future<LinkTelemetryView> telemetry();
  Future<ZiRpcResult> rpc(
    String method,
    String path, {
    Map<String, String> headers = const {},
    Uint8List? body,
  });
  Future<ZiRpcResult> rpcToHost(
    String? hostId,
    String method,
    String path, {
    Map<String, String> headers = const {},
    Uint8List? body,
  }) =>
      rpc(method, path, headers: headers, body: body);
  Future<void> close();
}

typedef _ConfigureC = ffi.Int32 Function(ffi.Pointer<Utf8>);
typedef _ConfigureDart = int Function(ffi.Pointer<Utf8>);
typedef _VoidIntC = ffi.Int32 Function();
typedef _VoidIntDart = int Function();
typedef _PairQrC = ffi.Pointer<Utf8> Function(
    ffi.Pointer<Utf8>, ffi.Pointer<Utf8>);
typedef _PairQrDart = ffi.Pointer<Utf8> Function(
    ffi.Pointer<Utf8>, ffi.Pointer<Utf8>);
typedef _SubSessC = ffi.Int32 Function(ffi.Pointer<Utf8>);
typedef _SubSessDart = int Function(ffi.Pointer<Utf8>);
typedef _SwitchHostC = ffi.Int32 Function(ffi.Pointer<Utf8>, ffi.Pointer<Utf8>);
typedef _SwitchHostDart = int Function(ffi.Pointer<Utf8>, ffi.Pointer<Utf8>);
typedef _RpcHostC = ffi.Pointer<ffi.Uint8> Function(
  ffi.Pointer<Utf8>,
  ffi.Pointer<Utf8>,
  ffi.Pointer<Utf8>,
  ffi.Pointer<Utf8>,
  ffi.Pointer<ffi.Uint8>,
  ffi.Size,
  ffi.Pointer<ffi.Size>,
);
typedef _RpcHostDart = ffi.Pointer<ffi.Uint8> Function(
  ffi.Pointer<Utf8>,
  ffi.Pointer<Utf8>,
  ffi.Pointer<Utf8>,
  ffi.Pointer<Utf8>,
  ffi.Pointer<ffi.Uint8>,
  int,
  ffi.Pointer<ffi.Size>,
);
typedef _TelemC = ffi.Pointer<Utf8> Function();
typedef _TelemDart = ffi.Pointer<Utf8> Function();
typedef _PollBatchC = ffi.Pointer<ffi.Uint8> Function(
  ffi.Uint32,
  ffi.Uint32,
  ffi.Uint32,
  ffi.Pointer<ffi.Size>,
);
typedef _PollBatchDart = ffi.Pointer<ffi.Uint8> Function(
  int,
  int,
  int,
  ffi.Pointer<ffi.Size>,
);
typedef _SetUiActiveC = ffi.Int32 Function(ffi.Int32);
typedef _SetUiActiveDart = int Function(int);
typedef _FreeStrC = ffi.Void Function(ffi.Pointer<Utf8>);
typedef _FreeStrDart = void Function(ffi.Pointer<Utf8>);
typedef _FreeBytesC = ffi.Void Function(ffi.Pointer<ffi.Uint8>, ffi.Size);
typedef _FreeBytesDart = void Function(ffi.Pointer<ffi.Uint8>, int);

ffi.DynamicLibrary _openZiNetLibrary() {
  if (Platform.isAndroid || Platform.isLinux) {
    return ffi.DynamicLibrary.open('libziagent_net.so');
  }
  if (Platform.isWindows) {
    return ffi.DynamicLibrary.open('ziagent_net.dll');
  }
  if (Platform.isMacOS) {
    return ffi.DynamicLibrary.open('libziagent_net.dylib');
  }
  return ffi.DynamicLibrary.process();
}

/// 常驻可复用 FFI Worker Isolate：消除高频 RPC / 256 KiB 分片同步时反复创建 Isolate 与 `dlopen` 开销。
class _ZiFfiWorker {
  Isolate? _isolate;
  SendPort? _sendPort;
  ReceivePort? _rxPort;
  Completer<SendPort>? _starting;
  int _nextId = 1;
  final Map<int, Completer<Object?>> _pending = {};
  bool _closed = false;

  int get inFlight => _pending.length;

  Future<T> call<T>(String op, [Map<String, Object?> args = const {}]) async {
    if (_closed) throw StateError('ZiFfiWorker closed');
    final port = await _ensurePort();
    if (_closed) throw StateError('ZiFfiWorker closed');
    final id = _nextId++;
    final completer = Completer<Object?>();
    _pending[id] = completer;
    port.send(<String, Object?>{'id': id, 'op': op, ...args});
    try {
      final res = await completer.future;
      return res as T;
    } finally {
      _pending.remove(id);
    }
  }

  Future<SendPort> _ensurePort() async {
    if (_sendPort != null) return _sendPort!;
    if (_starting != null) return _starting!.future;
    final starting = Completer<SendPort>();
    _starting = starting;
    final rx = ReceivePort();
    _rxPort = rx;
    rx.listen((msg) {
      if (msg is SendPort) {
        _sendPort = msg;
        if (!starting.isCompleted) starting.complete(msg);
        return;
      }
      if (msg is List && msg.length == 3) {
        final id = msg[0] as int;
        final ok = msg[1] as bool;
        final payload = msg[2];
        final c = _pending.remove(id);
        if (c != null && !c.isCompleted) {
          if (ok) {
            c.complete(payload);
          } else {
            c.completeError(StateError(payload?.toString() ?? 'FFI 调用失败'));
          }
        }
      }
    });
    try {
      final iso = await Isolate.spawn(_workerMain, rx.sendPort);
      if (_closed) {
        iso.kill(priority: Isolate.immediate);
      } else {
        _isolate = iso;
      }
    } catch (e) {
      if (!starting.isCompleted) starting.completeError(e);
    }
    return starting.future;
  }

  static void _workerMain(SendPort replyPort) {
    final cmdRx = ReceivePort();
    replyPort.send(cmdRx.sendPort);
    ffi.DynamicLibrary? lib;
    _ConfigureDart? fnConfigure;
    _SwitchHostDart? fnSwitchHost;
    _VoidIntDart? fnDisconnect;
    _VoidIntDart? fnNetworkChanged;
    _SubSessDart? fnSubscribeSession;
    _TelemDart? fnTelemetry;
    _PairQrDart? fnPairQr;
    _RpcHostDart? fnRpcHost;
    _SetUiActiveDart? fnSetUiActive;
    _ConfigureDart? fnSetDataDir;
    _FreeStrDart? fnFreeStr;
    _FreeBytesDart? fnFreeBytes;

    void ensureLoaded() {
      if (lib != null) return;
      final loaded = _openZiNetLibrary();
      lib = loaded;
      fnConfigure =
          loaded.lookupFunction<_ConfigureC, _ConfigureDart>('zi_net_configure');
      fnSwitchHost = loaded
          .lookupFunction<_SwitchHostC, _SwitchHostDart>('zi_net_switch_host');
      fnDisconnect = loaded
          .lookupFunction<_VoidIntC, _VoidIntDart>('zi_net_disconnect');
      fnNetworkChanged = loaded
          .lookupFunction<_VoidIntC, _VoidIntDart>('zi_net_network_changed');
      fnSubscribeSession = loaded.lookupFunction<_SubSessC, _SubSessDart>(
          'zi_net_subscribe_session');
      fnTelemetry =
          loaded.lookupFunction<_TelemC, _TelemDart>('zi_net_telemetry_json');
      fnPairQr =
          loaded.lookupFunction<_PairQrC, _PairQrDart>('zi_net_pair_qr');
      fnRpcHost =
          loaded.lookupFunction<_RpcHostC, _RpcHostDart>('zi_net_rpc_host');
      fnSetUiActive = loaded
          .lookupFunction<_SetUiActiveC, _SetUiActiveDart>('zi_net_set_ui_active');
      fnSetDataDir =
          loaded.lookupFunction<_ConfigureC, _ConfigureDart>('zi_net_set_data_dir');
      fnFreeStr =
          loaded.lookupFunction<_FreeStrC, _FreeStrDart>('zi_net_free_str');
      fnFreeBytes = loaded
          .lookupFunction<_FreeBytesC, _FreeBytesDart>('zi_net_free_bytes');
    }

    cmdRx.listen((msg) {
      if (msg == null) {
        cmdRx.close();
        return;
      }
      if (msg is! Map) return;
      final id = msg['id'] as int;
      final op = msg['op'] as String;
      try {
        ensureLoaded();
        switch (op) {
          case 'configure':
            final p = (msg['payload'] as String).toNativeUtf8();
            try {
              replyPort.send([id, true, fnConfigure!(p)]);
            } finally {
              calloc.free(p);
            }
          case 'switchHost':
            final pH = (msg['hostId'] as String).toNativeUtf8();
            final pS = (msg['sessionId'] as String).toNativeUtf8();
            try {
              replyPort.send([id, true, fnSwitchHost!(pH, pS)]);
            } finally {
              calloc.free(pH);
              calloc.free(pS);
            }
          case 'disconnect':
            fnDisconnect!();
            replyPort.send([id, true, 0]);
          case 'networkChanged':
            fnNetworkChanged!();
            replyPort.send([id, true, 0]);
          case 'setDataDir':
            final pDir = (msg['path'] as String).toNativeUtf8();
            try {
              replyPort.send([id, true, fnSetDataDir!(pDir)]);
            } finally {
              calloc.free(pDir);
            }
          case 'subscribeSession':
            final p = (msg['sessionId'] as String).toNativeUtf8();
            try {
              fnSubscribeSession!(p);
              replyPort.send([id, true, 0]);
            } finally {
              calloc.free(p);
            }
          case 'setUiActive':
            fnSetUiActive!((msg['active'] as bool) ? 1 : 0);
            replyPort.send([id, true, 0]);
          case 'telemetry':
            final ptr = fnTelemetry!();
            if (ptr == ffi.nullptr) {
              replyPort.send([id, true, '{}']);
            } else {
              final s = ptr.toDartString();
              fnFreeStr!(ptr);
              replyPort.send([id, true, s]);
            }
          case 'pairQr':
            final pQr = (msg['qrJson'] as String).toNativeUtf8();
            final pName = (msg['deviceName'] as String).toNativeUtf8();
            try {
              final outPtr = fnPairQr!(pQr, pName);
              if (outPtr == ffi.nullptr) {
                replyPort.send([id, true, '']);
              } else {
                final out = outPtr.toDartString();
                fnFreeStr!(outPtr);
                replyPort.send([id, true, out]);
              }
            } finally {
              calloc.free(pQr);
              calloc.free(pName);
            }
          case 'rpcHost':
            final pHost = (msg['host'] as String).toNativeUtf8();
            final pM = (msg['method'] as String).toNativeUtf8();
            final pP = (msg['path'] as String).toNativeUtf8();
            final pH = (msg['headersJson'] as String).toNativeUtf8();
            final bodyMsg = msg['body'] as TransferableTypedData?;
            final reqBody = bodyMsg == null
                ? Uint8List(0)
                : bodyMsg.materialize().asUint8List();
            final pBody = reqBody.isEmpty
                ? ffi.nullptr.cast<ffi.Uint8>()
                : calloc<ffi.Uint8>(reqBody.length);
            if (reqBody.isNotEmpty) {
              pBody.asTypedList(reqBody.length).setAll(0, reqBody);
            }
            final outLenPtr = calloc<ffi.Size>();
            try {
              final respPtr = fnRpcHost!(
                  pHost, pM, pP, pH, pBody, reqBody.length, outLenPtr);
              final totalLen = outLenPtr.value;
              if (respPtr == ffi.nullptr || totalLen < 6) {
                replyPort.send([id, true, null]);
              } else {
                final xfer = TransferableTypedData.fromList(
                    [respPtr.asTypedList(totalLen)]);
                fnFreeBytes!(respPtr, totalLen);
                replyPort.send([id, true, xfer]);
              }
            } finally {
              calloc.free(pHost);
              calloc.free(pM);
              calloc.free(pP);
              calloc.free(pH);
              if (pBody != ffi.nullptr) calloc.free(pBody);
              calloc.free(outLenPtr);
            }
        }
      } catch (e) {
        replyPort.send([id, false, e.toString()]);
      }
    });
  }

  Future<void> close() async {
    _closed = true;
    for (final c in _pending.values) {
      if (!c.isCompleted) c.completeError(StateError('ZiFfiWorker closed'));
    }
    _pending.clear();
    _sendPort?.send(null);
    _isolate?.kill(priority: Isolate.immediate);
    _isolate = null;
    _rxPort?.close();
    _rxPort = null;
  }
}

/// 生产级 `dart:ffi` 单栈 `iroh 1.6` 驱动（直连进程内 `libziagent_net.so` 单例）。
/// - `_lifecycleWorker`：配对/建连/切机/网络切换，不阻塞推送控制或业务 RPC；
/// - `_pushCtrlWorker`：低延迟订阅控制与遥测查询；
/// - `_rpcPool`（按需扩至 4 个并发 Worker）：消除单 Isolate 队头阻塞；
/// - `_bulkWorker`：专用 `256 KiB` 媒体分片收发通道。
class ZiNetFfiDriver implements ZiNetDriver {
  late final Future<void> _dataReady;

  ZiNetFfiDriver() {
    _startPollIsolate();
    _dataReady = _initDataDir();
  }

  /// 在首次 configure/pair 前把应用数据目录注入 Rust 内核，
  /// 使其持久化本机 QUIC 身份密钥（稳定 EndpointId）。失败则退回临时身份，行为与旧版一致。
  Future<void> _initDataDir() async {
    try {
      final dir = await getApplicationSupportDirectory();
      await _lifecycleWorker.call<int>('setDataDir', {'path': dir.path});
    } catch (_) {}
  }

  static const int _maxConcurrentRpcWorkers = 2;

  final StreamController<Map<String, Object?>> _eventsCtrl =
      StreamController<Map<String, Object?>>.broadcast();
  final _ZiFfiWorker _lifecycleWorker = _ZiFfiWorker();
  final _ZiFfiWorker _pushCtrlWorker = _ZiFfiWorker();
  final _ZiFfiWorker _interactiveWorker = _ZiFfiWorker();
  final List<_ZiFfiWorker> _rpcPool = [];
  final _ZiFfiWorker _bulkWorker = _ZiFfiWorker();
  ReceivePort? _rxPort;
  Isolate? _pollIsolate;
  bool _closed = false;

  _ZiFfiWorker _acquireRpcWorker() {
    if (_rpcPool.isEmpty) {
      final first = _ZiFfiWorker();
      _rpcPool.add(first);
      return first;
    }
    _ZiFfiWorker best = _rpcPool.first;
    for (final w in _rpcPool) {
      if (w.inFlight == 0) return w;
      if (w.inFlight < best.inFlight) best = w;
    }
    if (best.inFlight > 0 && _rpcPool.length < _maxConcurrentRpcWorkers) {
      final extra = _ZiFfiWorker();
      _rpcPool.add(extra);
      return extra;
    }
    return best;
  }

  @override
  Stream<Map<String, Object?>> get events => _eventsCtrl.stream;

  void _startPollIsolate() {
    if (_pollIsolate != null || _closed) return;
    _rxPort = ReceivePort();
    _rxPort!.listen((msg) {
      if (_eventsCtrl.isClosed) return;
      if (msg is List) {
        for (final item in msg) {
          if (item is Map) {
            _eventsCtrl.add(item.cast<String, Object?>());
          }
        }
      } else if (msg is Map) {
        _eventsCtrl.add(msg.cast<String, Object?>());
      } else if (msg is String) {
        try {
          final parsed = jsonDecode(msg);
          if (parsed is Map) {
            _eventsCtrl.add(parsed.cast<String, Object?>());
          }
        } catch (_) {}
      }
    });
    unawaited(
      Isolate.spawn(_pollWorker, _rxPort!.sendPort).then((iso) {
        if (_closed) {
          iso.kill(priority: Isolate.immediate);
        } else {
          _pollIsolate = iso;
        }
      }),
    );
  }

  static void _pollWorker(SendPort port) {
    late final ffi.DynamicLibrary lib;
    try {
      lib = _openZiNetLibrary();
    } catch (_) {
      return;
    }
    final pollBatch = lib.lookupFunction<_PollBatchC, _PollBatchDart>('zi_net_poll_batch');
    final freeBytes = lib.lookupFunction<_FreeBytesC, _FreeBytesDart>('zi_net_free_bytes');
    final outLenPtr = calloc<ffi.Size>();
    try {
      while (true) {
        outLenPtr.value = 0;
        final ptr = pollBatch(1, 5000, 32, outLenPtr);
        final totalLen = outLenPtr.value;
        if (ptr == ffi.nullptr || totalLen == 0) {
          if (ptr != ffi.nullptr) freeBytes(ptr, totalLen);
          continue;
        }
        late final Uint8List copy;
        try {
          copy = Uint8List.fromList(ptr.asTypedList(totalLen));
        } finally {
          freeBytes(ptr, totalLen);
        }
        final frames = ziDecodeAndCoalesceBatchBytes(copy);
        if (frames.isNotEmpty) {
          port.send(frames);
        }
      }
    } finally {
      calloc.free(outLenPtr);
    }
  }

  @override
  Future<ZiLinkCredentials> pairWithQr(
    String qrJson,
    String deviceName,
  ) async {
    await _dataReady;
    final rawResp = await _lifecycleWorker.call<String>('pairQr', {
      'qrJson': qrJson,
      'deviceName': deviceName,
    });
    if (rawResp.isEmpty) throw StateError('扫码配对响应为空');
    final map = jsonDecode(rawResp) as Map;
    if (map['ok'] != true) {
      throw StateError((map['error'] ?? '扫码配对失败').toString());
    }
    final res = map['result'] as Map;
    return ZiLinkCredentials(
      peerEndpointId: (res['peer_endpoint_id'] ?? '').toString(),
      directAddrs: [
        if (res['direct_addrs'] is List)
          for (final a in res['direct_addrs'] as List) a.toString(),
      ],
      deviceToken: (res['token'] ?? '').toString(),
      deviceId: (res['device_id'] ?? '').toString(),
      hostName: (res['host_name'] ?? '').toString(),
      relayUrl: (res['relay_url'] ?? '').toString(),
    );
  }

  @override
  Future<void> configure(ZiLinkCredentials creds, {String? sessionId}) async {
    await _configureRawJson(jsonEncode(creds.toJson(sessionId: sessionId)));
  }

  @override
  Future<void> configureMulti(ZiHostVault vault, {String? sessionId}) async {
    if (vault.isEmpty) return;
    await _configureRawJson(jsonEncode(vault.toJson(sessionId: sessionId)));
  }

  Future<void> _configureRawJson(String payload) async {
    await _dataReady;
    final rc = await _lifecycleWorker.call<int>('configure', {'payload': payload});
    if (rc != 0) throw StateError('初始化 iroh QUIC 长连接失败');
  }

  @override
  Future<void> switchHost(String hostId, {String? sessionId}) async {
    final rc = await _lifecycleWorker.call<int>('switchHost', {
      'hostId': hostId,
      'sessionId': sessionId ?? '',
    });
    if (rc != 0) throw StateError('切换目标 PC 失败');
  }

  @override
  Future<void> disconnect() => _lifecycleWorker.call<int>('disconnect');

  @override
  Future<void> networkChanged() => _lifecycleWorker.call<int>('networkChanged');

  Future<void> _pushOp(Map<String, Object?> op) =>
      _pushCtrlWorker.call<int>('subscribeSession', {'sessionId': jsonEncode(op)});

  @override
  Future<void> subscribeSession(String? sessionId, {int? knownRev}) {
    final clean = (sessionId ?? '').trim();
    if (clean.isNotEmpty && knownRev != null && knownRev > 0) {
      return _pushOp({'op': 'subscribe_session', 'session_id': clean, 'known_rev': knownRev});
    }
    return _pushCtrlWorker.call<int>('subscribeSession', {'sessionId': clean});
  }

  @override
  Future<void> unsubscribeSession(String sessionId) =>
      _pushOp({'op': 'unsubscribe_session', 'session_id': sessionId});

  @override
  Future<void> subscribeGroup(String groupId) =>
      _pushOp({'op': 'subscribe_group', 'group_id': groupId});

  @override
  Future<void> unsubscribeGroup(String groupId) =>
      _pushOp({'op': 'unsubscribe_group', 'group_id': groupId});

  @override
  Future<void> setUiActive(bool active) => _pushCtrlWorker.call<int>(
        'setUiActive',
        {'active': active},
      );

  @override
  Future<LinkTelemetryView> telemetry() async {
    final raw = await _pushCtrlWorker.call<String>('telemetry');
    final m = jsonDecode(raw);
    return m is Map ? LinkTelemetryView.fromMap(m) : const LinkTelemetryView();
  }

  @override
  Future<ZiRpcResult> rpc(
    String method,
    String path, {
    Map<String, String> headers = const {},
    Uint8List? body,
  }) =>
      rpcToHost(null, method, path, headers: headers, body: body);

  @override
  Future<ZiRpcResult> rpcToHost(
    String? hostId,
    String method,
    String path, {
    Map<String, String> headers = const {},
    Uint8List? body,
  }) async {
    final targetHost = hostId ?? '';
    final hdrJson = headers.isEmpty ? '{}' : jsonEncode(headers);
    final reqBody = body ?? Uint8List(0);
    final isBulk = path.startsWith('/v1/personal/blobs/') || path.contains('/artifacts');
    final isInteractive = method == 'POST' &&
        (path.endsWith('/commands') ||
            path.startsWith('/v1/sessions/open') ||
            path.startsWith('/v1/sessions/fork') ||
            path.endsWith('/messages') ||
            path.endsWith('/stop-member') ||
            path.startsWith('/v1/personal/open'));
    final worker = isBulk
        ? _bulkWorker
        : (isInteractive ? _interactiveWorker : _acquireRpcWorker());
    final xfer = await worker.call<TransferableTypedData?>('rpcHost', {
      'host': targetHost,
      'method': method,
      'path': path,
      'headersJson': hdrJson,
      'body': reqBody.isEmpty ? null : TransferableTypedData.fromList([reqBody]),
    });
    if (xfer == null) {
      return ZiRpcResult(
          status: 0, contentType: 'text/plain', body: Uint8List(0));
    }
    final packed = xfer.materialize().asUint8List();
    if (packed.length < 6) {
      return ZiRpcResult(
          status: 0, contentType: 'text/plain', body: Uint8List(0));
    }
    final bd = ByteData.sublistView(packed);
    final status = bd.getUint16(0, Endian.big);
    final ctLen = bd.getUint32(2, Endian.big);
    final ctEnd = (6 + ctLen).clamp(6, packed.length);
    final ct = utf8.decode(
      Uint8List.sublistView(packed, 6, ctEnd),
      allowMalformed: true,
    );
    final respBody = Uint8List.sublistView(packed, ctEnd);
    return ZiRpcResult(status: status, contentType: ct, body: respBody);
  }

  @override
  Future<void> close() async {
    _closed = true;
    _pollIsolate?.kill(priority: Isolate.immediate);
    _pollIsolate = null;
    _rxPort?.close();
    _rxPort = null;
    await _lifecycleWorker.close();
    await _pushCtrlWorker.close();
    await _interactiveWorker.close();
    for (final w in _rpcPool) {
      await w.close();
    }
    _rpcPool.clear();
    await _bulkWorker.close();
    await _eventsCtrl.close();
  }
}

const _nonCoalescibleDeltaKeys = <String>{'items', 'appended_items', 'updated_last_item', 'updated_items', 'run_item_start'};

bool _canCoalesceDeltaPair(Map<String, Object?> prevFrame, Map<String, Object?> nextFrame) {
  if (prevFrame['type'] != 'delta' || nextFrame['type'] != 'delta') return false;
  final sid = prevFrame['session_id']?.toString() ?? '';
  if (sid.isEmpty || sid != (nextFrame['session_id']?.toString() ?? '')) return false;
  final pd = prevFrame['delta'], nd = nextFrame['delta'];
  if (pd is! Map || nd is! Map) return false;
  for (final k in _nonCoalescibleDeltaKeys) {
    if (pd.containsKey(k) || nd.containsKey(k)) return false;
  }
  final prevSeq = pd['seq'];
  final nextStart = nd['seq_min'] ?? nd['seq'];
  if (prevSeq is num && nextStart is num && nextStart.toInt() > prevSeq.toInt() + 1) {
    return false;
  }
  return true;
}

Map<String, Object?> _mergeDeltaMaps(Map<Object?, Object?> prevDelta, Map<Object?, Object?> nextDelta) {
  final merged = <String, Object?>{for (final e in prevDelta.entries) e.key.toString(): e.value};
  if (!merged.containsKey('seq_min') && prevDelta['seq'] != null) {
    merged['seq_min'] = prevDelta['seq'];
  }
  void mergeAppend(String fullKey, String appendKey, Object? val) {
    final add = val?.toString() ?? '';
    if (merged.containsKey(fullKey)) {
      merged[fullKey] = '${merged[fullKey] ?? ''}$add';
    } else {
      merged[appendKey] = '${merged[appendKey] ?? ''}$add';
    }
  }

  for (final e in nextDelta.entries) {
    final k = e.key.toString(), v = e.value;
    if (k == 'seq_min') {
      continue;
    } else if (k == 'partial_text') {
      merged.remove('partial_text_append');
      merged[k] = v;
    } else if (k == 'partial_text_append') {
      mergeAppend('partial_text', 'partial_text_append', v);
    } else if (k == 'partial_reasoning_summary') {
      merged.remove('partial_reasoning_append');
      merged[k] = v;
    } else if (k == 'partial_reasoning_append') {
      mergeAppend('partial_reasoning_summary', 'partial_reasoning_append', v);
    } else {
      merged[k] = v;
    }
  }
  return merged;
}

/// 解码 `zi_net_poll_batch` 长度前缀二进制帧并在后台 Isolate 合并同会话连续流式 delta。
List<Map<String, Object?>> ziDecodeAndCoalesceBatchBytes(Uint8List bytes) {
  final raw = <Map<String, Object?>>[];
  final bd = ByteData.sublistView(bytes);
  var off = 0;
  while (off + 4 <= bytes.length) {
    final len = bd.getUint32(off, Endian.big);
    off += 4;
    if (off + len > bytes.length) break;
    if (len > 0) {
      try {
        final decoded = jsonDecode(utf8.decode(Uint8List.sublistView(bytes, off, off + len)));
        if (decoded is Map) raw.add(decoded.cast<String, Object?>());
      } catch (_) {}
    }
    off += len;
  }
  return ziCoalescePushFrames(raw);
}

List<Map<String, Object?>> ziCoalescePushFrames(List<Map<String, Object?>> raw) {
  if (raw.length <= 1) return raw;
  final out = <Map<String, Object?>>[];
  for (final frame in raw) {
    if (out.isNotEmpty && _canCoalesceDeltaPair(out.last, frame)) {
      final prev = out.last;
      out[out.length - 1] = <String, Object?>{
        ...prev,
        'delta': _mergeDeltaMaps(prev['delta'] as Map<Object?, Object?>, frame['delta'] as Map<Object?, Object?>),
      };
    } else {
      out.add(frame);
    }
  }
  return out;
}
