part of 'workbench_state.dart';

/// 会话归档/导出/重命名、消息提交/命令派发、侧栏/设置面板与群事件处理混入。
mixin _WorkbenchCommands on Notifier<WorkbenchState>, _WorkbenchModelAdmin, _WorkbenchSplitPanes, _WorkbenchOps, _WorkbenchRecovery {
  Map<String, ({String title, int updatedMs})> get _preservedSavedMeta;
  Set<String> get _hiddenDiskNames;
  Set<String> get _freshCreatedSessions;
  Set<String> get _wakingHibernatedSids;
  @override
  Map<String, int> get _localTabOpenedAtMs;
  Map<String, DateTime> get _catalogAbsentSince;
  Set<String> get _locallyClosedTabs;
  Set<String> get _closedWorkerSessions;
  Map<String, ({String clientId, String text, List<String> cmds, List<PendingLocalAttachment> atts})> get _lastPendingInput;
  int _optSeq = 0;
  int _nextUpdatedMs();
  Map<String, List<OptimisticInput>> _dropOptimistic(Map<String, List<OptimisticInput>> cur, String sid, String clientId);
  @override
  // ignore: unused_element_parameter
  Future<void> _registerOpenedSession(ZiIpcClient c, SessionSummary summary, {String fallbackWorkspace = '', String? resumeName, String? botKey, bool isFork = false, bool activate = false, SplitSlot? targetSlot});
  Future<void> refreshWorkspaceCatalog([String? workspace]);
  Future<void> refreshArchivedSessions();
  Future<void> openExistingSession({String? sessionId, String? workspace, String? resumeName, String? sessionDir});
  @override
  // ignore: unused_element_parameter
  Future<void> newSession({String? resumeName, String? workspaceOverride, SplitSlot? targetSlot});
  void insertTabAt(String sessionId, int index);
  Future<void> closeTab(String sessionId);
  @override
  Future<void> _detachOpenTab(String sessionId, {required bool preserveIfNonEmpty, required bool deleteFromDiskIfEmptyOrDeleted, bool forceHideSaved = false, bool unsubscribeOnly = false, bool skipServerClose = false});
  void _cacheOptimisticImages(String clientId, List<Uint8List?> images);
  WorkbenchState _stateWithoutSessions(
    Iterable<String> sids, {
    required List<String> openTabs,
    required String? activeSessionId,
  });

  void _archiveEntry(SessionSummary summary, {SavedSessionEntry? savedEntry, bool silent = false}) {
    _hiddenDiskNames.add(savedEntry?.uniqueKey ?? (summary.sessionDir.isNotEmpty ? summary.sessionDir : summary.name));
    state = state.copyWith(
      archivedSessions: [
        summary,
        for (final a in state.archivedSessions)
          if (a.sessionId != summary.sessionId &&
              (summary.sessionDir.isEmpty || a.sessionDir != summary.sessionDir))
            a,
      ],
      savedSessions: savedEntry != null
          ? state.savedSessions.where((e) => e.uniqueKey != savedEntry.uniqueKey).toList()
          : null,
    );
    if (!silent) {
      showToast(ZiStrings.tr(ref.read(themePrefsProvider).language, 'archive.archivedToast', {'title': summary.title}));
    }
  }

  Future<(SessionSummary, bool)> _persistArchive(
    SessionSummary base, {
    String? sessionId,
    String? workspace,
    String? name,
    String? sessionDir,
    String? title,
  }) async {
    final c = _client;
    if (c == null) return (base, false);
    try {
      final rec = await c.archiveSession(
        sessionId: sessionId,
        workspace: (workspace ?? '').isNotEmpty ? workspace : null,
        name: name,
        sessionDir: (sessionDir ?? '').isNotEmpty ? sessionDir : null,
        title: title,
      );
      return (
        SessionSummary(
          sessionId: rec.sessionId.isNotEmpty ? rec.sessionId : base.sessionId,
          name: rec.name.isNotEmpty ? rec.name : base.name,
          title: rec.title.isNotEmpty ? rec.title : base.title,
          workspace: rec.workspace.isNotEmpty ? rec.workspace : base.workspace,
          model: rec.model.isNotEmpty ? rec.model : base.model,
          effort: base.effort,
          sessionDir: rec.sessionDir.isNotEmpty ? rec.sessionDir : base.sessionDir,
        ),
        true,
      );
    } catch (e) {
      DesktopLogger.warn('archive', 'archiveSession(${name ?? sessionId}) error: $e');
      return (base, false);
    }
  }

  Future<void> archiveSession(String sessionId) async {
    final s = state.sessions[sessionId];
    if (s == null) return;
    final lang = ref.read(themePrefsProvider).language;
    final diskName = state.sessionNames[sessionId] ?? sessionId;
    final ws = (state.sessionWorkspaces[sessionId] ?? state.workspace).trim();
    final tabDir = (diskName.isNotEmpty && ws.isNotEmpty)
        ? '$ws${Platform.pathSeparator}.ziagent${Platform.pathSeparator}sessions${Platform.pathSeparator}$diskName'
        : '';
    final title = state.displayTitleFor(sessionId, lang);
    final base = SessionSummary(sessionId: s.sessionId, name: diskName, title: title, workspace: ws, model: s.model, effort: s.effort, sessionDir: tabDir);
    final (summary, closedOnServer) = await _persistArchive(base, sessionId: s.sessionId, workspace: ws, name: diskName, sessionDir: tabDir, title: title);
    if (!closedOnServer) {
      // 服务端归档失败时绝不本地先隐藏：保留会话并提示，避免「归档没落盘、人先消失」（重启才复活）。
      showToast(lang == 'en' ? 'Archive failed; conversation kept' : '归档失败，已保留该对话');
      return;
    }
    _archiveEntry(summary);
    await _detachOpenTab(sessionId, preserveIfNonEmpty: false, deleteFromDiskIfEmptyOrDeleted: false, forceHideSaved: true, skipServerClose: closedOnServer);
  }

  Future<void> archiveSavedSession(SavedSessionEntry entry, {bool silent = false}) async {
    final ws = entry.workspace.isNotEmpty ? entry.workspace : state.workspace;
    final base = SessionSummary(
      sessionId: entry.sessionId ?? (entry.sessionDir.isNotEmpty ? entry.sessionDir : entry.name),
      name: entry.name,
      title: entry.displayTitle,
      workspace: ws,
      model: '',
      sessionDir: entry.sessionDir,
    );
    final (summary, closedOnServer) = await _persistArchive(base, sessionId: entry.sessionId, workspace: ws, name: entry.name, sessionDir: entry.sessionDir, title: entry.displayTitle);
    if (!closedOnServer) {
      if (!silent) showToast(ref.read(themePrefsProvider).language == 'en' ? 'Archive failed; conversation kept' : '归档失败，已保留该对话');
      return;
    }
    _archiveEntry(summary, savedEntry: entry, silent: silent);
  }

  Future<void> restoreArchived(SessionSummary summary) async {
    _hiddenDiskNames.remove(summary.name);
    if (summary.sessionDir.isNotEmpty) _hiddenDiskNames.remove(summary.sessionDir);
    if (summary.workspace.isNotEmpty) {
      _hiddenDiskNames.remove('${summary.workspace}::${summary.name}');
      _hiddenDiskNames.remove('${summary.workspace}${Platform.pathSeparator}.ziagent${Platform.pathSeparator}sessions${Platform.pathSeparator}${summary.name}');
    }
    state = state.copyWith(
      archivedSessions: state.archivedSessions.where((a) => a.sessionId != summary.sessionId).toList(),
    );
    try {
      await _client?.restoreArchivedSession(
        uniqueKey: summary.sessionId,
        sessionDir: summary.sessionDir.isNotEmpty ? summary.sessionDir : null,
        sessionId: summary.sessionId,
      );
    } catch (e) {
      DesktopLogger.warn('archive', 'restoreArchivedSession error: $e');
    }
    await openExistingSession(
      workspace: summary.workspace.isNotEmpty ? summary.workspace : null,
      resumeName: summary.sessionDir.isNotEmpty ? null : summary.name,
      sessionDir: summary.sessionDir.isNotEmpty ? summary.sessionDir : null,
    );
    showToast('已恢复会话 ${summary.title}');
  }

  Future<void> deleteArchived(String sessionId) async {
    SessionSummary? target;
    for (final a in state.archivedSessions) {
      if (a.sessionId == sessionId) {
        target = a;
        break;
      }
    }
    state = state.copyWith(
      archivedSessions: state.archivedSessions.where((a) => a.sessionId != sessionId).toList(),
    );
    if (_client != null && target != null) {
      try {
        await _client!.deleteArchivedSession(
          uniqueKey: target.sessionId,
          workspace: target.workspace.isNotEmpty ? target.workspace : null,
          name: target.name.isNotEmpty ? target.name : null,
          sessionDir: target.sessionDir.isNotEmpty ? target.sessionDir : null,
          sessionId: target.sessionId,
        );
      } catch (e) {
        DesktopLogger.warn('archive', 'deleteArchivedSession error: $e');
      }
    }
    showToast('已永久删除归档记录');
  }

  String formatSessionMarkdown(SessionStateView s, {String? fallbackTitle}) =>
      ziFormatSessionMarkdown(s, fallbackTitle: fallbackTitle);

  String exportSessionMarkdown(String sessionId) {
    final s = state.sessions[sessionId];
    if (s == null) return '';
    return formatSessionMarkdown(s);
  }

  Future<T> _withSavedSession<T>(ZiIpcClient c, SavedSessionEntry entry, Future<T> Function(String sid) action) async {
    final targetWs = entry.workspace.isNotEmpty ? entry.workspace : state.workspace;
    final summary = await c.openSession(
      workspace: targetWs.isNotEmpty ? targetWs : null,
      resume: entry.sessionDir.isNotEmpty ? null : entry.name,
      sessionDir: entry.sessionDir.isNotEmpty ? entry.sessionDir : null,
    );
    final wasOpen = state.openTabs.contains(summary.sessionId);
    try {
      return await action(summary.sessionId);
    } finally {
      if (!wasOpen) {
        try { await c.closeSession(summary.sessionId); } catch (_) {}
      }
    }
  }

  Future<String?> exportSavedSessionMarkdown(SavedSessionEntry entry, {String? fallbackTitle}) async {
    final title = (fallbackTitle ?? entry.displayTitle).trim();
    if (_client == null) return '# $title\n';
    return _withClient((c) async {
      return _withSavedSession(c, entry, (sid) async {
        final body = await c.sendCommand(sid, {'type': 'session'});
        final reply = body['reply'];
        if (reply is Map && reply['type'] == 'session' && reply['data'] is Map) {
          return formatSessionMarkdown(SessionStateView.fromFullView(reply['data'] as Map), fallbackTitle: title);
        }
        return '# $title\n';
      });
    }, errPrefix: '导出失败');
  }

  Future<void> renameSession(String sessionId, String nextTitle) => _rename(sessionId, nextTitle);

  Future<void> renameSavedSession(SavedSessionEntry entry, String nextTitle) => _rename(entry.sessionId ?? '', nextTitle, entry);

  final _renames = <String,Object>{};
  Future<void> _rename(String sid, String input, [SavedSessionEntry? saved]) async {
    final clean = input.trim().replaceAll(RegExp(r'\s+'), ' ');
    final old = saved?.title ?? state.sessions[sid]?.sessionTitle ?? '';
    if (clean.isEmpty || clean == old) return;
    final key = sid.isEmpty ? saved!.uniqueKey : sid;
    final ticket = _renames[key] = Object();
    void apply(String title, {bool rollback = false}) {
      if (_renames[key] != ticket) return;
      final cur = state.sessions[sid];
      state = state.copyWith(
        sessions: cur == null || (rollback && cur.sessionTitle != clean) ? null :
            WorkbenchNotifier._mapWith(state.sessions, sid, cur.applyDelta({'session_title': title})),
        savedSessions: saved == null ? null : [for (final s in state.savedSessions)
          if (s.uniqueKey != saved.uniqueKey || (rollback && s.title != clean)) s else
            SavedSessionEntry(name: s.name, title: title, updatedMs: s.updatedMs, isOpen: s.isOpen,
              sessionId: s.sessionId, workspace: s.workspace, sessionDir: s.sessionDir, source: s.source, summary: s.summary),
        ],
      );
    }
    apply(clean);
    try {
      final c = _client;
      if (c == null) throw StateError('未连接');
      Future<Map<Object?, Object?>> send(String id) => c.sendCommand(id, {'type': 'rename_session', 'title': clean});
      final res = await (sid.isEmpty ? _withSavedSession(c, saved!, send) : send(sid));
      if (_renames[key] != ticket) return;
      final reply = res['reply'];
      final applied = reply is Map && reply['data'] is Map ? reply['data']['session_title'] as String? ?? clean : clean;
      if (saved != null) _preservedSavedMeta[saved.uniqueKey] = (title: applied, updatedMs: saved.updatedMs);
      if (applied != clean) apply(applied);
      showToast(ZiStrings.tr(ref.read(themePrefsProvider).language, 'sidebar.renamedToast', {'title': applied}));
    } catch (e) {
      if (_renames[key] != ticket) return;
      apply(old, rollback: true);
      showToast('重命名失败：$e');
    } finally {
      if (_renames[key] == ticket) _renames.remove(key);
    }
  }

  void setDraft(String sessionId, String text) {
    if ((state.drafts[sessionId] ?? '') == text) return;
    state = state.copyWith(drafts: WorkbenchNotifier._mapWith(state.drafts, sessionId, text));
    _scheduleDraftPersist(sessionId, text: text);
  }

  void setActiveCommands(String sessionId, List<String> cmds) {
    state = state.copyWith(
      activeCommands: WorkbenchNotifier._mapWith(state.activeCommands, sessionId, List.unmodifiable(cmds)),
    );
    _scheduleDraftPersist(sessionId, commands: cmds);
  }

  void addActiveCommand(String sessionId, String cmd) {
    final clean = cmd.trim().toLowerCase();
    if (clean.isEmpty) return;
    final cur = List<String>.of(state.activeCommands[sessionId] ?? const []);
    if (clean == 'normal') {
      cur.removeWhere((c) => const {'plan', 'explore', 'swarm'}.contains(c));
    } else if (!ziIsCombinableSlash(clean)) {
      cur.removeWhere((c) => !ziIsCombinableSlash(c));
      cur.add(clean);
    } else {
      if (const {'plan', 'explore', 'swarm'}.contains(clean)) cur.remove('normal');
      if (!cur.contains(clean)) cur.add(clean);
    }
    setActiveCommands(sessionId, cur);
  }

  void removeActiveCommand(String sessionId, String cmd) {
    final cur = List<String>.of(state.activeCommands[sessionId] ?? const [])..remove(cmd);
    setActiveCommands(sessionId, cur);
  }

  void removeLastActiveCommand(String sessionId) {
    final cur = List<String>.of(state.activeCommands[sessionId] ?? const []);
    if (cur.isEmpty) return;
    cur.removeLast();
    setActiveCommands(sessionId, cur);
  }

  void clearActiveCommands(String sessionId) => setActiveCommands(sessionId, const []);

  void addAttachments(String sessionId, List<PendingLocalAttachment> items) {
    final cur = state.attachments[sessionId] ?? const [];
    final ids = {for (final a in cur) a.id};
    final added = items.where((a) => ids.add(a.id)).toList();
    if (added.isEmpty) return;
    state = state.copyWith(attachments: WorkbenchNotifier._mapWith(state.attachments, sessionId, [...cur, ...added]));
    _scheduleDraftPersist(sessionId, added: added);
  }

  void removeAttachment(String sessionId, String attachmentId) {
    final cur = state.attachments[sessionId] ?? const [];
    state = state.copyWith(
      attachments: WorkbenchNotifier._mapWith(
        state.attachments,
        sessionId,
        cur.where((a) => a.id != attachmentId).toList(),
      ),
    );
    _scheduleDraftPersist(sessionId, removed: attachmentId);
  }

  /// 直达子代理:用户消息直接投递给指定子代理(不经主会话转发)。被拒/失败返回 false 供调用方回退提及路径。
  Future<bool> sendAgentMessage(
    String text, {
    required String agentId,
    String? sessionId,
    String? mode,
  }) async {
    final sid = sessionId ?? state.activeSessionId;
    final c = _client;
    if (sid == null || c == null || agentId.isEmpty || text.trim().isEmpty) return false;
    try {
      final res = await c.sendCommand(sid, {
        'type': 'agent_message',
        'agent_id': agentId,
        'text': text,
        'mode': mode == 'queue' ? 'queue' : 'steer',
      });
      return res['error'] == null;
    } catch (_) {
      return false;
    }
  }

  Future<bool> submitMessage(
    String text, {
    List<String> cmds = const [],
    String? mode,
    bool fromComposer = true,
    String? sessionId,
  }) async {
    final sid = sessionId ?? state.activeSessionId;
    final c = _client;
    if (sid == null || c == null) {
      showToast('尚未连接 ZiAgent 守护进程');
      return false;
    }
    final clean = text.trim();
    final atts = fromComposer ? (state.attachments[sid] ?? const <PendingLocalAttachment>[]) : const <PendingLocalAttachment>[];
    if (clean.isEmpty && cmds.isEmpty && atts.isEmpty) return false;

    final prevDraftText = text;
    final prevCmds = List<String>.of(cmds);
    final prevAtts = List<PendingLocalAttachment>.of(atts);
    final effectiveMode = (mode ?? ref.read(themePrefsProvider).asyncInputMode) == 'queue' ? 'queue' : 'steer';
    final images = <Map<String, String>>[];
    final optImageBytes = <Uint8List?>[];
    final wireAtts = <Map<String, Object?>>[];
    for (final a in atts) {
      if (a.kind == 'image') {
        Uint8List? rawBytes = a.imageBytes;
        String? b64 = a.base64Data;
        if (b64 != null && b64.isNotEmpty && (rawBytes == null || rawBytes.isEmpty)) {
          try {
            rawBytes = base64Decode(b64);
          } catch (_) {}
        }
        b64 ??= rawBytes != null ? base64Encode(rawBytes) : null;
        if (b64 != null && b64.isNotEmpty) {
          images.add({
            'label': a.title,
            'media_type': a.mediaType ?? 'image/png',
            'base64': b64,
          });
          optImageBytes.add(rawBytes);
          continue;
        }
      }
      final k = a.wireKind ?? a.kind;
      wireAtts.add({
        'label': a.title,
        'kind': k,
        if (a.mediaType != null && a.mediaType!.isNotEmpty) 'media_type': a.mediaType,
        if (a.path != null && a.path!.isNotEmpty) 'path': a.path,
        if (a.textContent != null && a.textContent!.isNotEmpty) 'text': a.textContent,
        if (a.sizeBytes != null) 'size_bytes': a.sizeBytes,
      });
    }
    final cmdPrefix = cmds.isEmpty ? '' : cmds.map((e) => '/$e').join(' ');
    final combinedHead = [cmdPrefix, clean].where((s) => s.isNotEmpty).join(' ');
    final shownText = clean;
    final submittedModes = <String>[];
    for (final cmd in cmds) {
      final lc = cmd.trim().toLowerCase();
      if (lc == 'normal') {
        submittedModes.clear();
      } else if (lc.isNotEmpty && !submittedModes.contains(lc)) {
        submittedModes.add(lc);
      }
    }
    if (!cmds.contains('normal')) {
      final curSession = state.sessions[sid];
      if (curSession != null) {
        for (final m in curSession.modes) {
          final lc = m.trim().toLowerCase();
          if (lc.isNotEmpty && !submittedModes.contains(lc)) submittedModes.add(lc);
        }
        if ((curSession.goal?.isActive ?? false) && !submittedModes.contains('goal')) {
          submittedModes.add('goal');
        }
      }
    }
    final wireInput = combinedHead;
    final clientId = 'opt-${DateTime.now().microsecondsSinceEpoch}-${_optSeq++}';
    final addOptimistic = WorkbenchNotifier._willStartUserTurn(clean, cmds, atts);

    _cacheOptimisticImages(clientId, optImageBytes);
    _lastPendingInput[sid] = (clientId: clientId, text: prevDraftText, cmds: prevCmds, atts: prevAtts);
    _freshCreatedSessions.remove(sid);
    final nextFreshIds = state.freshNewSessionIds.contains(sid)
        ? (Set<String>.of(state.freshNewSessionIds)..remove(sid))
        : state.freshNewSessionIds;
    final tsMap = Map<String, int>.of(state.sessionUpdatedMs)..[sid] = _nextUpdatedMs();
    final nextOpt = addOptimistic
        ? WorkbenchNotifier._mapWith(state.optimisticInputs, sid, [
            ...(state.optimisticInputs[sid] ?? const <OptimisticInput>[]),
            OptimisticInput(
              clientId: clientId,
              text: shownText,
              mode: effectiveMode,
              createdMs: DateTime.now().millisecondsSinceEpoch,
              attachments: List.of(atts),
              modes: submittedModes,
            ),
          ])
        : state.optimisticInputs;
    if (fromComposer) {
      state = state.copyWith(
        drafts: WorkbenchNotifier._mapWith(state.drafts, sid, ''),
        activeCommands: WorkbenchNotifier._mapWith(state.activeCommands, sid, const <String>[]),
        attachments: WorkbenchNotifier._mapWith(state.attachments, sid, const <PendingLocalAttachment>[]),
        optimisticInputs: nextOpt,
        sessionUpdatedMs: tsMap,
        freshNewSessionIds: nextFreshIds,
      );
      _deletePersistedDraftFor(sid);
    } else {
      state = state.copyWith(optimisticInputs: nextOpt, sessionUpdatedMs: tsMap, freshNewSessionIds: nextFreshIds);
    }

    try {
      if (_closedWorkerSessions.remove(sid)) {
        await c.sendCommand(sid, const {'type': 'session'});
        await c.subscribe(sid);
      }
      final isSlash = cmds.isNotEmpty || clean.startsWith('/');
      final body = await c.sendCommand(
        sid,
        isSlash
            ? {
                'type': 'slash',
                'input': wireInput,
                'images': images,
                if (wireAtts.isNotEmpty) 'attachments': wireAtts,
                'mode': effectiveMode,
                'effort': null,
              }
            : {
                'type': 'submit',
                'text': wireInput,
                'images': images,
                if (wireAtts.isNotEmpty) 'attachments': wireAtts,
                'mode': effectiveMode,
                'effort': null,
              },
        requestId: clientId,
      );
      final reply = body['reply'];
      if (reply is Map && reply['type'] == 'data') {
        if (addOptimistic) {
          state = state.copyWith(optimisticInputs: _dropOptimistic(state.optimisticInputs, sid, clientId));
        }
        if (reply['data'] is Map) {
          _handleSlashReplyData(combinedHead, reply['data'] as Map<Object?, Object?>, sessionId: sid);
        }
      }
      if (state.sessionRetryErrors.containsKey(sid)) {
        state = state.copyWith(sessionRetryErrors: WorkbenchNotifier._mapWithout(state.sessionRetryErrors, sid));
      }
      _scheduleTabsPersist();
      return true;
    } catch (e, st) {
      if (_lastPendingInput[sid]?.clientId == clientId) {
        _lastPendingInput.remove(sid);
      }
      if (fromComposer) {
        final curDraft = state.drafts[sid] ?? '';
        final restoredDraft = curDraft.isEmpty
            ? prevDraftText
            : (prevDraftText.trim().isEmpty ? curDraft : '$prevDraftText\n$curDraft');
        final curCmds = state.activeCommands[sid] ?? const <String>[];
        final mergedCmds = <String>[
          ...prevCmds,
          for (final cmd in curCmds)
            if (!prevCmds.contains(cmd)) cmd,
        ];
        final curAtts = state.attachments[sid] ?? const <PendingLocalAttachment>[];
        final seenAttIds = <String>{for (final a in prevAtts) a.id};
        final mergedAtts = <PendingLocalAttachment>[
          ...prevAtts,
          for (final a in curAtts)
            if (seenAttIds.add(a.id)) a,
        ];
        state = state.copyWith(
          drafts: WorkbenchNotifier._mapWith(state.drafts, sid, restoredDraft),
          activeCommands: WorkbenchNotifier._mapWith(state.activeCommands, sid, List.unmodifiable(mergedCmds)),
          attachments: WorkbenchNotifier._mapWith(state.attachments, sid, mergedAtts),
          optimisticInputs: addOptimistic ? _dropOptimistic(state.optimisticInputs, sid, clientId) : null,
        );
        _scheduleDraftPersist(sid, text: restoredDraft, commands: mergedCmds, added: prevAtts);
      } else if (addOptimistic) {
        state = state.copyWith(optimisticInputs: _dropOptimistic(state.optimisticInputs, sid, clientId));
      }
      DesktopLogger.error('submit', 'submitMessage failed', e, st);
      showToast('发送失败：$e', isError: true);
      return false;
    }
  }

  void _handleSlashReplyData(String input, Map<Object?, Object?> data, {String? sessionId}) {
    String pretty(Object? v) => const JsonEncoder.withIndent('  ').convert(v);
    if (data.containsKey('modes') && !data.containsKey('help') && !data.containsKey('status')) {
      final notice = data['notice']?.toString().trim();
      if (notice != null && notice.isNotEmpty) {
        return showToast(notice);
      }
      final modes = ((data['modes'] as List?) ?? const []).map((e) => e.toString()).toList();
      return showToast(modes.isEmpty ? '已切回普通默认模式' : '已激活策略：${modes.join(' + ')}');
    }
    if (data.containsKey('agent_limit')) return showToast('并发子代理上限已设置为 ${data['agent_limit']}');
    if (data.containsKey('session_title')) return showToast('会话已重命名为「${data['session_title']}」');

    var title = input.split(RegExp(r'\s+')).firstWhere((s) => s.isNotEmpty, orElse: () => '/command');
    final buf = StringBuffer();
    if (data['help'] is Map) {
      title = '/help · 斜杠命令指南';
      final help = data['help'] as Map;
      void writeCmdSection(String heading, List? items) {
        buf.writeln(heading);
        for (final item in items ?? const []) {
          if (item is Map) buf.writeln('  ${item['cmd']}  —  ${item['desc']}');
        }
      }
      writeCmdSection('可组合策略与目标命令（支持任意顺序叠加，如 `/goal /plan /swarm ...`）：', help['combinable'] as List?);
      writeCmdSection('\n会话、模型与上下文控制命令：', help['controls'] as List?);
      buf.writeln('\n组合示例：');
      for (final ex in (help['examples'] as List?) ?? const []) {
        buf.writeln('  $ex');
      }
    } else if (data.containsKey('goal') || data.containsKey('previous_goals')) {
      title = '/goal · 目标状态';
      final g = data['goal'];
      if (g is Map) {
        buf.writeln('当前 Goal：${g['condition'] ?? ''}\n状态：${g['status'] ?? ''} · 已推进 ${g['continuations'] ?? 0}/${g['max_continuations'] ?? 0} 轮');
        if (g['reason'] != null) buf.writeln('最近理由：${g['reason']}');
      } else {
        buf.writeln('当前会话无活动 /goal 目标（可通过 `/goal <条件>` 或 `/goal /plan <条件>` 启动）。');
      }
      final prev = (data['previous_goals'] as List?) ?? const [];
      if (prev.isNotEmpty) {
        buf.writeln('\n历史目标（${prev.length} 条）：');
        for (final item in prev) {
          if (item is Map) buf.writeln('- [${item['status']}] ${item['condition']}');
        }
      }
    } else if (data.containsKey('todo')) {
      final todo = data['todo'];
      if (todo is! Map) return showToast('当前暂无 To-Do List');
      title = '/todo · 分阶段任务清单';
      buf.writeln('${todo['title'] ?? 'To-Do List'} (revision ${todo['revision'] ?? 0})');
      if ((todo['goal'] ?? '').toString().isNotEmpty) buf.writeln('目标：${todo['goal']}');
      for (final ph in (todo['phases'] as List?) ?? const []) {
        if (ph is! Map) continue;
        buf.writeln('\n[${ph['label']}]');
        for (final st in (ph['steps'] as List?) ?? const []) {
          if (st is Map) buf.writeln('  - [${st['status']}] ${st['id']}: ${st['title']}');
        }
      }
    } else if (data['status'] is Map) {
      title = '/status · 会话状态';
      buf.write(pretty(data['status']));
    } else if (data['explore'] is Map) {
      title = '/explore · 探索状态';
      buf.write(pretty(data['explore']));
    } else if (data.containsKey('context')) {
      title = '/context · 上下文诊断';
      buf.write(pretty(data['context']));
    } else {
      if (data.containsKey('model_catalog') || data.containsKey('model_ids')) {
        title = '/model · 模型目录';
      } else if (data.containsKey('capability') || data.containsKey('effort_source')) {
        title = '/effort · 思考强度';
        showToast('思考强度：${data['effort'] ?? '未配置（沿用模型默认）'} (${data['effort_source'] ?? 'omitted'})');
      }
      buf.write(pretty(data));
    }

    _openTextPreview(title: title, textContent: buf.toString().trimRight(), sessionId: sessionId);
  }

  Future<void> setStrategyMode(String mode, bool enabled, {String? sessionId}) {
    final sid = sessionId ?? state.activeSessionId;
    final cur = sid != null ? state.sessions[sid] : null;
    final delta = cur != null ? ziBuildStrategyModeDelta(cur, mode, enabled) : null;
    return _sendCmd(
      {'type': 'mode', 'mode': mode, 'enabled': enabled},
      errorPrefix: '切换模式失败',
      successToast: mode == 'normal'
          ? '已切回普通默认模式'
          : (enabled ? '已启用 $mode' : '已关闭 $mode'),
      optimisticDelta: delta,
      sessionId: sessionId,
    );
  }

  Future<void> resetExplore({String? sessionId}) {
    final sid = sessionId ?? state.activeSessionId;
    final cur = sid != null ? state.sessions[sid] : null;
    final hasExplore = cur != null && (cur.modes.contains('Explore') || cur.explorePhase != null);
    return _sendCmd(
      const {'type': 'reset_explore'},
      errorPrefix: '重置 Explore 状态失败',
      successToast: '已重置 Explore 研究状态',
      optimisticDelta: hasExplore ? const {'explore_phase': 'broad_scan'} : null,
      sessionId: sessionId,
    );
  }

  Future<void> _sendCmd(
    Map<String, Object?> payload, {
    required String errorPrefix,
    String? successToast,
    Map<String, Object?>? optimisticDelta,
    String? sessionId,
  }) async {
    final sid = sessionId ?? state.activeSessionId;
    if (sid == null) return;
    try {
      final body = await _client?.sendCommand(sid, payload);
      final cur = state.sessions[sid];
      if (cur != null && optimisticDelta != null) {
        state = state.copyWith(sessions: WorkbenchNotifier._mapWith(state.sessions, sid, cur.applyDelta(optimisticDelta)));
      }
      final reply = body?['reply'];
      final replyData = reply is Map ? reply['data'] : null;
      final serverNotice = replyData is Map ? replyData['notice']?.toString().trim() : null;
      if (serverNotice != null && serverNotice.isNotEmpty) {
        showToast(serverNotice);
      } else if (successToast != null) {
        showToast(successToast);
      }
    } catch (e) {
      showToast('$errorPrefix：$e');
    }
  }

  Future<void> cancelActiveTurn({String? sessionId}) async {
    final sid = sessionId ?? state.activeSessionId;
    if (sid == null) return;
    await _withClient((c) async {
      final body = await c.sendCommand(sid, {'type': 'cancel'});
      final pending = _lastPendingInput.remove(sid);
      if (state.optimisticInputs.containsKey(sid)) {
        state = state.copyWith(optimisticInputs: WorkbenchNotifier._mapWithout(state.optimisticInputs, sid));
      }
      final reply = body['reply'];
      final restored = (reply is Map ? reply['data'] : null) is Map
          ? ((reply as Map)['data'] as Map)['restored_draft']?.toString()
          : null;
      if (restored != null && restored.trim().isNotEmpty) {
        final cmds = pending != null ? pending.cmds : ziStripCombinableSlashes(restored).cmds;
        final draft = pending != null ? pending.text : ziStripCombinableSlashes(restored).rest;
        if (cmds.isNotEmpty) {
          final existingCmds = state.activeCommands[sid] ?? const <String>[];
          setActiveCommands(sid, [
            ...cmds,
            for (final c in existingCmds)
              if (!cmds.contains(c)) c,
          ]);
        }
        final existingDraft = state.drafts[sid] ?? '';
        final mergedDraft = existingDraft.trim().isEmpty
            ? draft
            : (draft.trim().isEmpty ? existingDraft : '$draft\n$existingDraft');
        setDraft(sid, mergedDraft);
        if (pending != null && pending.atts.isNotEmpty) addAttachments(sid, pending.atts);
      }
    }, errPrefix: '停止请求失败');
  }

  Future<void> yieldActiveTool({String? sessionId}) => _sendCmd(
        const {'type': 'yield_active_tool'},
        errorPrefix: '转入后台失败',
        sessionId: sessionId,
        successToast: '已将运行中命令平稳转入后台',
      );

  Future<void> setOutputStyle(String style, {String? sessionId}) async {
    if (sessionId != null) {
      return _sendCmd(
        {'type': 'set_output_style', 'style': style},
        errorPrefix: '切换输出风格失败',
        optimisticDelta: {'output_style': style},
        sessionId: sessionId,
      );
    }
    final targets = <String>[
      for (final sid in state.openTabs)
        if (!state.botSessionKeys.containsKey(sid)) sid,
      if (state.activeSessionId != null &&
          !state.openTabs.contains(state.activeSessionId) &&
          !state.botSessionKeys.containsKey(state.activeSessionId))
        state.activeSessionId!,
    ];
    for (final sid in targets) {
      await _sendCmd(
        {'type': 'set_output_style', 'style': style},
        errorPrefix: '切换输出风格失败',
        optimisticDelta: {'output_style': style},
        sessionId: sid,
      );
    }
  }

  Future<void> setContentStyle(String style, {String? sessionId}) async {
    if (sessionId != null) {
      return _sendCmd(
        {'type': 'set_content_style', 'style': style},
        errorPrefix: '切换内容风格失败',
        optimisticDelta: {'content_style': style},
        sessionId: sessionId,
      );
    }
    final targets = <String>[
      for (final sid in state.openTabs)
        if (!state.botSessionKeys.containsKey(sid)) sid,
      if (state.activeSessionId != null &&
          !state.openTabs.contains(state.activeSessionId) &&
          !state.botSessionKeys.containsKey(state.activeSessionId))
        state.activeSessionId!,
    ];
    for (final sid in targets) {
      await _sendCmd(
        {'type': 'set_content_style', 'style': style},
        errorPrefix: '切换内容风格失败',
        optimisticDelta: {'content_style': style},
        sessionId: sid,
      );
    }
  }

  Future<bool> editAndResubmitPrompt({
    required String? messageId,
    required String newText,
    bool restoreFiles = false,
    String? sessionId,
  }) async {
    final sid = sessionId ?? state.activeSessionId;
    final clean = newText.trim();
    if (sid == null || clean.isEmpty) return false;
    if (messageId == null || messageId.isEmpty) {
      showToast('该消息缺少回退 ID，暂不支持编辑重发');
      return false;
    }
    return (await _withClient((c) async {
          if (state.sessions[sid]?.busy == true) await c.sendCommand(sid, {'type': 'cancel'});
          await c.sendCommand(sid, {
            'type': 'rewind',
            'message_id': messageId,
            'before': true,
            if (restoreFiles) 'restore_files': true,
          });
          await submitMessage(clean, fromComposer: false, sessionId: sid);
          return true;
        }, errPrefix: '编辑重发失败')) ??
        false;
  }

  Future<void> compactContext({String? sessionId}) => _sendCmd(
        {'type': 'compact', 'focus': ''},
        errorPrefix: '压缩失败',
        successToast: '正在压缩历史上下文...',
        sessionId: sessionId,
      );

  Future<void> clearGoal({String? sessionId}) => _sendCmd(
        {'type': 'clear_goal'},
        errorPrefix: '关闭目标失败',
        successToast: '已关闭当前 /goal 目标',
        sessionId: sessionId,
      );

  Future<void> setShell(String? shell, {String? sessionId}) => _sendCmd(
        {'type': 'set_shell', 'shell': shell},
        errorPrefix: '切换 Shell 失败',
        successToast: shell == null ? '已恢复 Shell 自动探测' : '已切换默认 Shell 为 $shell',
        sessionId: sessionId,
      );

  Future<void> setModel(String name, {String? sessionId}) async {
    await _sendCmd({'type': 'model', 'name': name}, errorPrefix: '切换模型失败', sessionId: sessionId);
    (this as WorkbenchNotifier).preconnectModel(sessionId ?? state.activeSessionId, name);
  }

  Future<void> setDefaultModel(String name, {String? sessionId}) async {
    final lang = ref.read(themePrefsProvider).language;
    final label = ziShortModelId(name);
    String nextDefault = label;
    try {
      final returned = await _client?.setDefaultModel(name);
      if (returned != null && returned.trim().isNotEmpty) nextDefault = returned.trim();
    } catch (e) {
      showToast('设置默认模型失败：$e');
      return;
    }
    state = state.copyWith(defaultModel: nextDefault);
    final targetSid = sessionId ?? state.activeSessionId;
    // 运行中会话同样下发切换：守护进程侧只换选择、下一次请求生效，不再因忙跳过而切换无反应。
    if (targetSid != null) {
      await setModel(name, sessionId: targetSid);
    }
    for (final sid in state.openTabs) {
      if (sid != targetSid &&
          state.isFreshNewSession(sid) &&
          !state.botSessionKeys.containsKey(sid)) {
        await setModel(name, sessionId: sid);
      }
    }
    showToast(ZiStrings.tr(lang, 'models.defaultSetToast', {'name': label}));
  }

  Future<void> setDefaultWorkspace(String? path) async {
    final clean = path?.trim();
    final lang = ref.read(themePrefsProvider).language;
    final c = _client;
    if (c == null) {
      showToast(lang == 'en' ? 'Not connected to ZiAgent daemon' : '尚未连接 ZiAgent 守护进程');
      return;
    }
    final ({String workspace, bool custom}) res;
    try {
      final arg = (clean != null && clean.isNotEmpty)
          ? ZiBackendPath.toBackendPath(clean, targetIsWsl: c.isWslBackend, wslDistro: c.wslDistro)
          : null;
      res = await c.setDefaultWorkspace(arg);
    } catch (e) {
      showToast('更改工作区失败：$e');
      return;
    }
    final nextWs = res.workspace;
    final nextCustom = res.custom;
    try {
      final overrideFile = WorkbenchNotifier._defaultWorkspaceOverrideFile(state.activeBackendId);
      if (overrideFile != null) {
        final marker = WorkbenchNotifier._defaultWorkspaceExplicitMarkerFile(state.activeBackendId);
        if (nextCustom && nextWs.isNotEmpty) {
          await overrideFile.parent.create(recursive: true);
          await overrideFile.writeAsString(nextWs, flush: true);
          // 显式标记：只有设置页主动设定才写，供启动时与项目污染存量区分。
          if (marker != null) await marker.writeAsString('explicit\n', flush: true);
        } else if (await overrideFile.exists()) {
          await overrideFile.delete();
          if (marker != null && await marker.exists()) await marker.delete();
        }
      }
    } catch (_) {}
    state = state.copyWith(workspace: nextWs, hasCustomWorkspace: nextCustom, recentWorkspaces: WorkbenchNotifier._mergeRecentWorkspaces(state.recentWorkspaces, nextWs), hiddenProjectWorkspaces: _withoutHiddenProject(state.hiddenProjectWorkspaces, nextWs));
    await refreshWorkspaceCatalog(nextWs);
    final activeId = state.activeSessionId;
    if (activeId != null && state.isFreshNewSession(activeId) && !WorkbenchNotifier._sameWorkspacePath(state.sessionWorkspaces[activeId] ?? '', nextWs)) {
      await newSession(workspaceOverride: nextWs);
      await closeTab(activeId);
    }
    showToast(lang == 'en' ? 'Workspace updated: $nextWs' : '默认本地工作区已更新：$nextWs');
  }

  Future<void> setTodoCollapsed(bool collapsed, {String? sessionId}) {
    final sid = sessionId ?? state.activeSessionId;
    final curTodo = sid != null ? state.sessions[sid]?.todo : null;
    return _sendCmd(
      {
        'type': 'todo',
        'operation': {'action': 'set_collapsed', 'collapsed': collapsed},
      },
      errorPrefix: '更新 To-Do 折叠状态失败',
      optimisticDelta: curTodo != null ? {'todo': {...curTodo.toJson(), 'collapsed': collapsed}} : null,
      sessionId: sessionId,
    );
  }

  Future<String?> forkSession(String sessionId, {String? title}) => _withClient((c) async {
        final ws = (state.sessionWorkspaces[sessionId] ?? state.workspace).trim();
        final summary = await c.forkSession(
          sessionId: sessionId,
          workspace: ws.isNotEmpty ? ws : null,
          name: state.sessionNames[sessionId],
          title: title,
        );
        await _registerOpenedSession(
          c,
          summary,
          fallbackWorkspace: ws,
          botKey: state.botSessionKeys[sessionId],
          isFork: true,
          activate: true,
        );
        unawaited(refreshWorkspaceCatalog(summary.workspace.isNotEmpty ? summary.workspace : ws));
        final lang = ref.read(themePrefsProvider).language;
        final shown = summary.title.isNotEmpty ? summary.title : state.displayTitleFor(summary.sessionId, lang);
        showToast(ZiStrings.tr(lang, 'sidebar.branchedToast', {'title': shown}));
        return summary.sessionId;
      }, errPrefix: '创建分支失败', toastOffline: true);

  Future<String?> forkSavedSession(SavedSessionEntry entry) => _withClient((c) async {
        final ws = entry.workspace.isNotEmpty ? entry.workspace : state.workspace;
        final summary = await c.forkSession(
          sessionId: entry.sessionId,
          workspace: ws.isNotEmpty ? ws : null,
          name: entry.name,
          sessionDir: entry.sessionDir.isNotEmpty ? entry.sessionDir : null,
        );
        await _registerOpenedSession(c, summary, fallbackWorkspace: ws, isFork: true, activate: true);
        unawaited(refreshWorkspaceCatalog(summary.workspace.isNotEmpty ? summary.workspace : ws));
        final lang = ref.read(themePrefsProvider).language;
        final shown = summary.title.isNotEmpty ? summary.title : state.displayTitleFor(summary.sessionId, lang);
        showToast(ZiStrings.tr(lang, 'sidebar.branchedToast', {'title': shown}));
        return summary.sessionId;
      }, errPrefix: '创建分支失败', toastOffline: true);

  Future<void> setEffort(String? effort, {String? sessionId}) =>
      _sendCmd({'type': 'effort', 'value': effort ?? 'default'}, errorPrefix: '设置思考强度失败', sessionId: sessionId);

  Future<void> setCompactionThresholds({
    int? summaryPercent,
    int? keepPercent,
    String? sessionId,
  }) =>
      _sendCmd(
        {
          'type': 'set_compaction',
          'auto_compact': true,
          'summary_percent': ?summaryPercent,
          'keep_percent': ?keepPercent,
        },
        errorPrefix: '更新压缩阈值失败',
        optimisticDelta: {
          'auto_compact': true,
          'compaction_summary_percent': ?summaryPercent,
          'compaction_keep_percent': ?keepPercent,
        },
        sessionId: sessionId,
      );

  Future<void> setContextLimit(int? limit, {String? sessionId}) => _sendCmd(
        {'type': 'set_context_limit', 'limit': limit},
        errorPrefix: '设置上下文窗口上限失败',
        optimisticDelta: {'context_limit_override': limit, 'context_limit': ?limit},
        sessionId: sessionId,
      );

  Future<void> answerQuestion(String batchId, String questionId, String text, {bool custom = false, String? sessionId}) => _sendCmd(
        {'type': 'answer', 'batch': batchId, 'question': questionId, 'text': text, 'custom': custom},
        errorPrefix: '提交回答失败',
        sessionId: sessionId,
      );

  Future<void> skipQuestion(String batchId, String reason, {String? sessionId}) => _sendCmd(
        {'type': 'skip_question', 'batch': batchId, 'reason': reason},
        errorPrefix: '跳过问题失败',
        sessionId: sessionId,
      );

  Future<void> sendJobInput(String jobId, String input, {String? sessionId}) =>
      _sendJobSteer('向后台任务 $jobId 发送输入：$input', sessionId: sessionId);

  Future<String?> readTimelineText(String sessionId, ArtifactRef ref) async {
    final client = _client;
    if (client == null || ref.bytes > 4 * 1024 * 1024) return null;
    final bytes = await client.readArtifact(sessionId, ref);
    return bytes.isEmpty ? null : utf8.decode(bytes, allowMalformed: true);
  }

  Future<void> openArtifactPreview(ArtifactRef ref, {String? label, String? sessionId}) async {
    final sid = sessionId ?? state.activeSessionId;
    if (sid == null) return;
    await _withClient((c) async {
      final bytes = await c.readArtifact(sid, ref);
      if (bytes.isEmpty) {
        showToast('产物内容为空，无法预览');
        return;
      }
      if (ref.mediaType.startsWith('image/')) {
        final imgTitle = label ?? ref.id;
        final rawBytes = Uint8List.fromList(bytes);
        final sniffed = ZiImageMediaCodec.sniffMime(rawBytes);
        final displayBytes = (sniffed == 'image/png' || sniffed == 'image/jpeg' || sniffed == 'image/webp' || sniffed == 'image/gif')
            ? rawBytes
            : ((await ZiImageMediaCodec.normalize(rawBytes, fileName: imgTitle, maxBytes: ZiImageMediaCodec.maxFallbackBytes))?.bytes ?? rawBytes);
        final stagedPath = _stagePreviewImageBytes(displayBytes, imgTitle);
        openOrFocusPreviewTab(
          sessionId: sid,
          ensureSplit: true,
          match: (t) => t.tab == PreviewTabKind.image && t.title == imgTitle && t.imagePath == null,
          create: (id) => PreviewTabState(
            id: id,
            tab: PreviewTabKind.image,
            title: imgTitle,
            imagePath: stagedPath,
          ),
          update: (cur) => cur.copyWith(
            title: imgTitle,
            clearFilePath: true,
            clearFileModifiedMs: true,
            externalChangeConflict: false,
            imagePath: stagedPath,
            clearImageBytes: true,
          ),
        );
      } else {
        _openTextPreview(title: label ?? ref.id, textContent: utf8.decode(bytes, allowMalformed: true), sessionId: sid);
      }
    }, errPrefix: '读取产物失败');
  }

  /// 把图片字节落临时文件供预览标签按路径引用，避免整图字节长期驻留状态树（点击时同步写盘一次）。
  @override
  String _stagePreviewImageBytes(Uint8List bytes, String title) {
    final dir = Directory('${Directory.systemTemp.path}${Platform.pathSeparator}ziagent_preview_images');
    dir.createSync(recursive: true);
    var h = 0xcbf29ce484222325;
    for (final b in bytes) {
      h ^= b;
      h = (h * 0x100000001b5) & 0xFFFFFFFFFFFFFFFF;
    }
    final safeTitle = title.replaceAll(RegExp(r'[^\w.-]+'), '_');
    final path = '${dir.path}${Platform.pathSeparator}${bytes.length}_${h.toUnsigned(32).toRadixString(16)}_$safeTitle';
    final f = File(path);
    if (!f.existsSync()) f.writeAsBytesSync(bytes, flush: true);
    return path;
  }

  Future<void> openUserAttachmentPreview(
    DisplayAttachment att, {
    Uint8List? preloadedBytes,
    String? sessionId,
  }) async {
    final sid = sessionId ?? state.activeSessionId;
    if (att.kind == 'image') {
      var bytes = (preloadedBytes != null && preloadedBytes.isNotEmpty)
          ? preloadedBytes
          : cachedAttachmentBytesSync(att);
      if (bytes == null || bytes.isEmpty) {
        bytes = await loadAttachmentBytes(att, sessionId: sid);
      }
      if (bytes != null && bytes.isNotEmpty) {
        final imgTitle = att.title ?? '图片预览';
        final sniffed = ZiImageMediaCodec.sniffMime(bytes);
        final displayBytes = (sniffed == 'image/png' || sniffed == 'image/jpeg' || sniffed == 'image/webp' || sniffed == 'image/gif')
            ? bytes
            : ((await ZiImageMediaCodec.normalize(bytes, fileName: imgTitle, maxBytes: ZiImageMediaCodec.maxFallbackBytes))?.bytes ?? bytes);
        final stagedPath = _stagePreviewImageBytes(displayBytes, imgTitle);
        openOrFocusPreviewTab(
          sessionId: sid,
          ensureSplit: true,
          match: (t) => t.tab == PreviewTabKind.image && t.title == imgTitle && (t.imagePath == null || t.imagePath == stagedPath),
          create: (id) => PreviewTabState(id: id, tab: PreviewTabKind.image, title: imgTitle, imagePath: stagedPath),
          update: (cur) => cur.copyWith(
            title: imgTitle,
            clearFilePath: true,
            clearFileModifiedMs: true,
            externalChangeConflict: false,
            imagePath: stagedPath,
            clearImageBytes: true,
          ),
        );
        return;
      }
      final uri = att.uri?.trim();
      if (uri != null && uri.isNotEmpty && uri.startsWith('blob:')) {
        // blob: 引用不是本地路径：字节回读失败就是数据暂时不可达，不能用伪路径开空白预览页。
        showToast('图片数据暂时无法读取，请稍后重试');
        return;
      }
      if (uri != null && uri.isNotEmpty) {
        final resolved = resolveLocalFilePath(uri, sessionId: sid);
        if (!File(resolved).existsSync()) {
          showToast('本地图片文件不存在：$resolved');
          return;
        }
        final imgTitle = att.title ?? ziPathLeaf(resolved);
        openOrFocusPreviewTab(
          sessionId: sid,
          ensureSplit: true,
          match: (t) => t.tab == PreviewTabKind.image && t.imagePath == resolved,
          create: (id) => PreviewTabState(id: id, tab: PreviewTabKind.image, title: imgTitle, imagePath: resolved),
          update: (cur) => cur.copyWith(
            title: imgTitle,
            clearFilePath: true,
            clearFileModifiedMs: true,
            imagePath: resolved,
            clearImageBytes: true,
            externalChangeConflict: false,
          ),
        );
        return;
      }
      showToast('图片暂无法预览');
      return;
    }
    final uri = att.uri?.trim();
    if (uri != null && uri.isNotEmpty) {
      final resolved = resolveLocalFilePath(uri, sessionId: sid);
      if (att.kind == 'folder') {
        showToast(Directory(resolved).existsSync() ? '文件夹：$resolved' : '文件夹不存在：$resolved');
        return;
      }
      if (File(resolved).existsSync()) {
        await openLocalFilePreview(resolved, sessionId: sid);
        return;
      }
    }
    if (att.artifact != null) {
      await openArtifactPreview(att.artifact!, label: att.title, sessionId: sid);
      return;
    }
    showToast('本地文件不存在：${att.title ?? att.uri ?? att.kind}');
  }


  void toggleSidebar() {
    state = state.copyWith(sidebarVisible: !state.sidebarVisible);
    _scheduleUiStatePersist();
  }

  void setSidebarWidth(double w) {
    state = state.copyWith(sidebarWidth: w.clamp(216.0, 336.0));
    _scheduleUiStatePersist();
  }

  static Map<String, bool> _mapWithout(Map<String, bool> src, String key) {
    if (!src.containsKey(key)) return src;
    return {...src}..remove(key);
  }

  static Set<String> _withoutHiddenProject(Set<String> hidden, String workspace) {
    final norm = ziNormalizeWorkspace(workspace);
    if (!hidden.contains(norm)) return hidden;
    return {...hidden}..remove(norm);
  }

  /// 删除左侧项目：从最近项目移除并隐藏该项目分组（会话记录本身保留，时间模式仍可找到）。
  void removeProjectWorkspace(String workspace) {
    final norm = ziNormalizeWorkspace(workspace);
    if (norm.isEmpty) return;
    state = state.copyWith(
      recentWorkspaces: [for (final w in state.recentWorkspaces) if (ziNormalizeWorkspace(w) != norm) w],
      sidebarGroupExpanded: _mapWithout(state.sidebarGroupExpanded, 'proj:$norm'),
      hiddenProjectWorkspaces: {...state.hiddenProjectWorkspaces, norm},
    );
    _scheduleUiStatePersist(immediate: true);
  }

  void setSidebarGroupExpanded(String groupKey, bool expanded) {
    if (state.sidebarGroupExpanded[groupKey] == expanded) return;
    state = state.copyWith(
      sidebarGroupExpanded: WorkbenchNotifier._mapWith(state.sidebarGroupExpanded, groupKey, expanded),
    );
    _scheduleUiStatePersist(immediate: true);
  }

  /// 置顶/取消置顶（左栏会话条目与顶栏/分屏标签共用同一集合）。
  /// 置顶时已打开的会话标签移到最前；取消置顶后移到剩余置顶标签之后。
  void toggleSessionPin(String pinKey) {
    final key = pinKey.trim();
    if (key.isEmpty) return;
    final next = Set<String>.of(state.pinnedSessionKeys);
    final pinning = next.add(key);
    if (!pinning) next.remove(key);
    var tabs = state.openTabs;
    if (tabs.contains(key)) {
      final rest = [for (final t in tabs) if (t != key) t];
      if (pinning) {
        tabs = [key, ...rest];
      } else {
        final pinnedCount = rest.where(next.contains).length;
        final at = pinnedCount.clamp(0, rest.length);
        tabs = [...rest.sublist(0, at), key, ...rest.sublist(at)];
      }
      if (tabs.join('\u0000') == state.openTabs.join('\u0000')) tabs = state.openTabs;
    }
    state = state.copyWith(pinnedSessionKeys: Set<String>.unmodifiable(next), openTabs: tabs);
    _scheduleUiStatePersist(immediate: true);
    _scheduleTabsPersist();
  }
  void _maybeRefreshBots(bool load) {
    if (!load) return;
    unawaited(refreshBots());
    unawaited(refreshBotSettings());
  }

  void _maybeCancelQrOnRouteChange(
    bool wasOpen,
    String prevSection,
    bool nextOpen,
    String nextSection,
  ) {
    if (wasOpen && prevSection == 'connections' && (!nextOpen || nextSection != 'connections')) {
      unawaited(cancelPendingPairingIfAny());
    }
  }

  void toggleSettings([bool? open]) {
    final wasOpen = state.settingsOpen;
    final prevSection = state.settingsSection;
    final next = open ?? !wasOpen;
    state = state.copyWith(
      settingsOpen: next,
      sidebarVisible: next ? true : state.sidebarVisible,
    );
    _maybeCancelQrOnRouteChange(wasOpen, prevSection, next, state.settingsSection);
    _maybeRefreshBots(next && state.settingsSection == 'bots');
    if (next && state.settingsSection == 'usage') {
      unawaited(refreshUsage());
    } else if (next && state.settingsSection == 'schedules') {
      unawaited(refreshScheduleTimeline());
    } else if (next && state.settingsSection == 'models') {
      unawaited(refreshModelPricing());
      unawaited(refreshModelAdmin());
    } else if (next && state.settingsSection == 'bots') {
      unawaited(refreshBotSettings());
    } else if (next && state.settingsSection == 'archive') {
      unawaited(refreshArchivedSessions());
    } else if (next && state.settingsSection == 'connections') {
      unawaited(refreshConnectionOverview());
    }
  }

  void setSettingsSection(String sec) {
    final wasOpen = state.settingsOpen;
    final prevSection = state.settingsSection;
    state = state.copyWith(settingsSection: sec, settingsOpen: true, sidebarVisible: true);
    _maybeCancelQrOnRouteChange(wasOpen, prevSection, true, sec);
    _maybeRefreshBots(sec == 'bots');
    if (sec == 'usage') {
      unawaited(refreshUsage());
    } else if (sec == 'schedules') {
      unawaited(refreshScheduleTimeline());
    } else if (sec == 'models') {
      unawaited(refreshModelPricing());
      unawaited(refreshModelAdmin());
    } else if (sec == 'bots') {
      unawaited(refreshBotSettings());
    } else if (sec == 'archive') {
      unawaited(refreshArchivedSessions());
    } else if (sec == 'connections') {
      unawaited(refreshConnectionOverview());
    }
  }

  void setSidebarNavMode(String mode) {
    final normalized = mode == 'bots' ? 'bots' : 'sessions';
    if (state.sidebarNavMode == normalized && !state.settingsOpen) return;
    final wasOpen = state.settingsOpen;
    final prevSection = state.settingsSection;
    state = state.copyWith(sidebarNavMode: normalized, settingsOpen: false);
    _scheduleUiStatePersist(immediate: true);
    _maybeCancelQrOnRouteChange(wasOpen, prevSection, false, prevSection);
    if (normalized == 'bots') {
      unawaited(refreshBots());
      unawaited(refreshGroups());
    }
  }

  void openGroupTasksPanel({bool toggle = true, String? sessionId}) {
    final sid = sessionId ?? state.activeSessionId;
    final cur = (sid != null ? state.previews[sid] : null) ?? state.preview;
    final alreadyGroup = !state.settingsOpen && cur.visible && cur.tab == PreviewTabKind.group;
    if (toggle && alreadyGroup) {
      closePreviewTab(cur.activeTab.id, sessionId: sid);
      return;
    }
    final wasOpen = state.settingsOpen;
    final prevSection = state.settingsSection;
    state = state.copyWith(settingsOpen: false);
    _maybeCancelQrOnRouteChange(wasOpen, prevSection, false, prevSection);
    openOrFocusPreviewTab(
      sessionId: sid,
      ensureSplit: sid != null,
      match: (t) => t.tab == PreviewTabKind.group,
      create: (id) => PreviewTabState(id: id, tab: PreviewTabKind.group, title: '群任务与协同'),
      update: (t) => t.copyWith(title: '群任务与协同'),
    );
  }

  void toggleBotSearch() => state = state.copyWith(botSearchVisible: !state.botSearchVisible);

  void openBotModal({BotSummaryView? editBot}) {
    state = state.copyWith(
      botModalOpen: true,
      botModalEditBot: editBot,
      clearBotModalEditBot: editBot == null,
    );
    unawaited(refreshBots());
  }

  void closeBotModal() => state = state.copyWith(
        botModalOpen: false,
        clearBotModalEditBot: true,
      );

  void openProjectModal() => state = state.copyWith(projectModalOpen: true);

  void closeProjectModal() => state = state.copyWith(projectModalOpen: false);

  Future<bool> createOrOpenProject({
    required String path,
    required bool createNew,
    bool initGit = false,
    bool createAgentsMd = false,
  }) async {
    final lang = ref.read(themePrefsProvider).language;
    final en = lang == 'en';
    final cleanPath = path.trim().replaceAll(RegExp(r'[\\/]+$'), '');
    if (cleanPath.isEmpty) {
      showToast(en ? 'Please specify a project directory path' : '请指定项目文件夹路径');
      return false;
    }
    final c = _client;
    var resolvedPath = cleanPath;
    if (c != null && (c.isWslBackend || ZiBackendPath.isPosixAbs(cleanPath))) {
      try {
        final backendPath = ZiBackendPath.toBackendPath(
          cleanPath,
          targetIsWsl: c.isWslBackend,
          wslDistro: c.wslDistro,
        );
        final res = await c.createOrOpenProject(
          path: backendPath,
          createNew: createNew,
          initGit: initGit,
          createAgentsMd: createAgentsMd,
        );
        resolvedPath = res.workspace.isNotEmpty ? res.workspace : backendPath;
      } catch (e) {
        showToast(en ? 'Failed to prepare project directory: $e' : '准备项目目录失败：$e');
        return false;
      }
    } else {
      final dir = Directory(cleanPath);
      try {
        if (createNew) {
          if (!await dir.exists()) {
            await dir.create(recursive: true);
          }
          if (createAgentsMd) {
            final agentsFile = File('$cleanPath${Platform.pathSeparator}AGENTS.md');
            if (!await agentsFile.exists()) {
              final leaf = ziPathLeaf(cleanPath);
              await agentsFile.writeAsString('# $leaf\n\n项目上下文与工程规范说明。\n');
            }
          }
          if (initGit && !await Directory('$cleanPath${Platform.pathSeparator}.git').exists()) {
            try {
              final exitCode = await Zone.root.run(() async {
                final proc = await Process.start('git', ['init'], workingDirectory: cleanPath);
                await proc.stdin.close();
                await Future.wait([
                  proc.stdout.drain<void>(),
                  proc.stderr.drain<void>(),
                ]);
                return proc.exitCode;
              }).timeout(const Duration(seconds: 4));
              if (exitCode != 0) {
                DesktopLogger.warn('project', 'git init failed ($exitCode)');
              }
            } catch (e) {
              DesktopLogger.warn('project', 'git init skipped: $e');
            }
          }
        } else if (!await dir.exists()) {
          showToast(en ? 'Directory does not exist: $cleanPath' : '文件夹不存在：$cleanPath');
          return false;
        }
      } catch (e) {
        showToast(en ? 'Failed to prepare project directory: $e' : '准备项目目录失败：$e');
        return false;
      }

      // 项目切换只影响本会话落点，绝不再写服务端默认工作区（默认目录仅设置页可改）。
    }

    final prevActiveId = state.activeSessionId;
    final shouldCloseFreshPrev = prevActiveId != null &&
        state.isFreshNewSession(prevActiveId) &&
        !WorkbenchNotifier._sameWorkspacePath(state.sessionWorkspaces[prevActiveId] ?? '', resolvedPath);

    final keepProjectMode = const {'project', 'time_project', 'project_time'}.contains(state.sidebarGroupMode)
        ? state.sidebarGroupMode
        : 'project';
    final projKey = 'proj:${ziNormalizeWorkspace(resolvedPath)}';
    state = state.copyWith(
      workspace: resolvedPath,
      recentWorkspaces: WorkbenchNotifier._mergeRecentWorkspaces(state.recentWorkspaces, resolvedPath),
      hiddenProjectWorkspaces: _withoutHiddenProject(state.hiddenProjectWorkspaces, resolvedPath),
      projectModalOpen: false,
      sidebarNavMode: 'sessions',
      sidebarGroupMode: keepProjectMode,
      sidebarGroupExpanded: WorkbenchNotifier._mapWith(state.sidebarGroupExpanded, projKey, true),
      settingsOpen: false,
    );
    _scheduleUiStatePersist();

    if (c != null) {
      await refreshWorkspaceCatalog(resolvedPath);
      await newSession(workspaceOverride: resolvedPath);
      if (shouldCloseFreshPrev && state.openTabs.contains(prevActiveId)) {
        await closeTab(prevActiveId);
      }
      unawaited(refreshBots());
    }

    final projName = ziPathLeaf(resolvedPath);
    showToast(
      createNew
          ? (en ? 'Created and switched to project "$projName"' : '已创建并进入项目「$projName」')
          : (en ? 'Opened project "$projName"' : '已切换进入项目「$projName」'),
    );
    return true;
  }

  void _onGroupEvent(Map<Object?, Object?> ev) {
    final kind = ev['kind']?.toString();
    if (kind == 'groups_list_changed') {
      final list = ((ev['groups'] as List?) ?? const []).whereType<Map>().map(GroupSummaryView.fromMap).toList();
      state = state.copyWith(groups: list);
    } else if (kind == 'group_snapshot') {
      final gid = ev['group_id']?.toString() ?? '';
      final rawView = ev['view'];
      if (gid.isNotEmpty && rawView is Map) {
        final view = GroupViewState.fromMap(rawView);
        state = state.copyWith(groupViews: WorkbenchNotifier._mapWith(state.groupViews, gid, view));
      }
    } else if (kind == 'group_created') {
      final rawView = ev['view'];
      if (rawView is Map) {
        final view = GroupViewState.fromMap(rawView);
        final gid = view.group.id;
        final exists = state.groups.any((g) => g.group.id == gid);
        final nextGroups = exists
            ? state.groups
            : [
                GroupSummaryView(
                  group: view.group,
                  activeCount: view.activeMembers.length,
                  autoRoundsUsed: view.cycle.autoRoundsUsed,
                  limited: view.cycle.limited,
                  openTasks: view.tasks.where((t) => t.status == 'open').length,
                ),
                ...state.groups,
              ];
        state = state.copyWith(
          groups: nextGroups,
          groupViews: WorkbenchNotifier._mapWith(state.groupViews, gid, view),
        );
        if (ev['by_bot'] == true) {
          final en = ref.read(themePrefsProvider).language == 'en';
          showToast(en ? 'Group "${view.group.name}" created by Bot' : 'Bot 已自主创建群聊「${view.group.name}」');
        }
      }
    } else if (kind == 'member_stream') {
      final gid = ev['group_id']?.toString() ?? '';
      final rawMember = ev['member'];
      final cur = gid.isNotEmpty ? state.groupViews[gid] : null;
      if (cur != null && rawMember is Map) {
        final live = MemberLiveStateView.fromMap(rawMember);
        state = state.copyWith(
          groupViews: WorkbenchNotifier._mapWith(state.groupViews, gid, cur.withMemberStream(live)),
        );
      }
    }
  }

  void _onBotEvent(Map<Object?, Object?> ev) {
    final kind = (ev['kind'] ?? '').toString();
    if (kind == 'bot_upserted' && ev['bot'] is Map) {
      final bot = BotSummaryView.fromMap(ev['bot'] as Map);
      final nextBots = [
        for (final b in state.bots)
          if (b.key != bot.key) b,
        bot,
      ];
      state = state.copyWith(bots: nextBots);
      return;
    }
    if (kind == 'bot_deleted') {
      final scope = (ev['scope'] ?? 'global').toString();
      final name = (ev['name'] ?? '').toString();
      final key = '$scope:$name';
      state = state.copyWith(
        bots: [for (final b in state.bots) if (b.key != key) b],
        botSessions: WorkbenchNotifier._mapWithout(state.botSessions, key),
      );
      return;
    }
    if (kind == 'bot_status_changed') {
      final scope = (ev['scope'] ?? 'global').toString();
      final name = (ev['name'] ?? '').toString();
      final key = '$scope:$name';
      final sid = ev['active_session_id']?.toString();
      final busy = ev['busy'] == true;
      final activity = ev['activity']?.toString();
      final hasError = ev['has_error'] == true;
      state = state.copyWith(
        bots: [
          for (final b in state.bots)
            if (b.key == key)
              b.withLiveState(
                activeSessionId: sid,
                clearActiveSessionId: sid == null || sid.isEmpty,
                busy: busy,
                activity: activity,
                clearActivity: activity == null || activity.isEmpty,
                hasError: hasError,
              )
            else
              b,
        ],
      );
      return;
    }
    if (kind == 'bot_settings_updated' && ev['settings'] is Map) {
      state = state.copyWith(botSettings: BotGlobalSettingsView.fromMap(ev['settings'] as Map));
      return;
    }
    if (kind == 'bot_sessions_changed') {
      final scope = (ev['scope'] ?? 'global').toString();
      final name = (ev['name'] ?? '').toString();
      final bot = state.findBotByKey('$scope:$name');
      if (bot != null &&
          (state.expandedBotKeys.contains(bot.key) || state.botSessions.containsKey(bot.key))) {
        unawaited(refreshBotSessions(bot));
      }
      unawaited(refreshBots());
      return;
    }
    unawaited(refreshBots());
  }

  @override
  Future<bool> _subscribeAndStoreGroup(String groupId) async {
    if (_client == null) return true;
    return (await _withClient((c) async {
          final view = await c.subscribeGroup(groupId);
          state = state.copyWith(groupViews: WorkbenchNotifier._mapWith(state.groupViews, groupId, view));
          return true;
        }, errPrefix: '打开群聊失败')) ??
        false;
  }

  void toggleBotExpanded(String botKey) {
    final next = Set<String>.of(state.expandedBotKeys);
    final expanding = !next.remove(botKey);
    if (expanding) next.add(botKey);
    state = state.copyWith(expandedBotKeys: next);
    if (expanding) {
      final bot = state.findBotByKey(botKey);
      if (bot != null) unawaited(refreshBotSessions(bot));
    }
  }

  void toggleBotArchiveExpanded(String botKey) {
    final next = Set<String>.of(state.expandedBotArchiveKeys);
    if (!next.remove(botKey)) next.add(botKey);
    state = state.copyWith(expandedBotArchiveKeys: next);
  }

  @override
  Future<String?> _openAndRegisterBotSession(BotSummaryView bot, {bool newTopic = false, String? topic, bool activate = false}) =>
      _withClient((c) async {
        final prevSid = (activate && !state.split.hasAnyExtra && state.activeGroupId == null) ? state.activeSessionId : null;
        final res = await c.openBotSession(scope: bot.scope, name: bot.name, newTopic: newTopic, topic: topic);
        await _registerOpenedSession(c, res.summary, botKey: bot.key, activate: activate);
        if (prevSid != null && prevSid != res.summary.sessionId) {
          unawaited(_disposeUnusedNewSessionIfLeaving(prevSid, stayingOnSid: res.summary.sessionId));
        }
        unawaited(refreshBotSessions(bot));
        unawaited(refreshBots());
        return res.summary.sessionId;
      }, errPrefix: '打开 Bot 对话失败', toastOffline: true);

  @override
  void _syncCatalogOpenTabs(SessionCatalog cat) {
    final c = _client;
    if (c == null) return;
    // 恢复期目录快照可能落后于持久化布局（sid 重映射/守护进程未就绪），
    // 此时同步会误删正在恢复的分屏会话，故恢复完成前跳过目录对账。
    if (_restoringSessionState || _bootRestorePending) return;
    final openInCat = {for (final s in cat.open) s.sessionId};
    // 被分屏标签栏引用的会话是用户钉住的可见布局，目录缺席不得摘除；
    // 单窗格时正在看的会话由 visibleRefs/active 保护（paneTabsFor 合成视图会把
    // 全部标签都算进来、使真无引用标签永不摘除，故不用它）。
    final splitRefs = <String>{
      for (final s in SplitSlot.values) ...[
        for (final t in state.split.tabsFor(s).tabs)
          if (t.sessionId != null && t.sessionId!.isNotEmpty) t.sessionId!,
        if (state.split.savedChatFor(s)?.sessionId case final savedSid? when savedSid.isNotEmpty) savedSid,
      ],
    };
    final visibleRefs = state.visibleSessionIds();
    final savedIds = <String>{
      for (final e in cat.saved)
        if (e.sessionId != null && e.sessionId!.isNotEmpty) e.sessionId!,
    };
    bool inSavedCatalog(String sid) {
      if (savedIds.contains(sid)) return true;
      final name = state.sessionNames[sid];
      if (name == null || name.isEmpty) return false;
      final ws = state.sessionWorkspaces[sid] ?? state.workspace;
      return cat.saved.any((e) =>
          e.name == name &&
          (e.workspace.isEmpty || ws.isEmpty || WorkbenchNotifier._sameWorkspacePath(e.workspace, ws)));
    }

    final nowMs = DateTime.now().millisecondsSinceEpoch;
    final now = DateTime.fromMillisecondsSinceEpoch(nowMs);
    final nextTabs = <String>[];
    final removed = <String>[];
    final toSubscribe = <String>[];

    for (final sid in state.openTabs) {
      if (openInCat.contains(sid)) {
        _catalogAbsentSince.remove(sid);
        nextTabs.add(sid);
        // 对账补订阅：会话仍在服务端 open，但其 Worker 已关闭（桌面流已随之终止）时，可见/活跃会话立即重新订阅拉快照——
        // 否则手机端唤醒该会话后发的消息桌面端永远收不到（假活标签），破坏同会话双向同步。
        // 仅以「Worker 已关闭」为准入：刚打开/恢复中的会话由其自身订阅全量历史，不在此重复订阅（防尾窗截断）。
        if ((visibleRefs.contains(sid) || sid == state.activeSessionId) &&
            _closedWorkerSessions.contains(sid) &&
            !toSubscribe.contains(sid)) {
          toSubscribe.add(sid);
        }
        continue;
      }
      final view = state.sessions[sid];
      final hasLiveWork = view != null &&
          (view.busy || view.pendingInputs.isNotEmpty || view.activeTools.isNotEmpty || hasLocalDraftOrPending(sid));
      final hardKeep = splitRefs.contains(sid) ||
          visibleRefs.contains(sid) ||
          sid == state.activeSessionId ||
          state.hibernatedTitles.containsKey(sid) ||
          _wakingHibernatedSids.contains(sid) ||
          state.botSessionKeys.containsKey(sid) ||
          state.sessionNames[sid] == 'personal_companion' ||
          hasLiveWork;
      if (hardKeep) {
        _catalogAbsentSince.remove(sid);
        nextTabs.add(sid);
        // 服务端内存休眠驱逐后会话只剩 saved 记录：可见会话立即重新订阅透明唤醒，
        // 绝不能因单帧目录缺席摘标签、切走当前会话。
        if ((visibleRefs.contains(sid) || sid == state.activeSessionId) && !toSubscribe.contains(sid)) {
          toSubscribe.add(sid);
        }
        continue;
      }
      if (inSavedCatalog(sid)) {
        // 已落盘休眠（saved 可见）≠ 被删除：保留标签，等待用户点开时唤醒。
        _catalogAbsentSince.remove(sid);
        nextTabs.add(sid);
        continue;
      }
      // 其余情形要求「缺席持续 + 非刚打开」双确认才摘标签：目录快照天然可能滞后
      // （守护进程重启、跨工作区切换、休眠驱逐竞态），单帧缺席绝不判定会话已消失。
      final absentSince = _catalogAbsentSince.putIfAbsent(sid, () => now);
      final recentlyOpened = nowMs - (_localTabOpenedAtMs[sid] ?? 0) < 30000;
      // 无本地视图且无草稿的纯名存标签可即时摘除（恢复残影/他端已删）；
      // 有本地痕迹的会话必须持续缺席满 30 秒才摘，防快照滞后误吃。
      final noFootprint = view == null && !hasLocalDraftOrPending(sid);
      if (recentlyOpened || (!noFootprint && now.difference(absentSince) < const Duration(seconds: 30))) {
        nextTabs.add(sid);
      } else {
        removed.add(sid);
      }
    }
    _catalogAbsentSince.removeWhere((sid, _) => !state.openTabs.contains(sid));

    if (!ZiWindowBridge.isSecondaryWindow) {
      for (final s in cat.open) {
        if (s.name == 'personal_companion' ||
            nextTabs.contains(s.sessionId) ||
            _locallyClosedTabs.contains(s.sessionId)) {
          continue;
        }
        // 快照为准：标签表没有的会话不补成标签，避免已关会话被目录推送复活；保存列表里仍可点开。
        continue;
      }
    }

    if (removed.isEmpty && toSubscribe.isEmpty && nextTabs.length == state.openTabs.length) return;

    var nextActive = state.activeSessionId;
    for (final sid in removed) {
      _freshCreatedSessions.remove(sid);
      _localTabOpenedAtMs.remove(sid);
      _catalogAbsentSince.remove(sid);
      if (nextActive == sid) nextActive = null;
    }
    if (nextActive == null && nextTabs.isNotEmpty) nextActive = nextTabs.first;
    state = _stateWithoutSessions(removed, openTabs: nextTabs, activeSessionId: nextActive);

    for (final sid in toSubscribe) {
      unawaited(c.subscribe(sid).catchError((_) {}));
    }
    if (nextTabs.isEmpty && state.activeGroupId == null && !state.split.hasAnyExtra) {
      unawaited(newSession());
    }
  }

  String buildCrossDragWireJson(ZiPaneDragPayload payload) {
    final sid = payload.sessionId;
    if (sid != null && sid.isNotEmpty && sid != '_default') {
      _flushSessionDraftSync(sid);
    }
    return jsonEncode(payload.toWireMap(
      sessionName: sid != null ? state.sessionNames[sid] : null,
      sessionWorkspace: sid != null ? state.sessionWorkspaces[sid] : null,
      sessionBotKey: sid != null ? state.botSessionKeys[sid] : null,
      backendId: state.activeBackendId,
    ));
  }

  Future<void> detachTransferredTab(
    ZiPaneDragPayload payload, {
    bool closeWindowIfEmpty = true,
  }) async {
    if (payload.kind == 'session' && payload.sessionId != null) {
      final sid = payload.sessionId!;
      _locallyClosedTabs.add(sid);
      if (closeWindowIfEmpty && ZiWindowBridge.isSecondaryWindow && _totalOpenTabCount() <= 1) {
        unawaited(ZiWindowBridge.close());
        return;
      }
      await _detachOpenTab(
        sid,
        preserveIfNonEmpty: false,
        deleteFromDiskIfEmptyOrDeleted: false,
        unsubscribeOnly: true,
      );
      return;
    }
    if (payload.kind == 'group' && payload.groupId != null) {
      if (closeWindowIfEmpty && ZiWindowBridge.isSecondaryWindow && _totalOpenTabCount() <= 1) {
        unawaited(ZiWindowBridge.close());
        return;
      }
      if (state.activeGroupId == payload.groupId) {
        state = state.copyWith(clearActiveGroup: true);
        _scheduleTabsPersist();
      }
      return;
    }
    if (payload.kind == 'tab' && payload.sourceSlot != null && payload.content != null) {
      final slot = payload.sourceSlot!;
      final item = payload.content!;
      if (item.sessionId != null && item.sessionId!.isNotEmpty) {
        _locallyClosedTabs.add(item.sessionId!);
      }
      if (closeWindowIfEmpty && ZiWindowBridge.isSecondaryWindow && _totalOpenTabCount() <= 1) {
        unawaited(ZiWindowBridge.close());
        return;
      }
      final cur = state.split.tabsFor(slot).tabs;
      var idx = cur.indexWhere((t) => t.sameTarget(item));
      if (idx < 0 && payload.tabIndex != null && payload.tabIndex! >= 0 && payload.tabIndex! < cur.length) {
        idx = payload.tabIndex!;
      }
      if (idx >= 0) {
        await closeTabInSlot(slot, idx, unsubscribeOnly: true);
      }
      return;
    }
    if (payload.kind == 'preview_tab' && payload.previewTab != null) {
      final tab = payload.previewTab!;
      final storeKey = payload.previewStoreKey ?? payload.sessionId ?? '_default';
      final src = state.previews[storeKey] ?? const PreviewState();
      final rem = src.effectiveTabs.where((t) => t.id != tab.id).toList();
      final prevs = Map<String, PreviewState>.of(state.previews);
      var sp = state.split;
      if (rem.isEmpty) {
        if (storeKey.startsWith('pane:')) {
          prevs.remove(storeKey);
        } else {
          prevs[storeKey] = src.copyWith(visible: false, expanded: false, tabs: const [], activeTabId: '');
        }
        if (payload.sourceSlot != null) {
          final slotTabs = sp.tabsFor(payload.sourceSlot!);
          final rmIdx = slotTabs.tabs.indexWhere((c) => c.kind == SplitPaneKind.preview && (c.previewKey ?? c.sessionId ?? '_default') == storeKey);
          if (rmIdx >= 0) sp = sp.withTabs(payload.sourceSlot!, slotTabs.removeAt(rmIdx));
        }
      } else {
        final nextActive = src.activeTabId == tab.id ? rem.first.id : src.activeTabId;
        prevs[storeKey] = src.copyWith(tabs: rem, activeTabId: nextActive);
      }
      _applyNormalizedSplit(sp, previewsOverride: prevs);
      if (closeWindowIfEmpty && ZiWindowBridge.isSecondaryWindow && _totalOpenTabCount() <= 0) {
        unawaited(ZiWindowBridge.close());
      }
    }
  }

  Future<bool> acceptCrossWindowTabDrop(
    Map<String, dynamic> wire, {
    int? captionInsertIndex,
    SplitSlot? targetSlot,
    bool insertRightCol = false,
    bool insertTopRow = false,
    int? insertColumnIndex,
    int? slotInsertAt,
    String? targetPreviewStoreKey,
    String? insertBeforePreviewTabId,
  }) async {
    final c = _client;
    if (c == null) return false;
    final wireBackend = wire['backend_id']?.toString();
    if (wireBackend != null && wireBackend.isNotEmpty && wireBackend != state.activeBackendId) {
      final en = ref.read(themePrefsProvider).language == 'en';
      showToast(en ? 'Cannot drag tabs across different backends' : '暂不支持跨不同后端窗口拖拽标签', isError: true);
      return false;
    }
    final payload = ZiPaneDragPayload.fromWireMap(wire);
    if (payload == null) return false;
    final sessionName = wire['session_name']?.toString();
    final sessionWs = wire['session_workspace']?.toString();
    final sessionBotKey = wire['session_bot_key']?.toString();

    Future<bool> ensureSessionAttached(String sid) async {
      _locallyClosedTabs.remove(sid);
      _hiddenDiskNames.remove(sid);
      if (sessionName != null && sessionName.isNotEmpty) _hiddenDiskNames.remove(sessionName);
      _localTabOpenedAtMs[sid] = DateTime.now().millisecondsSinceEpoch;
      final nameMap = Map<String, String>.of(state.sessionNames);
      final wsMap = Map<String, String>.of(state.sessionWorkspaces);
      final botMap = Map<String, String>.of(state.botSessionKeys);
      if (sessionName != null && sessionName.isNotEmpty && !nameMap.containsKey(sid)) nameMap[sid] = sessionName;
      if (sessionWs != null && sessionWs.isNotEmpty && !wsMap.containsKey(sid)) wsMap[sid] = sessionWs;
      if (sessionBotKey != null && sessionBotKey.isNotEmpty && !botMap.containsKey(sid)) botMap[sid] = sessionBotKey;
      final nextTabs = state.openTabs.contains(sid) ? state.openTabs : [...state.openTabs, sid];
      state = state.copyWith(
        openTabs: nextTabs,
        sessionNames: nameMap,
        sessionWorkspaces: wsMap,
        botSessionKeys: botMap,
      );
      try {
        await c.subscribe(sid);
      } catch (e) {
        DesktopLogger.warn('cross_tab', 'subscribe($sid) failed: $e');
        return false;
      }
      await _restoreDraftIntoState(
        sid,
        name: sessionName,
        workspace: sessionWs,
        refreshFromDisk: true,
      );
      return true;
    }

    if (payload.kind == 'preview_tab' && payload.previewTab != null) {
      var tab = payload.previewTab!.copyWith(id: _nextPreviewTabId());
      final pPath = tab.tab == PreviewTabKind.image ? (tab.imagePath ?? tab.filePath) : tab.filePath;
      if (pPath != null && pPath.isNotEmpty) {
        if (tab.tab == PreviewTabKind.text && tab.textContent.isEmpty) {
          try {
            final (txt, isBin) = await _readPreviewTextFileWithPath(pPath);
            if (!isBin) tab = tab.copyWith(textContent: txt);
          } catch (_) {}
        } else if (tab.tab == PreviewTabKind.image && tab.imageBytes == null) {
          try {
            final bytes = await readRemoteOrLocalBytes(pPath);
            if (bytes != null && bytes.isNotEmpty) tab = tab.copyWith(imageBytes: bytes);
          } catch (_) {}
        }
      }
      var hostSid = payload.sessionId;
      if (hostSid != null && hostSid.isNotEmpty && hostSid != '_default') {
        final attached = await ensureSessionAttached(hostSid);
        if (!attached) hostSid = state.activeSessionId;
      } else {
        hostSid = state.activeSessionId;
      }
      if (targetPreviewStoreKey != null && targetPreviewStoreKey.isNotEmpty) {
        final dst = state.previews[targetPreviewStoreKey] ?? const PreviewState();
        final dstTabs = List<PreviewTabState>.of(dst.tabs);
        final insIdx = insertBeforePreviewTabId != null
            ? dstTabs.indexWhere((t) => t.id == insertBeforePreviewTabId)
            : -1;
        if (insIdx >= 0) {
          dstTabs.insert(insIdx, tab);
        } else {
          dstTabs.add(tab);
        }
        state = state.copyWith(
          settingsOpen: false,
          previews: WorkbenchNotifier._mapWith(
            state.previews,
            targetPreviewStoreKey,
            dst.copyWith(visible: true, tabs: dstTabs, activeTabId: tab.id),
          ),
        );
        _scheduleTabsPersist();
        return true;
      }
      if (targetSlot != null) {
        await dropToSplitSlot(
          targetSlot,
          ZiPaneDragPayload.previewTab(
            hostSid ?? '_default',
            tab,
            previewStoreKey: '__cross_window__',
          ),
          insertAtIndex: slotInsertAt,
          insertRightCol: insertRightCol,
          insertTopRow: insertTopRow,
          insertColumnIndex: insertColumnIndex,
        );
        return true;
      }
      final key = hostSid ?? '_default';
      final dst = state.previews[key] ?? const PreviewState();
      state = state.copyWith(
        settingsOpen: false,
        activeSessionId: hostSid ?? state.activeSessionId,
        clearActiveGroup: hostSid != null,
        previews: WorkbenchNotifier._mapWith(
          state.previews,
          key,
          dst.copyWith(visible: true, tabs: [...dst.tabs, tab], activeTabId: tab.id),
        ),
      );
      _scheduleTabsPersist();
      return true;
    }

    final item = payload.kind == 'tab' ? payload.content : null;
    if (item?.kind == SplitPaneKind.session || payload.kind == 'session') {
      final sid = item?.sessionId ?? payload.sessionId;
      if (sid == null || sid.isEmpty) return false;
      if (!await ensureSessionAttached(sid)) return false;
      if (targetSlot != null) {
        await dropToSplitSlot(
          targetSlot,
          ZiPaneDragPayload.session(sid, title: payload.title),
          insertAtIndex: slotInsertAt,
          insertRightCol: insertRightCol,
          insertTopRow: insertTopRow,
          insertColumnIndex: insertColumnIndex,
        );
      } else {
        insertTabAt(sid, captionInsertIndex ?? state.openTabs.length);
        state = state.copyWith(clearActiveGroup: true);
      }
      _scheduleTabsPersist();
      return true;
    }

    if (item?.kind == SplitPaneKind.group || payload.kind == 'group') {
      final gid = item?.groupId ?? payload.groupId;
      if (gid == null || gid.isEmpty) return false;
      await refreshGroups();
      if (!await _subscribeAndStoreGroup(gid)) return false;
      if (targetSlot != null) {
        await dropToSplitSlot(
          targetSlot,
          ZiPaneDragPayload.group(gid, title: payload.title),
          insertAtIndex: slotInsertAt,
          insertRightCol: insertRightCol,
          insertTopRow: insertTopRow,
          insertColumnIndex: insertColumnIndex,
        );
      } else {
        state = state.copyWith(activeGroupId: gid, settingsOpen: false);
        _scheduleTabsPersist();
      }
      return true;
    }

    if (item?.kind == SplitPaneKind.agent || payload.kind == 'subagent') {
      final sid = item?.sessionId ?? payload.sessionId;
      final aid = item?.agentId ?? payload.agentId;
      if (sid == null || sid.isEmpty || aid == null || aid.isEmpty) return false;
      if (!await ensureSessionAttached(sid)) return false;
      await dropToSplitSlot(
        targetSlot ?? SplitSlot.tr,
        ZiPaneDragPayload.subagent(sid, aid, title: item?.title ?? payload.title),
        insertAtIndex: slotInsertAt,
        insertRightCol: insertRightCol,
        insertTopRow: insertTopRow,
        insertColumnIndex: insertColumnIndex,
      );
      return true;
    }

    if (item?.kind == SplitPaneKind.preview) {
      final sid = item!.sessionId;
      if (sid != null && sid.isNotEmpty) {
        await ensureSessionAttached(sid);
      }
      final dest = targetSlot ?? SplitSlot.tr;
      openPreviewTabInSlot(dest, tab: item.previewTab, sessionId: sid);
      return true;
    }

    return false;
  }
}
