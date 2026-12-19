import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math';
import 'dart:typed_data';

import 'package:ziagent_protocol/ziagent_protocol.dart';

import 'zi_net_ffi.dart';

/// 单栈 `iroh 1.6` E2EE QUIC 跨端客户端实现（零 HTTP/WS 回退）：
/// - 实现标准 `ZiTransportClient`（供会话、Bot、群聊、模型与个人空间统一消费）；
/// - 内置 `256 KiB` 断点分片传输与即时连接遥测。
class IrohTransportClient extends ZiTransportClient {
  IrohTransportClient({ZiNetDriver? driver})
      : driver = driver ?? ZiNetFfiDriver() {
    _sub = this.driver.events.listen(_handlePushFrame);
  }

  final ZiNetDriver driver;
  late final StreamSubscription<Map<String, Object?>> _sub;

  final StreamController<ZiSessionPatchEvent> _patchCtrl =
      StreamController<ZiSessionPatchEvent>.broadcast();
  final StreamController<SessionCatalog> _catalogCtrl =
      StreamController<SessionCatalog>.broadcast();
  final StreamController<Map<Object?, Object?>> _groupCtrl =
      StreamController<Map<Object?, Object?>>.broadcast();
  final StreamController<Map<Object?, Object?>> _schedCtrl =
      StreamController<Map<Object?, Object?>>.broadcast();
  final StreamController<Map<Object?, Object?>> _personalCtrl =
      StreamController<Map<Object?, Object?>>.broadcast();
  final StreamController<Map<Object?, Object?>> _botCtrl =
      StreamController<Map<Object?, Object?>>.broadcast();
  final StreamController<Map<Object?, Object?>> _modelCtrl =
      StreamController<Map<Object?, Object?>>.broadcast();
  final StreamController<LinkTelemetryView> _telemetryCtrl =
      StreamController<LinkTelemetryView>.broadcast();
  final StreamController<Map<Object?, Object?>> _hostHintCtrl =
      StreamController<Map<Object?, Object?>>.broadcast();

  String? _activeSessionId;
  final Set<String> _subscribedSessions = {};

  /// 命令意图 ID 的安全随机源：128 位随机数 hex 编码铸造（`int-<32 hex>`，共 36 字符，
  /// 符合服务端 request_id 的 1–96 ASCII 字母/数字/点/下划线/连字符校验；不可预测，
  /// 且跨进程重启不与既有顺序号碰撞）。
  static final Random _intentRandom = Random.secure();

  /// 铸造一个新的 128 位安全随机意图 ID（`int-` 前缀 + 16 字节 hex）。
  ///
  /// 本文件的 [dispatchCommand] 在调用方未提供 requestId 时经此统一铸 ID；
  /// 状态层 Submit 路径也经此同一入口铸 ID 并在失败重试时复用首次 ID。
  static String mintIntentId() {
    final buf = StringBuffer('int-');
    for (var i = 0; i < 16; i++) {
      buf.write(_intentRandom.nextInt(256).toRadixString(16).padLeft(2, '0'));
    }
    return buf.toString();
  }

  String _formFactor = 'phone';
  bool _pushStreamReady = false;
  final Map<String, ({Completer<SessionStateView?> completer, SessionStateView? cached})> _pushSubWaiters = {};
  final Map<String, int> _lastPushResolvedSeq = {};
  /// 各会话当前运行 ID（原始视图/增量帧 `run.id`）：协议模型 `SessionStateView` 只保留
  /// `run.started_ms` 不留运行 ID，故在原始帧层跟踪，供 stop/edit 等取消路径铸
  /// `cancel_run{expected_run_id}`；跟踪不到时调用方回退旧 `cancel` 语义。
  final Map<String, String> _currentRunIds = {};

  int? takeLastPushResolvedSeq(String sessionId) => _lastPushResolvedSeq.remove(sessionId);

  /// 从原始视图/增量 map 维护 [_currentRunIds]：无 `run` 键不动（unchanged 短路帧等）；
  /// `run` 为带 id 的对象则更新；`run` 显式为 null（运行已结束）则清除该会话运行 ID；
  /// `run` 对象无 id（个别帧裁剪后只剩 started_ms）不动已有跟踪，防误清快照捕获的 ID。
  void _captureRunId(String sessionId, Object? viewOrDelta) {
    if (sessionId.isEmpty || viewOrDelta is! Map) return;
    final m = viewOrDelta.cast<Object?, Object?>();
    if (!m.containsKey('run')) return;
    final run = m['run'];
    if (run is! Map) {
      _currentRunIds.remove(sessionId);
      return;
    }
    final id = (run['id'] ?? run['run_id'])?.toString().trim() ?? '';
    if (id.isNotEmpty) _currentRunIds[sessionId] = id;
  }

  /// 该会话当前运行 ID（传输层从原始帧跟踪到时才有，否则 null）。
  String? currentRunIdFor(String sessionId) => _currentRunIds[sessionId];

  /// 以可信运行 ID 更新跟踪（如 cancel_run 的 stale_run 回复里给出的 current_run_id）；
  /// 空 ID 等同作废。
  void rememberRunId(String sessionId, String? runId) {
    final clean = runId?.trim() ?? '';
    if (clean.isEmpty) {
      _currentRunIds.remove(sessionId);
    } else {
      _currentRunIds[sessionId] = clean;
    }
  }

  /// 作废该会话跟踪的运行 ID（如服务端回 stale_run 且未给 current_run_id 后）：
  /// 后续取消回退旧 `cancel`，直到下一原始帧带来新的 `run.id`。
  void forgetRunId(String sessionId) => _currentRunIds.remove(sessionId);

