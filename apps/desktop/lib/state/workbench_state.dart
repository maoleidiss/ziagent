import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:isolate';
import 'dart:math' as math;
import 'dart:typed_data';

import 'package:flutter/widgets.dart' show WidgetsBinding;
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart'
    show ZiImageMediaCodec, ziClassifyFileAttachment, ziDecodeTextBytes, ziMarkdownCacheStats, ziTrimMarkdownCache;

import 'preview_terminal_model.dart';

import '../l10n/strings.g.dart';
import '../platform/window_bridge.dart';
import '../protocol/ipc_client.dart';
import '../protocol/wsl_backend_installer.dart';
import '../protocol/models.dart';
import '../services/desktop_logger.dart';
import '../services/window_settings.dart';
import '../theme/zi_theme.dart';

part 'workbench_state_models.dart';
part 'workbench_model_admin.dart';
part 'workbench_split_panes.dart';
part 'workbench_ops.dart';
part 'workbench_recovery.dart';
part 'workbench_state_commands.dart';

final workbenchProvider =
    NotifierProvider<WorkbenchNotifier, WorkbenchState>(WorkbenchNotifier.new);

class WorkbenchNotifier extends Notifier<WorkbenchState> with _WorkbenchModelAdmin, _WorkbenchSplitPanes, _WorkbenchOps, _WorkbenchRecovery, _WorkbenchCommands {
  bool _guideChecked = false;
  static final RegExp _uuidNameRe = RegExp(
    r'^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$',
    caseSensitive: false,
  );

  @override
  ZiIpcClient? _client;
  StreamSubscription<ZiIpcPatchEvent>? _patchSub;
  StreamSubscription<SessionCatalog>? _catSub;
  StreamSubscription<ZiModelCatalogChangedEvent>? _modelCatSub;
  StreamSubscription<Map<Object?, Object?>>? _groupSub;
  StreamSubscription<Map<Object?, Object?>>? _botSub;
  StreamSubscription<Map<Object?, Object?>>? _schedSub;
  StreamSubscription<Map<Object?, Object?>>? _gatewaySub;
  final StreamController<Map<Object?, Object?>> _gatewayEventsCtrl =
      StreamController<Map<Object?, Object?>>.broadcast();
  Stream<Map<Object?, Object?>> get gatewayEvents => _gatewayEventsCtrl.stream;
  final StreamController<ZiIpcPtyEvent> _ptyEventsCtrl =
      StreamController<ZiIpcPtyEvent>.broadcast();
  @override
  Stream<ZiIpcPtyEvent> get ptyEvents => _ptyEventsCtrl.stream;
  StreamSubscription<ZiIpcPtyEvent>? _ptySub;
  StreamSubscription<String>? _traySub;
  StreamSubscription<bool>? _visSub;
  Timer? _toastTimer;
  Timer? _idleTrimTimer;
  Timer? _activeTrimTimer;
  Timer? _hiddenTabSweepTimer;
  final Set<String> _historyLoadingSids = {};
  // 最近一次成功上滑回补的时间：宽限期内窗口修剪跳过该会话，避免刚回补的历史页被立即再裁。
  final Map<String, DateTime> _recentHistoryPageAt = {};
  // 上翻预取页缓存：后台预取的下一页（页尾与当前窗口起点相接时直接应用，滑到顶零等待）。
  final Map<String, ({int rev, int itemsOffset, int totalItems, List<DisplayItem> items})> _prefetchedHistoryPage = {};
  DateTime? _lastPreconnectAt;
  String? _lastPreconnectTarget;
  final Map<String, DateTime> _hiddenTabSince = {};
  @override
  final Set<String> _wakingHibernatedSids = {};
  static const Duration _hiddenTabHibernateAfter = Duration(seconds: 60);
  Process? _ownedDaemon;
  bool _daemonExited = true;
  @override
  bool _exitingAll = false;
  bool _sweepingAutoArchive = false;
  @override
  final Map<String, ({String title, int updatedMs})> _preservedSavedMeta = {};
  @override
  final Set<String> _hiddenDiskNames = {};
  @override
  final Set<String> _freshCreatedSessions = {};
  @override
  final Map<String, int> _localTabOpenedAtMs = {};
  @override
  final Map<String, DateTime> _catalogAbsentSince = {};
  @override
  final Set<String> _locallyClosedTabs = {};
  @override
  final Set<String> _closedWorkerSessions = {};
  @override
  final Map<String, ({String clientId, String text, List<String> cmds, List<PendingLocalAttachment> atts})> _lastPendingInput = {};
  @override
  final ZiAttachmentBytesCache _attachmentCache = ZiAttachmentBytesCache();
  @override
  final ZiAttachmentBytesCache _thumbCache = ZiAttachmentBytesCache(maxEntries: 32, maxBytes: 4 * 1024 * 1024);
  final Map<String, List<Uint8List?>> _optimisticImageCache = {};
  static const int _maxOptimisticCacheEntries = 24;

  @override
  void _cacheOptimisticImages(String clientId, List<Uint8List?> images) {
    if (clientId.isEmpty || !images.any((b) => b != null && b.isNotEmpty)) return;
    _optimisticImageCache.remove(clientId);
    _optimisticImageCache[clientId] = images;
    while (_optimisticImageCache.length > _maxOptimisticCacheEntries) {
      _optimisticImageCache.remove(_optimisticImageCache.keys.first);
    }
  }

  @override
  Uint8List? cachedAttachmentBytesSync(
    DisplayAttachment att, {
    String? clientId,
    int imageIndex = 0,
  }) {
    final hit = _attachmentCache.getSync(att);
    if (hit != null) return hit;
    if (clientId != null && clientId.isNotEmpty) {
      final optImgs = _optimisticImageCache[clientId];
      if (optImgs != null && imageIndex >= 0 && imageIndex < optImgs.length) {
        final bytes = optImgs[imageIndex];
        if (bytes != null && bytes.isNotEmpty) {
          _attachmentCache.put(ZiAttachmentBytesCache.cacheKey(att), bytes);
          return bytes;
        }
      }
    }
    return null;
  }

  bool get hasClient => _client != null;

  bool isHistoryLoading(String sessionId) => _historyLoadingSids.contains(sessionId);

  void preconnectModel([String? sessionId, String? modelReference]) {
    final c = _client;
    if (c == null) return;
    final sid = sessionId ?? state.activeSessionId;
    final key = '${sid ?? ''}:${modelReference ?? ''}';
    final now = DateTime.now();
    if (_lastPreconnectAt != null &&
        _lastPreconnectTarget == key &&
        now.difference(_lastPreconnectAt!) < const Duration(seconds: 40)) {
      return;
    }
    _lastPreconnectAt = now;
    _lastPreconnectTarget = key;
    unawaited(c.preconnect(sessionId: sid, modelReference: modelReference).catchError((_) {}));
  }

  // 仅在历史坐标系真正变化时作废在途分页。顺序以同一订阅的推送序号为准。
  final Map<String, int> _historyEpochs = {};
  final Map<String, (int, int)> _historyStreams = {};

  Future<bool> loadMoreHistory(String sessionId, {int limit = 60}) async {
    final c = _client;
    final cur = state.sessions[sessionId];
    if (c == null || cur == null || !cur.hasEarlierHistory || _historyLoadingSids.contains(sessionId)) {
      return false;
    }
    _historyLoadingSids.add(sessionId);
    try {
      final epoch = _historyEpochs[sessionId] ?? 0;
      // 预取页命中（页尾与当前窗口起点相接且总数坐标一致）直接应用，滑到顶零等待；未命中才现取。
      final cached = _prefetchedHistoryPage.remove(sessionId);
      final page = (cached != null && cached.itemsOffset + cached.items.length == cur.itemsOffset && cached.totalItems == cur.totalItems)
          ? (itemsOffset: cached.itemsOffset, totalItems: cached.totalItems, items: cached.items)
          : await c.loadHistoryBefore(sessionId, beforeIndex: cur.itemsOffset, limit: limit.clamp(1, 96));
      final latest = state.sessions[sessionId];
      // 坐标系失效只看快照代次：忙碌流式期间 eventRevision 高频递增，旧守卫会把整页误丢；
      // 压缩后的尾窗快照已递增代次并改变 itemsOffset，足以拦截过期页，尾部追加不改变更早页绝对下标。
      if (latest == null || latest.itemsOffset != cur.itemsOffset || (_historyEpochs[sessionId] ?? 0) != epoch || c != _client) return false;
      final merged = latest.prependHistoryPage(
        pageOffset: page.itemsOffset,
        totalCount: page.totalItems,
        pageItems: page.items,
      );
      if (identical(merged, latest)) return false;
      state = state.copyWith(
        sessions: Map<String, SessionStateView>.of(state.sessions)..[sessionId] = merged,
      );
      _recentHistoryPageAt[sessionId] = DateTime.now();
      return true;
    } catch (e) {
      DesktopLogger.warn('session', 'loadMoreHistory($sessionId) failed: $e');
      return false;
    } finally {
      _historyLoadingSids.remove(sessionId);
    }
  }

  /// 后台预取下一页更早历史（只缓存不应用）：上翻加载完成后调用，
  /// 下一次滑到顶直接命中缓存页，滚动不再逐页干等服务端往返。
  Future<void> prefetchEarlierHistory(String sessionId) async {
    final c = _client;
    final cur = state.sessions[sessionId];
    if (c == null || cur == null || !cur.hasEarlierHistory || _historyLoadingSids.contains(sessionId)) {
      return;
    }
    final epoch = _historyEpochs[sessionId] ?? 0;
    final cached = _prefetchedHistoryPage[sessionId];
    if (cached != null && cached.itemsOffset + cached.items.length == cur.itemsOffset && cached.totalItems == cur.totalItems) return;
    try {
      final page = await c.loadHistoryBefore(sessionId, beforeIndex: cur.itemsOffset, limit: 96);
      final latest = state.sessions[sessionId];
      if (page.items.isEmpty || c != _client || latest == null || latest.itemsOffset != cur.itemsOffset || (_historyEpochs[sessionId] ?? 0) != epoch) return;
      _prefetchedHistoryPage.remove(sessionId);
      if (_prefetchedHistoryPage.length >= 4) _prefetchedHistoryPage.remove(_prefetchedHistoryPage.keys.first);
      _prefetchedHistoryPage[sessionId] = (rev: cur.eventRevision, itemsOffset: page.itemsOffset, totalItems: page.totalItems, items: page.items);
    } catch (_) {
      // 预取失败静默：下次上翻走常规现取路径。
    }
  }

  static bool _willStartUserTurn(String clean, List<String> cmds, List<PendingLocalAttachment> atts) =>
      ziWillStartUserTurn(clean, cmds, hasAttachments: atts.isNotEmpty);

  @override
  WorkbenchState _stateWithoutSessions(
    Iterable<String> sids, {
    required List<String> openTabs,
    required String? activeSessionId,
    List<SavedSessionEntry>? savedSessions,
  }) {
    final ids = sids.toSet();
    for (final sid in ids) {
      _flushSessionDraftSync(sid);
      _appliedDrafts.remove(sid);
      _prefetchedHistoryPage.remove(sid);
    }
    Map<String, V> prune<V>(Map<String, V> m) {
      if (ids.isEmpty || !ids.any(m.containsKey)) return m;
      return Map<String, V>.of(m)..removeWhere((k, _) => ids.contains(k));
    }
    var split = state.split;
    for (final sid in ids) {
      split = _pruneSplitForRemoved(split, sessionId: sid);
    }
    _closedWorkerSessions.removeAll(ids);
    for (final sid in ids) {
      _hiddenTabSince.remove(sid);
      _wakingHibernatedSids.remove(sid);
    }
    return state.copyWith(
      openTabs: openTabs,
      activeSessionId: activeSessionId,
      clearActiveSession: activeSessionId == null,
      savedSessions: savedSessions,
      sessions: prune(state.sessions),
      freshNewSessionIds: Set<String>.of(state.freshNewSessionIds)..removeAll(ids),
      knownSessionTitles: prune(state.knownSessionTitles),
      hibernatedTitles: prune(state.hibernatedTitles),
      sessionNames: prune(state.sessionNames),
      sessionWorkspaces: prune(state.sessionWorkspaces),
      previews: prune(state.previews),
      sessionUpdatedMs: prune(state.sessionUpdatedMs),
      drafts: prune(state.drafts),
      activeCommands: prune(state.activeCommands),
      attachments: prune(state.attachments),
      optimisticInputs: prune(state.optimisticInputs),
      sessionRetryErrors: prune(state.sessionRetryErrors),
      settledAgentSignatures: prune(state.settledAgentSignatures),
      botSessionKeys: prune(state.botSessionKeys),
      split: split,
    );
  }

  @override
  Map<String, List<OptimisticInput>> _dropOptimistic(
    Map<String, List<OptimisticInput>> cur,
    String sid,
    String clientId,
  ) {
    final list = cur[sid];
    if (list == null || list.isEmpty) return cur;
    final next = list.where((e) => e.clientId != clientId).toList(growable: false);
    return next.isEmpty ? _mapWithout(cur, sid) : _mapWith(cur, sid, next);
  }

  Map<String, List<OptimisticInput>> _reconcileOptimistic(
    Map<String, List<OptimisticInput>> cur,
    String sid,
    SessionStateView? nextSession,
  ) {
    if (nextSession != null && _optimisticImageCache.isNotEmpty) {
      bool warmFrom(String? cid, List<DisplayAttachment> atts) {
        if (cid == null || cid.isEmpty) return false;
        final optImgs = _optimisticImageCache[cid];
        if (optImgs == null) return false;
        final imgAtts = [for (final a in atts) if (a.kind == 'image') a];
        var allCached = imgAtts.isNotEmpty;
        for (var i = 0; i < imgAtts.length && i < optImgs.length; i++) {
          final bytes = optImgs[i];
          final key = ZiAttachmentBytesCache.cacheKey(imgAtts[i]);
          if (bytes != null && bytes.isNotEmpty && key.isNotEmpty) {
            _attachmentCache.put(key, bytes);
          } else if (key.isEmpty) {
            allCached = false;
          }
        }
        return allCached && imgAtts.length >= optImgs.length;
      }
      for (final it in nextSession.items) {
        if (it.kind == 'user' && it.clientId != null) {
          if (warmFrom(it.clientId, it.attachments)) {
            _optimisticImageCache.remove(it.clientId);
          }
        }
      }
      for (final p in nextSession.pendingInputs) {
        warmFrom(p.requestId, p.attachments);
      }
    }
    final list = cur[sid];
    if (list == null || list.isEmpty || nextSession == null) return cur;
    final seenIds = <String>{
      for (final it in nextSession.items)
        if (it.kind == 'user' && it.clientId != null) it.clientId!,
      for (final p in nextSession.pendingInputs)
        if (p.requestId != null) p.requestId!,
    };
    if (seenIds.isEmpty) return cur;
    final remaining = list.where((opt) => !seenIds.contains(opt.clientId)).toList(growable: false);
    if (remaining.length == list.length) return cur;
    return remaining.isEmpty ? _mapWithout(cur, sid) : _mapWith(cur, sid, remaining);
  }

  static Map<K, V> _mapWith<K, V>(Map<K, V> base, K key, V value) =>
      Map<K, V>.of(base)..[key] = value;

  static Map<K, V> _mapWithout<K, V>(Map<K, V> base, K key) =>
      Map<K, V>.of(base)..remove(key);

  static String _localDateYmd([DateTime? dt]) {
    final now = dt ?? DateTime.now();
    final y = now.year.toString().padLeft(4, '0');
    final m = now.month.toString().padLeft(2, '0');
    final d = now.day.toString().padLeft(2, '0');
    return '$y-$m-$d';
  }

  static File? _defaultWorkspaceOverrideFile([String? backendId]) {
    final localDir = DesktopLogger.resolveBackendLocalDir(backendId);
    if (localDir == null) return null;
    return File('${localDir.path}${Platform.pathSeparator}default_workspace');
  }

  static File? _defaultWorkspaceExplicitMarkerFile([String? backendId]) {
    final overrideFile = _defaultWorkspaceOverrideFile(backendId);
    if (overrideFile == null) return null;
    return File('${overrideFile.path}.explicit');
  }

