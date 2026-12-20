part of 'mobile_state.dart';

extension MobileNotifierDomainActions on MobileNotifier {
  SessionCatalog _mergeCatalogWithLocalDrafts(SessionCatalog serverCat) {
    final drafts = [
      for (final s in _st.catalog.open)
        if (MobileAppState.isLocalDraftId(s.sessionId) &&
            !serverCat.open.any((o) => o.sessionId == s.sessionId))
          s,
    ];
    if (drafts.isEmpty) return serverCat;
    final nextUpdated = Map<String, int>.of(serverCat.openUpdatedMs);
    for (final d in drafts) {
      final ms = _st.catalog.openUpdatedMs[d.sessionId];
      if (ms != null) nextUpdated[d.sessionId] = ms;
    }
    return SessionCatalog(
      workspace: serverCat.workspace,
      open: [...drafts, ...serverCat.open],
      saved: serverCat.saved,
      openUpdatedMs: nextUpdated,
    );
  }

  Future<void> _recoverSessionGap(String sessionId) async {
    if (_disposed || MobileAppState.isLocalDraftId(sessionId) || _gapRecoveringSessions.contains(sessionId)) {
      return;
    }
    final attempt = (_gapRecoveryAttempts[sessionId] ?? 0) + 1;
    if (attempt > _maxGapRecoveryAttempts) {
      // 连续补读仍无法弥合缺口（多半服务端快照/流持续异常）：清链计数与冻结缓冲放弃本轮，
      // 防 快照->回放->新缺口->补读 的无限循环；后续流恢复后下一次缺口将从 1 重新计数。
      _gapRecoveryAttempts.remove(sessionId);
      _pendingGapDeltas.remove(sessionId);
      return;
    }
    _gapRecoveryAttempts[sessionId] = attempt;
    _gapRecoveringSessions.add(sessionId);
    try {
      final view = await client.fetchSessionViewIfChanged(sessionId);
      if (_disposed || view == null) return;
      final map = _upsertAndPruneSessions(_st.sessions, sessionId, view);
      final nextOpt = _reconcileOptimistic(_st.optimisticInputs, sessionId, view);
      _emit(_st.copyWith(sessions: map, optimisticInputs: nextOpt));
      // RPC 快照不带代次/序号水位：清代次与水位，回放首帧增量据其代次重新采纳（版本门仍防重复应用）。
      _streamEpoch.remove(sessionId);
      _lastStreamSeq.remove(sessionId);
      final hid = _activeHostId;
      if (hid != null) unawaited(hostCache.saveSession(hid, view));
      // 快照已装：先清冻结标记、取出冻结期缓冲，再按入场顺序走正常 _applySessionPatch
      // 路径回放。带 event_revision 的 delta 若 revision<=快照 revision 说明已包含在
      // 快照内，丢弃防重复应用；其余回放经 _applySessionPatch 的冻结期检查——回放再
      // 触发缺口时新一轮补读会把该会话重新加入冻结集，未回放条目随之重新落回缓冲。
      final buffered = _pendingGapDeltas.remove(sessionId) ?? const [];
      _gapRecoveringSessions.remove(sessionId);
      final snapshotRev = view.eventRevision;
      for (final patch in buffered) {
        final pRev = patch['event_revision'];
        if (pRev is num && pRev.toInt() <= snapshotRev) continue;
        _applySessionPatch(ZiSessionPatchEvent(sessionId: sessionId, patch: patch));
      }
      if (!_gapRecoveringSessions.contains(sessionId)) {
        // 回放未再开缺口：本轮补读链干净收尾，清链计数供下次缺口重新计数。
        _gapRecoveryAttempts.remove(sessionId);
      }
    } catch (_) {
    } finally {
      // 保留既有延迟移除：失败（或未重开）时延迟 1200ms 后退出冻结集；但计数已被更新的
      // 下一轮补读接管时（回放触发新缺口已递增 attempt），本轮延迟回调不得提前把新一轮
      // 的冻结标记摘掉，故按 attempt 守卫。
      Future<void>.delayed(const Duration(milliseconds: 1200), () {
        if (_gapRecoveryAttempts[sessionId] == attempt) _gapRecoveringSessions.remove(sessionId);
      });
    }
  }

  /// 加载更早一页历史并合并进本地缓存视图（开机先本地、需要时再向上拉取）。
  Future<void> loadEarlierHistory(String sessionId) async {
    if (_disposed || _loadingEarlierSessions.contains(sessionId)) return;
    final view = _st.sessions[sessionId];
    if (view == null || !view.hasEarlierHistory) return;
    final hid = _activeHostId;
    _loadingEarlierSessions.add(sessionId);
    try {
      final local = hid == null ? null : await hostCache.earlier(hid, view);
      if (_disposed || hid != _activeHostId) return;
      final page = local ?? await client.loadHistoryBefore(sessionId, beforeIndex: view.itemsOffset);
      if (_disposed || hid != _activeHostId) return;
      final latest = _st.sessions[sessionId];
      // 不再以 eventRevision 为守卫：忙碌流式时其高频递增会把合法更早页整页丢弃；
      // 坐标系重置（压缩快照）必然改变 itemsOffset 绝对坐标且总数不回退，由此拦截过期页。
      if (latest == null || latest.itemsOffset != view.itemsOffset || latest.totalItems < page.totalItems) return;
      final merged = latest.prependHistoryPage(pageOffset: page.itemsOffset, totalCount: page.totalItems, pageItems: page.items);
      if (identical(merged, latest)) throw StateError('历史页未衔接');
      _emit(_st.copyWith(sessions: _upsertAndPruneSessions(_st.sessions, sessionId, merged)));
    } catch (_) {
      if (!_disposed && hid == _activeHostId) showToast('更早记录尚未同步，请连接电脑后重试');
    } finally {
      _loadingEarlierSessions.remove(sessionId);
    }
  }

  Future<void> _refreshAndCacheCatalog(String? hid) async {
    try {
      final cat = await client.fetchCatalog();
      // 空目录帧不覆盖本地缓存（本地优先，后台同步到真实目录后再替换）。
      if (cat.open.isEmpty &&
          cat.saved.isEmpty &&
          (_st.catalog.open.isNotEmpty || _st.catalog.saved.isNotEmpty)) {
        return;
      }
      if (!_disposed) {
        _emit(_st.copyWith(catalog: _mergeCatalogWithLocalDrafts(cat)));
        if (hid != null) unawaited(hostCache.saveHostMeta(hid, catalog: cat));
      }
    } catch (_) {}
  }