  void setFormFactor(String factor) {
    final clean = factor.trim().toLowerCase();
    if (clean == 'phone' || clean == 'tablet' || clean == 'desktop') {
      _formFactor = clean;
    }
  }

  @override
  String get transportName => 'iroh-quic';

  @override
  Stream<ZiSessionPatchEvent> get patches => _patchCtrl.stream;

  @override
  Stream<SessionCatalog> get catalogUpdates => _catalogCtrl.stream;

  @override
  Stream<Map<Object?, Object?>> get groupEvents => _groupCtrl.stream;

  @override
  Stream<Map<Object?, Object?>> get scheduleEvents => _schedCtrl.stream;

  @override
  Stream<Map<Object?, Object?>> get personalEvents => _personalCtrl.stream;

  Stream<Map<Object?, Object?>> get botEvents => _botCtrl.stream;

  Stream<Map<Object?, Object?>> get modelUpdates => _modelCtrl.stream;

  Stream<LinkTelemetryView> get telemetryUpdates => _telemetryCtrl.stream;

  Stream<Map<Object?, Object?>> get hostHintUpdates => _hostHintCtrl.stream;

  static String get _platformHeader {
    if (Platform.isAndroid) return 'android';
    if (Platform.isIOS) return 'ios';
    if (Platform.isMacOS) return 'macos';
    if (Platform.isWindows) return 'windows';
    return 'linux';
  }

  void _clearPushWaiters() {
    for (final w in _pushSubWaiters.values) {
      if (!w.completer.isCompleted) w.completer.complete(null);
    }
    _pushSubWaiters.clear();
  }

  void _handlePushFrame(Map<String, Object?> frame) {
    final type = (frame['type'] ?? '').toString();
    switch (type) {
      case 'hello':
        _pushStreamReady = true;
        if (!_hostHintCtrl.isClosed) {
          _hostHintCtrl.add(frame.cast<Object?, Object?>());
        }
      case 'telemetry':
        final t = frame['telemetry'];
        if (t is Map) {
          final parsed = LinkTelemetryView.fromMap(t);
          if (!parsed.isConnected) {
            _pushStreamReady = false;
            _clearPushWaiters();
          }
          if (!_telemetryCtrl.isClosed) _telemetryCtrl.add(parsed);
        }
      case 'catalog':
        _pushStreamReady = true;
        final c = frame['catalog'];
        if (c is Map && !_catalogCtrl.isClosed) {
          _catalogCtrl.add(SessionCatalog.fromMap(c));
        }
      case 'session_ack':
        _pushStreamReady = true;
        final sid = (frame['session_id'] ?? _activeSessionId ?? '').toString();
        final rev = (frame['event_revision'] as num?)?.toInt() ?? 0;
        final ackEpoch = frame['subscription_epoch'];
        if (ackEpoch is num && ackEpoch.toInt() > 0 && !_patchCtrl.isClosed) {
          // Ack 代次标记帧（无 seq）：状态层据此采纳订阅代次，本地缓存即当前基线无需再拉快照。
          _patchCtrl.add(ZiSessionPatchEvent(sessionId: sid, patch: {
            'subscription_epoch': ackEpoch,
            if (frame['event_revision'] != null) 'event_revision': frame['event_revision'],
          }));
        }
        final waiter = _pushSubWaiters.remove(sid);
        if (waiter != null && !waiter.completer.isCompleted) {
          final cached = waiter.cached;
          if (cached != null && rev > 0 && cached.eventRevision == rev) {
            _lastPushResolvedSeq[sid] = 0;
            waiter.completer.complete(cached);
          } else {
            waiter.completer.complete(null);
          }
        }
      case 'session':
        _pushStreamReady = true;
        final sid = (frame['session_id'] ?? _activeSessionId ?? '').toString();
        if (sid.isNotEmpty) {
          _captureRunId(sid, frame['view']);
          final patch = <Object?, Object?>{
            'session': frame['view'],
            'error': frame['error'],
            'notice': frame['notice'],
            if (frame['event_revision'] != null)
              'event_revision': frame['event_revision'],
            if (frame['seq'] != null) 'seq': frame['seq'],
            if (frame['subscription_epoch'] != null)
              'subscription_epoch': frame['subscription_epoch'],
            if (frame['base_seq'] != null) 'base_seq': frame['base_seq'],
          };
          if (!_patchCtrl.isClosed) {
            _patchCtrl.add(ZiSessionPatchEvent(sessionId: sid, patch: patch));
          }
          final waiter = _pushSubWaiters.remove(sid);
          if (waiter != null && !waiter.completer.isCompleted) {
            if (frame['seq'] is num) {
              _lastPushResolvedSeq[sid] = (frame['seq'] as num).toInt();
            }
            waiter.completer.complete(SessionStateView.fromFullView(patch));
          }
        }
      case 'delta':
        _pushStreamReady = true;
        final sid = (frame['session_id'] ?? _activeSessionId ?? '').toString();
        final delta = frame['delta'];
        if (sid.isNotEmpty && delta is Map) {
          final deltaMap = delta.cast<Object?, Object?>();
          _captureRunId(sid, deltaMap);
          if (!_patchCtrl.isClosed) {
            _patchCtrl.add(ZiSessionPatchEvent(sessionId: sid, patch: deltaMap));
          }
          final waiter = _pushSubWaiters.remove(sid);
          if (waiter != null && !waiter.completer.isCompleted) {
            if (waiter.cached != null && deltaMap['seq'] is num) {
              _lastPushResolvedSeq[sid] = (deltaMap['seq'] as num).toInt();
            }
            waiter.completer.complete(waiter.cached?.applyDelta(deltaMap));
          }
        }
      case 'models':
        if (!_modelCtrl.isClosed) {
          _modelCtrl.add(frame.cast<Object?, Object?>());
        }
      case 'bot_event':
        final ev = frame['event'];
        if (ev is Map && !_botCtrl.isClosed) {
          _botCtrl.add(ev.cast<Object?, Object?>());
        }
      case 'group_event':
        final ev = frame['event'];
        if (ev is Map && !_groupCtrl.isClosed) {
          _groupCtrl.add(ev.cast<Object?, Object?>());
        }
      case 'schedule_event':
        final ev = frame['event'];
        if (ev is Map && !_schedCtrl.isClosed) {
          _schedCtrl.add(ev.cast<Object?, Object?>());
        }
      case 'personal_event':
        final ev = frame['event'];
        if (ev is Map && !_personalCtrl.isClosed) {
          _personalCtrl.add(ev.cast<Object?, Object?>());
        }
    }
  }