  // Mirrors windows_workspace_root in daemon_catalog.rs. Installer upgrades swap
  // the current[-instance] slot; build trees and TEMP can disappear at any time.
  static Directory windowsWorkspaceRoot(Directory dir, Directory temp, Directory ziHome) {
    final sep = Platform.pathSeparator;
    final path = dir.path.toLowerCase().replaceAll('/', sep);
    final tmp = temp.path.toLowerCase().replaceAll('/', sep);
    final leaf = ziPathLeaf(path);
    var root = dir;
    if (!File('${dir.path}$sep.ziagent-setup.json').existsSync()) {
      if ((leaf == 'current' || leaf.startsWith('current-') || leaf == 'pending') && ziPathLeaf(dir.parent.path).toLowerCase() == 'desktop') {
        root = dir.parent;
      } else if (path == tmp || path.startsWith('$tmp$sep') || path.contains('${sep}target$sep') || path.contains('${sep}build${sep}windows$sep')) {
        root = Directory('${ziHome.path}${sep}desktop');
      }
    }
    return Directory('${root.path}${sep}Workspaces');
  }

  static final String _dailyWorkspaceRoot = Platform.isWindows
      ? windowsWorkspaceRoot(File(Platform.resolvedExecutable).parent, Directory.systemTemp,
          DesktopLogger.resolveZiHomeDir() ?? File(Platform.resolvedExecutable).parent).path
      : '${Platform.environment['HOME'] ?? Directory.current.path}/ziagent';

  static ({String path, bool custom}) _workspacePreference(String id, String raw, String? remoteHome) {
    final value = raw.trim();
    final wsl = id.startsWith('wsl:');
    if (wsl || !Platform.isWindows ? ZiBackendPath.isPosixAbs(value) : ZiBackendPath.isWindowsAbs(value)) {
      return (path: value, custom: true);
    }
    if (wsl) {
      final h = (remoteHome ?? '').trim().replaceAll(RegExp(r'/+$'), '');
      return (path: h.isNotEmpty ? '$h/ziagent/${_localDateYmd()}' : '', custom: false);
    }
    return (path: '$_dailyWorkspaceRoot${Platform.pathSeparator}${_localDateYmd()}', custom: false);
  }

  // Bootstrap seed only. No probing/creating a potentially remote custom path on
  // the UI isolate. Older explicit preferences may not have a .explicit marker.
  static ({String path, bool custom}) resolveDefaultLocalWorkspace({String? backendId, String? remoteHome}) {
    final id = DesktopLogger.sanitizeBackendKey(backendId ?? DesktopLogger.activeBackendId);
    var raw = '';
    try {
      raw = _defaultWorkspaceOverrideFile(id)?.readAsStringSync() ?? '';
    } on FileSystemException catch (_) {}
    return _workspacePreference(id, raw, remoteHome);
  }

  int _workspaceRead = 0;
  StreamSubscription<FileSystemEvent>? _workspaceWatch;
  Timer? _workspaceDebounce;

  Future<String> _refreshDefaultWorkspace(ZiIpcClient c) async {
    final generation = ++_workspaceRead;
    final file = _defaultWorkspaceOverrideFile(c.backendId);
    var raw = '';
    try {
      if (file != null) raw = await file.readAsString();
    } on PathNotFoundException {
      // Reset or first run.
    } on FileSystemException catch (e) {
      DesktopLogger.warn('workspace', 'Cannot read workspace preference: $e');
      return ref.mounted ? state.defaultWorkspace : '';
    }
    if (!ref.mounted || !identical(c, _client)) return '';
    if (generation != _workspaceRead) return state.defaultWorkspace;
    final next = _workspacePreference(c.backendId, raw, c.isWslBackend ? c.remoteHome : null);
    if (state.defaultWorkspace != next.path || state.hasCustomWorkspace != next.custom) {
      state = state.copyWith(defaultWorkspace: next.path, hasCustomWorkspace: next.custom,
          recentWorkspaces: _mergeRecentWorkspaces(state.recentWorkspaces, next.path));
    }
    return next.path;
  }

  Future<void> _watchWorkspace(ZiIpcClient c) async {
    final file = _defaultWorkspaceOverrideFile(c.backendId);
    if (file == null) return;
    try {
      await file.parent.create(recursive: true);
      if (!ref.mounted || !identical(_client, c)) return;
      _workspaceWatch = file.parent.watch().listen((e) {
        if (e.path != file.path && !(e is FileSystemMoveEvent && e.destination == file.path)) return;
        _workspaceDebounce?.cancel();
        _workspaceDebounce = Timer(const Duration(milliseconds: 35), () => _refreshDefaultWorkspace(c));
      }, onError: (Object e) => DesktopLogger.warn('workspace', 'Workspace watch failed: $e'));
    } on FileSystemException catch (e) {
      DesktopLogger.warn('workspace', 'Workspace watch unavailable: $e');
    }
    if (ref.mounted && identical(_client, c)) await _refreshDefaultWorkspace(c);
  }

  @override
  void _cancelStreams() {
    _workspaceRead++;
    _workspaceDebounce?.cancel();
    unawaited(_workspaceWatch?.cancel()); _workspaceWatch = null;
    unawaited(_patchSub?.cancel()); _patchSub = null;
    _historyStreams.clear();
    _prefetchedHistoryPage.clear();
    unawaited(_catSub?.cancel()); _catSub = null;
    unawaited(_modelCatSub?.cancel()); _modelCatSub = null;
    unawaited(_groupSub?.cancel()); _groupSub = null;
    unawaited(_botSub?.cancel()); _botSub = null;
    unawaited(_schedSub?.cancel()); _schedSub = null;
    unawaited(_gatewaySub?.cancel()); _gatewaySub = null;
  }

  StreamSubscription<bool>? _focusSyncSub;

  @override
  WorkbenchState build() {
    ZiWindowBridge.beforeSecondaryClose = disconnectForWindowClose;
    _traySub = ZiWindowBridge.onTrayAction.listen(_onTrayAction);
    _visSub = ZiWindowBridge.onVisibilityChanged.listen(_onWindowVisibilityChanged);
    _focusSyncSub = ZiWindowBridge.onFocusChanged.listen((focused) {
      if (!focused) {
        _flushOnBlur();
      } else {
        final client = _client;
        if (client != null) unawaited(_refreshDefaultWorkspace(client));
        if (state.activeSessionId != null) unawaited(_restoreDraftIntoState(state.activeSessionId!, refreshFromDisk: true));
      }
    });
    ref.listen<bool>(themePrefsProvider.select((p) => p.preventSleep), (_, next) => syncPreventSleep(next));
    ref.listen<String>(themePrefsProvider.select((p) => p.autoArchiveDays), (_, _) => unawaited(_sweepAutoArchive()));
    ref.onDispose(() {
      if (ZiWindowBridge.beforeSecondaryClose == disconnectForWindowClose) ZiWindowBridge.beforeSecondaryClose = null;
      _toastTimer?.cancel(); _idleTrimTimer?.cancel();
      _activeTrimTimer?.cancel(); _hiddenTabSweepTimer?.cancel();
      _flushAllPersistenceSync();
      ZiWindowBridge.unregisterSecondaryWindow();
      _disposeRecoveryResources();
      unawaited(_traySub?.cancel()); unawaited(_visSub?.cancel()); unawaited(_focusSyncSub?.cancel());
      _cancelStreams();
      unawaited(_ptySub?.cancel());
      unawaited(_ptyEventsCtrl.close());
      unawaited(_gatewayEventsCtrl.close()); unawaited(_client?.close());
      // 守护进程常驻：关闭窗口不再杀掉后端，手机端连接不随桌面重启而中断；
      // 升级/卸载由 install-ziagent.ps1 按安装目录停止进程。
    });
    _activeTrimTimer = Timer.periodic(const Duration(seconds: 60), (_) => _runActivePeriodicMemoryTrim());
    _hiddenTabSweepTimer = Timer.periodic(const Duration(seconds: 20), (_) => _sweepCompletelyHiddenIdleTabs());
    // 冷启动恢复未完成前禁止一切标签落盘：首帧焦点事件可能抢在连接守护进程之前触发
    // 同步落盘，把空初始状态覆盖进 tabs.json → 重启后恢复读到空白名单只剩新对话。
    _bootRestorePending = true;
    final savedBackend = DesktopLogger.loadSavedBackendId();
    DesktopLogger.setActiveBackendId(savedBackend);
    _watchDrafts();
    final ui = _loadUiStateSync();
    // 首帧即恢复上次界面：同步读本地存档种入标签/分屏/预览/侧栏清单/标题，
    // 后端连上后由 _restorePersistedTabsOnConnect 按真实目录对齐改映射（只读种子、不写盘）。
    final seed = _seedBootSnapshot();
    Future.microtask(_bootstrap);
    Future.microtask(() {
      for (final sid in seed.openTabs) {
        unawaited(_restoreDraftIntoState(sid, name: seed.sessionNames[sid], workspace: seed.sessionWorkspaces[sid]));
      }
    });
    final initWs = resolveDefaultLocalWorkspace(backendId: savedBackend);
    return WorkbenchState(
      connecting: true,
      activeBackendId: savedBackend,
      workspace: initWs.path,
      defaultWorkspace: initWs.path,
      hasCustomWorkspace: initWs.custom,
      recentWorkspaces: initWs.path.isNotEmpty ? [initWs.path] : const [],
      openTabs: seed.openTabs,
      activeSessionId: seed.activeSessionId,
      sessionNames: seed.sessionNames,
      sessionWorkspaces: seed.sessionWorkspaces,
      knownSessionTitles: seed.knownSessionTitles,
      sessionUpdatedMs: seed.sessionUpdatedMs,
      savedSessions: seed.savedSessions,
      freshNewSessionIds: seed.freshNewSessionIds,
      botSessionKeys: seed.botSessionKeys,
      split: seed.split,
      previews: seed.previews,
      sidebarVisible: ui.sidebarVisible ?? true,
      sidebarWidth: ui.sidebarWidth ?? 254.0,
      sidebarGroupMode: ui.sidebarGroupMode ?? 'time',
      sidebarNavMode: ui.sidebarNavMode ?? 'sessions',
      sidebarGroupExpanded: ui.sidebarGroupExpanded,
      pinnedSessionKeys: ui.pinnedSessionKeys,
      hiddenProjectWorkspaces: ui.hiddenProjectWorkspaces,
    );
  }

  static bool _sameWorkspacePath(String a, String b) {
    final na = a.trim().replaceAll(RegExp(r'[\\/]+$'), ''), nb = b.trim().replaceAll(RegExp(r'[\\/]+$'), '');
    if (na.isEmpty || nb.isEmpty) return na == nb;
    if (na.startsWith('/') || nb.startsWith('/')) return na == nb;
    return Platform.isWindows ? na.toLowerCase() == nb.toLowerCase() : na == nb;
  }

  static List<String> _mergeRecentWorkspaces(List<String> existing, String next) {
    final clean = next.trim().replaceAll(RegExp(r'[\\/]+$'), '');
    if (clean.isEmpty) return existing;
    return List.unmodifiable([clean, for (final item in existing) if (!_sameWorkspacePath(item, clean)) item].take(8));
  }

  void _onWindowVisibilityChanged(bool visible) {
    if (!visible) {
      _flushOnBlur();
      unawaited(cancelPendingPairingIfAny());
    }
  }

  void _onTrayAction(String action) {
    switch (action) {
      case 'newSession': unawaited(newSession());
      case 'openSettings': toggleSettings(true);
      case 'restartDaemon': unawaited(restartDaemon());
      case 'quitAll': unawaited(shutdownAndExitAll());
    }
  }

  Future<void> _closeAllAndDisconnect(ZiIpcClient? c) async {
    if (c == null || c.isClosed) return;
    for (final sid in List.of(state.openTabs)) {
      try { await c.closeSession(sid).timeout(const Duration(milliseconds: 280)); } catch (_) {}
    }
    try { await c.close().timeout(const Duration(milliseconds: 600)); } catch (_) {}
    await Future<void>.delayed(const Duration(milliseconds: 80));
  }

  Future<void> disconnectForWindowClose() async {
    _toastTimer?.cancel(); _idleTrimTimer?.cancel();
    _activeTrimTimer?.cancel(); _hiddenTabSweepTimer?.cancel();
    await _flushBeforeDisconnect();
    // 独立窗口干净关闭 → 注销登记（异常关闭不走这里，重启时才会复活）。
    ZiWindowBridge.unregisterSecondaryWindow();
    _disposeRecoveryResources();
    unawaited(ZiWindowBridge.setPreventSleep(false));
    _cancelStreams();
    final c = _client; _client = null;
    if (c != null && !c.isClosed) {
      // 关窗前逐个通知守护关闭本窗会话：守护按全局订阅计数保护（主窗仍订阅时不会真关），
      // 转移来的会话归零后转 saved 并推送目录变更，主窗左栏记录立即恢复（此前只关 socket 致记录消失约 90 秒）。
      for (final sid in List.of(state.openTabs)) {
        try { await c.closeSession(sid).timeout(const Duration(milliseconds: 280)); } catch (_) {}
      }
      try { await c.close().timeout(const Duration(milliseconds: 800)); } catch (_) {}
      // 让 Dart EventHandler 线程与 WinSock AF_UNIX 完成底层句柄释放后再退出进程。
      await Future<void>.delayed(const Duration(milliseconds: 120));
    }
  }

  Future<void> shutdownAndExitAll() async {
    if (_exitingAll) return;
    _exitingAll = true;
    _toastTimer?.cancel(); _idleTrimTimer?.cancel();
    _activeTrimTimer?.cancel(); _hiddenTabSweepTimer?.cancel();
    await _flushBeforeDisconnect();
    _disposeRecoveryResources();
    unawaited(ZiWindowBridge.setPreventSleep(false));
    final c = _client, daemonPid = (c != null && c.isWslBackend) ? 0 : (c?.daemonPid ?? _ownedDaemon?.pid ?? 0);
    _cancelStreams();
    await _closeAllAndDisconnect(c);
    _client = null; _ownedDaemon = null;
    await ZiWindowBridge.forceExit(daemonPid);
  }

  @override
  Future<T?> _withClient<T>(Future<T> Function(ZiIpcClient c) fn, {String? errPrefix, bool toastOffline = false}) async {
    final c = _client;
    if (c == null) {
      if (toastOffline) showToast('尚未连接 ZiAgent 守护进程');
      return null;
    }
    try {
      return await fn(c);
    } catch (e, st) {
      if (errPrefix != null) {
        DesktopLogger.warn('wb', '$errPrefix: $e\n$st');
        showToast('$errPrefix：$e');
      }
      return null;
    }
  }

  Future<List<ZiBackendProfile>> refreshAvailableBackends({bool probeWsl = true}) async {
    final list = await DaemonDiscovery.discoverBackends(probeWslDaemons: probeWsl);
    state = state.copyWith(availableBackends: list);
    return list;
  }