  Future<void> _pruneLocalSessionState({
    required String? hid,
    String? sessionId,
    String? deletedDir,
    String? savedUniqueKey,
    bool keepSaved = false,
    bool persistActiveSwitch = false,
    bool refreshCatalog = true,
  }) async {
    if (sessionId != null) _freshCreatedSessions.remove(sessionId);
    if (!keepSaved && sessionId != null && hid != null) unawaited(hostCache.removeSession(hid, sessionId));
    final remainingOpen = [for (final s in _st.catalog.open) if (sessionId == null || s.sessionId != sessionId) s];
    final remainingSaved = keepSaved
        ? _st.catalog.saved
        : [
            for (final s in _st.catalog.saved)
              if ((sessionId == null || s.sessionId != sessionId) &&
                  (savedUniqueKey == null || s.uniqueKey != savedUniqueKey) &&
                  (deletedDir == null || deletedDir.isEmpty || s.sessionDir != deletedDir))
                s,
          ];
    final remainingSessions = Map<String, SessionStateView>.of(_st.sessions);
    if (sessionId != null) remainingSessions.remove(sessionId);
    final remainingOpt = (sessionId != null && _st.optimisticInputs.containsKey(sessionId))
        ? (Map<String, List<MobileOptimisticInput>>.of(_st.optimisticInputs)..remove(sessionId))
        : null;
    final removingActive = sessionId != null && _st.activeSessionId == sessionId;
    String? nextActive;
    if (removingActive) {
      final normal = remainingOpen.where((s) => s.name != 'personal_companion').toList();
      if (normal.isNotEmpty) nextActive = normal.first.sessionId;
      if (persistActiveSwitch && hid != null) {
        unawaited(hostCache.saveHostMeta(hid, lastActiveSessionId: nextActive, clearLastActive: nextActive == null));
      }
    }
    final nextCatalog = SessionCatalog(
      workspace: _st.catalog.workspace,
      open: remainingOpen,
      saved: remainingSaved,
      openUpdatedMs: Map<String, int>.of(_st.catalog.openUpdatedMs)..remove(sessionId),
    );
    _emit(_st.copyWith(
      sessions: remainingSessions,
      optimisticInputs: remainingOpt,
      catalog: nextCatalog,
      activeSessionId: removingActive ? nextActive : null,
      clearActiveSession: removingActive && nextActive == null,
    ));
    if (removingActive && nextActive != null) {
      unawaited(selectSession(nextActive, closeDrawer: false));
    } else if (hid != null) {
      unawaited(hostCache.saveHostMeta(hid, catalog: nextCatalog));
    }
    if (refreshCatalog) unawaited(_refreshAndCacheCatalog(hid));
  }

  Future<void> deleteSession(String sessionId) async {
    final hid = _activeHostId;
    if (MobileAppState.isLocalDraftId(sessionId)) {
      await _pruneLocalSessionState(hid: hid, sessionId: sessionId, keepSaved: true, persistActiveSwitch: true, refreshCatalog: false);
      return;
    }
    try {
      await client.deleteSession(sessionId);
      unawaited(client.unsubscribeSession(sessionId).catchError((_) {}));
    } catch (e) {
      if (!_disposed) showToast('删除会话失败：$e');
      return;
    }
    if (_disposed) return;
    String? deletedDir;
    for (final s in _st.catalog.saved) {
      if (s.sessionId == sessionId) {
        deletedDir = s.sessionDir;
        break;
      }
    }
    await _pruneLocalSessionState(hid: hid, sessionId: sessionId, deletedDir: deletedDir, persistActiveSwitch: true, refreshCatalog: false);
    if (!_disposed) showToast('已永久删除会话');
  }

  Future<void> deleteSavedSession(SavedSessionEntry entry) async {
    try {
      await client.deleteSavedSession(
        workspace: entry.workspace.isNotEmpty ? entry.workspace : null,
        name: entry.name,
        sessionDir: entry.sessionDir.isNotEmpty ? entry.sessionDir : null,
      );
    } catch (e) {
      if (!_disposed) showToast('删除历史会话失败：$e');
      return;
    }
    if (_disposed) return;
    await _pruneLocalSessionState(hid: _activeHostId, savedUniqueKey: entry.uniqueKey, refreshCatalog: false);
    if (!_disposed) showToast('已删除「${entry.displayTitle}」');
  }

  Future<void> archiveSession({SessionSummary? open, SavedSessionEntry? saved}) async {
    final hid = _activeHostId;
    final sid = open?.sessionId ?? saved?.sessionId;
    if (MobileAppState.isLocalDraftId(sid)) {
      if (!_disposed) showToast('草稿会话尚未发送，可直接删除');
      return;
    }
    final title = open != null ? (open.title.isNotEmpty ? open.title : open.name) : (saved?.displayTitle ?? '');
    try {
      await client.archiveSession(
        sessionId: sid,
        workspace: open?.workspace ?? saved?.workspace,
        name: open?.name ?? saved?.name,
        sessionDir: saved?.sessionDir,
        title: title,
      );
      if (sid != null && sid.isNotEmpty) unawaited(client.unsubscribeSession(sid).catchError((_) {}));
    } catch (e) {
      if (!_disposed) showToast('归档会话失败：$e');
      return;
    }
    if (_disposed) return;
    await _pruneLocalSessionState(hid: hid, sessionId: sid, savedUniqueKey: saved?.uniqueKey, refreshCatalog: false);
    if (!_disposed) showToast('已归档会话');
  }

  Future<void> forkSession({SessionSummary? open, SavedSessionEntry? saved}) async {
    final prevSid = _st.activeSessionId;
    final sid = open?.sessionId ?? saved?.sessionId;
    if (MobileAppState.isLocalDraftId(sid)) {
      await createNewSession(workspace: open?.workspace);
      return;
    }
    final rawTitle = open != null ? (open.title.isNotEmpty ? open.title : open.name) : (saved?.displayTitle ?? '');
    final branchTitle = rawTitle.trim().isNotEmpty ? '${rawTitle.trim()} (分支)' : null;
    _emit(_st.copyWith(creatingSession: true, drawerOpen: false));
    try {
      final forked = await client.forkSessionWithView(
        sessionId: sid,
        workspace: open?.workspace ?? saved?.workspace,
        name: open?.name ?? saved?.name,
        sessionDir: saved?.sessionDir,
        title: branchTitle,
      );
      if (_disposed) return;
      await _acceptOpenedSession(summary: forked.summary, view: forked.view, prevSid: prevSid, isFresh: false);
      if (!_disposed) showToast('已创建分支会话');
    } catch (e) {
      if (!_disposed) showToast('创建分支失败：$e');
    } finally {
      if (!_disposed) _emit(_st.copyWith(creatingSession: false));
    }
  }

  Future<String?> exportSessionMarkdown({SessionSummary? open, SavedSessionEntry? saved}) async {
    final sid = open?.sessionId ?? saved?.sessionId;
    final title = open != null ? (open.title.isNotEmpty ? open.title : open.name) : (saved?.displayTitle ?? 'ZiAgent 会话');
    if (sid != null && _st.sessions[sid] != null) {
      return ziFormatSessionMarkdown(_st.sessions[sid]!, fallbackTitle: title).trimRight();
    }
    if (MobileAppState.isLocalDraftId(sid)) {
      return '# ${title.isNotEmpty ? title : '新会话'}';
    }
    try {
      return await client.exportSessionMarkdown(
        sessionId: sid,
        workspace: open?.workspace ?? saved?.workspace,
        name: open?.name ?? saved?.name,
        sessionDir: saved?.sessionDir,
        title: title,
      );
    } catch (e) {
      if (!_disposed) showToast('导出 Markdown 失败：$e');
      return null;
    }
  }

  Future<({String defaultWorkspace, String defaultParent, List<Map<Object?, Object?>> workspaces})?> fetchWorkspacesOverview() async {
    try {
      return await client.fetchWorkspaces();
    } catch (e) {
      if (!_disposed) showToast('获取工作区列表失败：$e');
      return null;
    }
  }