  Future<Map<Object?, Object?>> _rpcJson(
    String method,
    String path, {
    Object? body,
    Map<String, String> headers = const {},
    String? hostId,
  }) async {
    final bytes =
        body == null ? null : Uint8List.fromList(utf8.encode(jsonEncode(body)));
    final mergedHeaders = {
      'x-ziagent-platform': _platformHeader,
      'x-ziagent-form-factor': _formFactor,
      ...headers,
    };
    final resp = await driver.rpcToHost(
      hostId,
      method,
      path,
      headers: mergedHeaders,
      body: bytes,
    );
    if (!resp.isOk) {
      final msg = resp.textBody().trim();
      if (resp.status == 404 && msg.isEmpty && path.contains('/mirror?')) {
        throw UnsupportedError('请升级电脑端以启用离线历史');
      }
      throw StateError(msg.isEmpty ? '请求失败 (${resp.status})' : msg);
    }
    return resp.jsonMap();
  }

  Future<void> switchHost(String hostId, {String? sessionId}) async {
    _pushStreamReady = false;
    _clearPushWaiters();
    // 切主机后旧主机的运行 ID 一律作废（宁回退旧 cancel，不发陈旧 expected_run_id）。
    _currentRunIds.clear();
    _activeSessionId = sessionId;
    _subscribedSessions
      ..clear()
      ..addAll([if (sessionId != null && sessionId.isNotEmpty) sessionId]);
    await driver.switchHost(hostId, sessionId: sessionId);
  }

  @override
  Future<SessionCatalog> fetchCatalog({String? workspace}) async {
    final query = workspace != null && workspace.isNotEmpty
        ? '?workspace=${Uri.encodeQueryComponent(workspace)}'
        : '';
    final m = await _rpcJson('GET', '/v1/sessions$query');
    return SessionCatalog.fromMap(m);
  }

  /// 目录 epoch 短路拉取：epoch 未变时服务端只回 unchanged 小帧，返回 null 表示沿用本地目录。
  Future<SessionCatalog?> fetchCatalogIfChanged({int? knownEpoch}) async {
    final q = (knownEpoch != null && knownEpoch > 0)
        ? '?since_epoch=$knownEpoch'
        : '';
    final m = await _rpcJson('GET', '/v1/sessions$q');
    if (m['unchanged'] == true) return null;
    return SessionCatalog.fromMap(m);
  }

  Future<SessionStateView?> fetchSessionViewIfChanged(
    String sessionId, {
    int? knownRev,
  }) async {
    final useKnown = knownRev != null && knownRev > 0;
    final path = '/v1/sessions/$sessionId?known_rev=${useKnown ? knownRev : 0}&window=true';
    final m = await _rpcJson('GET', path).timeout(const Duration(seconds: 12));
    _captureRunId(sessionId, m);
    if (m['unchanged'] == true) return null;
    final view = SessionStateView.fromFullView(m);
    if (view.sessionId != sessionId) throw StateError('电脑返回了不匹配的会话');
    return view;
  }

  Future<Set<String>> historyChanges(String host, Map<String, String> known) async {
    final changed = <String>{};
    final ids = known.keys.toList();
    for (var i = 0; i < ids.length; i += 1024) {
      final batch = {for (final id in ids.skip(i).take(1024)) id: known[id]};
      final r = await driver.rpcToHost(host, 'POST', '/v1/history/changes',
          headers: const {'content-type':'application/json'}, body: utf8.encode(jsonEncode(batch))).timeout(const Duration(seconds: 20));
      if (r.status == 404 || r.status == 405) return ids.toSet();
      if (!r.isOk) throw StateError('历史比对失败 (${r.status})');
      changed.addAll((r.jsonMap()['changed'] as List).cast<String>().where(batch.containsKey));
    }
    return changed;
  }

  Future<Map<Object?, Object?>> historyManifest(String host, String sid, String? known) =>
      _rpcJson('GET', '/v1/sessions/$sid/mirror?known=${Uri.encodeQueryComponent(known ?? '')}', hostId: host);

  Future<Uint8List> historyPart(String host, String sid, String part) async {
    final r = await driver.rpcToHost(host, 'GET', '/v1/sessions/$sid/mirror?part=$part');
    if (!r.isOk) throw StateError('历史分块读取失败 (${r.status})');
    return r.body;
  }