  Future<bool> _tryConnectClient(ZiIpcClient client, {List<String>? resumeNames}) async {
    // 每次连接尝试都重新进入启动恢复窗口（订阅流在恢复开始前就可能收到目录推送/焦点事件）。
    _bootRestorePending = true;
    try {
      _client = client;
      _listenClientDisconnect(client);
      if (!client.isWslBackend) {
        unawaited(ZiWindowBridge.trackDaemonPid(client.daemonPid));
      }
      _cancelStreams();
      unawaited(_watchWorkspace(client));
      _patchSub = client.patches.listen(_onPatch, onError: (Object e, StackTrace st) => DesktopLogger.error('ipc', 'Patch stream error', e, st));
      _catSub = client.catalogUpdates.listen(_onCatalog, onError: (Object e, StackTrace st) => DesktopLogger.error('ipc', 'Catalog stream error', e, st));
      _modelCatSub = client.modelCatalogUpdates.listen(_onModelCatalogChanged, onError: (Object e, StackTrace st) => DesktopLogger.error('ipc', 'Model catalog stream error', e, st));
      _groupSub = client.groupEvents.listen(_onGroupEvent, onError: (Object e, StackTrace st) => DesktopLogger.error('ipc', 'Group stream error', e, st));
      _botSub = client.botEvents.listen(_onBotEvent, onError: (Object e, StackTrace st) => DesktopLogger.error('ipc', 'Bot stream error', e, st));
      _schedSub = client.scheduleEvents.listen(_onScheduleEvent, onError: (Object e, StackTrace st) => DesktopLogger.error('ipc', 'Schedule stream error', e, st));
      _gatewaySub = client.gatewayEvents.listen(_onGatewayEvent, onError: (Object e, StackTrace st) => DesktopLogger.error('ipc', 'Gateway stream error', e, st));
      unawaited(_ptySub?.cancel());
      _ptySub = client.ptyEvents.listen((ev) {
        if (!_ptyEventsCtrl.isClosed) _ptyEventsCtrl.add(ev);
      });
      final cat = client.initialCatalog ?? await client.listSessions();
      DesktopLogger.info('boot', 'Connected (${client.transportName}/${client.backendId}) open=${cat.open.length} saved=${cat.saved.length}');
      var resolvedWs = client.isWslBackend
          ? resolveDefaultLocalWorkspace(backendId: client.backendId, remoteHome: client.remoteHome)
          : resolveDefaultLocalWorkspace(backendId: 'local');
      var activeCat = cat;
      if (client.isWslBackend) {
        // 与本机一致：显式自定义才推回服务端；默认（每日目录）则把服务端被项目切换
        // 污染的存量默认重置回每日目录，禁止再把服务端工作区当默认采纳。
        if (!_sameWorkspacePath(cat.workspace, resolvedWs.path) && !ZiWindowBridge.isSecondaryWindow && (resolvedWs.custom || cat.workspace.isNotEmpty)) {
          try {
            final synced = await client.setDefaultWorkspace(resolvedWs.custom ? resolvedWs.path : null);
            if (synced.workspace.isNotEmpty) {
              resolvedWs = (path: synced.workspace, custom: synced.custom);
              activeCat = await client.listSessions();
            }
          } catch (_) {}
        }
      } else if (!_sameWorkspacePath(cat.workspace, resolvedWs.path) && !ZiWindowBridge.isSecondaryWindow) {
        try {
          final synced = await client.setDefaultWorkspace(resolvedWs.custom ? resolvedWs.path : null);
          if (synced.workspace.isNotEmpty) {
            resolvedWs = (path: synced.workspace, custom: synced.custom);
            activeCat = await client.listSessions();
          }
        } catch (_) {}
      }
      final nameMap = Map<String, String>.of(state.sessionNames);
      final wsMap = Map<String, String>.of(state.sessionWorkspaces);
      final titleMap = Map<String, String>.of(state.knownSessionTitles);
      final freshIds = Set<String>.of(state.freshNewSessionIds);
      final tsMap = _mergeCatalogTimestamps(activeCat, state.sessionUpdatedMs);
      for (final s in activeCat.open) {
        if (s.name.isNotEmpty) nameMap[s.sessionId] = s.name;
        if (s.workspace.isNotEmpty) wsMap[s.sessionId] = s.workspace;
        if (s.title.trim().isNotEmpty) {
          titleMap[s.sessionId] = s.title.trim();
          freshIds.remove(s.sessionId);
        }
      }
      state = state.copyWith(
        connected: true,
        connecting: false,
        switchingBackend: false,
        activeBackendId: client.backendId,
        transportName: client.transportName,
        workspace: resolvedWs.path,
        hasCustomWorkspace: resolvedWs.custom,
        recentWorkspaces: _mergeRecentWorkspaces(state.recentWorkspaces, resolvedWs.path),
        sessionNames: nameMap,
        sessionWorkspaces: wsMap,
        knownSessionTitles: titleMap,
        freshNewSessionIds: freshIds,
        sessionUpdatedMs: tsMap,
        savedSessions: _bootRestorePending ? _unionSavedCatalog(state.savedSessions, _normalizeSavedCatalog(activeCat.saved)) : _normalizeSavedCatalog(activeCat.saved),
        defaultModel: client.initialDefaultModel.isNotEmpty ? client.initialDefaultModel : state.defaultModel,
        defaultModelCatalog: client.initialModelCatalog.isNotEmpty ? client.initialModelCatalog : state.defaultModelCatalog,
        defaultProviders: client.initialConfiguredProviders.isNotEmpty ? client.initialConfiguredProviders : state.defaultProviders,
        modelCatalogRevision: state.modelCatalogRevision + 1,
      );
      final launch = ZiWindowBridge.launchConfig;
      final isSecondary = ZiWindowBridge.isSecondaryWindow;
      if (launch.hasExplicitTarget) {
        await _applyLaunchTarget(client, activeCat, launch);
      } else if (isSecondary) {
        await newSession();
      } else {
        await _restorePersistedTabsOnConnect(client, activeCat, resumeNames: resumeNames);
      }
      // 恢复决策完成，解除落盘封锁并把当前（已恢复）布局立即写盘。
      _bootRestorePending = false;
      _scheduleTabsPersist();
      // 主窗口恢复的最后一步：把异常关闭残留的独立窗口按登记表重新拉起（一次性）。
      if (!isSecondary && !launch.hasExplicitTarget) {
        unawaited(ZiWindowBridge.restoreSecondaryWindows());
      }
      unawaited(refreshBots());
      unawaited(refreshGroups());
      if (!isSecondary) {
        unawaited(refreshBotSettings());
        final offerGuide = !_guideChecked && state.canOfferModelGuide(seen: _modelGuideSeen, targeted: launch.hasExplicitTarget);
        _guideChecked = true;
        final initialTab = state.activeSessionId;
        unawaited(refreshModelAdmin(onEmpty: !offerGuide ? null : () {
          if (state.activeSessionId != initialTab || !state.canOfferModelGuide(seen: _modelGuideSeen, targeted: false)) return;
          state = state.copyWith(settingsOpen: true, settingsSection: 'models', sidebarVisible: true, modelGuide: true);
          _rememberModelGuide();
        }));
        unawaited(refreshArchivedSessions());
        unawaited(refreshConnectionOverview());
      }
      return true;
    } catch (e) {
      DesktopLogger.warn('boot', 'Connect post-handshake failed: $e');
      if (identical(_client, client)) _client = null;
      await client.close();
      return false;
    }
  }

  @override
  Future<bool> _connectExistingOnly({List<String>? resumeNames}) async {
    final backendId = DesktopLogger.activeBackendId;
    if (backendId.startsWith('wsl:')) return false;
    final disc = await DaemonDiscovery.readDefault();
    return disc != null && await _tryConnect(disc, resumeNames: resumeNames);
  }

  @override
  Future<void> _connectOrSpawn({List<String>? resumeNames, String? spawnFailMsg}) async {
    final backendId = DesktopLogger.activeBackendId;
    if (backendId.startsWith('wsl:')) {
      final distro = backendId.substring(4);
      final inst = DesktopLogger.sanitizeInstanceName(
        ZiWindowBridge.launchConfig.instanceName ?? Platform.environment['ZIAGENT_INSTANCE'],
      );
      final cached = state.availableBackends.cast<ZiBackendProfile?>().firstWhere(
            (b) => b != null && b.id == backendId,
            orElse: () => null,
          );
      final client = await ZiIpcClient.connectWslStdio(
        distro: distro,
        daemonBin: cached?.daemonBin,
        workspace: ZiBackendPath.isPosixAbs(state.workspace) ? state.workspace : null,
        instanceName: inst,
      );
      if (!await _tryConnectClient(client, resumeNames: resumeNames)) {
        throw ZiIpcException(spawnFailMsg ?? '连接 WSL ($distro) ziagent-daemon 失败');
      }
      return;
    }
    var disc = await DaemonDiscovery.readDefault();
    if (disc == null || !(await _tryConnect(disc, resumeNames: resumeNames))) {
      DesktopLogger.info('boot', 'No active daemon or connect failed, spawning local daemon');
      await _spawnLocalDaemon();
      disc = await DaemonDiscovery.readDefault();
      if (disc == null || !(await _tryConnect(disc, resumeNames: resumeNames))) {
        throw ZiIpcException(spawnFailMsg ?? '未能连接到 ziagent-daemon，请检查模型配置或稍后重试');
      }
    }
  }

  Future<void> switchBackend(String targetBackendId) async {
    final targetId = DesktopLogger.sanitizeBackendKey(targetBackendId);
    if (state.switchingBackend) return;
    if (targetId == state.activeBackendId && state.connected) return;
    final lang = ref.read(themePrefsProvider).language;
    final en = lang == 'en';

    final targetProfile = state.availableBackends.cast<ZiBackendProfile?>().firstWhere((b) => b != null && b.id == targetId, orElse: () => null);
    if (targetProfile != null && targetProfile.isWsl && !targetProfile.daemonReady && targetId != state.activeBackendId) {
      showToast(
        targetProfile.unsupported
            ? targetProfile.unsupportedReason
            : (en ? 'Linux backend is not installed in ${targetProfile.distro}. Open Settings → Execution Backend and tap Install.' : '该发行版尚未安装 Linux 后端，请在「设置 → 运行后端」点「安装后端」。'),
        isError: true,
      );
      return;
    }

    await _flushBeforeDisconnect();
    _cancelStreams();
    unawaited(_ptySub?.cancel());
    _ptySub = null;
    unawaited(_disconnectSub?.cancel());
    _disconnectSub = null;

    final oldClient = _client;
    _client = null;
    if (oldClient != null && !oldClient.isClosed) {
      try { await oldClient.close().timeout(const Duration(milliseconds: 800)); } catch (_) {}
    }

    DesktopLogger.setActiveBackendId(targetId);
    await DesktopLogger.saveBackendId(targetId);
    _resetDraftRecoveryForBackendSwitch();
    _watchDrafts();
    final ui = _loadUiStateSync();
    resetPreviewPlacesCache();
    _hiddenDiskNames.clear();
    _preservedSavedMeta.clear();
    _freshCreatedSessions.clear();
    _localTabOpenedAtMs.clear();
    _catalogAbsentSince.clear();
    _locallyClosedTabs.clear();
    _closedWorkerSessions.clear();
    _lastPendingInput.clear();
    _attachmentCache.clear();
    _optimisticImageCache.clear();
    _hiddenTabSince.clear();
    _wakingHibernatedSids.clear();

    final initWs = resolveDefaultLocalWorkspace(backendId: targetId);
    state = WorkbenchState(
      connecting: true,
      switchingBackend: true,
      activeBackendId: targetId,
      availableBackends: state.availableBackends,
      workspace: initWs.path,
      defaultWorkspace: initWs.path,
      hasCustomWorkspace: initWs.custom,
      recentWorkspaces: initWs.path.isNotEmpty ? [initWs.path] : const [],
      sidebarVisible: ui.sidebarVisible ?? state.sidebarVisible,
      sidebarWidth: ui.sidebarWidth ?? state.sidebarWidth,
      sidebarGroupMode: ui.sidebarGroupMode ?? state.sidebarGroupMode,
      sidebarNavMode: ui.sidebarNavMode ?? state.sidebarNavMode,
      // 目标后端从未写过 UI 状态时不得把当前展开态清空：以当前内存态为兜底合并落盘态。
      sidebarGroupExpanded: {...state.sidebarGroupExpanded, ...ui.sidebarGroupExpanded},
      pinnedSessionKeys: ui.pinnedSessionKeys,
      hiddenProjectWorkspaces: {...state.hiddenProjectWorkspaces, ...ui.hiddenProjectWorkspaces},
      settingsOpen: state.settingsOpen,
      settingsSection: state.settingsSection,
    );

    try {
      await _connectOrSpawn(spawnFailMsg: en ? 'Failed to connect to selected backend' : '切换并连接目标后端失败');
      unawaited(refreshAvailableBackends());
      final label = state.activeBackendProfile.displayLabel(lang);
      showToast(en ? 'Switched backend to $label' : '已切换至 $label 后端');
    } catch (e, st) {
      DesktopLogger.error('backend', 'switchBackend($targetId) failed', e, st);
      state = state.copyWith(
        connecting: false,
        switchingBackend: false,
        connected: false,
        connectionError: '$e',
      );
      showToast('$e', isError: true);
    }
  }

  Future<WslInstallResult> installWslBackend(ZiBackendProfile profile) async {
    final r = await WslBackendInstaller.installToDistro(profile);
    if (r.ok) unawaited(refreshAvailableBackends());
    return r;
  }

  Future<WslInstallResult> enableWslResident(ZiBackendProfile profile) async {
    final r = await WslBackendInstaller.enableSystemdService(profile);
    if (r.ok) unawaited(refreshAvailableBackends());
    return r;
  }

  Future<void> restartDaemon() async {
    final c = _client;
    final isWsl = c?.isWslBackend ?? state.isWslBackend;
    final oldPid = isWsl ? 0 : (c?.daemonPid ?? _ownedDaemon?.pid ?? 0);
    final resumeNames = [
      for (final sid in state.openTabs)
        if ((state.sessionNames[sid] ?? '').isNotEmpty) state.sessionNames[sid]!,
    ];
    _flushAllPersistenceSync();
    state = state.copyWith(connecting: true, connected: false, clearConnectionError: true);
    _cancelStreams();
    if (c != null && !c.isClosed) {
      try { await c.shutdownDaemon().timeout(const Duration(seconds: 3)); } catch (_) {}
      try { await c.close().timeout(const Duration(milliseconds: 500)); } catch (_) {}
      await Future<void>.delayed(const Duration(milliseconds: 220));
    }
    _client = null;
    _ownedDaemon = null;
    if (!isWsl && oldPid > 0 && await DaemonDiscovery.readDefault() != null) {
      await ZiWindowBridge.stopDaemon(oldPid);
    }
    try {
      await _connectOrSpawn(resumeNames: resumeNames, spawnFailMsg: '重启后端守护进程失败');
      showToast('已重启后端守护进程');
    } catch (e, st) {
      DesktopLogger.error('daemon', 'restartDaemon failed', e, st);
      state = state.copyWith(connecting: false, connected: false, connectionError: '$e');
    }
  }

  Future<void> _bootstrap() async {
    if (_bootstrapping) return;
    _bootstrapping = true;
    DesktopLogger.info('boot', 'Bootstrap started (backend=${state.activeBackendId}, workspace=${state.workspace})');
    state = state.copyWith(connecting: true, clearConnectionError: true);
    unawaited(refreshAvailableBackends());
    try {
      // 冷启动 15 秒静默重试窗口：后端未就绪期间反复尝试，界面保持首帧快照且不弹红错；
      // 正常情况下首次拉起后一次连上，窗口只是慢启动时的兜底。
      final deadline = DateTime.now().add(const Duration(seconds: 15));
      const delaysMs = [300, 500, 800, 1200, 1800, 2500, 3000];
      var attempt = 0;
      Object? lastErr;
      StackTrace? lastSt;
      while (true) {
        try {
          await _connectOrSpawn();
          return;
        } catch (e, st) {
          lastErr = e;
          lastSt = st;
          DesktopLogger.warn('boot', 'Connect attempt ${attempt + 1} failed (retry within 15s window): $e');
          if (_exitingAll || !DateTime.now().isBefore(deadline)) break;
          var delay = Duration(milliseconds: delaysMs[attempt < delaysMs.length ? attempt : delaysMs.length - 1]);
          final remaining = deadline.difference(DateTime.now());
          if (delay > remaining) delay = remaining;
          attempt++;
          await Future.delayed(delay);
          if (_exitingAll) break;
          state = state.copyWith(connecting: true, connected: false, clearConnectionError: true);
        }
      }
      DesktopLogger.error('boot', 'Bootstrap failed after 15s retry window', lastErr, lastSt);
      state = state.copyWith(
        connecting: false,
        connected: false,
        connectionError: lastErr is ZiIpcException ? lastErr.toString() : '未能连接到 ziagent-daemon，请检查模型配置或稍后重试',
      );
    } finally {
      _bootstrapping = false;
    }
  }

  Future<bool> _tryConnect(DaemonDiscovery disc, {List<String>? resumeNames}) async {
    try {
      final client = await ZiIpcClient.connect(disc);
      return await _tryConnectClient(client, resumeNames: resumeNames);
    } catch (e) {
      DesktopLogger.warn('boot', 'Connect attempt failed (will spawn local daemon if needed): $e');
      return false;
    }
  }