  Future<bool> createOrOpenProject({
    String? path,
    String? parent,
    String? name,
    bool createNew = true,
    bool initGit = true,
    bool createAgentsMd = true,
  }) async {
    try {
      final res = await client.createOrOpenProject(
        path: path,
        parent: parent,
        name: name,
        createNew: createNew,
        initGit: initGit,
        createAgentsMd: createAgentsMd,
        openSession: true,
      );
      if (_disposed) return false;
      if (res.session != null) {
        await selectSession(res.session!.sessionId);
      } else {
        await createNewSession(workspace: res.workspace);
      }
      await _refreshAndCacheCatalog(_activeHostId);
      if (!_disposed) showToast(createNew ? '已创建并进入项目「${res.name}」' : '已切换进入项目「${res.name}」');
      return true;
    } catch (e) {
      if (!_disposed) showToast('操作项目失败：$e');
      return false;
    }
  }

  // ── Page 5: Model Admin ─────────────────────────────────────────────────

  void _applyModelAdmin(ModelAdminSnapshotView admin) {
    if (_disposed) return;
    _emit(_st.copyWith(modelAdmin: admin));
    final hid = _activeHostId;
    if (hid != null) unawaited(hostCache.saveHostMeta(hid, modelAdmin: admin));
  }

  Future<void> refreshModelAdmin() async {
    try {
      _applyModelAdmin(await client.fetchModelAdmin());
    } catch (_) {}
  }

  Future<void> syncModelsDev() async {
    try {
      final res = await client.syncModelsDev();
      _applyModelAdmin(res.snapshot);
      if (!_disposed) showToast('已同步 models.dev 模型库（${res.count} 款）');
    } catch (e) {
      if (!_disposed) showToast('同步 models.dev 失败：$e');
    }
  }

  Future<void> updateDefaultModel(String modelRef) async {
    try {
      _applyModelAdmin(await client.setDefaultModel(modelRef));
      if (!_disposed) showToast('已更新全局默认模型：${ziShortModelId(modelRef)}');
    } catch (e) {
      if (!_disposed) showToast('切换默认模型失败：$e');
    }
  }

  Future<void> setSessionModel(String sessionId, String modelRef) async {
    final cur = _st.sessions[sessionId];
    if (cur != null) {
      final next = cur.applyDelta({'model': modelRef, 'model_reference': modelRef});
      _emit(_st.copyWith(sessions: _upsertAndPruneSessions(_st.sessions, sessionId, next)));
    }
    if (MobileAppState.isLocalDraftId(sessionId)) {
      if (!_disposed) showToast('草稿已选用模型：${ziShortModelId(modelRef)}');
      return;
    }
    await _sendDockCmd(
      sessionId,
      {'type': 'model', 'name': modelRef},
      toast: '本会话已切换模型：${ziShortModelId(modelRef)}',
      errPrefix: '切换模型失败',
    );
  }

  Future<void> setSessionEffort(String sessionId, String? effort) async {
    final clean = (effort == null || effort.trim().isEmpty || effort == 'default') ? null : effort.trim();
    final cur = _st.sessions[sessionId];
    if (cur != null) {
      final next = cur.applyDelta({'effort': clean});
      _emit(_st.copyWith(sessions: _upsertAndPruneSessions(_st.sessions, sessionId, next)));
    }
    if (MobileAppState.isLocalDraftId(sessionId)) return;
    await _sendDockCmd(
      sessionId,
      {'type': 'effort', 'value': clean ?? 'default'},
      errPrefix: '设置思考强度失败',
    );
  }

  Future<void> setSessionOutputStyle(String sessionId, String style) async {
    final cur = _st.sessions[sessionId];
    if (cur != null) {
      final next = cur.applyDelta({'output_style': style});
      _emit(_st.copyWith(sessions: _upsertAndPruneSessions(_st.sessions, sessionId, next)));
    }
    if (MobileAppState.isLocalDraftId(sessionId)) {
      if (!_disposed) showToast('草稿已切换输出风格');
      return;
    }
    await _sendDockCmd(
      sessionId,
      {'type': 'set_output_style', 'style': style},
      toast: '已切换输出风格',
      errPrefix: '切换输出风格失败',
    );
  }

  Future<void> setSessionContentStyle(String sessionId, String style) async {
    final cur = _st.sessions[sessionId];
    if (cur != null) {
      final next = cur.applyDelta({'content_style': style});
      _emit(_st.copyWith(sessions: _upsertAndPruneSessions(_st.sessions, sessionId, next)));
    }
    if (MobileAppState.isLocalDraftId(sessionId)) {
      if (!_disposed) showToast('草稿已切换内容风格');
      return;
    }
    await _sendDockCmd(
      sessionId,
      {'type': 'set_content_style', 'style': style},
      toast: '已切换内容风格',
      errPrefix: '切换内容风格失败',
    );
  }

  Future<void> compactSessionContext(String sessionId) =>
      _sendDockCmd(sessionId, const {'type': 'compact', 'focus': ''}, toast: '正在压缩历史上下文…', errPrefix: '压缩上下文失败');

  Future<void> setTodoCollapsed(String sessionId, bool collapsed) async {
    final cur = _st.sessions[sessionId];
    if (cur?.todo != null) {
      final next = cur!.applyDelta({'todo': {...cur.todo!.toJson(), 'collapsed': collapsed}});
      _emit(_st.copyWith(sessions: _upsertAndPruneSessions(_st.sessions, sessionId, next)));
    }
    await _sendDockCmd(
      sessionId,
      {'type': 'todo', 'operation': {'action': 'set_collapsed', 'collapsed': collapsed}},
      errPrefix: '更新 To-Do 状态失败',
    );
  }

  Future<bool> editAndRewindUserMessage(
    String sessionId, {
    required String messageId,
    required String newText,
    bool restoreFiles = false,
  }) async {
    final clean = newText.trim();
    if (clean.isEmpty || messageId.isEmpty) return false;
    try {
      if (_st.sessions[sessionId]?.busy == true) {
        await client.dispatchCommand(sessionId, _cancelCommandFor(sessionId));
      }
      await client.dispatchCommand(sessionId, {
        'type': 'rewind',
        'message_id': messageId,
        'before': true,
        if (restoreFiles) 'restore_files': true,
      });
      return await sendSessionPrompt(sessionId, clean);
    } catch (e) {
      if (!_disposed) showToast('编辑重发失败：$e');
      return false;
    }
  }

  Future<void> fetchArchivedSessions() async {
    if (!_st.isPaired) return;
    try {
      final list = await client.listArchivedSessions();
      if (!_disposed) _emit(_st.copyWith(archivedSessions: list));
    } catch (e) {
      if (!_disposed) showToast('获取归档列表失败：$e');
    }
  }

  Future<void> restoreArchivedSession(SessionSummary entry) async {
    try {
      await client.restoreArchivedSession(
        uniqueKey: entry.sessionId,
        sessionDir: entry.sessionDir,
        sessionId: entry.sessionId.isNotEmpty ? entry.sessionId : null,
      );
      if (!_disposed) {
        _emit(_st.copyWith(
          archivedSessions: _st.archivedSessions.where((e) => e.sessionId != entry.sessionId || e.sessionDir != entry.sessionDir).toList(growable: false),
        ));
        unawaited(_refreshAndCacheCatalog(_activeHostId));
        showToast('已恢复归档会话');
      }
    } catch (e) {
      if (!_disposed) showToast('恢复归档失败：$e');
    }
  }