  /// 加载更早一页历史（与桌面 IPC load_history_before 同语义）。
  Future<({int itemsOffset, int totalItems, List<DisplayItem> items})> loadHistoryBefore(
    String sessionId, {
    required int beforeIndex,
    int limit = 60,
  }) async {
    final m = await _rpcJson('GET', '/v1/sessions/$sessionId/history?before_index=$beforeIndex&limit=$limit&max_bytes=262144').timeout(const Duration(seconds: 12));
    final raw = (m['items'] as List?) ?? const [];
    return (
      itemsOffset: (m['items_offset'] as num?)?.toInt() ?? beforeIndex,
      totalItems: (m['total_items'] as num?)?.toInt() ?? 0,
      items: [for (final e in raw) if (e is Map) DisplayItem.fromMap(e)],
    );
  }

  Future<void> subscribePushOnly(String sessionId, {int? knownRev}) async {
    _activeSessionId = sessionId;
    _subscribedSessions.add(sessionId);
    await driver.subscribeSession(sessionId, knownRev: knownRev);
  }

  @override
  Future<SessionStateView> subscribeSession(
    String sessionId, {
    int? afterSeq,
    int? knownRev,
    SessionStateView? cached,
  }) async {
    _activeSessionId = sessionId;
    _subscribedSessions.add(sessionId);
    _lastPushResolvedSeq.remove(sessionId);
    final useKnown = knownRev != null && knownRev > 0 && cached != null;
    final waiter = _pushStreamReady ? Completer<SessionStateView?>() : null;
    if (waiter != null) _pushSubWaiters[sessionId] = (completer: waiter, cached: cached);
    // A stuck control worker must not block the independent read lane.
    unawaited(driver.subscribeSession(sessionId, knownRev: useKnown ? knownRev : null).catchError((_) {
      if (waiter != null && !waiter.isCompleted) waiter.complete(null);
    }));
    if (waiter != null) {
      try {
        final push = await waiter.future.timeout(const Duration(milliseconds: 350), onTimeout: () => null);
        if (push != null && push.sessionId == sessionId) return push;
      } finally {
        if (_pushSubWaiters[sessionId]?.completer == waiter) _pushSubWaiters.remove(sessionId);
      }
    }
    final fresh = await fetchSessionViewIfChanged(sessionId, knownRev: useKnown ? knownRev : null);
    return fresh ?? cached ?? (throw StateError('会话视图缺失'));
  }

  @override
  Future<void> unsubscribeSession(String sessionId) async {
    _subscribedSessions.remove(sessionId);
    if (_activeSessionId == sessionId) {
      _activeSessionId =
          _subscribedSessions.isNotEmpty ? _subscribedSessions.last : null;
    }
    await driver.unsubscribeSession(sessionId);
  }

  @override
  Future<void> subscribeGroup(String groupId) =>
      driver.subscribeGroup(groupId);

  @override
  Future<void> unsubscribeGroup(String groupId) =>
      driver.unsubscribeGroup(groupId);

  Future<Uint8List> readArtifact(
    String sessionId,
    ArtifactRef ref, {
    String? hostId,
  }) async {
    final bytes = Uint8List.fromList(utf8.encode(jsonEncode(ref.toMap())));
    final resp = await driver.rpcToHost(
      hostId,
      'POST',
      '/v1/sessions/$sessionId/artifacts',
      headers: {
        'content-type': 'application/json',
        'x-ziagent-platform': _platformHeader,
        'x-ziagent-form-factor': _formFactor,
      },
      body: bytes,
    );
    if (!resp.isOk) {
      final msg = resp.textBody().trim();
      throw StateError(msg.isEmpty ? '读取产物失败 (${resp.status})' : msg);
    }
    return resp.body;
  }

  @override
  Future<Map<Object?, Object?>> dispatchCommand(
    String sessionId,
    Map<String, Object?> command, {
    String? requestId,
    String entrypoint = 'mobile_chat',
  }) {
    // request_id 是命令意图 ID（服务端按其去重并绑定命令指纹），不是外层 RPC 关联号
    // （本传输 _rpcJson 无独立关联字段，顺序号此前正是充当此意图 ID）。调用方显式提供时
    // 原样透传（如 Submit 的 clientId、失败重试复用的首次意图 ID）；为空时铸新的安全随机
    // 意图 ID，使停止/编辑重提等不传 requestId 的变更调用也各有稳定且不可预测的意图 ID。
    final cleanRequestId = requestId?.trim() ?? '';
    final rid = cleanRequestId.isNotEmpty ? cleanRequestId : mintIntentId();
    return _rpcJson(
      'POST',
      '/v1/sessions/$sessionId/commands',
      headers: {'x-ziagent-entrypoint': entrypoint},
      body: {
        'request_id': rid,
        'command': command,
      },
    );
  }

  Future<({SessionSummary summary, SessionStateView? view})> openSessionWithView({
    String? workspace,
    String? name,
    String? resume,
    String? sessionDir,
    String entrypoint = 'mobile_chat',
    String? formFactor,
  }) async {
    final ff = formFactor ?? _formFactor;
    final kind =
        entrypoint == 'mobile_muse' || entrypoint == 'personal_companion'
            ? 'mobile_muse'
            : 'mobile_chat';
    final m = await _rpcJson(
      'POST',
      '/v1/sessions/open?include_view=1&window=true',
      headers: {
        'x-ziagent-entrypoint': entrypoint,
        'x-ziagent-form-factor': ff,
      },
      body: {
        'workspace': ?workspace,
        'name': ?name,
        'resume': ?resume,
        'session_dir': ?sessionDir,
        'include_view': true,
        'client': {
          'kind': kind,
          'interactive': true,
          'supports_images': true,
          'sidebar_preview': false,
          'visual_components': false,
          'platform': _platformHeader,
          'form_factor': ff,
        },
      },
    );
    return _parseOpenWithView(m);
  }