  Future<void> _applyLaunchTarget(ZiIpcClient client, SessionCatalog cat, ZiLaunchConfig launch) async {
    if (launch.attachSessionId case final sid?) {
      // 不以瞬时目录快照为准：守护能定位（活动会话或休眠冷加载唤醒）即挂接，
      // 多窗口同会话打开始终可用，目录滞后不再误判「找不到」。
      try {
        await client.subscribe(sid);
        state = state.copyWith(openTabs: [sid], activeSessionId: sid, clearActiveGroup: true);
        await _restoreDraftIntoState(sid, refreshFromDisk: true);
        return;
      } catch (e) {
        DesktopLogger.warn('boot', 'attachSession($sid) failed: $e');
      }
    }
    if (launch.attachSessionId case final sid?) {
      // attach 不到 open（守护刚重启/会话已休眠只在 saved）：先从 saved 按 sid 恢复，禁止直接落到空白新会话顶替。
      final savedEntry = cat.saved.cast<SavedSessionEntry?>().firstWhere((e) => e != null && e.sessionId == sid, orElse: () => null);
      if (savedEntry != null) {
        await openExistingSession(
          sessionId: sid,
          workspace: savedEntry.workspace.isNotEmpty ? savedEntry.workspace : null,
          resumeName: savedEntry.name.isNotEmpty ? savedEntry.name : null,
          sessionDir: savedEntry.sessionDir.isNotEmpty ? savedEntry.sessionDir : null,
        );
        if (state.openTabs.isNotEmpty) return;
      }
    }
    if (launch.openSavedName case final savedName?) {
      await openExistingSession(
        resumeName: savedName,
        workspace: launch.workspace,
        sessionDir: launch.sessionDir,
      );
      if (state.openTabs.isNotEmpty) return;
    }
    if (launch.openGroupId case final gid?) {
      await refreshGroups();
      await openGroup(gid);
      return;
    }
    if (launch.openBotKey case final bkey?) {
      await refreshBots();
      final bot = state.findBotByKey(bkey);
      if (bot != null) {
        await openBotSession(bot, topic: launch.openBotTopic);
        return;
      }
    }
    if (launch.openAgentSessionId != null && launch.openAgentId != null) {
      final sid = launch.openAgentSessionId!;
      if (cat.open.any((s) => s.sessionId == sid)) {
        try {
          await client.subscribe(sid);
          state = state.copyWith(
            openTabs: [sid],
            activeSessionId: sid,
            split: SplitGridState(
              tlTabs: SplitPaneTabs.single(SplitPaneContent.agent(sid, launch.openAgentId!, title: launch.title ?? '')),
            ),
          );
          return;
        } catch (_) {}
      }
    }
    if (launch.openPreviewKind case final pk?) {
      final tab = PreviewTabKind.values.cast<PreviewTabKind?>().firstWhere((k) => k?.name == pk, orElse: () => null) ??
          PreviewTabKind.terminal;
      String? sid = launch.previewSessionId;
      if (sid != null) {
        try {
          await client.subscribe(sid);
          state = state.copyWith(openTabs: [sid], activeSessionId: sid);
        } catch (_) {
          sid = null;
        }
      }
      if (sid == null) {
        await newSession();
        sid = state.activeSessionId;
      }
      if (sid != null) {
        PreviewTabState? restoredTab;
        final specPath = launch.previewSpecPath;
        if (specPath != null && specPath.isNotEmpty) {
          try {
            final f = File(specPath);
            if (await f.exists()) {
              final raw = jsonDecode(await f.readAsString());
              if (raw is Map<String, dynamic>) {
                restoredTab = PreviewTabState.fromLaunchJson(raw, fallbackId: _nextPreviewTabId());
              }
              // 规格文件保留不删：独立窗内预览变化会实时回写此文件，重启恢复到关闭瞬间状态。
            }
          } catch (_) {}
        }
        if (restoredTab != null) {
          final finalTab = restoredTab.copyWith(id: _nextPreviewTabId());
          updatePreview(
            (p) => p.copyWith(visible: true, expanded: true, tabs: [finalTab], activeTabId: finalTab.id),
            sessionId: sid,
          );
          if (finalTab.filePath != null &&
              finalTab.filePath!.isNotEmpty &&
              (finalTab.tab == PreviewTabKind.text || finalTab.tab == PreviewTabKind.image) &&
              finalTab.textContent.isEmpty &&
              finalTab.imageBytes == null) {
            unawaited(openLocalFilePreview(finalTab.filePath!, sessionId: sid));
          }
        } else {
          updatePreview((p) => p.copyWith(visible: true, expanded: true, tab: tab), sessionId: sid);
        }
        return;
      }
    }
    await newSession();
  }

  Future<void> _spawnLocalDaemon() async {
    // 同一进程内只拉起一次：重试窗口里反复进入时若已在启动/运行，直接返回由调用方继续试连接，
    // 禁止重复拉起第二个守护进程抢同一份 daemon.json。
    if (_ownedDaemon != null && !_daemonExited) return;
    await ZiWindowBridge.promotePendingDaemonIfPresent();
    final exeDir = File(Platform.resolvedExecutable).parent.path;
    final candidates = ZiWindowBridge.resolveLocalDaemonCandidates(exeDir);
    final exe = candidates.firstWhere((p) => File(p).existsSync(), orElse: () => '');
    if (exe.isEmpty) throw ZiIpcException('未找到 ziagent-daemon 可执行文件');

    final inst = DesktopLogger.sanitizeInstanceName(
      ZiWindowBridge.launchConfig.instanceName ?? Platform.environment['ZIAGENT_INSTANCE'],
    );
    final rawLocalDir = ZiWindowBridge.launchConfig.localDir ?? Platform.environment['ZIAGENT_LOCAL_DIR'];
    final localDir = (rawLocalDir != null && rawLocalDir.trim().isNotEmpty) ? rawLocalDir.trim() : null;
    // The UI seed is not an explicit workspace. Let the daemon read the saved
    // preference or create today's directory, which may not exist on first boot.
    final daemonArgs = <String>[
      if (inst != null) ...['--instance', inst],
      if (localDir != null) ...['--local-dir', localDir],
    ];
    final daemonEnv = <String, String>{
      'MIMALLOC_EAGER_COMMIT': '0',
      'MIMALLOC_ARENA_EAGER_COMMIT': '0',
      // A smaller initial arena avoids the 1 GiB reservation's metadata on
      // Windows. It can grow on demand; this is not a memory limit.
      if (Platform.isWindows && !Platform.environment.containsKey('MIMALLOC_ARENA_RESERVE'))
        'MIMALLOC_ARENA_RESERVE': '64MiB',
      'MIMALLOC_PURGE_DECOMMITS': '1',
      'MIMALLOC_PURGE_DELAY': '0',
      'ZIAGENT_INSTANCE': ?inst,
      'ZIAGENT_LOCAL_DIR': ?localDir,
    };
    DesktopLogger.info('daemon', 'Spawning local daemon: $exe ${daemonArgs.join(' ')}');
    final ready = Completer<void>();
    final stderrBuf = StringBuffer();
    _ownedDaemon = await Process.start(exe, daemonArgs, environment: daemonEnv);
    _daemonExited = false;
    _ownedDaemon!.stdout.transform(utf8.decoder).transform(const LineSplitter()).listen((line) {
      DesktopLogger.info('daemon-stdout', line);
      if (!ready.isCompleted && line.contains('ZiAgent Daemon ready')) ready.complete();
    });
    _ownedDaemon!.stderr.transform(utf8.decoder).listen((chunk) {
      if (stderrBuf.length < 2048) stderrBuf.write(chunk);
      DesktopLogger.warn('daemon-stderr', chunk.trim());
    });
    unawaited(
      _ownedDaemon!.exitCode.then((code) {
        _daemonExited = true;
        DesktopLogger.warn('daemon', 'Local daemon exited with code=$code');
        if (!ready.isCompleted) {
          final msg = stderrBuf.toString().trim();
          ready.completeError(ZiIpcException(
            msg.isNotEmpty ? 'ziagent-daemon 启动失败：$msg' : 'ziagent-daemon 提前退出 ($code)',
          ));
        }
      }),
    );
    try {
      await ready.future.timeout(const Duration(seconds: 8));
    } on TimeoutException {
      // 进程还活着只是就绪行未到：不判失败，交给调用方在重试窗口里继续试连接（端口可能已绑好）。
      if (_daemonExited) rethrow;
      DesktopLogger.warn('daemon', 'Daemon process alive but ready line not seen within 8s; caller will retry connect');
    }
  }

  @override
  int _nextUpdatedMs([Map<String, int>? extra]) {
    var peak = DateTime.now().millisecondsSinceEpoch;
    for (final v in state.sessionUpdatedMs.values) {
      if (v >= peak) peak = v + 1;
    }
    if (extra != null) {
      for (final v in extra.values) {
        if (v >= peak) peak = v + 1;
      }
    }
    return peak;
  }

  Map<String, int> _mergeCatalogTimestamps(SessionCatalog cat, Map<String, int> current) {
    final tsMap = Map<String, int>.of(current);
    for (final s in cat.open) {
      final catMs = cat.openUpdatedMs[s.sessionId] ?? 0;
      final viewMs = state.sessions[s.sessionId]?.lastRequestMs ?? 0;
      if (catMs > 0 || viewMs > 0) {
        tsMap[s.sessionId] = math.max(catMs, viewMs);
      }
    }
    return tsMap;
  }

  bool _isArchivedEntry(SavedSessionEntry entry) => state.archivedSessions.any((a) {
        final eSid = entry.sessionId;
        if (a.sessionId.isNotEmpty && eSid != null && eSid.isNotEmpty) {
          return a.sessionId == eSid;
        }
        if (a.sessionDir.isNotEmpty && entry.sessionDir.isNotEmpty) {
          return _sameWorkspacePath(a.sessionDir, entry.sessionDir);
        }
        // 无 sid/目录可对时只认「同名 + 同工作区」：旧实现任一侧工作区为空即命中，
        // 会把同名异区会话误判为已归档而从列表吞掉。
        return a.name == entry.name &&
            a.workspace.isNotEmpty &&
            entry.workspace.isNotEmpty &&
            _sameWorkspacePath(a.workspace, entry.workspace);
      });

  /// 开机恢复窗口内 saved 只并集不整表替换：滞后目录帧缺行时不得冲掉本地种子历史（吞历史）。
  List<SavedSessionEntry> _unionSavedCatalog(List<SavedSessionEntry> seed, List<SavedSessionEntry> fresh) {
    final freshKeys = {for (final e in fresh) e.uniqueKey};
    return [...seed.where((e) => !freshKeys.contains(e.uniqueKey)), ...fresh];
  }

  static final _uuidDirNameRe = RegExp(r'^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$');

  List<SavedSessionEntry> _normalizeSavedCatalog(List<SavedSessionEntry> raw) {
    final out = <SavedSessionEntry>[];
    for (final entry in raw) {
      if (_hiddenDiskNames.contains(entry.uniqueKey) ||
          (entry.sessionDir.isEmpty && _hiddenDiskNames.contains(entry.name)) ||
          _isArchivedEntry(entry) ||
          (!entry.isOpen && entry.title.trim().isEmpty && _uuidDirNameRe.hasMatch(entry.name))) {
        continue;
      }
      // 被本窗主动转移到其它窗口的会话：守护目录仍报 isOpen=true，但本窗不在标签中时须按历史行显示，
      // 否则副窗一操作/一关窗这条记录就从主窗左栏消失（合成行被目录整表替换吞掉）。
      final transferredAway = entry.isOpen && entry.sessionId != null && _locallyClosedTabs.contains(entry.sessionId) && !state.openTabs.contains(entry.sessionId);
      if (transferredAway) {
        out.add(SavedSessionEntry(name: entry.name, title: entry.title, updatedMs: entry.updatedMs, isOpen: false, sessionId: entry.sessionId, workspace: entry.workspace, sessionDir: entry.sessionDir, source: entry.source));
        continue;
      }
      final preserved = _preservedSavedMeta[entry.uniqueKey] ?? _preservedSavedMeta[entry.name];
      if (preserved != null && (entry.title.trim().isEmpty || entry.updatedMs == 0)) {
        out.add(SavedSessionEntry(
          name: entry.name,
          title: entry.title.trim().isNotEmpty ? entry.title : preserved.title,
          updatedMs: math.max(entry.updatedMs, preserved.updatedMs),
          isOpen: entry.isOpen,
          sessionId: entry.sessionId,
          workspace: entry.workspace,
          sessionDir: entry.sessionDir,
        ));
      } else {
        out.add(entry);
      }
    }
    return out;
  }

  void _onCatalog(SessionCatalog cat) {
    final nameMap = Map<String, String>.of(state.sessionNames);
    final wsMap = Map<String, String>.of(state.sessionWorkspaces);
    for (final s in cat.open) {
      if (s.name.isNotEmpty) {
        nameMap[s.sessionId] = s.name;
        _hiddenDiskNames.remove(s.name);
        if (s.sessionDir.isNotEmpty) _hiddenDiskNames.remove(s.sessionDir);
        if (s.workspace.isNotEmpty) _hiddenDiskNames.remove('${s.workspace}::${s.name}');
      }
      if (s.workspace.isNotEmpty) {
        wsMap[s.sessionId] = s.workspace;
      }
    }
    final activeWs = state.workspace.isNotEmpty ? state.workspace : cat.workspace;
    final matchesActive = _sameWorkspacePath(activeWs, cat.workspace);
    state = state.copyWith(
      workspace: activeWs,
      recentWorkspaces: _mergeRecentWorkspaces(state.recentWorkspaces, cat.workspace),
      sessionNames: nameMap,
      sessionWorkspaces: wsMap,
      sessionUpdatedMs: _mergeCatalogTimestamps(cat, state.sessionUpdatedMs),
      // 工作区不一致的目录帧只更新名称/时间戳，不得整表替换 saved 列表，
      // 否则当前工作区历史会被另一工作区的快照瞬间冲掉（“会话被吃”）。
      savedSessions: matchesActive ? _normalizeSavedCatalog(cat.saved) : null,
    );
    if (matchesActive) {
      _syncCatalogOpenTabs(cat);
      // 目录有任何变化就刷新本地快照（防抖写盘），保证下次冷启动首帧即最新清单/标题。
      _scheduleTabsPersist();
    }
    if (!matchesActive && _client != null) {
      unawaited(refreshWorkspaceCatalog(activeWs));
    // 恢复窗口内不扫自动归档：开机首帧目录可能滞后，静默归档会把历史行误吞进归档区。
    } else if (!_bootRestorePending && ref.read(themePrefsProvider).autoArchiveDays != 'never') {
      unawaited(_sweepAutoArchive());
    }
  }

  @override
  Future<void> refreshWorkspaceCatalog([String? workspace]) async {
    final c = _client;
    if (c == null) return;
    try {
      final cat = await c.listSessions(workspace: workspace ?? (state.workspace.isNotEmpty ? state.workspace : null));
      // 工作区守卫：目录帧工作区与目标不一致时只更新时间戳，绝不整表替换 saved（防异区快照冲掉本区历史）。
      final targetWs = workspace ?? state.workspace;
      final matchesTarget = targetWs.isEmpty || cat.workspace.isEmpty || _sameWorkspacePath(targetWs, cat.workspace);
      state = state.copyWith(
        sessionUpdatedMs: _mergeCatalogTimestamps(cat, state.sessionUpdatedMs),
        savedSessions: matchesTarget
            ? (cat.workspace.isEmpty ? _normalizeSavedCatalog(cat.saved) : [...state.savedSessions.where((e) => !_sameWorkspacePath(e.workspace, cat.workspace)), ..._normalizeSavedCatalog(cat.saved)])
            : null,
      );
    } catch (e) {
      DesktopLogger.warn('session', 'refreshWorkspaceCatalog(${workspace ?? state.workspace}) failed: $e');
    }
  }