  Future<void> deleteArchivedSession(SessionSummary entry) async {
    try {
      await client.deleteArchivedSession(
        uniqueKey: entry.sessionId,
        workspace: entry.workspace,
        name: entry.name,
        sessionDir: entry.sessionDir,
        sessionId: entry.sessionId.isNotEmpty ? entry.sessionId : null,
      );
      if (!_disposed) {
        _emit(_st.copyWith(
          archivedSessions: _st.archivedSessions.where((e) => e.sessionId != entry.sessionId || e.sessionDir != entry.sessionDir).toList(growable: false),
        ));
        showToast('已彻底删除归档会话');
      }
    } catch (e) {
      if (!_disposed) showToast('删除归档失败：$e');
    }
  }

  Future<void> updateModelPolicy({
    String? imageModel,
    int? defaultContextWindow,
    bool resetContextWindow = false,
    int? compactionSummaryPercent,
    int? compactionKeepPercent,
    String? globalEffort,
    String? toast,
  }) async {
    try {
      _applyModelAdmin(await client.updateModelPolicy(
        imageModel: imageModel,
        defaultContextWindow: defaultContextWindow,
        resetContextWindow: resetContextWindow,
        compactionSummaryPercent: compactionSummaryPercent,
        compactionKeepPercent: compactionKeepPercent,
        globalEffort: globalEffort,
      ));
      if (!_disposed) showToast(toast ?? '已更新模型策略');
    } catch (e) {
      if (!_disposed) showToast('更新模型策略失败：$e');
    }
  }

  Future<void> updateImageModel(String? modelRef) {
    final clean = modelRef?.trim();
    final isClear = clean == null || clean.isEmpty;
    return updateModelPolicy(
      imageModel: isClear ? 'clear' : clean,
      toast: isClear ? '已清除生图模型' : '已设置生图模型：${ziShortModelId(clean)}',
    );
  }

  Future<void> relayGroupMessage(String fromGroupId, String toGroupId, String text) async {
    try {
      await client.relayGroupMessage(fromGroupId, toGroupId, text);
      if (!_disposed) showToast('已跨群转发消息');
    } catch (e) {
      if (!_disposed) showToast('跨群转发失败：$e');
    }
  }

  Future<void> _sendDockCmd(String sessionId, Map<String, Object?> cmd, {String? toast, String errPrefix = '操作失败'}) async {
    try {
      await client.dispatchCommand(sessionId, cmd);
      if (toast != null && !_disposed) showToast(toast);
    } catch (e) {
      if (!_disposed) showToast('$errPrefix：$e');
    }
  }

  Future<void> sendJobInput(String sessionId, String jobId, String input) =>
      _sendDockCmd(sessionId, {'type': 'submit', 'text': '向后台任务 $jobId 发送输入：$input', 'images': const [], 'mode': 'steer', 'effort': null});

  Future<void> killJob(String sessionId, String jobId) =>
      _sendDockCmd(sessionId, {'type': 'submit', 'text': '停止后台任务 $jobId', 'images': const [], 'mode': 'steer', 'effort': null});

  Future<void> clearGoal(String sessionId) =>
      _sendDockCmd(sessionId, const {'type': 'clear_goal'}, toast: '已关闭当前 /goal 目标', errPrefix: '关闭目标失败');

  Future<void> setStrategyMode(String mode, bool enabled, {String? sessionId}) async {
    final sid = sessionId ?? _st.activeSessionId;
    if (sid == null) return;
    final cur = _st.sessions[sid];
    if (cur != null) {
      final next = cur.applyDelta(ziBuildStrategyModeDelta(cur, mode, enabled));
      _emit(_st.copyWith(sessions: _upsertAndPruneSessions(_st.sessions, sid, next)));
    }
    if (MobileAppState.isLocalDraftId(sid)) return;
    const labels = {'plan': '方案规划', 'swarm': '代理'};
    final lbl = labels[mode] ?? mode;
    await _sendDockCmd(sid, {'type': 'mode', 'mode': mode, 'enabled': enabled},
        toast: mode == 'normal' ? '已切回普通模式' : (enabled ? '已开启 $lbl' : '已关闭 $lbl'), errPrefix: '切换模式失败');
  }

  Future<void> applyLaunchAction(AndroidLaunchAction action) async {
    if (action.sharedText != null && action.sharedText!.trim().isNotEmpty) {
      _emit(_st.copyWith(tab: MobileTab.moments, momentsSubTab: 'posts', deepChatDraft: action.sharedText!.trim(), openMomentComposeRequested: true));
      return;
    }
    switch (action.tab) {
      case 'home':
        setTab(MobileTab.home);
      case 'moments':
        setTab(MobileTab.moments);
        if (action.composeMoment) _emit(_st.copyWith(openMomentComposeRequested: true));
      case 'bot':
        openDrawerTab('bots');
      case 'settings':
        setTab(MobileTab.settings);
      case 'sessions':
        setTab(MobileTab.sessions);
        if (action.sessionId != null && action.sessionId!.isNotEmpty) await selectSession(action.sessionId!);
    }
  }

  Future<void> renameSession(String sessionId, String title) async {
    final clean = title.trim();
    if (clean.isEmpty) return;
    if (!MobileAppState.isLocalDraftId(sessionId)) {
      try {
        await client.dispatchCommand(sessionId, {'type': 'rename_session', 'title': clean});
      } catch (e) {
        if (!_disposed) showToast('重命名失败：$e');
        return;
      }
    }
    final updatedOpen = [
      for (final s in _st.catalog.open)
        if (s.sessionId == sessionId)
          SessionSummary(sessionId: s.sessionId, name: s.name, title: clean, workspace: s.workspace, model: s.model, effort: s.effort)
        else
          s,
    ];
    final curView = _st.sessions[sessionId];
    final updatedSessions = curView != null ? _upsertAndPruneSessions(_st.sessions, sessionId, curView.applyDelta({'session_title': clean})) : null;
    if (!_disposed) {
      final nextCatalog = SessionCatalog(workspace: _st.catalog.workspace, open: updatedOpen, saved: _st.catalog.saved, openUpdatedMs: _st.catalog.openUpdatedMs);
      _emit(_st.copyWith(catalog: nextCatalog, sessions: updatedSessions));
      final hid = _activeHostId;
      if (hid != null && !MobileAppState.isLocalDraftId(sessionId)) {
        unawaited(hostCache.saveHostMeta(hid, catalog: nextCatalog));
        if (updatedSessions != null && updatedSessions[sessionId] != null) unawaited(hostCache.saveSession(hid, updatedSessions[sessionId]!));
      }
      showToast('已重命名为「$clean」');
    }
  }

  Future<void> renameSavedSession(SavedSessionEntry entry, String title) async {
    final clean = title.trim();
    if (clean.isEmpty) return;
    try {
      final summary = await client.openSession(
        workspace: entry.workspace.isNotEmpty ? entry.workspace : null,
        resume: entry.sessionDir.isNotEmpty ? null : entry.name,
        sessionDir: entry.sessionDir.isNotEmpty ? entry.sessionDir : null,
        formFactor: _st.formFactor,
      );
      try {
        await client.dispatchCommand(summary.sessionId, {'type': 'rename_session', 'title': clean});
      } finally {
        try {
          await client.closeSession(summary.sessionId);
        } catch (_) {}
      }
      await _refreshAndCacheCatalog(_activeHostId);
      if (!_disposed) showToast('已重命名为「$clean」');
    } catch (e) {
      if (!_disposed) showToast('重命名失败：$e');
    }
  }