  Future<SessionSummary> openSession({
    String? workspace,
    String? name,
    String? resume,
    String? sessionDir,
    String entrypoint = 'mobile_chat',
    String formFactor = 'phone',
  }) async =>
      (await openSessionWithView(
        workspace: workspace,
        name: name,
        resume: resume,
        sessionDir: sessionDir,
        entrypoint: entrypoint,
        formFactor: formFactor,
      ))
          .summary;

  Future<void> closeSession(String sessionId) async {
    await _rpcJson('POST', '/v1/sessions/$sessionId/close', body: const {});
  }

  Future<void> deleteSession(String sessionId) async {
    await _rpcJson('DELETE', '/v1/sessions/$sessionId');
  }

  Future<void> deleteSavedSession({
    String? workspace,
    required String name,
    String? sessionDir,
  }) async {
    await _rpcJson(
      'POST',
      '/v1/sessions/saved/delete',
      body: {
        if (workspace != null && workspace.isNotEmpty) 'workspace': workspace,
        'name': name,
        if (sessionDir != null && sessionDir.isNotEmpty)
          'session_dir': sessionDir,
      },
    );
  }

  static ({SessionSummary summary, SessionStateView? view}) _parseOpenWithView(Map<Object?, Object?> m) =>
      m['summary'] is Map
          ? (summary: SessionSummary.fromMap(m['summary'] as Map), view: m['view'] is Map ? SessionStateView.fromFullView(m['view'] as Map) : null)
          : (summary: SessionSummary.fromMap(m), view: null);

  Future<void> archiveSession({
    String? sessionId, String? workspace, String? name, String? sessionDir, String? title,
  }) async {
    await _rpcJson('POST', '/v1/sessions/archive', body: ziSessionRefBody(sessionId: sessionId, workspace: workspace, name: name, sessionDir: sessionDir, title: title));
  }

  Future<List<SessionSummary>> listArchivedSessions() async {
    final m = await _rpcJson('GET', '/v1/sessions/archived');
    return [
      if (m['archived'] is List)
        for (final item in m['archived'] as List)
          if (item is Map) SessionSummary.fromMap(item),
    ];
  }

  Future<void> restoreArchivedSession({
    String? uniqueKey, String? sessionDir, String? sessionId,
  }) async {
    await _rpcJson('POST', '/v1/sessions/archived/restore', body: {
      if (uniqueKey != null && uniqueKey.isNotEmpty) 'unique_key': uniqueKey,
      if (sessionDir != null && sessionDir.isNotEmpty) 'session_dir': sessionDir,
      if (sessionId != null && sessionId.isNotEmpty) 'session_id': sessionId,
    });
  }

  Future<void> deleteArchivedSession({
    String? uniqueKey, String? workspace, String? name, String? sessionDir, String? sessionId,
  }) async {
    await _rpcJson('POST', '/v1/sessions/archived/delete', body: {
      ...ziSessionRefBody(sessionId: sessionId, workspace: workspace, name: name, sessionDir: sessionDir),
      if (uniqueKey != null && uniqueKey.isNotEmpty) 'unique_key': uniqueKey,
    });
  }

  Future<({SessionSummary summary, SessionStateView? view})> forkSessionWithView({
    String? sessionId, String? workspace, String? name, String? sessionDir, String? title,
  }) async =>
      _parseOpenWithView(await _rpcJson('POST', '/v1/sessions/fork?include_view=1&window=true', body: ziSessionRefBody(sessionId: sessionId, workspace: workspace, name: name, sessionDir: sessionDir, title: title)));

  Future<String> exportSessionMarkdown({
    String? sessionId, String? workspace, String? name, String? sessionDir, String? title,
  }) async =>
      ((await _rpcJson('POST', '/v1/sessions/export', body: ziSessionRefBody(sessionId: sessionId, workspace: workspace, name: name, sessionDir: sessionDir, title: title)))['markdown'] ?? '').toString();

  Future<
      ({
        String defaultWorkspace,
        String defaultParent,
        List<Map<Object?, Object?>> workspaces,
      })> fetchWorkspaces() async {
    final m = await _rpcJson('GET', '/v1/workspaces');
    return (
      defaultWorkspace: (m['default_workspace'] ?? '').toString(),
      defaultParent: (m['default_parent'] ?? '').toString(),
      workspaces: <Map<Object?, Object?>>[
        if (m['workspaces'] is List)
          for (final w in m['workspaces'] as List)
            if (w is Map) w.cast<Object?, Object?>(),
      ],
    );
  }

  Future<({String workspace, String name, SessionSummary? session})>
      createOrOpenProject({
    String? path,
    String? parent,
    String? name,
    bool createNew = true,
    bool initGit = true,
    bool createAgentsMd = true,
    bool openSession = true,
  }) async {
    final m = await _rpcJson(
      'POST',
      '/v1/workspaces/project',
      body: {
        if (path != null && path.isNotEmpty) 'path': path,
        if (parent != null && parent.isNotEmpty) 'parent': parent,
        if (name != null && name.isNotEmpty) 'name': name,
        'create_new': createNew,
        'init_git': initGit,
        'create_agents_md': createAgentsMd,
        'open_session': openSession,
      },
    );
    return (
      workspace: (m['workspace'] ?? '').toString(),
      name: (m['name'] ?? '').toString(),
      session: m['session'] is Map
          ? SessionSummary.fromMap(m['session'] as Map)
          : null,
    );
  }