  void _onPatch(ZiIpcPatchEvent event) {
    final kind = event.patch['kind']?.toString();
    final header = kind == 'delta' ? event.patch['delta'] : event.patch;
    final previous = _historyStreams[event.sessionId];
    final epoch = header is Map ? header['subscription_epoch'] : null;
    final seq = header is Map ? header['seq'] : null;
    final consecutive = epoch is int && seq is int && previous == (epoch, seq - 1);
    if (epoch is int && seq is int) {
      _historyStreams[event.sessionId] = (epoch, seq);
    } else {
      _historyStreams.remove(event.sessionId);
    }
    final map = Map<String, SessionStateView>.of(state.sessions);
    final prevSession = map[event.sessionId];
    var tsMap = state.sessionUpdatedMs;
    if (kind == 'snapshot') {
      final viewObj = event.patch['view'];
      if (viewObj is Map) {
        if (viewObj['closed'] == true) {
          _closedWorkerSessions.add(event.sessionId);
        } else {
          _closedWorkerSessions.remove(event.sessionId);
        }
        final snap = SessionStateView.fromFullView(viewObj).sharingCatalogFrom(
          defaultCatalog: state.defaultModelCatalog,
          defaultProviders: state.defaultProviders,
        );
        final reuse = consecutive && event.patch['stable_history'] == true && prevSession != null &&
            prevSession.sessionId == snap.sessionId && prevSession.itemsOffset < prevSession.serverItemsOffset &&
            snap.itemsOffset > prevSession.itemsOffset && snap.itemsOffset <= prevSession.itemsOffset + prevSession.items.length;
        if (reuse) {
          map[event.sessionId] = snap.prependHistoryPage(pageOffset: prevSession.itemsOffset,
              totalCount: snap.totalItems, pageItems: prevSession.items);
        } else {
          map[event.sessionId] = snap;
          _prefetchedHistoryPage.remove(event.sessionId);
          _historyEpochs[event.sessionId] = (_historyEpochs[event.sessionId] ?? 0) + 1;
        }
        if (snap.lastRequestMs > 0) {
          tsMap = Map<String, int>.of(tsMap)..[event.sessionId] = snap.lastRequestMs;
        }
      }
    } else if (kind == 'delta') {
      final deltaObj = event.patch['delta'];
      if (deltaObj is Map && prevSession != null) {
        if (deltaObj['closed'] == true) {
          _closedWorkerSessions.add(event.sessionId);
        } else if (deltaObj['closed'] == false) {
          _closedWorkerSessions.remove(event.sessionId);
        }
        var nextView = prevSession.applyDelta(deltaObj).sharingCatalogFrom(
          defaultCatalog: state.defaultModelCatalog,
          defaultProviders: state.defaultProviders,
        );
        map[event.sessionId] = nextView;
        if (nextView.lastRequestMs > 0 &&
            (deltaObj.containsKey('last_request_ms') || nextView.lastRequestMs != prevSession.lastRequestMs)) {
          tsMap = Map<String, int>.of(tsMap)..[event.sessionId] = nextView.lastRequestMs;
        } else if (deltaObj['busy'] == true && !deltaObj.containsKey('last_request_ms')) {
          tsMap = Map<String, int>.of(tsMap)..[event.sessionId] = _nextUpdatedMs(tsMap);
        }
      }
    }
    final nextSession = map[event.sessionId];
    if (nextSession != null &&
        (nextSession.partialText.isNotEmpty ||
            nextSession.partialReasoningSummary.isNotEmpty ||
            nextSession.activeTools.isNotEmpty ||
            nextSession.planningTools.isNotEmpty ||
            (!nextSession.busy && prevSession?.busy == true))) {
      _lastPendingInput.remove(event.sessionId);
    }
    if (nextSession != null && !nextSession.busy && prevSession?.busy == true) {
      // 回合结束间隙释放框架图片/着色器缓存并软修剪 Markdown（不触碰业务状态）。
      WidgetsBinding.instance.handleMemoryPressure();
      ziTrimMarkdownCache(soft: true);
    }
    var nextSettled = state.settledAgentSignatures;
    if (nextSession != null) {
      final prevSettled = state.settledAgentSignatures[event.sessionId] ?? const <String, String>{};
      if (nextSession.agents.isNotEmpty || prevSettled.isNotEmpty) {
        final subs = nextSession.subagents;
        final anyBusy = nextSession.busy || subs.any((a) => a.busy);
        final Map<String, String> updatedSettled;
        if (!anyBusy) {
          updatedSettled = {for (final a in subs) a.agentId: a.dockSignature};
        } else {
          final byId = {for (final a in subs) a.agentId: a};
          updatedSettled = <String, String>{};
          prevSettled.forEach((id, sig) {
            final cur = byId[id];
            if (cur == null || (!cur.busy && cur.dockSignature == sig)) {
              updatedSettled[id] = sig;
            }
          });
        }
        final changed = updatedSettled.length != prevSettled.length ||
            updatedSettled.entries.any((e) => prevSettled[e.key] != e.value);
        if (changed) {
          nextSettled = Map<String, Map<String, String>>.of(state.settledAgentSignatures)
            ..[event.sessionId] = updatedSettled;
        }
      }
    }
    var nextPreviews = state.previews;
    // 若模型主动调用 desktop_preview，收集待打开指令并在 state 提交后按 seq 顺序打开（防止 nextPreviews 覆盖同步建好的 html/image 标签，窗口 spawn 限流 <=4）
    final curPrevForDir = state.previews[event.sessionId] ?? const PreviewState();
    final directivesToOpen = <PreviewDirectiveView>[];
    if (kind == 'delta' && nextSession != null && ZiWindowBridge.launchConfig.openPreviewKind == null) {
      final rawList = nextSession.previewDirectives.isNotEmpty
          ? nextSession.previewDirectives
          : (nextSession.previewDirective != null ? [nextSession.previewDirective!] : const <PreviewDirectiveView>[]);
      final pendingDirs = [
        for (final d in rawList)
          if (d.seq > curPrevForDir.lastDirectiveSeq) d,
      ];
      if (pendingDirs.isNotEmpty) {
        var maxSeq = curPrevForDir.lastDirectiveSeq;
        for (final d in pendingDirs) {
          if (d.seq > maxSeq) maxSeq = d.seq;
        }
        nextPreviews = Map<String, PreviewState>.of(nextPreviews)
          ..[event.sessionId] = curPrevForDir.copyWith(lastDirectiveSeq: maxSeq);
        var windowSpawns = 0;
        for (final d in pendingDirs) {
          if ((d.target ?? '').toLowerCase() == 'window') {
            if (windowSpawns >= 4) continue;
            windowSpawns++;
          }
          directivesToOpen.add(d);
        }
      }
    }
    // 默认关闭右侧预览区；仅在实时增量推送（delta）有新增/变更条目或刚结束时 O(Δ) 增量检测，避免每 33ms 文本流扫描全历史。
    final deltaMap = kind == 'delta' && event.patch['delta'] is Map ? (event.patch['delta'] as Map) : null;
    final hasDeltaItemChange = deltaMap != null &&
        ((deltaMap['appended_items'] is List && (deltaMap['appended_items'] as List).isNotEmpty) ||
            deltaMap['updated_last_item'] is Map ||
            (deltaMap['updated_items'] is List && (deltaMap['updated_items'] as List).isNotEmpty));
    final justFinished = prevSession?.busy == true && nextSession?.busy == false;
    if (kind == 'delta' &&
        justFinished &&
        nextSession != null &&
        ref.read(themePrefsProvider).notifyOnFinish &&
        (!ZiWindowBridge.isFocused || !ZiWindowBridge.isVisible)) {
      final lang = ref.read(themePrefsProvider).language;
      final title = state.displayTitleFor(event.sessionId, lang);
      final body = (nextSession.error != null && nextSession.error!.trim().isNotEmpty)
          ? (lang == 'en' ? '$title failed: ${nextSession.error}' : '$title 执行异常：${nextSession.error}')
          : (lang == 'en' ? '$title finished' : '$title 已完成回复');
      unawaited(ZiWindowBridge.showNotification('ZiAgent', body));
    }
    final shouldAutoPreview = kind == 'delta' && directivesToOpen.isEmpty && ZiWindowBridge.launchConfig.openPreviewKind == null &&
        (hasDeltaItemChange || justFinished) &&
        nextSession != null &&
        prevSession != null &&
        ref.read(themePrefsProvider).autoPreview;
    if (kind == 'delta' && nextSession != null && prevSession != null) {
      _notifyCompactionDelta(prevSession, nextSession);
    }
    final catalogChangedInPatch = nextSession != null &&
        (prevSession == null ||
            !identical(nextSession.modelCatalog, prevSession.modelCatalog) ||
            !identical(nextSession.configuredProviders, prevSession.configuredProviders));
    final syncDefaultCatalog = nextSession != null &&
        nextSession.modelCatalog.isNotEmpty &&
        (state.defaultModelCatalog.isEmpty ||
            (event.sessionId == state.activeSessionId && catalogChangedInPatch));
    final nextOptInputs = _reconcileOptimistic(state.optimisticInputs, event.sessionId, nextSession);
    final nextHibernated = state.hibernatedTitles.containsKey(event.sessionId)
        ? (Map<String, String>.of(state.hibernatedTitles)..remove(event.sessionId))
        : state.hibernatedTitles;
    final nextFreshIds = (nextSession != null &&
            state.freshNewSessionIds.contains(event.sessionId) &&
            (nextSession.sessionTitle.trim().isNotEmpty ||
                nextSession.busy ||
                nextSession.items.any((it) => it.kind == 'user' || it.kind == 'assistant' || it.kind == 'tool')))
        ? (Set<String>.of(state.freshNewSessionIds)..remove(event.sessionId))
        : state.freshNewSessionIds;
    // 「刚完成」绿点状态机：再次忙碌→清除；本轮刚结束→非当前会话加入、当前会话清除。
    var nextUnreadDone = state.unreadDoneSids;
    if (nextSession != null) {
      if (nextSession.busy) {
        if (nextUnreadDone.contains(event.sessionId)) {
          nextUnreadDone = Set<String>.of(nextUnreadDone)..remove(event.sessionId);
        }
      } else if (justFinished) {
        if (event.sessionId == state.activeSessionId) {
          if (nextUnreadDone.contains(event.sessionId)) {
            nextUnreadDone = Set<String>.of(nextUnreadDone)..remove(event.sessionId);
          }
        } else if (!nextUnreadDone.contains(event.sessionId)) {
          nextUnreadDone = Set<String>.of(nextUnreadDone)..add(event.sessionId);
        }
      }
    }
      state = state.copyWith(
        sessions: map,
        freshNewSessionIds: nextFreshIds,
        unreadDoneSids: nextUnreadDone,
        hibernatedTitles: nextHibernated,
        previews: nextPreviews,
        sessionUpdatedMs: tsMap,
        optimisticInputs: nextOptInputs,
        settledAgentSignatures: nextSettled,
        defaultModel: (state.defaultModel.isEmpty && (nextSession?.model.isNotEmpty ?? false)) ? nextSession!.model : null,
        defaultModelCatalog: syncDefaultCatalog ? nextSession.modelCatalog : null,
        defaultProviders: (nextSession != null && nextSession.configuredProviders.isNotEmpty && (state.defaultProviders.isEmpty || syncDefaultCatalog))
            ? nextSession.configuredProviders
            : null,
        modelCatalogRevision: (catalogChangedInPatch || syncDefaultCatalog) ? state.modelCatalogRevision + 1 : null,
      );
      if (nextSession != null) {
        _evaluateInterruptedSession(event.sessionId, nextSession, prevSession: prevSession);
      }
      if (directivesToOpen.isNotEmpty) {
        final sid = event.sessionId;
        unawaited(() async {
          final run = nextSession?.lastRequestMs ?? 0;
          for (final d in directivesToOpen) {
            if ((d.action ?? 'open') == 'open' && !await claimPreview(sid, run, d.seq)) continue;
            if (!ref.mounted || !state.sessions.containsKey(sid)) return;
            await openPreviewDirective(d, sessionId: sid);
          }
        }());
      }
      if (shouldAutoPreview) {
        _openAutoPreviewFromDelta(event.sessionId, prevSession, nextSession, deltaMap, justFinished);
      }
      if (kind == 'snapshot' || prevSession?.busy != nextSession?.busy) {
        _scheduleTabsPersist();
      }
      if (kind == 'snapshot' ||
          prevSession?.busy != nextSession?.busy ||
          !identical(prevSession?.agents, nextSession?.agents)) {
        syncPreventSleep();
      }
      if (kind == 'snapshot' || justFinished || nextSession?.busy != true) {
        _scheduleIdleMemoryTrim();
      }
  }

  // All windows receive the same delta. Give a focused conversation the first chance,
  // then let one background window claim it if the user is in another application.
  Future<bool> claimPreview(String sid, int run, int seq) async {
    final dir = resolveDraftsDir();
    if (dir == null) return ZiWindowBridge.isFocused;
    final delay = (state.activeSessionId == sid ? 0 : 170) + (ZiWindowBridge.isFocused ? 0 : 100);
    if (delay > 0) await Future<void>.delayed(Duration(milliseconds:delay));
    if (!ref.mounted) return false;
    final key = base64Url.encode(utf8.encode(sid));
    final file = File('${dir.parent.path}/preview-claims/$key-$run-$seq');
    try {
      await file.parent.create(recursive:true);
      await file.create(exclusive:true);
      unawaited(Future<void>.delayed(const Duration(minutes:2), () async {
        try { await file.delete(); } on FileSystemException { /* instance removed */ }
      }));
      return true;
    } on FileSystemException {
      return !await file.exists() && ZiWindowBridge.isFocused;
    }
  }

  void _openAutoPreviewFromDelta(
    String sid,
    SessionStateView prevSession,
    SessionStateView nextSession,
    Map? deltaMap,
    bool justFinished,
  ) {
    final candidateIndices = <int>{
      if (deltaMap != null && deltaMap['updated_items'] is List)
        for (final entry in (deltaMap['updated_items'] as List))
          if (entry is List && entry.length == 2)
            if ((entry[0] is int ? entry[0] as int : int.tryParse('${entry[0]}') ?? -1) case final idx
                when idx >= 0 && idx < nextSession.items.length)
              idx,
      if (deltaMap != null && deltaMap['updated_last_item'] is Map && prevSession.items.isNotEmpty)
        prevSession.items.length - 1,
      for (var i = prevSession.items.length; i < nextSession.items.length; i++) i,
    };
    for (final idx in candidateIndices.toList()..sort((a, b) => b.compareTo(a))) {
      final item = nextSession.items[idx];
      if (item.changes.isEmpty) continue;
      final prevKeys = {
        for (final ch in (idx < prevSession.items.length ? prevSession.items[idx].changes : const <FileDiffView>[]))
          '${ch.path}:${ch.kind}:${ch.added}:${ch.removed}',
      };
      for (final ch in item.changes.reversed) {
        if (!prevKeys.contains('${ch.path}:${ch.kind}:${ch.added}:${ch.removed}')) {
          unawaited(openChangedFilePreview(ch, sessionId: sid));
          return;
        }
      }
    }
    if (sid == state.activeSessionId && justFinished) {
      for (var i = nextSession.items.length - 1; i >= nextSession.runItemStart.clamp(0, nextSession.items.length); i--) {
        final item = nextSession.items[i];
        if (item.artifact != null && isDeliverableToolArtifact(item)) {
          unawaited(openArtifactPreview(item.artifact!, label: '${item.name} · ${item.artifact!.id}', sessionId: sid));
          return;
        }
      }
    }
  }

  void _notifyCompactionDelta(SessionStateView prevSession, SessionStateView nextSession) {
    final prevComp = prevSession.compaction;
    final nextComp = nextSession.compaction;
    if (nextComp == null) return;
    final lang = ref.read(themePrefsProvider).language;
    final newlyCompleted = nextComp.status == 'completed' &&
        (prevComp?.status != 'completed' ||
            nextComp.summaries > (prevComp?.summaries ?? 0) ||
            nextComp.clearedOutputs > (prevComp?.clearedOutputs ?? 0));
    if (newlyCompleted) {
      final deltaFreed = (prevSession.contextTokens != null &&
              nextSession.contextTokens != null &&
              prevSession.contextTokens! > nextSession.contextTokens!)
          ? prevSession.contextTokens! - nextSession.contextTokens!
          : 0;
      final freed = nextComp.lastFreedTokens ?? deltaFreed;
      showToast(
        freed > 0
            ? ZiStrings.tr(lang, 'context.compactedToast', {'freed': ziFmtTokens(freed)})
            : (lang == 'en' ? 'Context compacted' : '已压缩历史上下文'),
      );
    } else if (nextComp.status == 'failed' &&
        nextComp.error != null &&
        (prevComp?.status != 'failed' || prevComp?.error != nextComp.error)) {
      showToast('压缩失败：${nextComp.error}');
    }
  }

  void _scheduleIdleMemoryTrim() {
    _idleTrimTimer?.cancel();
    if (_client == null || state.sessions.values.any((s) => s.busy)) return;
    _idleTrimTimer = Timer(const Duration(seconds: 20), () {
      if (state.sessions.values.any((s) => s.busy)) return;
      ziTrimMarkdownCache();
      _trimIdleTerminalBuffers();
      unawaited(_releaseHiddenEditorTexts());
      // 历史图片缩略图依赖此缓存回读：只做容量修剪，不整表清空（整清后回读失败即永久空白）。
      _attachmentCache.trimTo(maxKeepEntries: 24, maxKeepBytes: 8 * 1024 * 1024);
      while (_optimisticImageCache.length > 8) {
        _optimisticImageCache.remove(_optimisticImageCache.keys.first);
      }
      unawaited(ZiWindowBridge.purgeMemory(deep: !ZiWindowBridge.isFocused || !ZiWindowBridge.isVisible));
    });
  }