  static ({List<DisplayAttachment> atts, List<Uint8List?> imgBytes}) _buildOptAttachments(
    List<Map<String, String>> images,
    List<Map<String, Object?>> attachments,
  ) {
    final atts = <DisplayAttachment>[];
    final imgBytes = <Uint8List?>[];
    Uint8List? tryDecode(String? b64) {
      if (b64 == null || b64.isEmpty) return null;
      try {
        return base64Decode(b64);
      } catch (_) {
        return null;
      }
    }

    for (final rawImg in images) {
      imgBytes.add(tryDecode(rawImg['base64']));
      atts.add(DisplayAttachment(kind: 'image', mediaType: rawImg['media_type'], title: rawImg['label']));
    }
    for (final raw in attachments) {
      final kind = raw['kind']?.toString() ?? 'file';
      final rawBytes = raw['bytes'] is Uint8List ? raw['bytes'] as Uint8List : null;
      if (kind == 'image') imgBytes.add(rawBytes ?? tryDecode(raw['base64']?.toString()));
      atts.add(DisplayAttachment(
        kind: kind,
        mediaType: raw['media_type']?.toString(),
        title: raw['label']?.toString() ?? 'file',
        sizeBytes: raw['size_bytes'] is num ? (raw['size_bytes'] as num).toInt() : null,
      ));
    }
    return (atts: atts, imgBytes: imgBytes);
  }

  Map<String, List<MobileOptimisticInput>> _markOptimisticFailed(
    Map<String, List<MobileOptimisticInput>> cur,
    String sid,
    String clientId,
    String error,
  ) {
    final list = cur[sid];
    if (list == null || list.isEmpty) return cur;
    var changed = false;
    final next = [
      for (final item in list)
        if (item.clientId == clientId) ...[
          () {
            changed = true;
            return item.withFailure(error);
          }(),
        ] else
          item,
    ];
    if (!changed) return cur;
    return Map<String, List<MobileOptimisticInput>>.of(cur)..[sid] = next;
  }

  void dismissFailedInput(String sessionId, String clientId) {
    _emit(_st.copyWith(optimisticInputs: _dropOptimistic(_st.optimisticInputs, sessionId, clientId)));
  }

  Future<bool> retryFailedInput(String sessionId, String clientId) async {
    final list = _st.optimisticInputs[sessionId];
    if (list == null) return false;
    MobileOptimisticInput? target;
    for (final item in list) {
      if (item.clientId == clientId) {
        target = item;
        break;
      }
    }
    if (target == null) return false;
    _emit(_st.copyWith(optimisticInputs: _dropOptimistic(_st.optimisticInputs, sessionId, clientId)));
    // 重试复用失败记录保存的首次意图 ID（target.requestIntentId）：服务端按 request_id
    // 去重，首次发送若已抵达服务端只会命中同一意图而非再建一条用户消息；同时气泡的
    // clientId 仍与该 ID 同值，保证与服务端回显的 client_id/request_id 对齐调和。
    return sendSessionPrompt(
      sessionId,
      target.text,
      isCompanion: target.isCompanion,
      intentId: target.requestIntentId,
      images: target.rawImages,
      attachments: target.rawAttachments,
    );
  }

  Future<bool> sendSessionPrompt(
    String sessionId,
    String text, {
    bool isCompanion = false,
    String? intentId,
    List<Map<String, String>> images = const [],
    List<Map<String, Object?>> attachments = const [],
  }) async {
    final clean = text.trim();
    if (clean.isEmpty && images.isEmpty && attachments.isEmpty) return false;
    var targetSid = _migratedDraftIds[sessionId] ?? sessionId;
    final view = _st.sessions[targetSid];
    final effectiveMode = (view?.busy ?? false) ? _st.asyncMode : 'steer';
    final isSlash = !isCompanion && clean.startsWith('/');
    // 意图 ID：新提交经传输层同一入口铸安全随机 ID（替代旧 opt-时间戳-顺序号）；失败重试
    // 由 retryFailedInput 传入首次保存的 intentId 复用。clientId 与意图 ID 同值（乐观
    // 气泡身份、图片缓存键、_lastPendingInput 与下发 request_id 共用同一值），使气泡能与
    // 服务端回显的 client_id/request_id 对齐，并让同 ID 重试被服务端去重。
    final passedIntentId = intentId?.trim() ?? '';
    final clientId = passedIntentId.isNotEmpty ? passedIntentId : IrohTransportClient.mintIntentId();
    final addOptimistic = isCompanion || MobileNotifier._willStartUserTurn(clean, attachments, images);

    final decodedOptByAttIndex = <int, Uint8List>{};
    if (addOptimistic) {
      final built = _buildOptAttachments(images, attachments);
      var imgCursor = images.length;
      for (var i = 0; i < attachments.length; i++) {
        if ((attachments[i]['kind']?.toString() ?? 'file') == 'image' && imgCursor < built.imgBytes.length) {
          final b = built.imgBytes[imgCursor++];
          if (b != null) decodedOptByAttIndex[i] = b;
        }
      }
      _cacheOptimisticImages(clientId, built.imgBytes);
      final nowMs = DateTime.now().millisecondsSinceEpoch;
      final nextOpt = Map<String, List<MobileOptimisticInput>>.of(_st.optimisticInputs);
      nextOpt[targetSid] = [
        ...(nextOpt[targetSid] ?? const <MobileOptimisticInput>[]),
        MobileOptimisticInput(
          clientId: clientId,
          intentId: clientId,
          text: clean,
          mode: effectiveMode,
          createdMs: nowMs,
          attachments: built.atts,
          rawAttachments: attachments,
          rawImages: images,
          isCompanion: isCompanion,
        ),
      ];
      final optCatalog = (!isCompanion && !MobileAppState.isLocalDraftId(targetSid))
          ? _catalogWithUpdatedMs(targetSid, nowMs)
          : null;
      _emit(_st.copyWith(optimisticInputs: nextOpt, catalog: optCatalog));
    }

    if (MobileAppState.isLocalDraftId(targetSid)) {
      final resolvedSid = await _bindLocalDraftToServer(targetSid);
      if (_disposed) return false;
      if (resolvedSid == null || resolvedSid.isEmpty) {
        if (addOptimistic) {
          _emit(_st.copyWith(
            optimisticInputs: _markOptimisticFailed(_st.optimisticInputs, targetSid, clientId, '未连接到工作站，点击重试'),
          ));
          showToast('发送失败：请检查与 PC 连接，可点击气泡重试');
          return true;
        }
        showToast('发送失败：请检查与 PC 连接');
        return false;
      }
      targetSid = resolvedSid;
    }

    _freshCreatedSessions.remove(targetSid);
    final wireImages = <Map<String, String>>[...images];
    final wireAtts = <Map<String, Object?>>[];
    try {
      final pendingUploads = <({int attIndex, String sha, Uint8List? bytes, File? file})>[];
      for (var attIdx = 0; attIdx < attachments.length; attIdx++) {
        final raw = attachments[attIdx];
        final kind = raw['kind']?.toString() ?? 'file';
        final label = raw['label']?.toString() ?? 'file';
        final mime = raw['media_type']?.toString();
        final b64 = raw['base64']?.toString();
        final rawBytes = raw['bytes'] is Uint8List ? raw['bytes'] as Uint8List : decodedOptByAttIndex[attIdx];
        final inlineText = raw['text']?.toString();
        final localPath = raw['local_path']?.toString();
        final sizeBytes = raw['size_bytes'];
        String? sha;
        Uint8List? uploadBytes = rawBytes;
        File? uploadFile;
        if (uploadBytes == null && b64 != null && b64.isNotEmpty) uploadBytes = base64Decode(b64);
        if (uploadBytes != null && uploadBytes.isNotEmpty) {
          final bytesForHash = uploadBytes;
          sha = bytesForHash.length > 16384
              ? await Isolate.run(() => crypto.sha256.convert(bytesForHash).toString())
              : crypto.sha256.convert(bytesForHash).toString();
        } else if ((inlineText == null || inlineText.isEmpty) && localPath != null && localPath.isNotEmpty) {
          final f = File(localPath);
          if (await f.exists()) {
            sha = (await crypto.sha256.bind(f.openRead()).first).toString();
            uploadFile = f;
          }
        }
        if (sha != null) pendingUploads.add((attIndex: wireAtts.length, sha: sha, bytes: uploadBytes, file: uploadFile));
        wireAtts.add({
          'label': label,
          'kind': kind,
          if (mime != null && mime.isNotEmpty) 'media_type': mime,
          'blob_sha256': ?sha,
          if (inlineText != null && inlineText.isNotEmpty) 'text': inlineText,
          'size_bytes': ?sizeBytes,
        });
      }
      if (pendingUploads.isNotEmpty) {
        if (!_disposed) _emit(_st.copyWith(uploadProgress: '上传附件 0/${pendingUploads.length}…'));
        final offsets = await client.checkBlobOffsets([for (final u in pendingUploads) u.sha]);
        var doneCount = 0;
        for (final u in pendingUploads) {
          final offset = offsets[u.sha];
          if (offset != null) {
            if (u.bytes != null) {
              await client.uploadBlobChunked(u.sha, u.bytes!, startOffset: offset);
            } else if (u.file != null) {
              await client.uploadBlobFileChunked(u.sha, u.file!, startOffset: offset);
            }
          }
          doneCount++;
          if (!_disposed) _emit(_st.copyWith(uploadProgress: '上传附件 $doneCount/${pendingUploads.length}…'));
        }
        if (!_disposed) _emit(_st.copyWith(clearUploadProgress: true));
      }
      if (addOptimistic) {
        _lastPendingInput[targetSid] = (clientId: clientId, text: clean, atts: attachments);
      }
      final latestView = _st.sessions[targetSid];
      final effectiveEffort = isCompanion ? null : (latestView?.effort ?? _st.selectedEffort);
      final cmd = isSlash
          ? <String, Object?>{'type': 'slash', 'input': clean, 'images': wireImages, if (wireAtts.isNotEmpty) 'attachments': wireAtts, 'mode': effectiveMode, 'effort': effectiveEffort}
          : <String, Object?>{'type': 'submit', 'text': clean, 'images': wireImages, if (wireAtts.isNotEmpty) 'attachments': wireAtts, 'mode': effectiveMode, 'effort': effectiveEffort};
      final res = await client.dispatchCommand(targetSid, cmd, requestId: clientId, entrypoint: isCompanion ? 'mobile_muse' : 'mobile_chat');
      if (!_disposed) {
        final reply = res['reply'];
        if (reply is Map && reply['type'] == 'data') {
          if (addOptimistic) {
            _emit(_st.copyWith(optimisticInputs: _dropOptimistic(_st.optimisticInputs, targetSid, clientId)));
          }
          final data = reply['data'];
          if (data != null && (data is! Map || data['recalled'] != true)) {
            _emit(_st.copyWith(commandDataEvent: (seq: ++_uiEventSeq, title: clean.split(RegExp(r'\s+')).first, data: data)));
          }
        }
        if (!isCompanion) _emit(_st.copyWith(catalog: _catalogWithUpdatedMs(targetSid, DateTime.now().millisecondsSinceEpoch)));
      }
      return true;
    } catch (e) {
      if (!_disposed) {
        if (addOptimistic) {
          _emit(_st.copyWith(
            clearUploadProgress: true,
            optimisticInputs: _markOptimisticFailed(_st.optimisticInputs, targetSid, clientId, '$e'),
          ));
          showToast('发送失败，可点击气泡重试');
          return true;
        }
        _emit(_st.copyWith(clearUploadProgress: true));
        showToast('发送失败：$e');
      }
      return false;
    }
  }