  // ── Bot & Group Orchestrator API ─────────────────────────────────────────

  Future<({List<BotSummaryView> bots, BotGlobalSettingsView settings})>
      listBots() async {
    final m = await _rpcJson('GET', '/v1/bots');
    final bots = <BotSummaryView>[
      if (m['bots'] is List)
        for (final item in m['bots'] as List)
          if (item is Map) BotSummaryView.fromMap(item),
    ];
    BotGlobalSettingsView settings = const BotGlobalSettingsView();
    try {
      final sm = await _rpcJson('GET', '/v1/bot-settings');
      if (sm['settings'] is Map) {
        settings = BotGlobalSettingsView.fromMap(sm['settings'] as Map);
      }
    } catch (_) {}
    return (bots: bots, settings: settings);
  }

  Future<BotSummaryView> upsertBot(Map<String, Object?> req) async {
    final m = await _rpcJson('POST', '/v1/bots', body: req);
    return BotSummaryView.fromMap(m['bot'] is Map ? m['bot'] as Map : m);
  }

  Future<void> deleteBot(String scope, String name) async {
    await _rpcJson(
      'DELETE',
      '/v1/bots/${Uri.encodeComponent(scope)}/${Uri.encodeComponent(name)}',
    );
  }

  Future<({SessionSummary summary, SessionStateView? view})> openBotWithView(
    String scope,
    String name, {
    bool newTopic = false,
    String? topic,
  }) async {
    final m = await _rpcJson(
      'POST',
      '/v1/bots/${Uri.encodeComponent(scope)}/${Uri.encodeComponent(name)}/open?include_view=1',
      headers: {'x-ziagent-entrypoint': 'mobile_bot_admin'},
      body: {'new_topic': newTopic, 'topic': ?topic},
    );
    return _parseOpenWithView(m);
  }

  Future<List<BotSessionEntryView>> listBotSessions(
    String scope,
    String name, {
    bool includeArchived = true,
  }) async {
    final m = await _rpcJson(
      'GET',
      '/v1/bots/${Uri.encodeComponent(scope)}/${Uri.encodeComponent(name)}/sessions?include_archived=${includeArchived ? '1' : '0'}',
    );
    return [
      if (m['sessions'] is List)
        for (final s in m['sessions'] as List)
          if (s is Map) BotSessionEntryView.fromMap(s),
    ];
  }

  Future<List<BotSessionEntryView>> renameBotSession(String scope, String name, String topic, String title) async {
    final m = await _rpcJson(
      'POST',
      '/v1/bots/${Uri.encodeComponent(scope)}/${Uri.encodeComponent(name)}/sessions/rename',
      body: {'topic': topic, 'title': title},
    );
    return [
      if (m['sessions'] is List)
        for (final s in m['sessions'] as List)
          if (s is Map) BotSessionEntryView.fromMap(s),
    ];
  }

  Future<List<BotSessionEntryView>> archiveBotSession(String scope, String name, String topic, bool archived) async {
    final m = await _rpcJson(
      'POST',
      '/v1/bots/${Uri.encodeComponent(scope)}/${Uri.encodeComponent(name)}/sessions/archive',
      body: {'topic': topic, 'archived': archived},
    );
    return [
      if (m['sessions'] is List)
        for (final s in m['sessions'] as List)
          if (s is Map) BotSessionEntryView.fromMap(s),
    ];
  }

  Future<bool> deleteBotSession(String scope, String name, String topic) async {
    final m = await _rpcJson(
      'POST',
      '/v1/bots/${Uri.encodeComponent(scope)}/${Uri.encodeComponent(name)}/sessions/delete',
      body: {'topic': topic},
    );
    return m['deleted'] == true;
  }

  Future<List<GroupSummaryView>> listGroups() async {
    final m = await _rpcJson('GET', '/v1/groups');
    return [
      if (m['groups'] is List)
        for (final g in m['groups'] as List)
          if (g is Map) GroupSummaryView.fromMap(g),
    ];
  }

  Future<GroupViewState> _rpcGroupView(String method, String path, {Map<String, Object?>? body}) async {
    final m = await _rpcJson(method, path, body: body);
    return GroupViewState.fromMap(m['view'] is Map ? m['view'] as Map : m);
  }

  Future<GroupViewState> getGroup(String groupId) => _rpcGroupView('GET', '/v1/groups/$groupId');
  Future<GroupViewState> createGroup(Map<String, Object?> req) => _rpcGroupView('POST', '/v1/groups', body: req);
  Future<GroupViewState> updateGroup(String groupId, Map<String, Object?> req) => _rpcGroupView('PATCH', '/v1/groups/$groupId', body: req);
  Future<void> deleteGroup(String groupId) async { await _rpcJson('DELETE', '/v1/groups/$groupId'); }

  Future<GroupViewState> sendGroupMessage(String groupId, String text, {List<Map<String, String>> mentions = const [], String? replyToId}) =>
      _rpcGroupView('POST', '/v1/groups/$groupId/messages', body: {'text': text, 'mentions': mentions, 'reply_to_id': ?replyToId});

  Future<GroupViewState> stopGroupMember(String groupId, String botKey) =>
      _rpcGroupView('POST', '/v1/groups/$groupId/stop-member', body: {'bot_key': botKey});

  Future<GroupViewState> pauseGroup(String groupId, {required bool paused}) =>
      _rpcGroupView('POST', '/v1/groups/$groupId/pause', body: {'paused': paused});