  /// 隐藏终端标签降本：久未活动的缓冲只保留近段历史（壳进程与当前屏幕不受影响）。
  void _trimIdleTerminalBuffers() {
    final nowMs = DateTime.now().millisecondsSinceEpoch;
    for (final b in ZiTermBuffer.liveBuffers) {
      if (nowMs - b.lastActivityMs > 600000 && b.history.length > 1500) {
        b.trimHistoryTo(1500);
      }
    }
  }

  /// 隐藏会话的编辑器文本副本降本：仅当状态文本与磁盘完全一致（无未保存编辑）时释放，
  /// 重新显示时由编辑器从文件回载；有出入则原样保留。
  /// 同步处理隐藏/非活跃预览图片标签：标签未实际呈现（会话不在任何可见窗格、预览窗格未呈现
  /// 该会话，或同会话内非活跃标签）且有 imagePath 可回源时，一并释放 imageBytes，
  /// 重开时由图片预览按路径重新读图解码；纯字节图片标签（无路径）必须保活字节。
  Future<void> _releaseHiddenEditorTexts() async {
    final visible = state.visibleSessionIds();
    // 分屏中实际呈现预览窗格的会话集合（预览窗格按会话展示其活跃标签）。
    final previewPaneSids = <String>{};
    for (final slot in SplitSlot.values) {
      final c = state.paneContentFor(slot);
      if (c?.kind == SplitPaneKind.preview && (c!.sessionId ?? '').isNotEmpty) {
        previewPaneSids.add(c.sessionId!);
      }
    }
    for (final e in state.previews.entries) {
      final sessionVisible = visible.contains(e.key);
      final ps = e.value;
      final activeId = ps.tabs.isEmpty ? '' : ps.activeTab.id;
      final previewPresented = previewPaneSids.contains(e.key) || (!state.split.hasAnyExtra && ps.visible);
      for (final t in ps.tabs) {
        final tabShown = sessionVisible && previewPresented && t.id == activeId;
        if (!tabShown &&
            t.tab == PreviewTabKind.image &&
            t.imageBytes != null &&
            t.imageBytes!.isNotEmpty &&
            (t.imagePath ?? '').trim().isNotEmpty) {
          updatePreview((p) => p.copyWith(clearImageBytes: true), sessionId: e.key, tabId: t.id);
          continue;
        }
        if (sessionVisible || t.tab != PreviewTabKind.text || t.textContent.isEmpty) continue;
        final path = (t.filePath ?? '').trim();
        if (path.isEmpty) continue;
        try {
          final disk = await File(path).readAsString();
          if (disk == t.textContent) {
            updatePreview((p) => p.copyWith(textContent: ''), sessionId: e.key, tabId: t.id);
          }
        } catch (_) {}
      }
    }
  }

  /// 桌面内存自报（每分钟随活跃修剪节拍）：进程私有驻留 + 状态代理计数。
  Future<void> _logMemStat() async {
    final stats = await ZiWindowBridge.processMemoryStats();
    String mb(int? b) => b == null ? '-' : (b / 1048576).toStringAsFixed(1);
    var items = 0;
    for (final s in state.sessions.values) {
      items += s.items.length;
    }
    var previewTabs = 0, previewText = 0, previewImg = 0;
    for (final ps in state.previews.values) {
      for (final t in ps.tabs) {
        previewTabs++;
        previewText += t.textContent.length;
        previewImg += t.imageBytes?.length ?? 0;
      }
    }
    final md = ziMarkdownCacheStats();
    DesktopLogger.info(
      'memstat',
      'wspriv=${mb(stats?.wsPriv)}MB priv=${mb(stats?.privBytes)}MB peak=${mb(stats?.peak)}MB '
      'sessions=${state.sessions.length} items=$items previews=$previewTabs '
      'previewTextKB=${previewText >> 10} previewImgKB=${previewImg >> 10} '
      'termLines=${ZiTermBuffer.totalHistoryLines} '
      'attCache=${_attachmentCache.entryCount}/${_attachmentCache.currentBytes >> 10}KB '
      'optCache=${_optimisticImageCache.length} mdCache=${md.blockEntries}/${md.blockChars >> 10}KB/${md.streamEntries}/${md.codeEntries}',
    );
  }

  /// 会话消息窗口化（活跃期每分钟节拍）：当前焦点会话不裁，避免阅读旧消息时
  /// 被窗口推进打断；其余会话（其他分屏窗格与完全隐藏标签）保留最近 200 条。
  /// 放宽保留后常规长会话整段常驻本地，上翻不再逐页往返。裁剪走协议层 trimItemsToTail：同步
  /// itemsOffset += cut 并调整 runItemStart，忙碌会话保留当前 run 不截断；之后上滑经
  /// loadMoreHistory 按新 itemsOffset 回补（prependHistoryPage 语义不变），仅多一次按需取页。
  void _trimSessionWindows() {
    if (state.sessions.isEmpty) return;
    final now = DateTime.now();
    _recentHistoryPageAt.removeWhere((_, at) => now.difference(at) >= const Duration(minutes: 3));
    final String? focusedSid;
    if (state.split.hasAnyExtra) {
      focusedSid = state.paneContentFor(state.split.focused)?.sessionId ?? state.activeSessionId;
    } else {
      focusedSid = state.activeGroupId == null ? state.activeSessionId : null;
    }
    var changed = false;
    final next = <String, SessionStateView>{};
    for (final e in state.sessions.entries) {
      final pagedAt = _recentHistoryPageAt[e.key];
      if (pagedAt != null && now.difference(pagedAt) < const Duration(minutes: 3)) {
        next[e.key] = e.value;
        continue;
      }
      // 正在阅读的会话不裁：裁剪会推进 itemsOffset 并改变滚动锚点，用户上翻旧消息时
      // 会出现“内容被吞 / 视口乱跳”。切走后下一轮节拍再按窗口收敛。
      if (e.key == focusedSid) {
        next[e.key] = e.value;
        continue;
      }
      final trimmed = e.value.trimItemsToTail(200);
      next[e.key] = trimmed;
      if (!identical(trimmed, e.value)) changed = true;
    }
    if (changed) {
      state = state.copyWith(sessions: next);
      // 窗口被裁后立即后台预取下一页，首次上滑即命中本地缓存。
      final fsid = focusedSid;
      if (fsid != null) unawaited(prefetchEarlierHistory(fsid));
    }
  }

  /// 活跃期低侵入保底内存裁剪（清理 Markdown/图片/附件缓存，并按窗口上限修剪各会话消息列表；
  /// 被裁早期历史不丢失，上滑时经 loadMoreHistory 按 itemsOffset 回补）。
  void _runActivePeriodicMemoryTrim() {
    unawaited(_logMemStat());
    if (_client == null) return;
    ziTrimMarkdownCache(soft: true);
    ZiWindowBridge.trimActiveImageCache();
    _attachmentCache.trimTo(maxKeepEntries: 8, maxKeepBytes: 4 * 1024 * 1024);
    if (_optimisticImageCache.length > 8) {
      while (_optimisticImageCache.length > 8) {
        _optimisticImageCache.remove(_optimisticImageCache.keys.first);
      }
    }
    if (!ZiWindowBridge.isFocused) {
      unawaited(ZiWindowBridge.trimMemory());
    }
    _trimSessionWindows();
  }

  /// 仅对**完全隐藏**（未在任何可见分屏窗格或主视图呈现）且完全空闲无未发草稿的标签页执行自动退订休眠：
  /// 保留标签标题/位置与磁盘持久化，卸载 Dart 重对象并向后端 `unsubscribe`，使后端休眠回收器释放至 0 RAM。
  void sweepHiddenIdleTabsForTest({Duration? threshold}) =>
      _sweepCompletelyHiddenIdleTabs(thresholdOverride: threshold);

  void _sweepCompletelyHiddenIdleTabs({Duration? thresholdOverride}) {
    final c = _client;
    if (c == null || c.isClosed || state.openTabs.length <= 1) {
      _hiddenTabSince.clear();
      return;
    }
    final threshold = thresholdOverride ?? _hiddenTabHibernateAfter;
    final now = DateTime.now();
    final visible = state.visibleSessionIds();
    final openSet = state.openTabs.toSet();
    _hiddenTabSince.removeWhere((sid, _) => !openSet.contains(sid) || visible.contains(sid));

    final toHibernate = <String>[];
    for (final sid in state.openTabs) {
      if (visible.contains(sid)) continue;
      if (state.hibernatedTitles.containsKey(sid)) {
        _hiddenTabSince.remove(sid);
        continue;
      }
      final s = state.sessions[sid];
      if (s == null) {
        _hiddenTabSince.remove(sid);
        continue;
      }
      final hasLiveWork = s.busy ||
          s.partialText.isNotEmpty ||
          s.partialReasoningSummary.isNotEmpty ||
          s.activeTools.isNotEmpty ||
          s.planningTools.isNotEmpty ||
          s.pendingQuestion != null ||
          s.pendingInputs.isNotEmpty ||
          s.activeJobs.isNotEmpty ||
          s.subagents.any((a) => a.busy);
      if (hasLiveWork || hasLocalDraftOrPending(sid) || state.isFreshNewSession(sid)) {
        _hiddenTabSince.remove(sid);
        continue;
      }
      final since = _hiddenTabSince.putIfAbsent(sid, () => now);
      if (now.difference(since) >= threshold) {
        toHibernate.add(sid);
      }
    }

    if (toHibernate.isEmpty) return;
    final lang = ref.read(themePrefsProvider).language;
    final nextSessions = Map<String, SessionStateView>.of(state.sessions);
    final nextHibernated = Map<String, String>.of(state.hibernatedTitles);
    for (final sid in toHibernate) {
      // 二次确认仍完全隐藏，绝不退订任何用户正在注视的窗格。
      if (state.visibleSessionIds().contains(sid)) continue;
      nextHibernated[sid] = state.displayTitleFor(sid, lang);
      nextSessions.remove(sid);
      _hiddenTabSince.remove(sid);
      unawaited(c.unsubscribe(sid).catchError((_) {}));
    }
    state = state.copyWith(
      sessions: nextSessions,
      hibernatedTitles: nextHibernated,
    );
  }

  @override
  void _ensureVisibleSessionsAwake([Iterable<String>? extraIds]) {
    final targets = <String>{
      ...state.visibleSessionIds(),
      ...?extraIds,
    };
    for (final sid in targets) {
      _hiddenTabSince.remove(sid);
      if (state.hibernatedTitles.containsKey(sid) ||
          (state.openTabs.contains(sid) && state.sessions[sid] == null)) {
        unawaited(_wakeHibernatedSession(sid));
      }
    }
  }

  Future<void> _wakeHibernatedSession(String sid) async {
    final c = _client;
    if (c == null || c.isClosed || _wakingHibernatedSids.contains(sid)) return;
    if (state.sessions.containsKey(sid) && !state.hibernatedTitles.containsKey(sid)) return;
    _wakingHibernatedSids.add(sid);
    Object? lastError;
    try {
      // 最多尝试 3 轮：会话被旧守护进程/其他窗口短暂占用（SessionInUse）时，旧进程退出后即可挂接。
      // 先前实现首轮失败即静默放弃且无报错，窗格只能停在空白等待态，历史会话永远打不开。
      for (var attempt = 0; attempt < 3; attempt++) {
        if (attempt > 0) {
          await Future<void>.delayed(Duration(milliseconds: attempt == 1 ? 700 : 1800));
          if (c.isClosed) return;
        }
        try {
          await c.subscribe(sid);
          _clearWakeError(sid);
          return;
        } catch (e) {
          if (c != _client || !state.openTabs.contains(sid)) return;
          lastError = e;
          // 后端已按 0-RAM 休眠驱逐，透明按磁盘名称 / Bot 键 / 目录清单重新挂接并订阅。
        }
        final botKey = state.botSessionKeys[sid];
        SessionSummary? resumed;
        if (botKey != null && botKey.contains(':')) {
          final parts = botKey.split(':');
          if (parts.length == 2) {
            try {
              final res = await c.openBotSession(scope: parts[0], name: parts[1]);
              resumed = res.summary;
            } catch (e) {
              lastError = e;
            }
          }
        }
        if (resumed == null) {
          final diskName = (state.sessionNames[sid] ?? '').trim();
          final ws = (state.sessionWorkspaces[sid] ?? state.workspace).trim();
          if (diskName.isNotEmpty) {
            try {
              resumed = await c.openSession(
                workspace: ws.isNotEmpty ? ws : null,
                resume: diskName,
                visualComponents: false,
              );
            } catch (e) {
              lastError = e;
            }
          }
        }
        if (resumed == null) {
          // 目录清单兜底：按 sessionId 反查条目，用其工作区/磁盘名/目录直接重开，
          // 不依赖 sessionNames 是否已回填（历史会话条目常只有清单信息）。
          final entry = state.savedSessions.cast<SavedSessionEntry?>().firstWhere(
                (e) => e?.sessionId == sid,
                orElse: () => null,
              );
          if (entry != null) {
            try {
              resumed = await c.openSession(
                workspace: entry.workspace.isNotEmpty ? entry.workspace : null,
                resume: entry.name.isNotEmpty ? entry.name : null,
                sessionDir: entry.sessionDir.isNotEmpty ? entry.sessionDir : null,
                visualComponents: false,
              );
            } catch (e) {
              lastError = e;
            }
          }
        }
        if (resumed == null) {
          // 无任何可用恢复路径时继续轮询订阅也无意义，立即收尾报错（否则白等三轮）。
          if (botKey == null &&
              (state.sessionNames[sid] ?? '').trim().isEmpty &&
              !state.savedSessions.any((e) => e.sessionId == sid)) {
            break;
          }
          continue;
        }
        final actualSid = resumed.sessionId;
        if (actualSid != sid) {
          _remapHibernatedSessionId(sid, actualSid);
        }
        try {
          await c.subscribe(actualSid);
          _clearWakeError(actualSid);
          if (actualSid != sid) _clearWakeError(sid);
          return;
        } catch (e) {
          lastError = e;
        }
      }
      // 全部尝试失败：写入会话级错误，窗格据此展示原因与「重试」入口，而非无限空白。
      final msg = lastError == null
          ? '无法加载该会话：未找到可恢复的会话记录。'
          : '无法加载该会话（可能正在其他窗口或旧进程中运行）：$lastError';
      state = state.copyWith(sessionRetryErrors: WorkbenchNotifier._mapWith(state.sessionRetryErrors, sid, msg));
    } catch (e) {
      DesktopLogger.warn('session', 'wakeHibernatedSession($sid) failed: $e');
    } finally {
      _wakingHibernatedSids.remove(sid);
    }
  }

  void _clearWakeError(String sid) {
    if (state.sessionRetryErrors.containsKey(sid)) {
      state = state.copyWith(sessionRetryErrors: WorkbenchNotifier._mapWithout(state.sessionRetryErrors, sid));
    }
  }

  void _remapHibernatedSessionId(String oldSid, String newSid) {
    final nextTabs = [
      for (final id in state.openTabs)
        if (id == oldSid) newSid else id,
    ];
    Map<String, V> remap<V>(Map<String, V> m) {
      if (!m.containsKey(oldSid)) return m;
      final copy = Map<String, V>.of(m);
      final val = copy.remove(oldSid);
      if (val != null) copy[newSid] = val;
      return copy;
    }
    var sp = state.split;
    for (final slot in SplitSlot.values) {
      final t = sp.tabsFor(slot);
      if (t.tabs.any((x) => x.sessionId == oldSid)) {
        final replaced = [
          for (final c in t.tabs)
            if (c.sessionId == oldSid)
              SplitPaneContent(
                kind: c.kind,
                sessionId: newSid,
                agentId: c.agentId,
                groupId: c.groupId,
                previewTab: c.previewTab,
                previewKey: c.previewKey == oldSid ? newSid : c.previewKey,
                title: c.title,
              )
            else
              c,
        ];
        sp = sp.withTabs(slot, t.copyWith(tabs: replaced));
      }
    }
    state = state.copyWith(
      openTabs: nextTabs,
      activeSessionId: state.activeSessionId == oldSid ? newSid : state.activeSessionId,
      hibernatedTitles: remap(state.hibernatedTitles),
      sessionNames: remap(state.sessionNames),
      knownSessionTitles: remap(state.knownSessionTitles),
      freshNewSessionIds: state.freshNewSessionIds.contains(oldSid)
          ? (Set<String>.of(state.freshNewSessionIds)..remove(oldSid)..add(newSid))
          : state.freshNewSessionIds,
      sessionWorkspaces: remap(state.sessionWorkspaces),
      sessionUpdatedMs: remap(state.sessionUpdatedMs),
      botSessionKeys: remap(state.botSessionKeys),
      previews: remap(state.previews),
      drafts: remap(state.drafts),
      activeCommands: remap(state.activeCommands),
      attachments: remap(state.attachments),
      split: sp,
    );
  }