  /// 取消命令：传输层跟踪到该会话当前运行 ID 时发 `cancel_run`（与 submit 等结构命令
  /// 完全相同的编码形态——类型字段旁平铺载荷，仅把类型名换成 `cancel_run`、载荷即
  /// `expected_run_id`，服务端据此校验目标运行是否仍为当前运行）；取不到运行 ID 时
  /// 保持旧 `{'type': 'cancel'}` 语义不变。切勿给 `cancel` 塞 `expected_run_id` 键
  /// （服务端 deny_unknown_fields 会拒）。
  Map<String, Object?> _cancelCommandFor(String sessionId) {
    final runId = client.currentRunIdFor(sessionId)?.trim() ?? '';
    if (runId.isEmpty) return const {'type': 'cancel'};
    return {'type': 'cancel_run', 'expected_run_id': runId};
  }

  Future<void> stopSessionRun(String sessionId) async {
    try {
      final res = await client.dispatchCommand(sessionId, _cancelCommandFor(sessionId));
      if (_disposed) return;
      final reply = res['reply'];
      final data = (reply is Map && reply['data'] is Map) ? (reply['data'] as Map) : null;
      if (data != null && data['stale_run'] == true) {
        // cancel_run 的目标运行已不是当前运行：服务端未中断任何运行（新运行仍在执行），
        // 不清待恢复草稿与乐观气泡，仅提示用户重新操作；跟踪 ID 按回复校正
        // （current_run_id 非空则换上它，否则作废回退旧 cancel），防重复踩同一陈旧 ID。
        client.rememberRunId(sessionId, data['current_run_id']?.toString());
        showToast('运行已切换，未中断当前运行');
        return;
      }
      final pending = _lastPendingInput.remove(sessionId);
      final nextOpt = _st.optimisticInputs.containsKey(sessionId)
          ? (Map<String, List<MobileOptimisticInput>>.of(_st.optimisticInputs)..remove(sessionId))
          : null;
      final restored = data != null ? data['restored_draft']?.toString() : null;
      final draftText = (restored != null && restored.trim().isNotEmpty)
          ? (pending?.text ?? restored.trim())
          : '';
      _emit(_st.copyWith(
        optimisticInputs: nextOpt,
        draftRestoreEvent: draftText.isNotEmpty
            ? (seq: ++_uiEventSeq, sessionId: sessionId, text: draftText, attachments: pending?.atts ?? const [])
            : null,
      ));
    } catch (e) {
      if (!_disposed) showToast('中断失败：$e');
    }
  }

  Future<void> yieldActiveTool(String sessionId) =>
      _sendDockCmd(sessionId, const {'type': 'yield_active_tool'}, toast: '已将运行中命令平稳转入后台', errPrefix: '转入后台失败');

  Future<void> answerQuestion(String sessionId, String batchId, String questionId, List<String> answers, {bool custom = false}) =>
      _sendDockCmd(sessionId, {'type': 'answer', 'batch': batchId, 'question': questionId, 'text': answers.join(', '), 'custom': custom}, errPrefix: '提交回答失败');

  Future<void> skipQuestion(String sessionId, String batchId) =>
      _sendDockCmd(sessionId, {'type': 'skip_question', 'batch': batchId, 'reason': '用户跳过'}, errPrefix: '跳过提问失败');