  Future<GroupViewState> continueGroup(String groupId, {int? newLimit}) =>
      _rpcGroupView('POST', '/v1/groups/$groupId/continue', body: {'new_limit': ?newLimit});

  Future<GroupViewState> clearGroup(String groupId) =>
      _rpcGroupView('POST', '/v1/groups/$groupId/clear', body: const {});

  Future<void> relayGroupMessage(String fromGroupId, String toGroupId, String text) async {
    await _rpcJson('POST', '/v1/groups/$fromGroupId/relay', body: {'to_group_id': toGroupId, 'text': text});
  }

  // ── Model Admin API ──────────────────────────────────────────────────────

  Future<ModelAdminSnapshotView> fetchModelAdmin() async {
    final m = await _rpcJson('GET', '/v1/model-providers');
    return ModelAdminSnapshotView.fromMap(m);
  }

  Future<ModelAdminSnapshotView> _snapshotOrFetch(Map<Object?, Object?> m) async =>
      m['snapshot'] is Map ? ModelAdminSnapshotView.fromMap(m['snapshot'] as Map) : await fetchModelAdmin();

  Future<ModelAdminSnapshotView> setDefaultModel(String modelRef) async =>
      _snapshotOrFetch(await _rpcJson('POST', '/v1/default-model', body: {'model': modelRef}));

  Future<ModelAdminSnapshotView> updateModelPolicy({
    String? imageModel,
    int? defaultContextWindow,
    bool resetContextWindow = false,
    int? compactionSummaryPercent,
    int? compactionKeepPercent,
    String? globalEffort,
  }) async =>
      _snapshotOrFetch(await _rpcJson(
        'POST',
        '/v1/model-policy',
        body: {
          'image_model': ?imageModel,
          'default_context_window': ?defaultContextWindow,
          if (resetContextWindow) 'reset_context_window': true,
          'compaction_summary_percent': ?compactionSummaryPercent,
          'compaction_keep_percent': ?compactionKeepPercent,
          'global_effort': ?globalEffort,
        },
      ));

  Future<({int count, bool cached, ModelAdminSnapshotView snapshot})> syncModelsDev() async {
    final m = await _rpcJson('POST', '/v1/models-dev/sync', body: const {});
    final meta = m['meta'] is Map ? m['meta'] as Map : const {};
    return (
      count: (meta['count'] as num?)?.toInt() ?? 0,
      cached: meta['cached'] == true,
      snapshot: await _snapshotOrFetch(m),
    );
  }

  Future<DetectProviderProtocolResultView> detectProviderProtocol({
    String? providerId,
    required String baseUrl,
    String? apiKey,
  }) async =>
      DetectProviderProtocolResultView.fromMap(await _rpcJson(
        'POST',
        '/v1/model-providers/detect-protocol',
        body: {
          'provider_id': ?providerId,
          'base_url': baseUrl,
          'api_key': ?apiKey,
        },
      ));

  // ── Personal Companion & Dual-Local Sync / Chunked Blobs ─────────────────

  Future<({SessionSummary summary, SessionStateView? view})>
      openPersonalCompanionWithView({
    String? formFactor,
  }) async {
    final ff = formFactor ?? _formFactor;
    final m = await _rpcJson(
      'POST',
      '/v1/personal/open?include_view=1',
      headers: {
        'x-ziagent-entrypoint': 'mobile_muse',
        'x-ziagent-form-factor': ff,
      },
      body: const {},
    );
    return _parseOpenWithView(m);
  }

  Future<({CompanionStatusView status, List<DelegationRecordView> delegations})>
      fetchPersonalStatus() async {
    final m = await _rpcJson('GET', '/v1/personal/status');
    final status = m['status'] is Map
        ? CompanionStatusView.fromMap(m['status'] as Map)
        : const CompanionStatusView();
    final delegations = <DelegationRecordView>[
      if (m['active_delegations'] is List)
        for (final d in m['active_delegations'] as List)
          if (d is Map) DelegationRecordView.fromMap(d),
    ];
    return (status: status, delegations: delegations);
  }

  Future<List<DelegationRecordView>> listDelegations() async {
    final m = await _rpcJson('GET', '/v1/personal/delegations');
    return [
      if (m['delegations'] is List)
        for (final d in m['delegations'] as List)
          if (d is Map) DelegationRecordView.fromMap(d),
    ];
  }

  Future<({List<String> tags, String category, String source})>
      classifyPersonalEntry({
    required String kind,
    String? title,
    required String text,
    List<String> tags = const [],
  }) async {
    final m = await _rpcJson(
      'POST',
      '/v1/personal/classify',
      body: {
        'kind': kind,
        if (title != null && title.trim().isNotEmpty) 'title': title.trim(),
        'text': text,
        'tags': tags,
      },
    );
    final resTags = <String>[
      if (m['tags'] is List)
        for (final t in m['tags'] as List)
          if (t != null && t.toString().trim().isNotEmpty)
            t.toString().trim(),
    ];
    return (
      tags: resTags,
      category: (m['category'] ?? '').toString(),
      source: (m['source'] ?? 'heuristic').toString(),
    );
  }

  Future<bool> reactMomentNow(String postId) async {
    final m = await _rpcJson(
      'POST',
      '/v1/personal/moments/${Uri.encodeComponent(postId)}/react-now',
      body: const {},
    );
    return m['queued'] == true;
  }

