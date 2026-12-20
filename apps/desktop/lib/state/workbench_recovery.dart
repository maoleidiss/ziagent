part of 'workbench_state.dart';

class _PersistedAttachmentMeta {
  const _PersistedAttachmentMeta({required this.id, required this.title, required this.kind, this.wireKind, this.path, this.mediaType, this.sizeBytes, this.blobKey, this.addedUs = 0});
  final String id, title, kind;
  final String? wireKind, path, mediaType, blobKey;
  final int? sizeBytes;
  final int addedUs;

  Map<String, Object?> toJson() => {
        'id': id, 'title': title, 'kind': kind,
        if (wireKind != null) 'wire_kind': wireKind,
        if (path != null) 'path': path,
        if (mediaType != null) 'media_type': mediaType,
        if (sizeBytes != null) 'size_bytes': sizeBytes,
        if (blobKey != null) 'blob_key': blobKey,
        if (addedUs > 0) 'added_us': addedUs,
      };

  factory _PersistedAttachmentMeta.fromMap(Map<String, dynamic> m) => _PersistedAttachmentMeta(
        id: (m['id'] ?? '').toString(), title: (m['title'] ?? '').toString(), kind: (m['kind'] ?? 'file').toString(),
        wireKind: m['wire_kind']?.toString(), path: m['path']?.toString(), addedUs: m['added_us'] as int? ?? 0,
        mediaType: m['media_type']?.toString(), sizeBytes: (m['size_bytes'] as num?)?.toInt(), blobKey: m['blob_key']?.toString(),
      );
}

class _PersistedDraftRecord {
  const _PersistedDraftRecord({
    required this.fileKey, required this.sessionId, required this.name, required this.workspace,
    required this.draft, required this.activeCommands, required this.attachments, required this.revision, required this.textUs, required this.commandsUs, required this.clearUs,
  });
  final String fileKey, sessionId, name, workspace, draft;
  final List<String> activeCommands;
  final List<_PersistedAttachmentMeta> attachments;
  final int revision, textUs, commandsUs, clearUs;
  bool get hasAny => draft.trim().isNotEmpty || activeCommands.isNotEmpty || attachments.isNotEmpty;

  Map<String, Object?> toJson() => {
        'session_id': sessionId, 'name': name, 'workspace': workspace, 'draft': draft,
        'active_commands': activeCommands, 'attachments': [for (final a in attachments) a.toJson()],
        'updated_ms': revision ~/ 1000, 'revision': revision, 'text_us': textUs, 'commands_us': commandsUs, 'clear_us': clearUs,
      };

  factory _PersistedDraftRecord.fromMap(String fileKey, Map<String, dynamic> m) => _PersistedDraftRecord(
        fileKey: fileKey, sessionId: (m['session_id'] ?? '').toString(), name: (m['name'] ?? '').toString(),
        workspace: (m['workspace'] ?? '').toString(), draft: (m['draft'] ?? '').toString(),
        activeCommands: [for (final c in (m['active_commands'] as List?) ?? const []) c.toString()],
        attachments: [for (final a in (m['attachments'] as List?) ?? const []) if (a is Map) _PersistedAttachmentMeta.fromMap(Map<String, dynamic>.from(a))],
        revision: m['revision'] as int? ?? ((m['updated_ms'] as num?)?.toInt() ?? 0) * 1000,
        textUs: m['text_us'] as int? ?? 0, commandsUs: m['commands_us'] as int? ?? 0, clearUs: m['clear_us'] as int? ?? 0,
      );
}

// 仅把本轮改动交给后台 isolate，普通按键不携带已有图片/粘贴快照。
class _DraftEdit {
  _DraftEdit(this.dir, this.key, this.sid, this.name, this.workspace);
  final Directory dir;
  final String key, sid, name, workspace;
  String? text;
  List<String>? commands;
  int textUs = 0, commandsUs = 0, clearUs = 0, stamp = 0;
  final changes = <String, (int, PendingLocalAttachment?)>{};
  int retries = 0;

  // Preserve failed fields, but never undo a later clear or overwrite newer input.
  void keepMissing(_DraftEdit older) {
    if (clearUs > 0) return;
    clearUs = older.clearUs;
    if (text == null) { text = older.text; textUs = older.textUs; }
    if (commands == null) { commands = older.commands; commandsUs = older.commandsUs; }
    for (final e in older.changes.entries) { changes.putIfAbsent(e.key, () => e.value); }
  }

  _PersistedDraftRecord commit() {
    dir.createSync(recursive: true);
    final base = '${dir.path}${Platform.pathSeparator}$key';
    final lock = File('$base.lock').openSync(mode: FileMode.append);
    // 不用 blockingExclusive：退出时也不能因其他进程持锁卡死。
    try {
      lock.lockSync();
      final file = File('$base.json');
      final old = file.existsSync() ? _PersistedDraftRecord.fromMap(key, jsonDecode(file.readAsStringSync())) : null;
      final blobs = Directory('${dir.path}${Platform.pathSeparator}blobs');
      File blob(String id) => File('${blobs.path}${Platform.pathSeparator}$id.bin');
      final cleared = math.max(old?.clearUs ?? 0, clearUs);
      final metas = {
        for (final a in old?.attachments ?? const <_PersistedAttachmentMeta>[])
          if (clearUs == 0 || a.addedUs > clearUs) a.id: a,
      };
      if (stamp > cleared) {
        for (final e in changes.entries) {
          final (us, a) = e.value;
          if (us <= cleared) continue;
          if (a == null) { metas.remove(e.key); continue; }
          if (metas.containsKey(a.id)) continue;
          final bytes = a.imageBytes ?? (a.base64Data != null ? base64Decode(a.base64Data!) :
              a.textContent != null ? utf8.encode(a.textContent!) : null);
          String? blobKey;
          if (bytes != null) {
            blobKey = '${key}_${_WorkbenchRecovery._fnvKey(a.id)}';
            blobs.createSync(recursive: true);
            blob(blobKey).writeAsBytesSync(bytes, flush: true);
          }
          metas[a.id] = _PersistedAttachmentMeta(id: a.id, title: a.title, kind: a.kind, wireKind: a.wireKind,
              path: a.path, mediaType: a.mediaType, sizeBytes: a.sizeBytes ?? bytes?.length, blobKey: blobKey, addedUs: us);
        }
      }
      // 发送清空也是带版本的更新，不能让晚到的旧输入重新生成草稿。
      final t = math.max(cleared, old?.textUs ?? 0), c = math.max(cleared, old?.commandsUs ?? 0);
      final rec = _PersistedDraftRecord(fileKey: key, sessionId: sid,
          name: name.isEmpty ? old?.name ?? '' : name, workspace: name.isEmpty ? old?.workspace ?? workspace : workspace,
          draft: text != null && textUs >= t ? text! : t > (old?.textUs ?? 0) ? '' : old?.draft ?? '',
          activeCommands: commands != null && commandsUs >= c ? commands! : c > (old?.commandsUs ?? 0) ? const [] : old?.activeCommands ?? const [],
          attachments: metas.values.toList(), revision: math.max(stamp, (old?.revision ?? 0) + 1),
          textUs: math.max(t, textUs), commandsUs: math.max(c, commandsUs), clearUs: cleared);
      final temp = File('$base.$pid.tmp');
      temp.writeAsStringSync(jsonEncode(rec.toJson()), flush: true);
      temp.renameSync(file.path);
      for (final a in old?.attachments ?? const <_PersistedAttachmentMeta>[]) {
        if (a.blobKey != null && !metas.containsKey(a.id) && a.blobKey!.startsWith('${key}_')) {
          try { blob(a.blobKey!).deleteSync(); } on FileSystemException { /* 其他进程可能正在读 */ }
        }
      }
      return rec;
    } finally {
      lock.closeSync();
    }
  }
}

class _PersistedOpenTab {
  const _PersistedOpenTab({required this.sessionId, required this.name, required this.workspace, this.botKey, this.isFresh = false, this.wasBusy = false, this.title = ''});
  final String sessionId, name, workspace, title;
  final String? botKey;
  final bool isFresh, wasBusy;

  Map<String, Object?> toJson() => {
        'session_id': sessionId, 'name': name, 'workspace': workspace,
        if (title.isNotEmpty) 'title': title,
        if (botKey != null && botKey!.isNotEmpty) 'bot_key': botKey, 'is_fresh': isFresh, 'was_busy': wasBusy,
      };

  factory _PersistedOpenTab.fromMap(Map<String, dynamic> m) => _PersistedOpenTab(
        sessionId: (m['session_id'] ?? '').toString(), name: (m['name'] ?? '').toString(), workspace: (m['workspace'] ?? '').toString(),
        botKey: m['bot_key']?.toString(), isFresh: m['is_fresh'] == true, wasBusy: m['was_busy'] == true, title: (m['title'] ?? '').toString(),
      );
}