  Future<void> promotePending(String sessionId, String pendingId) =>
      _sendDockCmd(sessionId, {'type': 'promote_pending_input', 'id': pendingId}, errPrefix: '插队发送失败');

  Future<void> recallPending(String sessionId, String pendingId, {String? requestId}) async {
    try {
      final res = await client.dispatchCommand(sessionId, {'type': 'recall_pending_input', 'id': pendingId});
      if (_disposed) return;
      final nextOpt = (requestId != null && requestId.isNotEmpty)
          ? _dropOptimistic(_st.optimisticInputs, sessionId, requestId)
          : null;
      final reply = res['reply'];
      final data = reply is Map ? reply['data'] : null;
      if (data is Map && data['recalled'] == true) {
        final recalledText = data['text']?.toString().trim() ?? '';
        final cached = _lastPendingInput[sessionId];
        final atts = (requestId != null && cached != null && cached.clientId == requestId)
            ? cached.atts
            : const <Map<String, Object?>>[];
        _emit(_st.copyWith(
          optimisticInputs: nextOpt,
          draftRestoreEvent: (recalledText.isNotEmpty || atts.isNotEmpty)
              ? (seq: ++_uiEventSeq, sessionId: sessionId, text: recalledText, attachments: atts)
              : null,
        ));
      } else if (nextOpt != null) {
        _emit(_st.copyWith(optimisticInputs: nextOpt));
      }
    } catch (e) {
      if (!_disposed) showToast('撤回失败：$e');
    }
  }