  Future<void> reconnect() => _bootstrap();

  @override
  Future<void> _registerOpenedSession(
    ZiIpcClient c,
    SessionSummary summary, {
    String fallbackWorkspace = '',
    String? resumeName,
    String? botKey,
    bool isFork = false,
    bool activate = false,
    SplitSlot? targetSlot,
  }) async {
    final sid = summary.sessionId;
    _locallyClosedTabs.remove(sid);
    _localTabOpenedAtMs[sid] = DateTime.now().millisecondsSinceEpoch;
    if (resumeName != null || botKey != null) _eligibleAutoRetrySids.add(sid);
    final isFreshCreate = !isFork && resumeName == null && botKey == null;
    await c.subscribe(sid);
    if (isFreshCreate) _freshCreatedSessions.add(sid);
    final freshIds = Set<String>.of(state.freshNewSessionIds);
    if (isFreshCreate && summary.title.trim().isEmpty) {
      freshIds.add(sid);
    } else {
      freshIds.remove(sid);
    }
    final tabs = List<String>.of(state.openTabs);
    if (!tabs.contains(sid)) tabs.add(sid);
    final nameMap = Map<String, String>.of(state.sessionNames);
    final wsMap = Map<String, String>.of(state.sessionWorkspaces);
    final titleMap = Map<String, String>.of(state.knownSessionTitles);
    final actualWs = summary.workspace.isNotEmpty ? summary.workspace : fallbackWorkspace;
    if (actualWs.isNotEmpty) wsMap[sid] = actualWs;
    if (summary.name.isNotEmpty) {
      nameMap[sid] = summary.name;
      _hiddenDiskNames.remove(summary.name);
      if (summary.sessionDir.isNotEmpty) _hiddenDiskNames.remove(summary.sessionDir);
      if (actualWs.isNotEmpty) {
        _hiddenDiskNames.remove('$actualWs::${summary.name}');
        _hiddenDiskNames.remove('$actualWs${Platform.pathSeparator}.ziagent${Platform.pathSeparator}sessions${Platform.pathSeparator}${summary.name}');
      }
    }
    final tsMap = Map<String, int>.of(state.sessionUpdatedMs);
    if (isFreshCreate) {
      tsMap[sid] = _nextUpdatedMs(tsMap);
      if (summary.title.trim().isNotEmpty) titleMap[sid] = summary.title.trim();
    } else {
      if (resumeName != null) {
        _hiddenDiskNames.remove(resumeName);
        if (actualWs.isNotEmpty) _hiddenDiskNames.remove('$actualWs::$resumeName');
      }
      final savedMatch = state.savedSessions.cast<SavedSessionEntry?>().firstWhere(
            (e) =>
                e != null &&
                (e.sessionId == sid ||
                    (resumeName != null &&
                        e.name == resumeName &&
                        (actualWs.isEmpty || e.workspace.isEmpty || _sameWorkspacePath(e.workspace, actualWs)))),
            orElse: () => null,
          );
      final bestTitle = summary.title.trim().isNotEmpty ? summary.title.trim() : (savedMatch?.title.trim() ?? '');
      if (bestTitle.isNotEmpty) titleMap[sid] = bestTitle;
      if (savedMatch != null && savedMatch.updatedMs > 0) {
        tsMap[sid] = savedMatch.updatedMs;
      }
    }
    final botMap = botKey != null
        ? (Map<String, String>.of(state.botSessionKeys)..[sid] = botKey)
        : state.botSessionKeys;
    var nextSplit = state.split;
    if (activate && nextSplit.hasAnyExtra) {
      // 新对话必须落入用户点击「新建对话」瞬间选中的分屏：targetSlot 由
      // newSession 在任何 await 之前按当时焦点捕获；这里仅当该窗格在等待
      // 期间已被关闭（为空）时才回退到活跃会话所在窗格/当前焦点，绝不默认首窗。
      final target = nextSplit.resolveNewChatSlot(preferred: targetSlot ?? nextSplit.focused, activeSessionId: state.activeSessionId);
      nextSplit = nextSplit.withTabs(target, nextSplit.tabsFor(target).upsertAndActivate(SplitPaneContent.session(sid))).copyWith(focused: target);
    }
    // 在项目分组里新建的会话若未把当前工作区切过去，界面标签/终端根/后续普通新建
    // 仍停在默认目录，用户会感到“在项目里新建却落了默认路径”（与项目弹窗流程对齐）。
    final adoptWorkspace = activate && isFreshCreate && actualWs.isNotEmpty;
    state = state.copyWith(
      openTabs: tabs,
      activeSessionId: activate ? sid : state.activeSessionId,
      clearActiveGroup: activate,
      // 仅让当前工作区跟随本会话；「显式默认」标记绝不随会话/项目切换漂移。
      workspace: adoptWorkspace ? actualWs : state.workspace,
      recentWorkspaces: adoptWorkspace ? _mergeRecentWorkspaces(state.recentWorkspaces, actualWs) : state.recentWorkspaces,
      freshNewSessionIds: freshIds,
      knownSessionTitles: titleMap,
      sessionNames: nameMap,
      sessionWorkspaces: wsMap,
      sessionUpdatedMs: tsMap,
      botSessionKeys: botMap,
      settingsOpen: activate ? false : state.settingsOpen,
      split: nextSplit,
    );
    if (botKey == null && resumeName == null && !isFork) {
      final prefStyle = ref.read(themePrefsProvider).outputStyle;
      if (prefStyle != 'milestone') {
        unawaited(setOutputStyle(prefStyle, sessionId: sid));
      }
    }
    if (botKey == null && resumeName == null && !isFork) {
      final prefContent = ref.read(themePrefsProvider).contentStyle;
      if (prefContent != 'product') {
        unawaited(setContentStyle(prefContent, sessionId: sid));
      }
    }
    if (resumeName != null) {
      await _restoreDraftIntoState(sid, name: summary.name.isNotEmpty ? summary.name : resumeName, workspace: actualWs);
    }
    _scheduleTabsPersist();
  }

  bool _isSessionInUseError(Object e) {
    final s = e.toString();
    return s.contains('其他进程中运行') ||
        s.contains('SessionInUse') ||
        s.contains('正在其他进程');
  }

  @override
  Future<String?> _openAndRegisterSession(
    ZiIpcClient c, {
    String? workspace,
    String? resumeName,
    String? sessionDir,
    bool activate = false,
    SplitSlot? targetSlot,
  }) async {
    Object? lastError;
    // 会话被旧守护/其他窗口短暂占用（SessionInUse）时有限重试：旧进程退出或锁释放后
    // 即可挂接同一会话多窗口同步。此前一次失败即弹窗「打开会话失败」、标签打不开
    // （截图问题），且顶部标签与左侧列表是用户最常点的两个入口，必须自动恢复。
    for (var attempt = 0; attempt < 3; attempt++) {
      if (attempt > 0) {
        await Future<void>.delayed(
          Duration(milliseconds: attempt == 1 ? 700 : 1800),
        );
        if (c.isClosed) return null;
      }
      try {
        final summary = await c.openSession(
          workspace: workspace != null && workspace.isNotEmpty ? workspace : null,
          resume: resumeName,
          sessionDir: sessionDir,
          visualComponents: false,
        );
        await _registerOpenedSession(
          c,
          summary,
          fallbackWorkspace: workspace ?? '',
          resumeName: resumeName ?? (sessionDir != null ? ziPathLeaf(sessionDir) : null),
          activate: activate,
          targetSlot: targetSlot,
        );
        if (!_autoRetryingSids.contains(summary.sessionId)) {
          _eligibleAutoRetrySids.add(summary.sessionId);
          final liveView = state.sessions[summary.sessionId];
          if (liveView != null) _evaluateInterruptedSession(summary.sessionId, liveView);
        }
        DesktopLogger.info('session', 'Opened session ${summary.sessionId} resume=$resumeName');
        return summary.sessionId;
      } catch (e, st) {
        lastError = e;
        if (!_isSessionInUseError(e)) {
          DesktopLogger.error('session', 'Open session failed', e, st);
          break;
        }
        DesktopLogger.warn('session', 'Open session in-use (retry $attempt): $e');
      }
    }
    DesktopLogger.error('session', 'Open session failed', lastError, StackTrace.current);
    showToast('打开会话失败：$lastError');
    return null;
  }

  @override
  String? _findOpenTabByName(String diskName, String? workspace) {
    final targetWs = (workspace ?? state.workspace).trim();
    for (final sid in state.openTabs) {
      if (state.sessionNames[sid] != diskName) continue;
      final openWs = (state.sessionWorkspaces[sid] ?? '').trim();
      if (targetWs.isEmpty || openWs.isEmpty || _sameWorkspacePath(openWs, targetWs)) {
        return sid;
      }
    }
    return null;
  }

  bool _canAutoDisposeOnLeave(String sid) {
    if (!state.openTabs.contains(sid) || state.split.hasAnyExtra) return false;
    if (state.botSessionKeys.containsKey(sid) || state.sessionNames[sid] == 'personal_companion') return false;
    if ((state.drafts[sid] ?? '').trim().isNotEmpty ||
        (state.attachments[sid] ?? const []).isNotEmpty ||
        (state.activeCommands[sid] ?? const []).isNotEmpty ||
        (state.optimisticInputs[sid] ?? const []).isNotEmpty ||
        state.previews[sid]?.visible == true) {
      return false;
    }
    // 无视图时绝不自动删除：快照未落地无法证明为空（此前仅凭 fresh 标记放行可能误删恢复中会话）。
    if (state.sessions[sid] == null) return false;
    return state.isDisposableEmptyNewSession(sid);
  }

  @override
  Future<void> _disposeUnusedNewSessionIfLeaving(String? leavingSid, {String? stayingOnSid}) async {
    if (leavingSid == null || leavingSid == stayingOnSid || !_canAutoDisposeOnLeave(leavingSid)) return;
      final hasContent = !state.isFreshNewSession(leavingSid);
      if (hasContent) return;
    _freshCreatedSessions.remove(leavingSid);
    await _detachOpenTab(
      leavingSid,
      preserveIfNonEmpty: false,
      deleteFromDiskIfEmptyOrDeleted: true,
      forceHideSaved: true,
      deleteOnServer: true,
    );
  }

  final Map<String, Future<void>> _openingSessionOps = {};
  Future<void>? _newSessionInFlight;

  @override
  Future<void> openExistingSession({
    String? sessionId,
    String? workspace,
    String? resumeName,
    String? sessionDir}) {
    // 同目标在途打开合并：快速连点历史/标签只执行一次，第二次直接等待同一结果。
    final key = sessionId ?? resumeName ?? sessionDir ?? workspace ?? '';
    if (key.isEmpty) {
      return _openExistingSessionImpl(sessionId: sessionId, workspace: workspace, resumeName: resumeName, sessionDir: sessionDir);
    }
    final existing = _openingSessionOps[key];
    if (existing != null) return existing;
    late final Future<void> op;
    op = _openExistingSessionImpl(sessionId: sessionId, workspace: workspace, resumeName: resumeName, sessionDir: sessionDir).whenComplete(() {
      if (identical(_openingSessionOps[key], op)) _openingSessionOps.remove(key);
    });
    _openingSessionOps[key] = op;
    return op;
  }

  Future<void> _openExistingSessionImpl({
    String? sessionId,
    String? workspace,
    String? resumeName,
    String? sessionDir,
  }) async {
    if (sessionId != null && state.openTabs.contains(sessionId)) {
      _openSessionInFocusedPane(sessionId);
      return;
    }
    if (resumeName != null) {
      final existingSid = _findOpenTabByName(resumeName, workspace);
      if (existingSid != null) {
        _openSessionInFocusedPane(existingSid);
        return;
      }
    }
    final c = _client;
    if (c == null) return;
    final prevSid = (!state.split.hasAnyExtra && state.activeGroupId == null) ? state.activeSessionId : null;
    if (sessionId != null && sessionId.isNotEmpty) {
      final saved = state.savedSessions.where((e) => e.sessionId == sessionId).firstOrNull;
      if (saved != null && !state.sessions.containsKey(sessionId)) {
        // 目录已有后端 ID：立即选中等待快照的标签，不构造会话正文。唤醒负责目录兜底及 ID 重映射。
        _locallyClosedTabs.remove(sessionId);
        _localTabOpenedAtMs[sessionId] = DateTime.now().millisecondsSinceEpoch;
        _eligibleAutoRetrySids.add(sessionId);
        state = state.copyWith(
          sessionNames: _mapWith(state.sessionNames, sessionId, saved.name),
          sessionWorkspaces: saved.workspace.isEmpty ? null : _mapWith(state.sessionWorkspaces, sessionId, saved.workspace),
          sessionUpdatedMs: saved.updatedMs <= 0 ? null : _mapWith(state.sessionUpdatedMs, sessionId, saved.updatedMs),
        );
        // 先登记在途唤醒，让 selectSession 的可见性检查复用同一订阅；迟到的 ACK 不改变焦点。
        final wake = _wakeHibernatedSession(sessionId);
        selectSession(sessionId);
        await _restoreDraftIntoState(sessionId, name: saved.name, workspace: saved.workspace);
        await wake;
        return;
      }
      // 无条件先订阅：活动会话/休眠会话由守护进程内按会话索引直接唤醒并多点同步，
      // 这是任意窗口点顶部/左侧标签秒开的主路径。重启后本地会话视图尚未回填时
      // 若先走「打开」全量建连会被在途占用误伤并弹窗失败（截图问题）。订阅失败
      // （未知 id/冷定位失败）才回落下方按磁盘名/目录打开。
      try {
        // 订阅唤醒给短窗口：超时立即回落打开全量恢复，避免两次各等满 25 秒叠成假死。
        await c.subscribe(sessionId, timeout: const Duration(seconds: 6));
        selectSession(sessionId);
        return;
      } catch (_) {}
    }
    final openedSid = await _openAndRegisterSession(
      c,
      workspace: workspace,
      resumeName: resumeName,
      sessionDir: sessionDir,
      activate: true,
    );
    if (prevSid != null && openedSid != null) {
      unawaited(_disposeUnusedNewSessionIfLeaving(prevSid, stayingOnSid: openedSid));
    }
    // _registerOpenedSession 已等待订阅 ACK，首帧异步到达，不能据此再次订阅并替换刚建立的流。
  }

  @override
  Future<void> newSession({String? resumeName, String? workspaceOverride, SplitSlot? targetSlot}) {
    // 无参新建（顶栏/快捷键/左栏「新建对话」）在途合并：连点只建一个会话。
    if (resumeName != null || workspaceOverride != null || targetSlot != null) {
      return _newSessionImpl(resumeName: resumeName, workspaceOverride: workspaceOverride, targetSlot: targetSlot);
    }
    final existing = _newSessionInFlight;
    if (existing != null) return existing;
    late final Future<void> op;
    op = _newSessionImpl().whenComplete(() {
      if (identical(_newSessionInFlight, op)) _newSessionInFlight = null;
    });
    _newSessionInFlight = op;
    return op;
  }

  Future<void> _newSessionImpl({String? resumeName, String? workspaceOverride, SplitSlot? targetSlot}) async {
    // 在任何 await 之前按「点击瞬间选中的分屏」锁定新对话的落点——左侧目录、
    // 顶栏、快捷键都汇聚到这里，因此所有入口一致：选中的是哪个分屏，新对话
    // 就出现在哪个分屏，而不是等待创建期间焦点一旦变化就误投到第一个分屏。
    final capturedSlot = state.split.hasAnyExtra ? state.split.resolveNewChatSlot(preferred: targetSlot ?? state.split.focused, activeSessionId: state.activeSessionId) : targetSlot;
    if (resumeName != null) {
      final existingSid = _findOpenTabByName(resumeName, workspaceOverride);
      if (existingSid != null) {
        _openSessionInFocusedPane(existingSid);
        return;
      }
    }
    final c = _client;
    if (c == null) return;
    final prevSid = (!state.split.hasAnyExtra && state.activeGroupId == null) ? state.activeSessionId : null;
    var targetWs = (workspaceOverride ?? state.workspace).trim();
    if (workspaceOverride == null && !state.hasCustomWorkspace) {
      final freshDaily = resolveDefaultLocalWorkspace();
      if (!_sameWorkspacePath(targetWs, freshDaily.path)) {
        targetWs = freshDaily.path;
        state = state.copyWith(
          workspace: targetWs,
          recentWorkspaces: _mergeRecentWorkspaces(state.recentWorkspaces, targetWs),
        );
        unawaited(c.setDefaultWorkspace(null));
      }
    }
    final openedSid = await _openAndRegisterSession(c, workspace: targetWs, resumeName: resumeName, activate: true, targetSlot: capturedSlot);
    if (prevSid != null && openedSid != null && prevSid != openedSid) {
      unawaited(_disposeUnusedNewSessionIfLeaving(prevSid, stayingOnSid: openedSid));
    }
  }