/// 桌面端未发送草稿/附件/空白新会话持久化 + 断线自动重连 + 异常中断自动重试（1–2 次）混入。
mixin _WorkbenchRecovery on Notifier<WorkbenchState>, _WorkbenchModelAdmin, _WorkbenchSplitPanes, _WorkbenchOps {
  bool get _exitingAll;
  set _client(ZiIpcClient? client);

  void _cancelStreams();
  Future<bool> _connectExistingOnly({List<String>? resumeNames});
  Future<void> _connectOrSpawn({List<String>? resumeNames});
  Future<void> _registerOpenedSession(
    ZiIpcClient c,
    SessionSummary summary, {
    String fallbackWorkspace = '',
    String? resumeName,
    String? botKey,
    bool activate = false,
    // ignore: unused_element_parameter
    SplitSlot? targetSlot,
  });
  @override
  // ignore: unused_element_parameter
  Future<String?> _openAndRegisterSession(ZiIpcClient c, {String? workspace, String? resumeName, String? sessionDir, bool activate = false, SplitSlot? targetSlot});
  // ignore: unused_element_parameter
  Future<void> newSession({String? resumeName, String? workspaceOverride, SplitSlot? targetSlot});
  void _syncCatalogOpenTabs(SessionCatalog cat);

  Map<String, int> get _localTabOpenedAtMs;
  Timer? _tabsPersistTimer;
  bool _tabsPersistDirty = false; // 恢复期改动被守卫拦下时置位，收尾立刻补写不丢弃。
  WindowSettings? _uiStore;
  SettingsMap? _lastUi;
  bool _modelGuideSeen = false;

  void _rememberModelGuide() {
    _modelGuideSeen = true;
    _sharedUi()?.change(const {}, const {'model_guide_seen': true}, immediate: true);
  }
  bool _restoringSessionState = false;
  // 启动恢复未完成标记：冷启动后连接守护进程耗时数秒，期间首帧焦点/可见性事件
  // 会触发 _flushAllPersistenceSync；若此时按空的初始状态写盘，会把 tabs.json
  // 覆盖成空白布局，随后恢复读到空名单 → 重启后只剩新对话。arm 于 build()/
  // _tryConnectClient 入口，恢复决策完成后清除；清除前一切标签落盘通道全部短路。
  bool _bootRestorePending = false;
  bool _bootstrapping = false;
  final _draftPersistTimers = <String, Timer>{}, _draftReadTimers = <String, Timer>{};
  final _draftPending = <String, _DraftEdit>{}, _draftWriting = <String, _DraftEdit>{};
  final _appliedDrafts = <String, int>{};
  final Map<String, _PersistedDraftRecord> _draftIndex = {};
  bool _draftIndexLoaded = false;
  int _draftClock = 0;
  StreamSubscription<FileSystemEvent>? _draftWatch;

  void _watchDrafts() {
    final dir = resolveDraftsDir();
    if (dir == null || _draftWatch != null) return;
    try {
      dir.createSync(recursive: true);
      final sub = dir.watch().listen((event) {
        final path = event is FileSystemMoveEvent ? event.destination ?? event.path : event.path;
        final leaf = ziPathLeaf(path);
        if (!leaf.startsWith('s_') || !leaf.endsWith('.json')) return;
        final key = leaf.substring(0, leaf.length - 5);
        _draftReadTimers[key] ??= Timer(const Duration(milliseconds: 12), () {
          _draftReadTimers.remove(key);
          unawaited(_readDraftFile(dir, key));
        });
      }, onError: (Object e) => DesktopLogger.warn('draft', 'Watch failed: $e'), onDone: () => _draftWatch = null);
      _draftWatch = sub;
      ref.onDispose(() => unawaited(sub.cancel()));
    } on FileSystemException catch (e) {
      DesktopLogger.warn('draft', 'Watch unavailable: $e');
    }
  }

  Future<void> _readDraftFile(Directory dir, String key) async {
    try {
      final data = await File('${dir.path}${Platform.pathSeparator}$key.json').readAsString();
      if (!ref.mounted || dir.path != resolveDraftsDir()?.path) return;
      final rec = _PersistedDraftRecord.fromMap(key, jsonDecode(data));
      if ((_draftIndex[key]?.revision ?? -1) >= rec.revision) return;
      _draftIndex[key] = rec;
      for (final sid in state.openTabs) {
        if (sid == rec.sessionId || (rec.name.isNotEmpty && rec.name == state.sessionNames[sid] &&
            WorkbenchNotifier._sameWorkspacePath(rec.workspace, state.sessionWorkspaces[sid] ?? state.workspace))) {
          unawaited(_applyDraft(sid, rec));
        }
      }
    } on FileSystemException { /* 目录替换或外部删除 */ }
      on FormatException { /* 兼容旧版非原子写入 */ }
  }

  void _stopDrafts() {
    unawaited(_draftWatch?.cancel());
    _draftWatch = null;
    for (final t in [..._draftPersistTimers.values, ..._draftReadTimers.values]) { t.cancel(); }
    _draftPersistTimers.clear();
    _draftReadTimers.clear();
    _draftPending.clear();
    _draftWriting.clear();
    _appliedDrafts.clear();
  }

  bool _reconnecting = false;
  StreamSubscription<String>? _disconnectSub;
  final Set<String> _eligibleAutoRetrySids = {};
  final Set<String> _autoRetryingSids = {};
  final Set<String> _inFlightRetryRpc = {};
  final Map<String, int> _autoRetryAttempts = {};
  final Set<String> _notifiedExhaustedSids = {};

  Directory? resolveDraftsDir() {
    final localDir = DesktopLogger.resolveBackendLocalDir();
    if (localDir == null) return null;
    return Directory('${localDir.path}${Platform.pathSeparator}drafts');
  }

  void _resetDraftRecoveryForBackendSwitch() {
    _tabsPersistTimer?.cancel();
    _tabsPersistTimer = null;
    _uiStore?.dispose();
    _uiStore = null;
    _lastUi = null;
    _stopDrafts();
    _draftIndex.clear();
    _draftIndexLoaded = false;
    _eligibleAutoRetrySids.clear();
    _autoRetryingSids.clear();
    _inFlightRetryRpc.clear();
    _autoRetryAttempts.clear();
    _notifiedExhaustedSids.clear();
  }

  void _disposeRecoveryResources() {
    _tabsPersistTimer?.cancel();
    _tabsPersistTimer = null;
    _uiStore?.dispose();
    _uiStore = null;
    _lastUi = null;
    _stopDrafts();
    unawaited(_disconnectSub?.cancel());
    _disconnectSub = null;
  }

  static String _fnvKey(String raw) {
    var h = 0xcbf29ce484222325;
    for (final b in utf8.encode(raw)) {
      h ^= b;
      h = (h * 0x100000001b3) & 0xFFFFFFFFFFFFFFFF;
    }
    return h.toRadixString(16).padLeft(16, '0');
  }

  // 新窗口可能尚未拿到目录名。首次写入只按 sid 定位；已有记录仍复用旧键，重启换 sid 时按名称 + 工作区找回。
  String _sessionDraftKey(String sid) => 's_${_fnvKey('sid::$sid')}';

  void _ensureDraftIndexLoadedSync() {
    if (_draftIndexLoaded) return;
    _draftIndexLoaded = true;
    _reloadDraftIndexFromDiskSync();
  }

  void _reloadDraftIndexFromDiskSync() {
    _draftIndex.clear();
    final dir = resolveDraftsDir();
    if (dir == null || !dir.existsSync()) return;
    try {
      for (final ent in dir.listSync()) {
        if (ent is! File) continue;
        final leaf = ziPathLeaf(ent.path);
        if (!leaf.startsWith('s_') || !leaf.endsWith('.json')) continue;
        try {
          final parsed = jsonDecode(ent.readAsStringSync());
          if (parsed is Map<String, dynamic>) {
            final rec = _PersistedDraftRecord.fromMap(leaf.substring(0, leaf.length - 5), parsed);
            _draftIndex[rec.fileKey] = rec;
          }
        } catch (_) {}
      }
    } catch (_) {}
  }

  _PersistedDraftRecord? _findDraftRecord({
    String? sessionId,
    String? name,
    String? workspace,
  }) {
    _ensureDraftIndexLoadedSync();
    final cleanName = (name ?? '').trim();
    final cleanWs = (workspace ?? '').trim();
    if (cleanName.isNotEmpty) {
      for (final r in _draftIndex.values) {
        if (r.name == cleanName &&
            (r.workspace.isEmpty || cleanWs.isEmpty || WorkbenchNotifier._sameWorkspacePath(r.workspace, cleanWs))) {
          return r;
        }
      }
    }
    if (sessionId != null && sessionId.isNotEmpty) {
      for (final r in _draftIndex.values) {
        if (r.sessionId == sessionId) return r;
      }
    }
    return null;
  }

  bool hasPersistedDraftForSavedEntry(SavedSessionEntry entry) =>
      _findDraftRecord(sessionId: entry.sessionId, name: entry.name, workspace: entry.workspace)?.hasAny == true;

  bool hasLocalUnsentDraft(String sid) =>
      (state.drafts[sid] ?? '').trim().isNotEmpty ||
      (state.activeCommands[sid] ?? const []).isNotEmpty ||
      (state.attachments[sid] ?? const []).isNotEmpty;

  bool hasLocalDraftOrPending(String sid) =>
      hasLocalUnsentDraft(sid) || (state.optimisticInputs[sid] ?? const []).isNotEmpty;

  void _scheduleDraftPersist(String sid, {String? text, List<String>? commands, List<PendingLocalAttachment> added = const [],
      String? removed, bool clear = false, String? name, String? workspace}) {
    final dir = resolveDraftsDir();
    if (dir == null) return;
    final change = _draftPending.putIfAbsent(sid, () {
      final n = (name ?? state.sessionNames[sid] ?? '').trim();
      final ws = (workspace ?? state.sessionWorkspaces[sid] ?? state.workspace).trim();
      final prior = _findDraftRecord(sessionId: sid, name: n, workspace: ws);
      return _DraftEdit(dir, prior?.fileKey ?? _sessionDraftKey(sid), sid,
          n.isEmpty ? prior?.name ?? '' : n, prior?.workspace ?? ws);
    });
    final stamp = _draftClock = math.max(_draftClock + 1, DateTime.now().microsecondsSinceEpoch);
    change.stamp = stamp;
    if (clear) {
      change.clearUs = stamp;
      change.changes.clear();
    }
    if (text != null) { change.text = text; change.textUs = stamp; }
    if (commands != null) { change.commands = List.of(commands); change.commandsUs = stamp; }
    for (final a in added) { change.changes[a.id] = (stamp, a); }
    if (removed != null) change.changes[removed] = (stamp, null);
    if (clear || added.isNotEmpty || removed != null) {
      _draftPersistTimers.remove(sid)?.cancel();
    }
    // 节流而非反复重置延时：连续打字时其他窗口也能看到进展。
    _draftPersistTimers[sid] ??= Timer(text == null || clear ? Duration.zero : const Duration(milliseconds: 75), () {
      _draftPersistTimers.remove(sid);
      if (ref.mounted && !_draftWriting.containsKey(sid)) unawaited(_writeDraft(sid));
    });
  }

  Future<void> _writeDraft(String sid, {bool sync = false}) async {
    final change = _draftPending.remove(sid);
    if (change == null) return;
    _draftWriting[sid] = change;
    try {
      for (var attempt = 0; ; attempt++) {
        try {
          final rec = sync ? change.commit() : await Isolate.run(change.commit);
          if (_draftWriting[sid] != change) return;
          if ((_draftIndex[rec.fileKey]?.revision ?? -1) < rec.revision) _draftIndex[rec.fileKey] = rec;
          break;
        } on FileSystemException {
          if (sync || attempt >= 5) rethrow;
          await Future<void>.delayed(Duration(milliseconds: 10 << attempt));
          if (_draftWriting[sid] != change) return;
        }
      }
    } catch (e) {
      DesktopLogger.warn('draft', 'Flush draft($sid) failed: $e');
      if (_draftWriting[sid] == change && ref.mounted) {
        final next = _draftPending.putIfAbsent(sid, () => change);
        if (next != change) next.keepMissing(change);
        _draftWriting.remove(sid);
        // Keep unsaved edits in memory after the bounded retries. A new edit or flush can retry.
        if (!sync && next.retries++ < 3) {
          _draftPersistTimers[sid] ??= Timer(const Duration(milliseconds: 500), () {
            _draftPersistTimers.remove(sid);
            if (ref.mounted && !_draftWriting.containsKey(sid)) unawaited(_writeDraft(sid));
          });
        }
      }
    } finally {
      if (_draftWriting[sid] == change) {
        _draftWriting.remove(sid);
        if (_draftPending.containsKey(sid) && !_draftPersistTimers.containsKey(sid)) {
          unawaited(_writeDraft(sid));
        } else if (ref.mounted && state.openTabs.contains(sid)) {
          if (_draftIndex[change.key] case final rec?) unawaited(_applyDraft(sid, rec));
        }
        if (_draftWriting.isEmpty && _draftPending.isEmpty) {
          _draftIdle?.complete();
          _draftIdle = null;
        }
      }
    }
  }

  @override
  void _flushSessionDraftSync(String sid) {
    _draftPersistTimers.remove(sid)?.cancel();
    if (!_draftWriting.containsKey(sid) && _draftPending.containsKey(sid)) unawaited(_writeDraft(sid, sync: true));
  }

  void _deletePersistedDraftFor(String sid, {String? name, String? workspace}) =>
      _scheduleDraftPersist(sid, clear: true, name: name, workspace: workspace);

  Future<List<PendingLocalAttachment>> _hydrateAttachments(Directory dir, List<_PersistedAttachmentMeta> metas,
      List<PendingLocalAttachment> current) async {
    final existing = {for (final a in current) a.id: a};
    final out = <PendingLocalAttachment>[];
    for (final m in metas) {
      if (existing[m.id] case final a?) { out.add(a); continue; }
      Uint8List? bytes;
      if (m.blobKey != null && m.blobKey!.isNotEmpty) {
        final bf = File('${dir.path}${Platform.pathSeparator}blobs${Platform.pathSeparator}${m.blobKey}.bin');
        if (await bf.exists()) {
          try {
            bytes = await bf.readAsBytes();
          } catch (_) {}
        }
      }
      if ((bytes == null || bytes.isEmpty) && m.kind == 'image' && m.path != null && m.path!.isNotEmpty) {
        final localPath = ZiBackendPath.toWindowsUnc(m.path!, wslDistro: state.activeWslDistro) ?? m.path!;
        final f = File(localPath);
        if (await f.exists() && await f.length() <= ZiImageMediaCodec.maxFallbackBytes) {
          try {
            final norm = await ZiImageMediaCodec.normalize(await f.readAsBytes(), fileName: m.title);
            bytes = norm?.bytes;
          } catch (_) {}
        }
      }
      if (m.kind == 'image' && (bytes == null || bytes.isEmpty)) continue;
      if (m.kind != 'image' && m.kind != 'skill' && m.path != null && m.path!.isNotEmpty) {
        final localPath = ZiBackendPath.toWindowsUnc(m.path!, wslDistro: state.activeWslDistro) ?? m.path!;
        final exists = m.kind == 'folder' ? await Directory(localPath).exists() : await File(localPath).exists();
        if (!exists && bytes == null) continue;
      }
      out.add(PendingLocalAttachment(
        id: m.id,
        title: m.title,
        kind: m.kind,
        wireKind: m.wireKind,
        path: m.path,
        mediaType: m.mediaType,
        textContent: m.wireKind == 'text' && bytes != null ? utf8.decode(bytes, allowMalformed: true) : null,
        imageBytes: m.kind == 'image' ? bytes : null,
        sizeBytes: m.sizeBytes ?? bytes?.length,
      ));
    }
    return out;
  }

  Future<void> _restoreDraftIntoState(
    String sid, {
    String? lookupSessionId,
    String? name,
    String? workspace,
    bool refreshFromDisk = false,
  }) async {
    final dir = resolveDraftsDir();
    if (dir == null) return;
    _watchDrafts();
    var lookupName = name ?? state.sessionNames[sid];
    var lookupWs = workspace ?? state.sessionWorkspaces[sid];
    if (lookupName == null || lookupName.trim().isEmpty || lookupWs == null || lookupWs.trim().isEmpty) {
      for (final e in state.savedSessions) {
        if (e.sessionId != sid) continue;
        if ((lookupName == null || lookupName.trim().isEmpty) && e.name.trim().isNotEmpty) lookupName = e.name;
        if ((lookupWs == null || lookupWs.trim().isEmpty) && e.workspace.trim().isNotEmpty) lookupWs = e.workspace;
        break;
      }
    }
    final id = lookupSessionId ?? sid;
    final rec = _findDraftRecord(sessionId: id, name: lookupName, workspace: lookupWs ?? state.workspace);
    final key = rec?.fileKey ?? _sessionDraftKey(id);
    if (refreshFromDisk) await _readDraftFile(dir, key);
    if (_draftIndex[key] case final latest?) await _applyDraft(sid, latest);
  }

  Future<void> _applyDraft(String sid, _PersistedDraftRecord rec) async {
    final dir = resolveDraftsDir();
    bool stale() => !ref.mounted || _draftWriting.containsKey(sid) || _draftPending.containsKey(sid) ||
        (_appliedDrafts[sid] ?? -1) >= rec.revision || _draftIndex[rec.fileKey] != rec;
    if (dir == null || stale()) return;
    final current = state.attachments[sid] ?? const <PendingLocalAttachment>[];
    final same = current.length == rec.attachments.length &&
        current.asMap().entries.every((e) => e.value.id == rec.attachments[e.key].id);
    final hydrated = same ? current : await _hydrateAttachments(dir, rec.attachments, current);
    if (stale()) return;
    _draftClock = math.max(_draftClock, rec.revision);
    _appliedDrafts[sid] = rec.revision;
    final textChanged = (state.drafts[sid] ?? '') != rec.draft;
    final commands = state.activeCommands[sid] ?? const <String>[];
    final commandsChanged = commands.length != rec.activeCommands.length ||
        commands.asMap().entries.any((e) => rec.activeCommands[e.key] != e.value);
    if (!textChanged && !commandsChanged && same) return;
    state = state.copyWith(
      drafts: textChanged ? WorkbenchNotifier._mapWith(state.drafts, sid, rec.draft) : null,
      activeCommands: commandsChanged ? WorkbenchNotifier._mapWith(state.activeCommands, sid, List.unmodifiable(rec.activeCommands)) : null,
      attachments: same ? null : WorkbenchNotifier._mapWith(state.attachments, sid, hydrated),
    );
  }

  static void _atomicWriteSync(File target, String content) {
    final tmp = File('${target.path}.tmp');
    final bak = File('${target.path}.bak');
    try {
      tmp.writeAsStringSync(content, flush: true);
      if (target.existsSync()) {
        try {
          final cur = target.readAsStringSync();
          if (cur.trim().isNotEmpty) {
            bak.writeAsStringSync(cur, flush: true);
          }
        } catch (_) {}
      }
      tmp.renameSync(target.path);
    } catch (_) {
      try {
        target.writeAsStringSync(content, flush: true);
      } catch (_) {}
      try {
        if (tmp.existsSync()) tmp.deleteSync();
      } catch (_) {}
    }
  }

  static Future<void> _atomicWriteAsync(File target, String content) async {
    final tmp = File('${target.path}.tmp');
    final bak = File('${target.path}.bak');
    try {
      await tmp.writeAsString(content, flush: true);
      if (await target.exists()) {
        try {
          final cur = await target.readAsString();
          if (cur.trim().isNotEmpty) {
            await bak.writeAsString(cur, flush: true);
          }
        } catch (_) {}
      }
      await tmp.rename(target.path);
    } catch (_) {
      try {
        await target.writeAsString(content, flush: true);
      } catch (_) {}
      try {
        if (await tmp.exists()) await tmp.delete();
      } catch (_) {}
    }
  }

  static Map<String, dynamic>? _readJsonWithBackupSync(File target) {
    for (final candidate in [target, File('${target.path}.bak')]) {
      if (!candidate.existsSync()) continue;
      try {
        final decoded = jsonDecode(candidate.readAsStringSync());
        if (decoded is Map<String, dynamic>) return decoded;
        if (decoded is Map) return Map<String, dynamic>.from(decoded);
      } catch (_) {}
    }
    return null;
  }

  SettingsMap _uiSnapshot() => {
    'sidebar_visible': state.sidebarVisible,
    'sidebar_width': state.sidebarWidth,
    'sidebar_group_mode': state.sidebarGroupMode,
    'sidebar_nav_mode': state.sidebarNavMode,
    'sidebar_group_expanded': state.sidebarGroupExpanded,
    'pinned_session_keys': state.pinnedSessionKeys.toList(),
    'hidden_project_workspaces': state.hiddenProjectWorkspaces.toList(),
  };

  WindowSettings? _sharedUi() {
    final dir = resolveDraftsDir();
    if (dir == null) return null;
    if (_uiStore != null) return _uiStore;
    final store = _uiStore = WindowSettings(File('${dir.path}${Platform.pathSeparator}ui_state.json'), (raw) {
      if (!ref.mounted || dir.path != resolveDraftsDir()?.path) return;
      final ui = _parseUiState(raw);
      final next = state.copyWith(
        sidebarVisible: ui.sidebarVisible, sidebarWidth: ui.sidebarWidth,
        sidebarGroupMode: ui.sidebarGroupMode, sidebarNavMode: ui.sidebarNavMode,
        sidebarGroupExpanded: ui.sidebarGroupExpanded, pinnedSessionKeys: ui.pinnedSessionKeys,
        hiddenProjectWorkspaces: ui.hiddenProjectWorkspaces,
      );
      final before = _uiSnapshot();
      if (raw.keys.any((key) => before.containsKey(key) && jsonEncode(raw[key]) != jsonEncode(before[key]))) state = next;
      _lastUi = _uiSnapshot();
    });
    ref.onDispose(store.dispose);
    unawaited(store.start());
    return store;
  }

  @override
  void _scheduleUiStatePersist({bool immediate = false}) {
    final store = _sharedUi();
    final next = _uiSnapshot();
    store?.change(_lastUi ?? {}, next, immediate: immediate);
    _lastUi = next;
  }

  void _flushOnBlur() {
    // A focus transfer must not rewrite the entire tab/catalog cache synchronously.
    unawaited(_uiStore?.flush());
    for (final sid in _draftPending.keys.toList()) {
      _draftPersistTimers.remove(sid)?.cancel();
      if (!_draftWriting.containsKey(sid)) unawaited(_writeDraft(sid));
    }
  }

  Future<void> flushUiForTest() async => _uiStore?.flush();

  _SidebarPrefs _loadUiStateSync() {
    final store = _sharedUi();
    final raw = store == null ? null : _readJsonWithBackupSync(store.file);
    _modelGuideSeen = _modelGuideSeen || raw?['model_guide_seen'] == true;
    final ui = _parseUiState(raw);
    _lastUi = {
      'sidebar_visible': ui.sidebarVisible ?? true, 'sidebar_width': ui.sidebarWidth ?? 254.0,
      'sidebar_group_mode': ui.sidebarGroupMode ?? 'time', 'sidebar_nav_mode': ui.sidebarNavMode ?? 'sessions',
      'sidebar_group_expanded': ui.sidebarGroupExpanded, 'pinned_session_keys': ui.pinnedSessionKeys.toList(),
      'hidden_project_workspaces': ui.hiddenProjectWorkspaces.toList(),
    };
    return ui;
  }

  _SidebarPrefs _parseUiState(SettingsMap? raw) {
    if (raw == null) {
      return (sidebarVisible: null, sidebarWidth: null, sidebarGroupMode: null, sidebarNavMode: null, sidebarGroupExpanded: const {}, pinnedSessionKeys: const {}, hiddenProjectWorkspaces: const {});
    }
    final vis = raw['sidebar_visible'] is bool ? raw['sidebar_visible'] as bool : null;
    final w = (raw['sidebar_width'] as num?)?.toDouble().clamp(216.0, 336.0);
    final rawMode = raw['sidebar_group_mode']?.toString();
    const validModes = {'time', 'project', 'time_project', 'project_time'};
    final mode = (rawMode != null && validModes.contains(rawMode)) ? rawMode : null;
    final rawNav = raw['sidebar_nav_mode']?.toString();
    const validNavModes = {'sessions', 'bots'};
    final navMode = (rawNav != null && validNavModes.contains(rawNav)) ? rawNav : null;
    final expanded = <String, bool>{};
    if (raw['sidebar_group_expanded'] is Map) {
      for (final e in (raw['sidebar_group_expanded'] as Map).entries) {
        if (e.value is bool) expanded[e.key.toString()] = e.value as bool;
      }
    }
    final pinnedKeys = <String>{
      if (raw['pinned_session_keys'] is List)
        for (final v in raw['pinned_session_keys'] as List)
          if (v is String && v.isNotEmpty) v,
    };
    final hiddenKeys = <String>{
      if (raw['hidden_project_workspaces'] is List)
        for (final v in raw['hidden_project_workspaces'] as List)
          if (v is String && v.isNotEmpty) v,
    };
    return (
      sidebarVisible: vis,
      sidebarWidth: w,
      sidebarGroupMode: mode,
      sidebarNavMode: navMode,
      sidebarGroupExpanded: Map<String, bool>.unmodifiable(expanded),
      pinnedSessionKeys: Set<String>.unmodifiable(pinnedKeys),
      hiddenProjectWorkspaces: Set<String>.unmodifiable(hiddenKeys),
    );
  }

  @override
  void _scheduleTabsPersist({bool immediate = false}) {
    if (ZiWindowBridge.isSecondaryWindow || resolveDraftsDir() == null) return;
    if (_restoringSessionState || _bootRestorePending) {
      _tabsPersistDirty = true;
      return;
    }
    _tabsPersistTimer?.cancel();
    if (immediate) {
      _tabsPersistTimer = null;
      _flushTabsSync();
      return;
    }
    _tabsPersistTimer = Timer(const Duration(milliseconds: 90), () {
      _tabsPersistTimer = null;
      _flushTabsSync(asyncWrite: true);
    });
  }

  void _flushTabsSync({bool asyncWrite = false}) {
    if (ZiWindowBridge.isSecondaryWindow) return;
    if ((_restoringSessionState || _bootRestorePending) && !_tabsPersistDirty) return; _tabsPersistDirty = false;
    final dir = resolveDraftsDir();
    if (dir == null) return;
    try {
      dir.createSync(recursive: true);
      final tabs = <_PersistedOpenTab>[];
      var activeIdx = 0;
      for (final sid in state.openTabs) {
        if (state.sessionNames[sid] == 'personal_companion') continue;
        if (sid == state.activeSessionId) activeIdx = tabs.length;
        tabs.add(_PersistedOpenTab(
          sessionId: sid,
          name: state.sessionNames[sid] ?? '',
          workspace: state.sessionWorkspaces[sid] ?? state.workspace,
          botKey: state.botSessionKeys[sid],
          isFresh: state.isFreshNewSession(sid),
          wasBusy: state.sessions[sid]?.busy == true,
          title: state.knownSessionTitles[sid] ?? '',
        ));
      }
      final file = File('${dir.path}${Platform.pathSeparator}tabs.json');
      final persistedPreviews = <String, Object?>{
        for (final e in state.previews.entries)
          if (e.value.visible || e.value.expanded || e.value.tabs.isNotEmpty)
            e.key: e.value.toPersistJson(),
      };
      final hasSplitData = state.split.hasAnyExtra || state.split.savedChats.isNotEmpty;
      // 防御纵深：空白启动态（零标签+无分屏+无预览）绝不能覆盖已有布局存档。
      // 用户关掉最后一个标签会立即经 newSession 落一个空白新标签，真实空态不会走到这里；
      // 能走到这里的只有恢复完成前的初始空状态或异常路径，手滑覆盖一次即永久丢失布局。
      if (tabs.isEmpty && !hasSplitData && persistedPreviews.isEmpty) {
        final existing = _readJsonWithBackupSync(file);
        final existingTabs = existing?['tabs'];
        if (((existingTabs is List && existingTabs.isNotEmpty) ||
            existing?['split'] is Map ||
            existing?['previews'] is Map)) {
          return;
        }
      }
      final encoded = jsonEncode({
        'version': 2,
        'active_index': tabs.isEmpty ? 0 : activeIdx.clamp(0, tabs.length - 1),
        if (state.activeGroupId != null && state.activeGroupId!.isNotEmpty) 'active_group_id': state.activeGroupId,
        'tabs': [for (final t in tabs) t.toJson()],
        if (state.split.hasAnyExtra || state.split.savedChats.isNotEmpty) 'split': state.split.toJson(),
        if (persistedPreviews.isNotEmpty) 'previews': persistedPreviews,
      });
      if (asyncWrite) {
        unawaited(_atomicWriteAsync(file, encoded));
      } else {
        _atomicWriteSync(file, encoded);
      }
      // 目录快照（已保存清单 + 标题 + 更新时间）：首屏种子立刻画出上次界面，
      // 后端连上后由真实目录对齐替换。与 tabs.json 同受 _bootRestorePending 守卫，绝不在恢复期覆盖。
      final cacheFile = File('${dir.path}${Platform.pathSeparator}catalog_cache.json');
      final cacheEncoded = jsonEncode({
        'version': 1,
        'saved': [
          for (final e in state.savedSessions)
            {'name': e.name, 'title': e.title, 'updated_ms': e.updatedMs, 'is_open': e.isOpen, 'session_id': e.sessionId ?? '', 'workspace': e.workspace, 'session_dir': e.sessionDir},
        ],
        'titles': {for (final e in state.knownSessionTitles.entries) if (e.value.trim().isNotEmpty) e.key: e.value},
        'updated': state.sessionUpdatedMs,
      });
      if (asyncWrite) {
        unawaited(_atomicWriteAsync(cacheFile, cacheEncoded));
      } else {
        _atomicWriteSync(cacheFile, cacheEncoded);
      }
    } catch (e) {
      DesktopLogger.warn('draft', 'Flush tabs failed: $e');
    }
  }

  Completer<void>? _draftIdle;
  Future<void> _flushBeforeDisconnect() async {
    _flushAllPersistenceSync(syncDrafts: false);
    await _uiStore?.flush();
    if (_draftWriting.isNotEmpty) {
      final idle = _draftIdle ??= Completer<void>();
      await idle.future.timeout(const Duration(seconds: 1), onTimeout: () {});
    }
  }

  void _flushAllPersistenceSync({bool syncDrafts = true}) {
    _tabsPersistTimer?.cancel();
    _tabsPersistTimer = null;
    unawaited(_uiStore?.flush());
    for (final sid in List.of(_draftPending.keys)) {
      _draftPersistTimers.remove(sid)?.cancel();
      if (syncDrafts) {
        _flushSessionDraftSync(sid);
      } else if (!_draftWriting.containsKey(sid)) {
        unawaited(_writeDraft(sid));
      }
    }
    _flushTabsSync();
  }

  ({
    int activeIndex,
    String? activeGroupId,
    List<_PersistedOpenTab> tabs,
    Map<String, Object?>? splitRaw,
    Map<String, Object?> previewsRaw,
  }) _loadPersistedTabsSync() {
    final dir = resolveDraftsDir();
    if (dir == null) {
      return (activeIndex: 0, activeGroupId: null, tabs: const [], splitRaw: null, previewsRaw: const {});
    }
    final raw = _readJsonWithBackupSync(File('${dir.path}${Platform.pathSeparator}tabs.json'));
    if (raw == null) {
      return (activeIndex: 0, activeGroupId: null, tabs: const [], splitRaw: null, previewsRaw: const {});
    }
    try {
      final tabs = <_PersistedOpenTab>[
        for (final item in (raw['tabs'] as List?) ?? const [])
          if (item is Map<String, dynamic>) _PersistedOpenTab.fromMap(item)
          else if (item is Map) _PersistedOpenTab.fromMap(Map<String, dynamic>.from(item)),
      ];
      final idx = (raw['active_index'] as num?)?.toInt() ?? 0;
      final gid = raw['active_group_id']?.toString();
      final splitRaw = raw['split'] is Map ? Map<String, Object?>.from(raw['split'] as Map) : null;
      final previewsRaw = raw['previews'] is Map ? Map<String, Object?>.from(raw['previews'] as Map) : const <String, Object?>{};
      return (
        activeIndex: idx,
        activeGroupId: (gid != null && gid.isNotEmpty) ? gid : null,
        tabs: tabs,
        splitRaw: splitRaw,
        previewsRaw: previewsRaw,
      );
    } catch (_) {
      return (activeIndex: 0, activeGroupId: null, tabs: const [], splitRaw: null, previewsRaw: const {});
    }
  }

  ({List<SavedSessionEntry> saved, Map<String, String> titles, Map<String, int> updated}) _loadCatalogCacheSync() {
    final empty = (saved: <SavedSessionEntry>[], titles: <String, String>{}, updated: <String, int>{});
    final dir = resolveDraftsDir();
    if (dir == null) return empty;
    final raw = _readJsonWithBackupSync(File('${dir.path}${Platform.pathSeparator}catalog_cache.json'));
    if (raw == null) return empty;
    try {
      final saved = <SavedSessionEntry>[];
      for (final item in (raw['saved'] as List?) ?? const []) {
        if (item is! Map) continue;
        final m = Map<String, dynamic>.from(item);
        final sid = (m['session_id'] ?? '').toString();
        saved.add(SavedSessionEntry(
          name: (m['name'] ?? '').toString(),
          title: (m['title'] ?? '').toString(),
          updatedMs: (m['updated_ms'] as num?)?.toInt() ?? 0,
          isOpen: m['is_open'] == true,
          sessionId: sid.isEmpty ? null : sid,
          workspace: (m['workspace'] ?? '').toString(),
          sessionDir: (m['session_dir'] ?? '').toString(),
        ));
      }
      final titles = <String, String>{};
      if (raw['titles'] is Map) {
        for (final e in (raw['titles'] as Map).entries) {
          final v = e.value?.toString() ?? '';
          if (v.isNotEmpty) titles[e.key.toString()] = v;
        }
      }
      final updated = <String, int>{};
      if (raw['updated'] is Map) {
        for (final e in (raw['updated'] as Map).entries) {
          if (e.value is num) updated[e.key.toString()] = (e.value as num).toInt();
        }
      }
      return (saved: saved, titles: titles, updated: updated);
    } catch (_) {
      return empty;
    }
  }

  /// 首帧种子：同步读本地存档立刻恢复上次界面（标签/分屏/预览/侧栏清单/标题）。
  /// 只读不写；后端连上后由 _restorePersistedTabsOnConnect 按真实目录对齐并替换。
  ({List<String> openTabs, String? activeSessionId, Map<String, String> sessionNames, Map<String, String> sessionWorkspaces, Map<String, String> knownSessionTitles, Map<String, int> sessionUpdatedMs, List<SavedSessionEntry> savedSessions, Set<String> freshNewSessionIds, Map<String, String> botSessionKeys, SplitGridState split, Map<String, PreviewState> previews}) _seedBootSnapshot() {
    ({List<String> openTabs, String? activeSessionId, Map<String, String> sessionNames, Map<String, String> sessionWorkspaces, Map<String, String> knownSessionTitles, Map<String, int> sessionUpdatedMs, List<SavedSessionEntry> savedSessions, Set<String> freshNewSessionIds, Map<String, String> botSessionKeys, SplitGridState split, Map<String, PreviewState> previews}) emptySeed() => (
          openTabs: const <String>[], activeSessionId: null, sessionNames: const <String, String>{}, sessionWorkspaces: const <String, String>{}, knownSessionTitles: const <String, String>{}, sessionUpdatedMs: const <String, int>{}, savedSessions: const <SavedSessionEntry>[], freshNewSessionIds: const <String>{}, botSessionKeys: const <String, String>{}, split: const SplitGridState(), previews: const <String, PreviewState>{},
        );
    // 独立窗口与显式拉起（attach/打开存档等）不种主窗快照，避免闪现错误布局，随后由 launch 目标接管。
    if (ZiWindowBridge.isSecondaryWindow || ZiWindowBridge.launchConfig.hasExplicitTarget) return emptySeed();
    final saved = _loadPersistedTabsSync();
    final cache = _loadCatalogCacheSync();
    final openTabs = <String>[];
    final nameMap = <String, String>{};
    final wsMap = <String, String>{};
    final titleMap = <String, String>{...cache.titles};
    final tsMap = <String, int>{...cache.updated};
    final freshIds = <String>{};
    final botKeys = <String, String>{};
    for (final t in saved.tabs) {
      if (t.sessionId.isEmpty || t.name == 'personal_companion') continue;
      if (!openTabs.contains(t.sessionId)) openTabs.add(t.sessionId);
      _localTabOpenedAtMs[t.sessionId] = DateTime.now().millisecondsSinceEpoch;
      if (t.name.isNotEmpty) nameMap[t.sessionId] = t.name;
      if (t.workspace.isNotEmpty) wsMap[t.sessionId] = t.workspace;
      if (t.title.isNotEmpty) titleMap[t.sessionId] = t.title;
      if (t.isFresh) freshIds.add(t.sessionId);
      if (t.botKey != null && t.botKey!.isNotEmpty) botKeys[t.sessionId] = t.botKey!;
    }
    final openSet = openTabs.toSet();
    final savedSessions = <SavedSessionEntry>[];
    for (final e in cache.saved) {
      final sid = e.sessionId;
      if (sid != null && sid.isNotEmpty) {
        nameMap.putIfAbsent(sid, () => e.name);
        if (e.title.trim().isNotEmpty) titleMap.putIfAbsent(sid, () => e.title.trim());
        if (e.updatedMs > 0) tsMap.putIfAbsent(sid, () => e.updatedMs);
      }
      savedSessions.add(SavedSessionEntry(name: e.name, title: e.title, updatedMs: e.updatedMs, isOpen: sid != null && openSet.contains(sid), sessionId: e.sessionId, workspace: e.workspace, sessionDir: e.sessionDir));
    }
    final previews = <String, PreviewState>{};
    for (final entry in saved.previewsRaw.entries) {
      if (entry.value is! Map) continue;
      final parsed = PreviewState.fromPersistMap(entry.value as Map);
      if (parsed.visible || parsed.expanded || parsed.tabs.isNotEmpty) previews[entry.key] = parsed;
    }
    var split = const SplitGridState();
    if (saved.splitRaw != null) {
      var parsed = SplitGridState.fromMap(saved.splitRaw!);
      bool valid(SplitPaneContent c) => switch (c.kind) {
            SplitPaneKind.session => c.sessionId != null && openSet.contains(c.sessionId),
            SplitPaneKind.group => c.groupId != null && c.groupId!.isNotEmpty,
            SplitPaneKind.agent => c.sessionId != null && openSet.contains(c.sessionId) && (c.agentId?.isNotEmpty ?? false),
            SplitPaneKind.preview => (c.previewKey != null && previews.containsKey(c.previewKey)) || (c.sessionId != null && openSet.contains(c.sessionId)),
          };
      for (final s in SplitSlot.values) {
        final cur = parsed.tabsFor(s);
        final filtered = cur.removeWhere((c) => !valid(c));
        if (filtered.tabs.length != cur.tabs.length) parsed = parsed.withTabs(s, filtered);
        final sc = parsed.savedChatFor(s);
        if (sc != null && !valid(sc)) parsed = parsed.withSavedChat(s, null);
      }
      parsed = _compactGrid(parsed);
      if (parsed.isMultiPane) {
        final target = parsed.tabsFor(parsed.focused).isNotEmpty ? parsed.focused : _firstNonEmptySlot(parsed);
        split = parsed.copyWith(focused: target);
      }
    }
    String? activeId;
    if (openTabs.isNotEmpty) {
      final fc = split.hasAnyExtra ? split.tabsFor(split.focused).active : null;
      if (fc?.kind == SplitPaneKind.session && fc!.sessionId != null && openSet.contains(fc.sessionId)) {
        activeId = fc.sessionId;
      } else {
        activeId = openTabs[saved.activeIndex.clamp(0, openTabs.length - 1)];
      }
    }
    return (openTabs: openTabs, activeSessionId: activeId, sessionNames: nameMap, sessionWorkspaces: wsMap, knownSessionTitles: titleMap, sessionUpdatedMs: tsMap, savedSessions: savedSessions, freshNewSessionIds: freshIds, botSessionKeys: botKeys, split: split, previews: previews);
  }

  static Set<String> _collectSplitReferencedSids(Map<String, Object?>? splitRaw) {
    final out = <String>{};
    if (splitRaw == null) return out;
    void scanContent(Object? m) {
      if (m is Map) {
        final sid = m['session_id']?.toString();
        if (sid != null && sid.isNotEmpty) out.add(sid);
      }
    }
    final slots = splitRaw['slots'];
    if (slots is Map) {
      for (final slotVal in slots.values) {
        if (slotVal is Map && slotVal['tabs'] is List) {
          for (final t in (slotVal['tabs'] as List)) {
            scanContent(t);
          }
        }
      }
    }
    final savedChats = splitRaw['saved_chats'];
    if (savedChats is Map) {
      for (final v in savedChats.values) {
        scanContent(v);
      }
    }
    return out;
  }

  static Set<String> _collectSplitReferencedGroupIds(Map<String, Object?>? splitRaw, String? activeGroupId) {
    final out = <String>{};
    if (activeGroupId != null && activeGroupId.isNotEmpty) out.add(activeGroupId);
    if (splitRaw == null) return out;
    final slots = splitRaw['slots'];
    if (slots is Map) {
      for (final slotVal in slots.values) {
        if (slotVal is Map && slotVal['tabs'] is List) {
          for (final t in (slotVal['tabs'] as List)) {
            if (t is Map && t['kind']?.toString() == 'group') {
              final gid = t['group_id']?.toString();
              if (gid != null && gid.isNotEmpty) out.add(gid);
            }
          }
        }
      }
    }
    return out;
  }

  Future<void> _hydrateRestoredPreviewFiles(Map<String, PreviewState> restored) async {
    for (final entry in restored.entries) {
      final storeKey = entry.key;
      for (final tab in entry.value.tabs) {
        final path = tab.tab == PreviewTabKind.image ? (tab.imagePath ?? tab.filePath) : tab.filePath;
        if (path == null || path.isEmpty) continue;
        if (tab.tab == PreviewTabKind.text && tab.textContent.isEmpty) {
          try {
            final (txt, isBin) = await _readPreviewTextFileWithPath(path);
            if (!isBin) {
              updatePreview(
                (p) => p.copyWith(textContent: txt),
                sessionId: storeKey,
                tabId: tab.id,
              );
            }
          } catch (_) {}
        } else if (tab.tab == PreviewTabKind.image && tab.imageBytes == null && (tab.imagePath ?? '').isEmpty) {
          try {
            final raw = await readRemoteOrLocalBytes(path);
            if (raw != null && raw.isNotEmpty) {
              updatePreview(
                (p) => p.copyWith(imageBytes: raw),
                sessionId: storeKey,
                tabId: tab.id,
              );
            }
          } catch (_) {}
        }
      }
    }
  }

  Future<void> _applyRestoredSplitAndPreviews(
    ({
      int activeIndex,
      String? activeGroupId,
      List<_PersistedOpenTab> tabs,
      Map<String, Object?>? splitRaw,
      Map<String, Object?> previewsRaw,
    }) saved,
    Map<String, String> sidRemap,
  ) async {
    final groupIds = _collectSplitReferencedGroupIds(saved.splitRaw, saved.activeGroupId);
    if (groupIds.isNotEmpty) {
      await refreshGroups();
      await Future.wait([for (final gid in groupIds) _subscribeAndStoreGroup(gid)]);
    }

    final restoredPreviews = <String, PreviewState>{};
    for (final entry in saved.previewsRaw.entries) {
      if (entry.value is! Map) continue;
      final rawKey = entry.key;
      final mappedKey = sidRemap[rawKey] ?? rawKey;
      final parsed = PreviewState.fromPersistMap(entry.value as Map);
      if (parsed.visible || parsed.expanded || parsed.tabs.isNotEmpty) {
        restoredPreviews[mappedKey] = parsed;
      }
    }

    SplitGridState nextSplit = const SplitGridState();
    if (saved.splitRaw != null) {
      var parsedSplit = SplitGridState.fromMap(
        saved.splitRaw!,
        remapSessionId: (old) => sidRemap[old] ?? old,
      );
      final openSet = state.openTabs.toSet();
      bool isValidContent(SplitPaneContent c) => switch (c.kind) {
            SplitPaneKind.session => c.sessionId != null && openSet.contains(c.sessionId),
            SplitPaneKind.group => c.groupId != null && (state.groupViews.containsKey(c.groupId) || state.groups.any((g) => g.group.id == c.groupId)),
            SplitPaneKind.agent => c.sessionId != null && openSet.contains(c.sessionId) && (c.agentId?.isNotEmpty ?? false),
            SplitPaneKind.preview => (c.previewKey != null && restoredPreviews.containsKey(c.previewKey)) ||
                (c.sessionId != null && openSet.contains(c.sessionId)),
          };
      for (final s in SplitSlot.values) {
        final curTabs = parsedSplit.tabsFor(s);
        final filtered = curTabs.removeWhere((c) => !isValidContent(c));
        if (filtered.tabs.length != curTabs.tabs.length) {
          parsedSplit = parsedSplit.withTabs(s, filtered);
        }
        final sc = parsedSplit.savedChatFor(s);
        if (sc != null && !isValidContent(sc)) {
          parsedSplit = parsedSplit.withSavedChat(s, null);
        }
      }
      parsedSplit = _compactGrid(parsedSplit);
      if (parsedSplit.isMultiPane) {
        final targetFocus = parsedSplit.tabsFor(parsedSplit.focused).isNotEmpty
            ? parsedSplit.focused
            : _firstNonEmptySlot(parsedSplit);
        nextSplit = parsedSplit.copyWith(focused: targetFocus);
      }
    }

    final nextActiveGroup = (saved.activeGroupId != null &&
            (state.groupViews.containsKey(saved.activeGroupId) || state.groups.any((g) => g.group.id == saved.activeGroupId)))
        ? saved.activeGroupId
        : null;
    final focusedContent = nextSplit.hasAnyExtra ? nextSplit.tabsFor(nextSplit.focused).active : null;
    final nextSid = focusedContent?.kind == SplitPaneKind.session
        ? focusedContent!.sessionId
        : state.activeSessionId;
    final finalGid = focusedContent?.kind == SplitPaneKind.group
        ? focusedContent!.groupId
        : nextActiveGroup;

    if (nextSplit.hasAnyExtra || restoredPreviews.isNotEmpty || finalGid != null || saved.previewsRaw.isNotEmpty) {
      // 预览以存档为准整体替换：只保留恢复期间新建条目（键不在存档原始键集合内）。
      final savedKeys = <String>{for (final k in saved.previewsRaw.keys) ...[k, sidRemap[k] ?? k]};
      final mergedPrevs = <String, PreviewState>{
        for (final e in state.previews.entries) if (!savedKeys.contains(e.key)) e.key: e.value,
        ...restoredPreviews,
      };
      state = state.copyWith(
        split: nextSplit,
        previews: mergedPrevs,
        activeSessionId: nextSid,
        activeGroupId: finalGid,
        clearActiveGroup: finalGid == null,
      );
      _ensureVisibleSessionsAwake(nextSid != null ? [nextSid] : null);
      if (restoredPreviews.isNotEmpty) {
        unawaited(_hydrateRestoredPreviewFiles(restoredPreviews));
      }
    }
  }

  Future<void> _restorePersistedTabsOnConnect(
    ZiIpcClient client,
    SessionCatalog activeCat, {
    List<String>? resumeNames,
  }) async {
    _restoringSessionState = true;
    try {
      final saved = _loadPersistedTabsSync();
      final splitRefSids = _collectSplitReferencedSids(saved.splitRaw);
      final visibleOpen = [
        for (final s in activeCat.open)
          if (s.name != 'personal_companion') s,
      ];
      if (visibleOpen.isNotEmpty) {
        final sidRemap = <String, String>{};
        final matchedOpenIds = <String>{};
        final orderedOpenIds = <String>[];
        for (final t in saved.tabs) {
          final match = visibleOpen.cast<SessionSummary?>().firstWhere(
                (s) =>
                    s != null &&
                    !matchedOpenIds.contains(s.sessionId) &&
                    (s.sessionId == t.sessionId || (t.name.isNotEmpty && s.name == t.name)),
                orElse: () => null,
              );
          if (match != null) {
            matchedOpenIds.add(match.sessionId);
            orderedOpenIds.add(match.sessionId);
            sidRemap[t.sessionId] = match.sessionId;
          }
        }
        // 以存档快照为准：快照没有的会话不补成标签（已关标签靠此复活）；快照内缺席仍按名续恢复。
        _eligibleAutoRetrySids.addAll(orderedOpenIds);
        await Future.wait([for (final s in visibleOpen) client.subscribe(s.sessionId)]);
        // 快照为空（首次启动/存档清空）时无命中标签：以第一个打开会话为活动标签兜底，避免空表取首元素崩溃。
        var activeId = orderedOpenIds.isEmpty ? visibleOpen.first.sessionId : orderedOpenIds.first;
        if (saved.tabs.isNotEmpty && saved.activeIndex >= 0 && saved.activeIndex < saved.tabs.length) {
          final target = saved.tabs[saved.activeIndex];
          final remapped = sidRemap[target.sessionId];
          if (remapped != null && orderedOpenIds.contains(remapped)) {
            activeId = remapped;
          }
        }
        state = state.copyWith(openTabs: orderedOpenIds.isEmpty ? [activeId] : orderedOpenIds, activeSessionId: activeId);
        // 给恢复标签盖「刚打开」时间戳：恢复后首帧目录滞后时进入 30 秒对账宽限，不得被无足迹即摘逻辑秒杀。
        final restoredAt = DateTime.now().millisecondsSinceEpoch;
        for (final sid in orderedOpenIds) {
          _localTabOpenedAtMs[sid] = restoredAt;
        }
        await Future.wait([for (final s in visibleOpen) _restoreDraftIntoState(s.sessionId, name: s.name, workspace: s.workspace)]);
        // 恢复在持久快照中存在、但守护进程尚未开启的空白页 / 草稿页 / 分屏引用会话。
        // 开会话的网络等待并行发出，登记仍按存档顺序串行执行，避免并发改写标签表竞态。
        final missingTabs = <_PersistedOpenTab>[];
        final missingDraft = <bool>[];
        for (final t in saved.tabs) {
          if (sidRemap.containsKey(t.sessionId)) continue;
          final alreadyOpen = state.openTabs.any(
            (id) => id == t.sessionId || (t.name.isNotEmpty && state.sessionNames[id] == t.name),
          );
          if (alreadyOpen) continue;
          final hasDraft = _findDraftRecord(sessionId: t.sessionId, name: t.name, workspace: t.workspace)?.hasAny == true;
          final inSplit = splitRefSids.contains(t.sessionId);
          // 守护进程启动瞬间的 open 快照可能还没包含某会话（自动恢复未完/目录滞后），
          // 标签并不等于已关闭：它在 saved 目录里仍可定位时必须按名 resume 恢复，
          // 否则该标签会被当作已关闭永久丢弃（重启后少一个标签）。
          final inSavedCatalog = activeCat.saved.any(
            (e) =>
                e.sessionId == t.sessionId ||
                (t.name.isNotEmpty &&
                    e.name == t.name &&
                    (e.workspace.isEmpty || t.workspace.isEmpty || WorkbenchNotifier._sameWorkspacePath(e.workspace, t.workspace))),
          );
          if (!t.isFresh && !hasDraft && !inSplit && !inSavedCatalog) continue;
          missingTabs.add(t);
          missingDraft.add(hasDraft);
        }
        if (missingTabs.isNotEmpty) {
          final openedList = await Future.wait([
            for (var i = 0; i < missingTabs.length; i++)
              _openRestoredTabSummary(client, missingTabs[i], allowFreshFallback: missingTabs[i].isFresh || missingDraft[i] || splitRefSids.contains(missingTabs[i].sessionId)),
          ]);
          for (var i = 0; i < missingTabs.length; i++) {
            final opened = openedList[i];
            if (opened == null) continue;
            final newSid = await _registerRestoredTab(client, missingTabs[i], opened);
            if (newSid != null) sidRemap[missingTabs[i].sessionId] = newSid;
          }
        }
        // 分屏里独有、顶部标签未收录的会话：在 saved 目录中按 sid 定位并补恢复，
        // 否则 _applyRestoredSplitAndPreviews 的 openSet 校验会把整个窗格过滤掉。
        final splitExtras = <_PersistedOpenTab>[];
        for (final sid in splitRefSids) {
          if (sidRemap.containsKey(sid)) continue;
          if (state.openTabs.contains(sid)) {
            sidRemap[sid] = sid;
            continue;
          }
          final entry = activeCat.saved.cast<SavedSessionEntry?>().firstWhere(
                (e) => e != null && e.sessionId == sid && e.name.isNotEmpty,
                orElse: () => null,
              );
          if (entry == null) continue;
          splitExtras.add(_PersistedOpenTab(sessionId: sid, name: entry.name, workspace: entry.workspace));
        }
        if (splitExtras.isNotEmpty) {
          final openedList = await Future.wait([for (final t in splitExtras) _openRestoredTabSummary(client, t, allowFreshFallback: true)]);
          for (var i = 0; i < splitExtras.length; i++) {
            final opened = openedList[i];
            if (opened == null) continue;
            final newSid = await _registerRestoredTab(client, splitExtras[i], opened);
            if (newSid != null) sidRemap[splitExtras[i].sessionId] = newSid;
          }
        }
        await _applyRestoredSplitAndPreviews(saved, sidRemap);
        return;
      }

      if (saved.tabs.isNotEmpty) {
        final sidRemap = <String, String>{};
        final restoredIds = <String>[];
        // 后端刚重启、已打开列表为空时：开会话并行发出，登记按存档顺序串行（防并发改标签表）。
        final openedList = await Future.wait([
          for (final t in saved.tabs)
            _openRestoredTabSummary(client, t, allowFreshFallback: t.isFresh || _findDraftRecord(sessionId: t.sessionId, name: t.name, workspace: t.workspace)?.hasAny == true || splitRefSids.contains(t.sessionId)),
        ]);
        for (var i = 0; i < saved.tabs.length; i++) {
          final opened = openedList[i];
          if (opened == null) continue;
          final sid = await _registerRestoredTab(client, saved.tabs[i], opened);
          if (sid != null) {
            sidRemap[saved.tabs[i].sessionId] = sid;
            restoredIds.add(sid);
            _eligibleAutoRetrySids.add(sid);
          }
        }
        // 同上：守护进程已重启（open 为空）时，分屏独有会话只能靠 saved 目录按 sid 补恢复。
        final splitExtras = <_PersistedOpenTab>[];
        for (final sid in splitRefSids) {
          if (sidRemap.containsKey(sid) || restoredIds.contains(sid)) {
            sidRemap.putIfAbsent(sid, () => sid);
            continue;
          }
          final entry = activeCat.saved.cast<SavedSessionEntry?>().firstWhere(
                (e) => e != null && e.sessionId == sid && e.name.isNotEmpty,
                orElse: () => null,
              );
          if (entry == null) continue;
          splitExtras.add(_PersistedOpenTab(sessionId: sid, name: entry.name, workspace: entry.workspace));
        }
        if (splitExtras.isNotEmpty) {
          final openedExtras = await Future.wait([for (final t in splitExtras) _openRestoredTabSummary(client, t, allowFreshFallback: true)]);
          for (var i = 0; i < splitExtras.length; i++) {
            final opened = openedExtras[i];
            if (opened == null) continue;
            final newSid = await _registerRestoredTab(client, splitExtras[i], opened);
            if (newSid != null) {
              sidRemap[splitExtras[i].sessionId] = newSid;
              restoredIds.add(newSid);
              _eligibleAutoRetrySids.add(newSid);
            }
          }
        }
        if (restoredIds.isNotEmpty) {
          final idx = saved.activeIndex.clamp(0, restoredIds.length - 1);
          state = state.copyWith(openTabs: restoredIds, activeSessionId: restoredIds[idx]);
          await _applyRestoredSplitAndPreviews(saved, sidRemap);
          return;
        }
      }

      if (resumeNames != null && resumeNames.isNotEmpty) {
        final restoredIds = <String>[];
        for (final r in resumeNames) {
          final sid = await _openAndRegisterSession(client, resumeName: r, activate: true);
          if (sid != null) {
            restoredIds.add(sid);
            _eligibleAutoRetrySids.add(sid);
            await _restoreDraftIntoState(sid, name: r);
          }
        }
        if (restoredIds.isNotEmpty) return;
      }

      // 真实目录否决了全部种子标签时清掉首帧种下的分屏/预览残影，再落到新会话。
      if (state.split.hasAnyExtra || state.previews.isNotEmpty) {
        state = state.copyWith(split: const SplitGridState(), previews: const {}, clearActiveSession: true, clearActiveGroup: true);
      }
      await newSession();
    } finally {
      _restoringSessionState = false;
      _tabsPersistDirty ? _flushTabsSync() : _scheduleTabsPersist(); // 恢复期改动补写（脏标记豁免守卫）。
    }
  }

  /// 只发开会话请求拿摘要（纯网络等待，可 Future.wait 并行）；登记状态由 _registerRestoredTab 按序串行做。
  Future<({SessionSummary summary, bool wasFresh, bool isBot})?> _openRestoredTabSummary(
    ZiIpcClient client,
    _PersistedOpenTab tab, {
    required bool allowFreshFallback,
  }) async {
    if (tab.botKey != null && tab.botKey!.isNotEmpty) {
      final parts = tab.botKey!.split(':');
      if (parts.length == 2) {
        try {
          final res = await client.openBotSession(scope: parts[0], name: parts[1]);
          return (summary: res.summary, wasFresh: false, isBot: true);
        } catch (_) {}
      }
    }
    final ws = tab.workspace.isNotEmpty ? tab.workspace : state.workspace;
    SessionSummary? summary;
    var wasCreatedFresh = false;
    if (tab.name.isNotEmpty) {
      try {
        summary = await client.openSession(workspace: ws, resume: tab.name, visualComponents: false);
      } catch (_) {
        summary = null;
      }
    }
    // 仅对真正的新空白标签允许开新会话兜底；已有名字的旧会话 resume 失败绝不用空白新会话顶替（旧会话被吞），
    // 空名且调用方允许时才兜底（草稿页随后靠恢复草稿重建）。
    if (summary == null && (tab.isFresh || (allowFreshFallback && tab.name.isEmpty))) {
      try {
        summary = await client.openSession(workspace: ws, visualComponents: false);
        wasCreatedFresh = true;
      } catch (_) {
        summary = null;
      }
    }
    if (summary == null) return null;
    return (summary: summary, wasFresh: wasCreatedFresh, isBot: false);
  }

  Future<String?> _registerRestoredTab(
    ZiIpcClient client,
    _PersistedOpenTab tab,
    ({SessionSummary summary, bool wasFresh, bool isBot}) opened,
  ) async {
    final summary = opened.summary;
    if (opened.isBot) {
      await _registerOpenedSession(client, summary, botKey: tab.botKey, activate: false);
      await _restoreDraftIntoState(summary.sessionId, name: summary.name, workspace: summary.workspace);
      return summary.sessionId;
    }
    final ws = tab.workspace.isNotEmpty ? tab.workspace : state.workspace;
    await _registerOpenedSession(
      client,
      summary,
      fallbackWorkspace: ws,
      resumeName: (!opened.wasFresh && tab.name.isNotEmpty) ? tab.name : null,
      activate: false,
    );
    await _restoreDraftIntoState(summary.sessionId, name: tab.name.isNotEmpty ? tab.name : summary.name, workspace: ws);
    if (state.drafts[summary.sessionId] == null &&
        state.activeCommands[summary.sessionId] == null &&
        state.attachments[summary.sessionId] == null) {
      await _restoreDraftIntoState(summary.sessionId, lookupSessionId: tab.sessionId, workspace: ws);
    }
    return summary.sessionId;
  }


  void _listenClientDisconnect(ZiIpcClient client) {
    unawaited(_disconnectSub?.cancel());
    _disconnectSub = client.unexpectedDisconnects.listen((reason) {
      if (_exitingAll || _reconnecting || !identical(_client, client)) return;
      unawaited(_handleUnexpectedDisconnect(reason));
    });
  }

  Future<void> _handleUnexpectedDisconnect(String reason) async {
    if (_reconnecting || _exitingAll) return;
    _reconnecting = true;
    final busyNames = <String>{
      for (final e in state.sessions.entries)
        if (e.value.busy || e.value.pendingInputs.isNotEmpty)
          (state.sessionNames[e.key] ?? e.key),
    };
    final resumeNames = [
      for (final sid in state.openTabs)
        if ((state.sessionNames[sid] ?? '').isNotEmpty) state.sessionNames[sid]!,
    ];
    _flushAllPersistenceSync();
    _cancelStreams();
    _client = null;
    state = state.copyWith(connected: false, connecting: true, clearConnectionError: true);
    showToast('连接意外中断，正在自动重连…');

    Object? lastErr = reason;
    const retryDelaysMs = [250, 450, 700, 900, 1200, 1500, 1500, 2000, 2500, 3000];
    try {
      for (var attempt = 1; attempt <= retryDelaysMs.length; attempt++) {
        if (_exitingAll) return;
        await Future<void>.delayed(Duration(milliseconds: retryDelaysMs[attempt - 1]));
        if (_exitingAll) return;
        try {
          if (!state.isWslBackend && attempt <= 3) {
            final attached = await _connectExistingOnly(resumeNames: resumeNames);
            if (!attached) continue;
          } else {
            await _connectOrSpawn(resumeNames: resumeNames);
          }
          if (_client != null) {
            for (final sid in state.openTabs) {
              final s = state.sessions[sid];
              final sName = state.sessionNames[sid] ?? sid;
              if (s != null && !s.busy && (s.outcome == '已中断' || busyNames.contains(sName))) {
                _eligibleAutoRetrySids.add(sid);
                _evaluateInterruptedSession(sid, s);
              }
            }
            return;
          }
        } catch (e) {
          lastErr = e;
        }
      }
      final errMsg = '执行失败：连接意外中断且自动重连失败（$lastErr）';
      state = state.copyWith(connecting: false, connected: false, connectionError: errMsg);
      showToast(errMsg, isError: true);
    } finally {
      _reconnecting = false;
    }
  }

  void _evaluateInterruptedSession(String sid, SessionStateView nextSession, {SessionStateView? prevSession}) {
    if (_exitingAll) return;
    final outcome = (nextSession.outcome ?? '').trim();
    final err = (nextSession.error ?? '').trim();
    final justFinished = prevSession?.busy == true && !nextSession.busy;

    if (nextSession.busy) {
      if (state.sessionRetryErrors.containsKey(sid)) {
        state = state.copyWith(sessionRetryErrors: WorkbenchNotifier._mapWithout(state.sessionRetryErrors, sid));
      }
      return;
    }

    if (_autoRetryingSids.contains(sid)) {
      if (outcome == '已完成') {
        _autoRetryingSids.remove(sid);
        _autoRetryAttempts.remove(sid);
        return;
      }
      if (justFinished && (err.isNotEmpty || outcome.startsWith('执行失败：') || outcome == '已中断')) {
        final attempts = _autoRetryAttempts[sid] ?? 0;
        final isPermanent = err.contains('模型') ||
            err.contains('NoModel') ||
            outcome.contains('已达上限') ||
            err.contains('已达上限');
        if (attempts < 2 && !isPermanent) {
          Future<void>.delayed(const Duration(milliseconds: 800), () {
            final latest = state.sessions[sid];
            if (!_exitingAll && latest != null && !latest.busy) {
              unawaited(_triggerAutoRetry(sid));
            }
          });
          return;
        }
        _autoRetryingSids.remove(sid);
        final finalMsg = err.isNotEmpty
            ? '执行失败：$err'
            : (outcome.startsWith('执行失败：') ? outcome : '执行失败：异常中断自动重试失败，请检查网络或配置后重试');
        if (err.isEmpty && !outcome.startsWith('执行失败：')) {
          state = state.copyWith(sessionRetryErrors: WorkbenchNotifier._mapWith(state.sessionRetryErrors, sid, finalMsg));
        }
        showToast(finalMsg, isError: true);
        return;
      }
      return;
    }

    if (outcome.startsWith('执行失败：异常中断自动重试已达上限') && _notifiedExhaustedSids.add(sid)) {
      showToast(outcome, isError: true);
      return;
    }

    if (_eligibleAutoRetrySids.remove(sid) &&
        outcome == '已中断' &&
        nextSession.pendingQuestion == null &&
        (_autoRetryAttempts[sid] ?? 0) < 2) {
      unawaited(_triggerAutoRetry(sid));
    }
  }

  Future<void> _triggerAutoRetry(String sid) async {
    final c = _client;
    if (_exitingAll || c == null || _inFlightRetryRpc.contains(sid)) return;
    final attempts = _autoRetryAttempts[sid] ?? 0;
    if (attempts >= 2) {
      const msg = '执行失败：异常中断自动重试已达上限（2 次），请检查网络或配置后重试';
      _autoRetryingSids.remove(sid);
      state = state.copyWith(sessionRetryErrors: WorkbenchNotifier._mapWith(state.sessionRetryErrors, sid, msg));
      showToast(msg, isError: true);
      return;
    }
    _inFlightRetryRpc.add(sid);
    _autoRetryingSids.add(sid);
    _autoRetryAttempts[sid] = attempts + 1;
    try {
      await c.sendCommand(sid, const {'type': 'retry_interrupted'});
      if (state.sessionRetryErrors.containsKey(sid)) {
        state = state.copyWith(sessionRetryErrors: WorkbenchNotifier._mapWithout(state.sessionRetryErrors, sid));
      }
      showToast('检测到任务异常中断，正在第 ${attempts + 1} 次自动重试…');
    } catch (e) {
      _autoRetryingSids.remove(sid);
      final errMsg = e.toString().startsWith('执行失败：') ? e.toString() : '执行失败：$e';
      state = state.copyWith(sessionRetryErrors: WorkbenchNotifier._mapWith(state.sessionRetryErrors, sid, errMsg));
      showToast(errMsg, isError: true);
    } finally {
      _inFlightRetryRpc.remove(sid);
    }
  }

  void flushPersistenceForTest() => _flushAllPersistenceSync();

  void beginBootRestoreForTest() => _bootRestorePending = true;

  _SidebarPrefs loadUiStateForTest() => _loadUiStateSync();

  Future<void> restoreTabsForTest(ZiIpcClient client, SessionCatalog activeCat) async {
    await _restorePersistedTabsOnConnect(client, activeCat);
    _bootRestorePending = false;
  }

  void syncCatalogForTest(SessionCatalog cat) => _syncCatalogOpenTabs(cat);

  Future<void> restoreDraftForTest(String sid, {bool refreshFromDisk = false}) =>
      _restoreDraftIntoState(sid, refreshFromDisk: refreshFromDisk);
}

typedef _SidebarPrefs = ({
    bool? sidebarVisible,
    double? sidebarWidth,
    String? sidebarGroupMode,
    String? sidebarNavMode,
    Map<String, bool> sidebarGroupExpanded,
    Set<String> pinnedSessionKeys,
    Set<String> hiddenProjectWorkspaces,
  });