  Uint8List? cachedAttachmentBytesSync(DisplayAttachment att, {String? clientId, int imageIndex = 0}) {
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

  Future<Uint8List?> loadAttachmentBytes(String sessionId, DisplayAttachment att) {
    final art = att.artifact;
    if (art == null || !_st.isPaired) return Future.value(null);
    return _attachmentCache.loadSingleFlight(att, () async {
      try {
        final bytes = await client.readArtifact(sessionId, art);
        return bytes.isNotEmpty && !_disposed ? bytes : null;
      } catch (_) {
        return null;
      }
    });
  }

  static final RegExp _dailyFolderWsRe = RegExp(r'^(?:[a-zA-Z]:)?[/\\].*[/\\]ziagent[/\\]\d{4}-\d{2}-\d{2}$', caseSensitive: false);

  String? _activeSessionWorkspace() {
    final sid = _st.activeSessionId;
    if (sid == null) return null;
    for (final s in _st.catalog.open) {
      if (s.sessionId == sid && s.workspace.trim().isNotEmpty) {
        final ws = s.workspace.trim();
        return _dailyFolderWsRe.hasMatch(ws) ? null : ws;
      }
    }
    return null;
  }

  Future<void> _acceptOpenedSession({
    required SessionSummary summary,
    SessionStateView? view,
    String? prevSid,
    bool closeDrawer = true,
    bool isFresh = false,
    int? knownUpdatedMs,
  }) async {
    final sid = summary.sessionId, hid = _activeHostId;
    final nextLast = Map<String, String>.of(_st.hostLastSessions);
    if (hid != null) {
      nextLast[hid] = sid;
      unawaited(hostCache.saveHostMeta(hid, lastActiveSessionId: sid));
    }
    final nextOpen = _st.catalog.open.any((s) => s.sessionId == sid) ? _st.catalog.open : [summary, ..._st.catalog.open];
    final existingMs = _st.catalog.openUpdatedMs[sid] ?? 0;
    final resolvedMs = (view != null && view.lastRequestMs > 0)
        ? view.lastRequestMs
        : ((knownUpdatedMs != null && knownUpdatedMs > 0)
            ? knownUpdatedMs
            : (existingMs > 0 ? existingMs : (isFresh ? DateTime.now().millisecondsSinceEpoch : 0)));
    final nextOpenUpdatedMs = Map<String, int>.of(_st.catalog.openUpdatedMs);
    if (resolvedMs > 0) nextOpenUpdatedMs[sid] = resolvedMs;
    final nextCat = SessionCatalog(workspace: _st.catalog.workspace, open: nextOpen, saved: _st.catalog.saved, openUpdatedMs: nextOpenUpdatedMs);
    if (view == null) {
      _emit(_st.copyWith(catalog: nextCat));
      await selectSession(sid, closeDrawer: closeDrawer);
      if (isFresh) _freshCreatedSessions.add(sid);
      return;
    }
    if (isFresh) _freshCreatedSessions.add(sid);
    final map = _upsertAndPruneSessions(_st.sessions, sid, view, nextActiveId: sid);
    final nextOpt = _reconcileOptimistic(_st.optimisticInputs, sid, view);
    _emit(_st.copyWith(
      activeSessionId: sid,
      drawerOpen: closeDrawer ? false : _st.drawerOpen,
      hostLastSessions: nextLast,
      catalog: nextCat,
      sessions: map,
      optimisticInputs: nextOpt,
    ));
    if (hid != null) {
      unawaited(hostCache.saveSession(hid, view));
      unawaited(hostCache.saveHostMeta(hid, catalog: nextCat));
    }
    if (prevSid != null && prevSid != sid) unawaited(_disposeUnusedNewSessionIfLeaving(prevSid, stayingOnSid: sid));
    unawaited(client.subscribePushOnly(sid, knownRev: view.eventRevision).catchError((_) {}));
  }

  Future<String?> _bindLocalDraftToServer(String localId) async {
    final already = _migratedDraftIds[localId];
    if (already != null && already.isNotEmpty) return already;
    final inflight = _inFlightDraftBinds[localId];
    if (inflight != null) return inflight;

    final future = () async {
      SessionSummary? draftSummary;
      for (final s in _st.catalog.open) {
        if (s.sessionId == localId) {
          draftSummary = s;
          break;
        }
      }
      final draftView = _st.sessions[localId];
      final rawWs = draftSummary?.workspace.trim() ?? '';
      final effectiveWs = rawWs.isNotEmpty ? rawWs : null;
      try {
        final opened = await client.openSessionWithView(workspace: effectiveWs, formFactor: _st.formFactor);
        if (_disposed) return null;
        final realSid = opened.summary.sessionId;
        var resolvedView = opened.view ?? SessionStateView(sessionId: realSid, model: opened.summary.model);
        if (draftView != null) {
          final desiredModel = draftView.modelReference ?? draftView.model;
          if (desiredModel.isNotEmpty && desiredModel != (resolvedView.modelReference ?? resolvedView.model)) {
            resolvedView = resolvedView.applyDelta({'model': draftView.model, 'model_reference': desiredModel});
            unawaited(client.dispatchCommand(realSid, {'type': 'model', 'name': desiredModel}).catchError((_) => <Object?, Object?>{}));
          }
          if (draftView.effort != null && draftView.effort != resolvedView.effort) {
            resolvedView = resolvedView.applyDelta({'effort': draftView.effort});
            unawaited(client.dispatchCommand(realSid, {'type': 'effort', 'value': draftView.effort!}).catchError((_) => <Object?, Object?>{}));
          }
          if (draftView.outputStyle != 'standard' && draftView.outputStyle != resolvedView.outputStyle) {
            resolvedView = resolvedView.applyDelta({'output_style': draftView.outputStyle});
            unawaited(client.dispatchCommand(realSid, {'type': 'set_output_style', 'style': draftView.outputStyle}).catchError((_) => <Object?, Object?>{}));
          }
          if (draftView.sessionTitle.trim().isNotEmpty && draftView.sessionTitle.trim() != resolvedView.sessionTitle) {
            final t = draftView.sessionTitle.trim();
            resolvedView = resolvedView.applyDelta({'session_title': t});
            unawaited(client.dispatchCommand(realSid, {'type': 'rename_session', 'title': t}).catchError((_) => <Object?, Object?>{}));
          }
          for (final m in draftView.modes) {
            if (!resolvedView.modes.contains(m)) {
              unawaited(client.dispatchCommand(realSid, {'type': 'mode', 'mode': m.toLowerCase(), 'enabled': true}).catchError((_) => <Object?, Object?>{}));
            }
          }
        }
        _migratedDraftIds[localId] = realSid;
        final hid = _activeHostId;
        final replacedOpen = <SessionSummary>[];
        var replaced = false;
        for (final s in _st.catalog.open) {
          if (s.sessionId == localId) {
            replacedOpen.add(opened.summary);
            replaced = true;
          } else if (s.sessionId != realSid) {
            replacedOpen.add(s);
          }
        }
        if (!replaced) replacedOpen.insert(0, opened.summary);

        final nextUpdated = Map<String, int>.of(_st.catalog.openUpdatedMs);
        final prevDraftMs = nextUpdated.remove(localId);
        final resolvedMs = resolvedView.lastRequestMs > 0
            ? resolvedView.lastRequestMs
            : (prevDraftMs ?? DateTime.now().millisecondsSinceEpoch);
        nextUpdated[realSid] = resolvedMs;
        final nextCat = SessionCatalog(workspace: _st.catalog.workspace, open: replacedOpen, saved: _st.catalog.saved, openUpdatedMs: nextUpdated);

        final nextSessions = _upsertAndPruneSessions(_st.sessions, realSid, resolvedView, nextActiveId: _st.activeSessionId == localId ? realSid : null)
          ..remove(localId);

        final movedOpt = _st.optimisticInputs[localId];
        Map<String, List<MobileOptimisticInput>>? nextOpt;
        if (movedOpt != null) {
          nextOpt = Map<String, List<MobileOptimisticInput>>.of(_st.optimisticInputs)..remove(localId);
          nextOpt[realSid] = [...(nextOpt[realSid] ?? const <MobileOptimisticInput>[]), ...movedOpt];
          nextOpt = _reconcileOptimistic(nextOpt, realSid, resolvedView);
        }

        final wasActive = _st.activeSessionId == localId;
        final nextLast = Map<String, String>.of(_st.hostLastSessions);
        if (wasActive && hid != null) {
          nextLast[hid] = realSid;
          unawaited(hostCache.saveHostMeta(hid, lastActiveSessionId: realSid));
        }

        _emit(_st.copyWith(
          activeSessionId: wasActive ? realSid : null,
          hostLastSessions: nextLast,
          catalog: nextCat,
          sessions: nextSessions,
          optimisticInputs: nextOpt,
          sessionMigratedEvent: (seq: ++_uiEventSeq, fromId: localId, toId: realSid),
        ));
        if (hid != null) {
          unawaited(hostCache.saveSession(hid, resolvedView));
          unawaited(hostCache.saveHostMeta(hid, catalog: nextCat));
        }
        unawaited(client.subscribePushOnly(realSid, knownRev: resolvedView.eventRevision).catchError((_) {}));
        return realSid;
      } catch (_) {
        return null;
      } finally {
        _inFlightDraftBinds.remove(localId);
      }
    }();
    _inFlightDraftBinds[localId] = future;
    return future;
  }

  Future<String> createNewSession({String? workspace}) async {
    final prevSid = _st.activeSessionId, cleanWs = workspace?.trim();
    final effectiveWs = (cleanWs != null && cleanWs.isNotEmpty) ? cleanWs : _activeSessionWorkspace();
    final localId = '${MobileAppState.localNewPrefix}${++_localDraftSeq}';
    final nowMs = DateTime.now().millisecondsSinceEpoch;
    final defaultModel = _st.modelAdmin.defaultModel;
    final summary = SessionSummary(
      sessionId: localId,
      name: localId,
      title: '新会话',
      workspace: effectiveWs ?? '',
      model: defaultModel,
      effort: _st.selectedEffort,
    );
    final view = SessionStateView(
      sessionId: localId,
      model: defaultModel,
      modelReference: defaultModel.isNotEmpty ? defaultModel : null,
      effort: _st.selectedEffort,
      lastRequestMs: nowMs,
    );
    final nextCat = SessionCatalog(
      workspace: _st.catalog.workspace,
      open: [summary, ..._st.catalog.open],
      saved: _st.catalog.saved,
      openUpdatedMs: {..._st.catalog.openUpdatedMs, localId: nowMs},
    );
    final nextSessions = _upsertAndPruneSessions(_st.sessions, localId, view, nextActiveId: localId);
    _emit(_st.copyWith(
      drawerOpen: false,
      activeSessionId: localId,
      catalog: nextCat,
      sessions: nextSessions,
    ));
    if (prevSid != null && prevSid != localId) {
      unawaited(_disposeUnusedNewSessionIfLeaving(prevSid, stayingOnSid: localId));
    }
    return localId;
  }

  Future<void> openSavedSession(SavedSessionEntry entry, {bool closeDrawer = true}) async {
    // 已知 ID 可走订阅唤醒，先读本地；仅老目录无 ID 时才按路径打开。
    if (entry.sessionId?.isNotEmpty == true) {
      await selectSession(entry.sessionId!, closeDrawer: closeDrawer);
      return;
    }
    final prevSid = _st.activeSessionId, host = _activeHostId;
    final gen = ++_selectSessionGen;
    _emit(_st.copyWith(drawerOpen: closeDrawer ? false : _st.drawerOpen, creatingSession: true));
    try {
      final opened = await client.openSessionWithView(
        workspace: entry.workspace.isNotEmpty ? entry.workspace : null,
        resume: entry.sessionDir.isNotEmpty ? null : entry.name,
        sessionDir: entry.sessionDir.isNotEmpty ? entry.sessionDir : null,
        formFactor: _st.formFactor,
      ).timeout(const Duration(seconds: 12));
      if (_disposed || host != _activeHostId || gen != _selectSessionGen) return;
      await _acceptOpenedSession(summary: opened.summary, view: opened.view, prevSid: prevSid, closeDrawer: closeDrawer, knownUpdatedMs: entry.updatedMs);
    } catch (e) {
      if (!_disposed) showToast('打开历史会话失败：$e');
    } finally {
      if (!_disposed) _emit(_st.copyWith(creatingSession: false));
    }
  }

  Future<void> closeSession(String sessionId) async {
    final hid = _activeHostId;
    if (MobileAppState.isLocalDraftId(sessionId)) {
      await _pruneLocalSessionState(hid: hid, sessionId: sessionId, keepSaved: true, persistActiveSwitch: true, refreshCatalog: false);
      return;
    }
    try {
      await client.closeSession(sessionId);
      await client.unsubscribeSession(sessionId);
    } catch (e) {
      if (!_disposed) showToast('关闭会话失败：$e');
      return;
    }
    if (_disposed) return;
    await _pruneLocalSessionState(hid: hid, sessionId: sessionId, keepSaved: true, persistActiveSwitch: true, refreshCatalog: false);
    if (!_disposed) showToast('已关闭会话');
  }
}