  /// 「打开」已在标签中的会话：非分屏时切过去；分屏时落到当前焦点窗格。
  /// 同一会话允许在多个分屏/窗口中同时打开，后端共用同一运行体多点订阅保持同步；
  /// 关掉其中一个窗格也不会影响其他窗格继续显示（关闭路径按引用计数判断）。
  void _openSessionInFocusedPane(String sid) {
    if (!state.split.hasAnyExtra) {
      selectSession(sid);
      return;
    }
    final sp = state.split;
    final item = SplitPaneContent.session(sid);
    final target = sp.focused;
    if (sp.tabsFor(target).tabs.any((t) => t.sameTarget(item))) {
      selectSession(sid);
      return;
    }
    state = state.copyWith(
      activeSessionId: sid,
      clearActiveGroup: true,
      settingsOpen: false,
      split: sp.withTabs(target, sp.tabsFor(target).upsertAndActivate(item)).copyWith(focused: target),
    );
    _ensureVisibleSessionsAwake([sid]);
    _scheduleTabsPersist();
  }

  void selectSession(String sessionId) {
    _markSessionViewed(sessionId);
    final prevSid = (!state.split.hasAnyExtra && state.activeGroupId == null) ? state.activeSessionId : null;
    final tabs = state.openTabs.contains(sessionId) ? state.openTabs : [...state.openTabs, sessionId];
    if (state.split.hasAnyExtra) {
      final sp = state.split;
      final item = SplitPaneContent.session(sessionId);
      SplitSlot? foundSlot;
      int foundIdx = -1;
      final focusedIdx = sp.tabsFor(sp.focused).tabs.indexWhere((t) => t.sameTarget(item));
      if (focusedIdx >= 0) {
        foundSlot = sp.focused;
        foundIdx = focusedIdx;
      } else {
        for (final slot in SplitSlot.values) {
          final idx = sp.tabsFor(slot).tabs.indexWhere((t) => t.sameTarget(item));
          if (idx >= 0) {
            foundSlot = slot;
            foundIdx = idx;
            break;
          }
        }
      }
      final targetSlot = foundSlot ?? sp.focused;
      final nextSlotTabs = foundSlot != null
          ? sp.tabsFor(targetSlot).copyWith(activeIndex: foundIdx)
          : sp.tabsFor(targetSlot).upsertAndActivate(item);
      state = state.copyWith(
        openTabs: tabs,
        activeSessionId: sessionId,
        clearActiveGroup: true,
        settingsOpen: false,
        split: sp.withTabs(targetSlot, nextSlotTabs).copyWith(focused: targetSlot),
      );
      _ensureVisibleSessionsAwake([sessionId]);
      _scheduleTabsPersist();
      return;
    }
    state = state.copyWith(
      openTabs: tabs,
      activeSessionId: sessionId,
      clearActiveGroup: true,
      settingsOpen: false,
    );
    _ensureVisibleSessionsAwake([sessionId]);
    _scheduleTabsPersist();
    if (prevSid != null) unawaited(_disposeUnusedNewSessionIfLeaving(prevSid, stayingOnSid: sessionId));
  }

  void reorderTab(int oldIndex, int newIndex) {
    if (oldIndex < 0 || oldIndex >= state.openTabs.length) return;
    final tabs = List<String>.of(state.openTabs);
    final id = tabs.removeAt(oldIndex);
    final target = newIndex.clamp(0, tabs.length);
    tabs.insert(target, id);
    state = state.copyWith(openTabs: tabs);
    _scheduleTabsPersist();
  }

  @override
  void insertTabAt(String sessionId, int index) {
    final tabs = List<String>.of(state.openTabs)..remove(sessionId);
    tabs.insert(index.clamp(0, tabs.length), sessionId);
    state = state.copyWith(openTabs: tabs, activeSessionId: sessionId, settingsOpen: false);
    _scheduleTabsPersist();
  }

  Future<void> _tryDeleteSessionDir(String diskName, {String? workspace, String? sessionDir}) async {
    final c = _client;
    if (c == null) return;
    final clean = diskName.trim();
    if (clean.isEmpty || clean == '.' || clean == '..' || clean.contains('/') || clean.contains('\\')) return;
    final ws = (workspace ?? state.workspace).trim();
    try {
      await c.deleteSavedSession(
        workspace: ws.isNotEmpty ? ws : null,
        name: clean,
        sessionDir: (sessionDir != null && sessionDir.trim().isNotEmpty) ? sessionDir.trim() : null,
      );
      return;
    } catch (e) {
      DesktopLogger.warn('session', 'IPC deleteSavedSession($clean) fallback: $e');
    }
    final dirPath = (sessionDir != null && sessionDir.trim().isNotEmpty)
        ? sessionDir.trim()
        : (ws.isEmpty ? '' : '$ws${Platform.pathSeparator}.ziagent${Platform.pathSeparator}sessions${Platform.pathSeparator}$clean');
    if (dirPath.isEmpty) return;
    final dir = Directory(dirPath);
    if (ziPathLeaf(dir.parent.path) != 'sessions') return;
    try {
      if (await dir.exists()) await dir.delete(recursive: true);
    } catch (e) {
      DesktopLogger.warn('session', 'Delete session dir($clean) skipped: $e');
    }
  }

  @override
  Future<void> _detachOpenTab(
    String sessionId, {
    required bool preserveIfNonEmpty,
    required bool deleteFromDiskIfEmptyOrDeleted,
    bool forceHideSaved = false,
    bool unsubscribeOnly = false,
    bool skipServerClose = false,
    bool deleteOnServer = false,
  }) async {
    if (!state.openTabs.contains(sessionId)) return;
    _freshCreatedSessions.remove(sessionId);
    _locallyClosedTabs.add(sessionId);
    final tabs = List<String>.of(state.openTabs)..remove(sessionId);
    final nextActive = state.activeSessionId == sessionId
        ? (tabs.isNotEmpty ? tabs.last : null)
        : state.activeSessionId;
    // 有未发草稿/待发输入即视为有内容：关标签/切工作区不得删草稿与目录（此前 fresh 判定不看草稿会吞草稿）。
    final hasContent = !state.isFreshNewSession(sessionId) || hasLocalDraftOrPending(sessionId);
    final diskName = state.sessionNames[sessionId] ?? '';
    final tabWs = (state.sessionWorkspaces[sessionId] ?? state.workspace).trim();
    final tabSessionDir = (diskName.isNotEmpty && tabWs.isNotEmpty)
        ? '$tabWs${Platform.pathSeparator}.ziagent${Platform.pathSeparator}sessions${Platform.pathSeparator}$diskName'
        : '';
    final saveKey = diskName.isNotEmpty ? diskName : sessionId;
    final saveUnique = tabSessionDir.isNotEmpty ? tabSessionDir : (tabWs.isNotEmpty ? '$tabWs::$saveKey' : saveKey);
    final lang = ref.read(themePrefsProvider).language;
    final knownTitle = state.displayTitleFor(sessionId, lang);
    final lastMs = state.sessionUpdatedMs[sessionId] ?? DateTime.now().millisecondsSinceEpoch;

    final nextSaved = List<SavedSessionEntry>.of(state.savedSessions)
      ..removeWhere((e) =>
          e.sessionId == sessionId ||
          e.uniqueKey == saveUnique ||
          (e.name == saveKey && (e.workspace.isEmpty || tabWs.isEmpty || _sameWorkspacePath(e.workspace, tabWs))));
    final keepInSidebar = preserveIfNonEmpty && hasContent && !forceHideSaved;
    if (keepInSidebar) {
      _hiddenDiskNames.remove(saveKey);
      _hiddenDiskNames.remove(saveUnique);
      _preservedSavedMeta[saveUnique] = (title: knownTitle, updatedMs: lastMs);
      nextSaved.insert(
        0,
        SavedSessionEntry(
          name: saveKey,
          title: knownTitle,
          updatedMs: lastMs,
          isOpen: false,
          sessionId: sessionId,
          workspace: tabWs,
          sessionDir: tabSessionDir,
        ),
      );
    } else if (!unsubscribeOnly) {
      if (diskName.isNotEmpty) _hiddenDiskNames.add(saveUnique);
      _hiddenDiskNames.add(sessionId);
      _preservedSavedMeta.remove(saveUnique);
      _preservedSavedMeta.remove(saveKey);
    }

    if (unsubscribeOnly && hasLocalDraftOrPending(sessionId)) {
      _flushSessionDraftSync(sessionId);
    } else if (!unsubscribeOnly && !keepInSidebar) {
      _deletePersistedDraftFor(sessionId, name: diskName, workspace: tabWs);
    }

    state = _stateWithoutSessions(
      [sessionId],
      openTabs: tabs,
      activeSessionId: nextActive,
      savedSessions: nextSaved,
    );
    _ensureVisibleSessionsAwake(nextActive != null ? [nextActive] : null);
    _scheduleTabsPersist(immediate: true);
    var deletedRemoteOk = false;
    if (!skipServerClose) {
      try {
        if (unsubscribeOnly) {
          await _client?.unsubscribe(sessionId);
        } else if (deleteOnServer) {
          await _client?.deleteSession(sessionId);
          deletedRemoteOk = true;
        } else {
          await _client?.closeSession(sessionId);
        }
      } catch (e) {
        DesktopLogger.warn('session', '${unsubscribeOnly ? 'unsubscribe' : (deleteOnServer ? 'deleteSession' : 'closeSession')}($sessionId) error: $e');
        if (deleteOnServer) {
          try {
            await _client?.closeSession(sessionId);
          } catch (_) {}
          // 休眠会话服务端删不掉时补本地删目录（用户已明确删除意图；删目录有父目录守卫）。
          if (diskName.isNotEmpty) {
            try { await _tryDeleteSessionDir(diskName, workspace: tabWs, sessionDir: tabSessionDir); } catch (_) {}
          }
        }
      }
    }
    if (!deletedRemoteOk && !unsubscribeOnly && !keepInSidebar && deleteFromDiskIfEmptyOrDeleted && diskName.isNotEmpty) {
      if (!hasContent && _uuidNameRe.hasMatch(diskName)) {
        await _tryDeleteSessionDir(diskName, workspace: tabWs, sessionDir: tabSessionDir);
      }
    }
    if (tabs.isEmpty && state.activeGroupId == null && !state.split.hasAnyExtra) await newSession();
  }

  /// 关闭顶部临时标签页：
  /// - 空白未使用的“新会话”直接取消并移除；
  /// - 已有内容的对话仅关闭顶部标签页，保留在左侧边栏持久列表中。
  @override
  Future<void> closeTab(String sessionId) => _detachOpenTab(
        sessionId,
        preserveIfNonEmpty: true,
        deleteFromDiskIfEmptyOrDeleted: true,
      );

  Future<void> deleteSession(String sessionId) async {
    final lang = ref.read(themePrefsProvider).language;
    final title = state.displayTitleFor(sessionId, lang);
    await _detachOpenTab(
      sessionId,
      preserveIfNonEmpty: false,
      deleteFromDiskIfEmptyOrDeleted: true,
      forceHideSaved: true,
      deleteOnServer: true,
    );
    showToast(ZiStrings.tr(lang, 'sidebar.deletedToast', {'title': title}));
  }

  Future<void> deleteSavedSession(SavedSessionEntry entry) async {
    final lang = ref.read(themePrefsProvider).language;
    final title = entry.displayTitle;
    _hiddenDiskNames.add(entry.uniqueKey);
    _preservedSavedMeta.remove(entry.uniqueKey);
    _preservedSavedMeta.remove(entry.name);
    _deletePersistedDraftFor(entry.sessionId ?? entry.name, name: entry.name, workspace: entry.workspace);
    state = state.copyWith(
      savedSessions: state.savedSessions.where((e) => e.uniqueKey != entry.uniqueKey).toList(),
    );
    await _tryDeleteSessionDir(
      entry.name,
      workspace: entry.workspace.isNotEmpty ? entry.workspace : null,
      sessionDir: entry.sessionDir.isNotEmpty ? entry.sessionDir : null,
    );
    showToast(ZiStrings.tr(lang, 'sidebar.deletedToast', {'title': title}));
  }

  Future<void> probeModels() => _sendCmd(
        {'type': 'probe_models'},
        errorPrefix: '探测模型失败',
        successToast: '已请求后端探测最新模型列表',
      );

  void _onGatewayEvent(Map<Object?, Object?> snapshot) {
    state = state.copyWith(gatewayOverview: _parseGatewayOverview(snapshot));
    if (!_gatewayEventsCtrl.isClosed) _gatewayEventsCtrl.add(snapshot);
  }

  void attachTestClient(ZiIpcClient client) {
    _client = client;
    unawaited(_patchSub?.cancel());
    _patchSub = client.patches.listen(_onPatch);
    unawaited(_catSub?.cancel());
    _catSub = client.catalogUpdates.listen(_onCatalog);
    unawaited(_botSub?.cancel());
    _botSub = client.botEvents.listen(_onBotEvent);
    unawaited(_gatewaySub?.cancel());
    _gatewaySub = client.gatewayEvents.listen(_onGatewayEvent);
    unawaited(_ptySub?.cancel());
    _ptySub = client.ptyEvents.listen((ev) {
      if (!_ptyEventsCtrl.isClosed) _ptyEventsCtrl.add(ev);
    });
    if (state.transportName == 'offline') {
      state = state.copyWith(transportName: 'ipc');
    }
  }

  void _onScheduleEvent(Map<Object?, Object?> ev) {
    if (!(state.settingsOpen && state.settingsSection == 'schedules') && state.scheduleTimeline == null) return;
    if (_lastSchedStartMs != null && _lastSchedEndMs != null) unawaited(_refreshLastSchedule());
  }

  @override
  Future<void> refreshArchivedSessions() async {
    final c = _client;
    if (c == null) return;
    try {
      final list = await c.listArchivedSessions();
      state = state.copyWith(archivedSessions: list);
      if (state.savedSessions.isNotEmpty) {
        state = state.copyWith(savedSessions: _normalizeSavedCatalog(state.savedSessions));
      }
      await _sweepAutoArchive();
    } catch (e) {
      DesktopLogger.warn('archive', 'refreshArchivedSessions failed: $e');
    }
  }

  Future<void> _sweepAutoArchive() async {
    final c = _client;
    if (c == null || _sweepingAutoArchive) return;
    final days = int.tryParse(ref.read(themePrefsProvider).autoArchiveDays);
    if (days == null || days <= 0) return;
    _sweepingAutoArchive = true;
    try {
      final cutoffMs = DateTime.now().millisecondsSinceEpoch - days * 86400 * 1000;
      final stale = [
        for (final e in state.savedSessions)
          if (!e.isOpen &&
              (e.sessionId == null || !state.openTabs.contains(e.sessionId)) &&
              e.updatedMs > 0 &&
              e.updatedMs < cutoffMs &&
              !_isArchivedEntry(e))
            e,
      ];
      for (final entry in stale) {
        await archiveSavedSession(entry, silent: true);
      }
      if (stale.isNotEmpty) {
        final lang = ref.read(themePrefsProvider).language;
        showToast(lang == 'en'
            ? 'Auto-archived ${stale.length} inactive sessions'
            : '已按策略自动归档 ${stale.length} 条过期会话');
      }
    } finally {
      _sweepingAutoArchive = false;
    }
  }

  @override
  void showToast(String msg, {bool isError = false}) {
    if (!ref.mounted) return;
    _toastTimer?.cancel();
    state = state.copyWith(toastMessage: msg, toastIsError: isError);
    _toastTimer = Timer(Duration(seconds: isError ? 5 : 3), () {
      if (!ref.mounted) return;
      state = state.copyWith(clearToast: true);
    });
  }
}