  Future<({List<Map<Object?, Object?>> ops, int nextSeq, bool hasMore})>
      syncPull({required int sinceSeq, int limit = 64, String? hostId}) async {
    final m = await _rpcJson(
      'GET',
      '/v1/personal/sync/pull?since_seq=$sinceSeq&limit=$limit',
      hostId: hostId,
    );
    final ops = <Map<Object?, Object?>>[
      if (m['ops'] is List)
        for (final o in m['ops'] as List)
          if (o is Map) o.cast<Object?, Object?>(),
    ];
    final nextSeq =
        m['next_seq'] is num ? (m['next_seq'] as num).toInt() : sinceSeq;
    return (ops: ops, nextSeq: nextSeq, hasMore: m['has_more'] == true);
  }

  Future<int> syncPush(List<Map<String, Object?>> ops, {String? hostId}) async {
    if (ops.isEmpty) return 0;
    final m = await _rpcJson(
      'POST',
      '/v1/personal/sync/push',
      body: {'ops': ops},
      hostId: hostId,
    );
    return m['applied'] is num ? (m['applied'] as num).toInt() : ops.length;
  }

  /// 查询待传/断点续传分片状态：返回需上传 sha256 及已收字节偏移（0=全新）。
  Future<Map<String, int>> checkBlobOffsets(List<String> hashes, {bool thumb = false, String? hostId}) async {
    if (hashes.isEmpty) return const {};
    final m = await _rpcJson('POST', '/v1/personal/blobs/check', body: {'hashes': hashes, 'thumb': thumb}, hostId: hostId);
    final out = <String, int>{};
    if (m['missing'] is List) {
      for (final h in m['missing'] as List) {
        final s = h?.toString().trim() ?? '';
        if (s.isNotEmpty) out[s] = 0;
      }
    }
    if (m['partial'] is List) {
      for (final p in m['partial'] as List) {
        if (p is Map) {
          final s = p['sha256']?.toString().trim() ?? '';
          final rx = p['received_bytes'];
          if (s.isNotEmpty) out[s] = rx is num ? rx.toInt() : 0;
        }
      }
    }
    return out;
  }

  Future<Set<String>> checkMissingBlobs(List<String> hashes, {bool thumb = false, String? hostId}) async =>
      (await checkBlobOffsets(hashes, thumb: thumb, hostId: hostId)).keys.toSet();

  Future<void> _uploadChunks(String sha256Hex, int total, Future<Uint8List> Function(int offset, int size) readSlice, {bool thumb = false, String? hostId, int startOffset = 0}) async {
    const chunkSize = 256 * 1024;
    if (total <= 0) return;
    var offset = (startOffset > 0 && startOffset < total) ? startOffset : 0;
    while (offset < total) {
      final chunk = await readSlice(offset, (total - offset).clamp(1, chunkSize));
      if (chunk.isEmpty) break;
      final end = offset + chunk.length;
      final resp = await driver.rpcToHost(hostId, 'PUT', '/v1/personal/blobs/$sha256Hex?thumb=$thumb&offset=$offset&total_bytes=$total&final=${end >= total}', body: chunk);
      if (!resp.isOk) throw StateError('媒体分片上传失败 (${resp.status})');
      offset = end;
    }
  }

  /// `256 KiB` 可断点续传分片上传媒体文件，零拷贝切片，单帧绝不撑爆 QUIC 流控窗口。
  Future<void> uploadBlobChunked(String sha256Hex, Uint8List bytes, {bool thumb = false, String? hostId, int startOffset = 0}) =>
      _uploadChunks(sha256Hex, bytes.length, (off, n) async => Uint8List.sublistView(bytes, off, off + n), thumb: thumb, hostId: hostId, startOffset: startOffset);

  /// 按 `256 KiB` 窗口流式读取本地媒体文件逐片上传，避免整文件读入内存引发峰值膨胀。
  Future<void> uploadBlobFileChunked(String sha256Hex, File file, {bool thumb = false, String? hostId, int startOffset = 0}) async {
    final total = await file.length();
    if (total <= 0) return;
    final raf = await file.open();
    try {
      var pos = -1;
      await _uploadChunks(sha256Hex, total, (off, n) async {
        if (off != pos) await raf.setPosition(off);
        final buf = await raf.read(n);
        pos = off + buf.length;
        return buf;
      }, thumb: thumb, hostId: hostId, startOffset: startOffset);
    } finally {
      await raf.close();
    }
  }

  Future<Uint8List> downloadBlobChunked(
    String sha256Hex, {
    bool thumb = false,
  }) async {
    const chunkSize = 256 * 1024;
    final builder = BytesBuilder(copy: false);
    var offset = 0;
    while (true) {
      final path =
          '/v1/personal/blobs/$sha256Hex?thumb=$thumb&offset=$offset&len=$chunkSize';
      final resp = await driver.rpc('GET', path);
      if (!resp.isOk) {
        throw StateError('读取媒体分片失败 (${resp.status})');
      }
      if (resp.body.isEmpty) break;
      builder.add(resp.body);
      if (resp.body.length < chunkSize) break;
      offset += resp.body.length;
    }
    return builder.takeBytes();
  }

  @override
  Future<void> close() async {
    _pushStreamReady = false;
    _clearPushWaiters();
    await _sub.cancel();
    await _patchCtrl.close();
    await _catalogCtrl.close();
    await _groupCtrl.close();
    await _schedCtrl.close();
    await _personalCtrl.close();
    await _botCtrl.close();
    await _modelCtrl.close();
    await _telemetryCtrl.close();
    await _hostHintCtrl.close();
    await driver.close();
  }
}
