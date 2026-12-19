part of 'workbench_state.dart';

/// 从 `blob:<sha256>.<ext>` 引用解析小写 SHA-256（历史用户图片以 Url 形式持久化时用）。
String? ziBlobUriSha256(String uri) {
  final trimmed = uri.trim();
  if (!trimmed.startsWith('blob:')) return null;
  final rest = trimmed.substring(5);
  final dot = rest.indexOf('.');
  final sha = (dot >= 0 ? rest.substring(0, dot) : rest).trim().toLowerCase();
  if (sha.length != 64) return null;
  for (final c in sha.codeUnits) {
    final ok = (c >= 0x30 && c <= 0x39) || (c >= 0x61 && c <= 0x66);
    if (!ok) return null;
  }
  return sha;
}

/// Bot/群聊、网关/移动配对、右侧预览文件操作、用量单价与定时任务 RPC 混入。
mixin _WorkbenchOps on Notifier<WorkbenchState>, _WorkbenchSplitPanes {
  @override
  ZiIpcClient? get _client;
  @override
  void showToast(String message, {bool isError = false});
  Future<T?> _withClient<T>(Future<T> Function(ZiIpcClient c) fn, {String? errPrefix, bool toastOffline = false});
  @override
  Future<bool> _subscribeAndStoreGroup(String groupId);
  @override
  Future<String?> _openAndRegisterBotSession(BotSummaryView bot, {bool newTopic = false, String? topic, bool activate = false});
  Future<void> _disposeUnusedNewSessionIfLeaving(String? leavingSid, {String? stayingOnSid});
  ZiAttachmentBytesCache get _attachmentCache;
  ZiAttachmentBytesCache get _thumbCache;
  String _stagePreviewImageBytes(Uint8List bytes, String title);
  Uint8List? cachedAttachmentBytesSync(DisplayAttachment att, {String? clientId, int imageIndex = 0});

  final Set<String> _pendingQrPlatforms = <String>{};
  int? _lastSchedStartMs, _lastSchedEndMs;
  String? _lastSchedProject, _lastSchedStatus;
  int _previewTabSeq = 0;

  /// Latest client-area logical bounds per preview tab id, reported by
  /// preview panes after each frame; included in preview acks so the
  /// daemon can crop screenshots to a tab.
  final Map<String, ({double x, double y, double width, double height})> _previewTabBounds = {};

  void reportPreviewBounds(String tabId, double x, double y, double width, double height) {
    if (tabId.isEmpty || width <= 0 || height <= 0) return;
    final prev = _previewTabBounds[tabId];
    if (prev != null && (prev.x - x).abs() < 0.5 && (prev.y - y).abs() < 0.5 && (prev.width - width).abs() < 0.5 && (prev.height - height).abs() < 0.5) return;
    _previewTabBounds[tabId] = (x: x, y: y, width: width, height: height);
  }

  @override
  String _nextPreviewTabId() {
    // 恢复持久化预览后 _previewTabSeq 仍是 0；不校准会重复生成 ptab_1，
    // 使按 id 匹配的激活/关闭/截图裁剪命中错误标签。
    var maxSeq = _previewTabSeq;
    final re = RegExp(r'^ptab_(\d+)$');
    for (final preview in state.previews.values) {
      for (final tab in preview.tabs) {
        final m = re.firstMatch(tab.id);
        final n = m == null ? null : int.tryParse(m.group(1)!);
        if (n != null && n > maxSeq) maxSeq = n;
      }
    }
    _previewTabSeq = maxSeq;
    return 'ptab_${++_previewTabSeq}';
  }
  Future<void> refreshBotSettings() => _withClient((c) async {
        final settings = await c.getBotSettings();
        state = state.copyWith(botSettings: settings);
      });

  Future<bool> updateBotSettings({String? defaultWorkspace, int? defaultGroupRoundLimit, bool? isolateGroupWorktrees}) async =>
      (await _withClient((c) async {
        final saved = await c.updateBotSettings(
          defaultWorkspace: defaultWorkspace,
          defaultGroupRoundLimit: defaultGroupRoundLimit,
          isolateGroupWorktrees: isolateGroupWorktrees,
        );
        state = state.copyWith(botSettings: saved);
        await refreshBots();
        showToast('已更新 Bot 默认配置');
        return true;
      }, errPrefix: '保存 Bot 全局配置失败', toastOffline: true)) ??
      false;

  Future<void> refreshGroups() async {
    final list = await _withClient((c) => c.listGroups());
    if (list != null) state = state.copyWith(groups: list);
  }

  Future<void> openGroup(String groupId) async {
    final prevSid = (!state.split.hasAnyExtra && state.activeGroupId == null) ? state.activeSessionId : null;
    if (state.split.hasAnyExtra) {
      final sp = state.split, target = sp.focused;
      state = state.copyWith(
        activeGroupId: groupId,
        settingsOpen: false,
        split: sp.withTabs(target, sp.tabsFor(target).upsertAndActivate(SplitPaneContent.group(groupId))),
      );
    } else {
      state = state.copyWith(activeGroupId: groupId, settingsOpen: false);
    }
    _scheduleTabsPersist();
    if (prevSid != null) unawaited(_disposeUnusedNewSessionIfLeaving(prevSid));
    await _subscribeAndStoreGroup(groupId);
  }

  void closeGroupView() {
    final gid = state.activeGroupId;
    state = state.copyWith(clearActiveGroup: true);
    _scheduleTabsPersist();
    if (gid != null) unawaited(_client?.unsubscribeGroup(gid));
  }

  void openGroupModal({String? editGroupId, BotRefView? preselectBot}) {
    state = state.copyWith(
      groupModalOpen: true,
      groupModalEditId: editGroupId,
      clearGroupModalEditId: editGroupId == null,
      groupModalPreselectBot: preselectBot,
      clearGroupModalPreselectBot: preselectBot == null,
    );
    unawaited(refreshBots());
  }

  void closeGroupModal() => state = state.copyWith(groupModalOpen: false, clearGroupModalEditId: true, clearGroupModalPreselectBot: true);

  Future<bool> _submitGroupForm(Future<GroupViewState> Function(ZiIpcClient c) call, String errPrefix, String toast, {bool activateAndSubscribe = false}) async =>
      (await _withClient((c) async {
        final view = await call(c);
        final gid = view.group.id;
        if (activateAndSubscribe) await c.subscribeGroup(gid);
        await refreshGroups();
        state = state.copyWith(
          activeGroupId: activateAndSubscribe ? gid : state.activeGroupId,
          groupViews: WorkbenchNotifier._mapWith(state.groupViews, gid, view),
          groupModalOpen: false,
          clearGroupModalEditId: true,
          clearGroupModalPreselectBot: activateAndSubscribe,
          settingsOpen: activateAndSubscribe ? false : state.settingsOpen,
        );
        showToast(toast.replaceFirst('{name}', view.group.name));
        return true;
      }, errPrefix: errPrefix, toastOffline: activateAndSubscribe)) ??
      false;

  Future<bool> createGroup({required String name, required List<BotRefView> members, required BotRefView coordinator, int? autoRoundLimit}) =>
      _submitGroupForm((c) => c.createGroup(name: name, members: members, coordinator: coordinator, autoRoundLimit: autoRoundLimit), '创建群聊失败', '已创建群聊「{name}」', activateAndSubscribe: true);

  Future<bool> updateGroup({required String groupId, String? name, List<BotRefView>? members, BotRefView? coordinator, int? autoRoundLimit}) =>
      _submitGroupForm((c) => c.updateGroup(groupId: groupId, name: name, members: members, coordinator: coordinator, autoRoundLimit: autoRoundLimit), '更新群聊失败', '已更新群聊成员与设置');

  Future<void> deleteGroup(String groupId) => _withClient((c) async {
        await c.deleteGroup(groupId);
        state = state.copyWith(
          groups: state.groups.where((g) => g.group.id != groupId).toList(),
          groupViews: WorkbenchNotifier._mapWithout(state.groupViews, groupId),
          clearActiveGroup: state.activeGroupId == groupId,
          split: _pruneSplitForRemoved(state.split, groupId: groupId),
        );
        _scheduleTabsPersist();
        showToast('已删除群聊');
      }, errPrefix: '删除群聊失败');

  Future<bool> _runGroupAction(String groupId, Future<GroupViewState> Function(ZiIpcClient c) call, String errorPrefix, {String? toast}) async =>
      (await _withClient((c) async {
        final view = await call(c);
        state = state.copyWith(groupViews: WorkbenchNotifier._mapWith(state.groupViews, groupId, view));
        if (toast != null) showToast(toast);
        return true;
      }, errPrefix: errorPrefix, toastOffline: true)) ??
      false;

  Future<bool> sendGroupMessage(String groupId, String text, {List<BotRefView> mentions = const [], String? replyToId}) =>
      _runGroupAction(groupId, (c) => c.sendGroupMessage(groupId: groupId, text: text, mentions: mentions, replyToId: replyToId), '发送群消息失败');

  Future<void> setGroupPaused(String groupId, bool paused) =>
      _runGroupAction(groupId, (c) => c.setGroupPaused(groupId, paused), '切换群暂停状态失败', toast: paused ? '已暂停群自动对话' : '已恢复群自动对话');

  Future<void> continueGroupRounds(String groupId, {int? newLimit}) =>
      _runGroupAction(groupId, (c) => c.continueGroupRounds(groupId, newLimit: newLimit), '继续群聊回合失败');

  Future<void> stopGroupMember(String groupId, String botKey) =>
      _runGroupAction(groupId, (c) => c.stopGroupMember(groupId, botKey), '停止成员失败');

  Future<void> clearGroupHistory(String groupId) =>
      _runGroupAction(groupId, (c) => c.clearGroupHistory(groupId), '清空群聊失败', toast: '已开启新话题');

  Future<void> relayGroupMessage({required String fromGroupId, required String toGroupId, required String text}) => _withClient((c) async {
        final res = await c.relayGroupMessage(fromGroupId: fromGroupId, toGroupId: toGroupId, text: text);
        showToast('已同步至群聊「${res['target_group_name'] ?? toGroupId}」');
      }, errPrefix: '跨群转发失败');

  Future<void> openBotSession(BotSummaryView bot, {bool newTopic = false, String? topic}) =>
      _openAndRegisterBotSession(bot, newTopic: newTopic, topic: topic, activate: true);

  Future<void> refreshBotSessions(BotSummaryView bot, {bool includeArchived = true}) async {
    final c = _client;
    if (c == null) return;
    try {
      final list = await c.listBotSessions(scope: bot.scope, name: bot.name, includeArchived: includeArchived);
      state = state.copyWith(
        botSessions: WorkbenchNotifier._mapWith(state.botSessions, bot.key, list),
      );
    } catch (e) {
      DesktopLogger.warn('bot', 'listBotSessions(${bot.key}) failed: $e');
    }
  }

  Future<void> renameBotSession(BotSummaryView bot, String topic, String title) => _withClient((c) async {
        final list = await c.renameBotSession(scope: bot.scope, name: bot.name, topic: topic, title: title);
        state = state.copyWith(botSessions: WorkbenchNotifier._mapWith(state.botSessions, bot.key, list));
        await refreshBots();
      }, errPrefix: '重命名 Bot 会话失败');

  Future<void> archiveBotSession(BotSummaryView bot, String topic, bool archived) => _withClient((c) async {
        final list = await c.archiveBotSession(scope: bot.scope, name: bot.name, topic: topic, archived: archived);
        state = state.copyWith(botSessions: WorkbenchNotifier._mapWith(state.botSessions, bot.key, list));
        await refreshBots();
        showToast(archived ? '已收纳 Bot 会话' : '已从收纳恢复 Bot 会话');
      }, errPrefix: archived ? '收纳 Bot 会话失败' : '恢复 Bot 会话失败');

  Future<void> deleteBotSession(BotSummaryView bot, String topic) => _withClient((c) async {
        final ok = await c.deleteBotSession(scope: bot.scope, name: bot.name, topic: topic);
        if (ok) {
          final cur = state.botSessions[bot.key] ?? const [];
          state = state.copyWith(
            botSessions: WorkbenchNotifier._mapWith(state.botSessions, bot.key, cur.where((s) => s.topic != topic).toList()),
          );
          await refreshBots();
          showToast('已删除 Bot 会话记录');
        }
      }, errPrefix: '删除 Bot 会话失败');

  Future<void> openBotTopicInNewWindow(BotSummaryView bot, String topic) async {
    if (!await ZiWindowBridge.spawnNewWindow(['--new-window', '--open-bot=${bot.key}', '--bot-topic=$topic'])) {
      showToast('无法在新窗口中打开 Bot 话题');
    }
  }

  Future<void> refreshBots() async {
    final c = _client;
    if (c == null) return;
    try {
      final remote = await c.listBots();
      state = state.copyWith(bots: remote);
    } catch (e) {
      DesktopLogger.warn('bot', 'listBots failed: $e');
    }
  }

  static String? _optTrim(String? v) {
    final t = (v ?? '').trim();
    return t.isEmpty ? null : t;
  }

  Future<bool> saveBot({
    required String name, required String scope, required String profile,
    String? displayName, String? tagline, BotAvatarSpec? avatar, String? rolePrompt,
    String? model, String? effort, int? contextLimit, int? maxOutputTokens,
    List<String> skills = const [], bool canDelegate = false,
    String? defaultWorkspace, List<String> starterPrompts = const [],
    String? outputStyle, List<String> pinnedConstraints = const [],
    bool? verifyGate, int? compactionSummaryPercent, int? compactionKeepPercent,
  }) async {
    final cleanName = name.trim();
    if (!RegExp(r'^[a-zA-Z0-9_-]+$').hasMatch(cleanName)) {
      showToast('Bot 标识仅支持字母、数字、- 和 _');
      return false;
    }
    final cleanWs = _optTrim(defaultWorkspace);
    final payload = BotSummaryView(
      name: cleanName,
      scope: scope == 'project' ? 'project' : 'global',
      profile: profile.trim().isEmpty ? 'general' : profile.trim(),
      displayName: _optTrim(displayName),
      tagline: _optTrim(tagline),
      avatar: avatar ?? BotAvatarSpec.forName(cleanName),
      rolePrompt: _optTrim(rolePrompt),
      model: _optTrim(model),
      effort: _optTrim(effort),
      contextLimit: contextLimit,
      maxOutputTokens: maxOutputTokens,
      skills: [for (final s in skills) if (s.trim().isNotEmpty) s.trim()],
      canDelegate: canDelegate,
      defaultWorkspace: cleanWs,
      effectiveWorkspace: cleanWs ?? (state.botSettings?.effectiveDefaultWorkspace ?? ''),
      starterPrompts: [for (final p in starterPrompts) if (p.trim().isNotEmpty) p.trim()],
      outputStyle: _optTrim(outputStyle),
      pinnedConstraints: [for (final c in pinnedConstraints) if (c.trim().isNotEmpty) c.trim()],
      verifyGate: verifyGate,
      compactionSummaryPercent: compactionSummaryPercent,
      compactionKeepPercent: compactionKeepPercent,
    );
    return (await _withClient((c) async {
          final saved = await c.upsertBot(payload);
          state = state.copyWith(bots: [for (final b in state.bots) if (b.key != saved.key) b, saved]);
          showToast('已注册保存 Bot「${saved.label}」');
          return true;
        }, errPrefix: '保存 Bot 失败', toastOffline: true)) ??
        false;
  }

  Future<void> deleteBot(String scope, String name) => _withClient((c) async {
        await c.deleteBot(scope: scope, name: name);
        final key = '$scope:$name';
        state = state.copyWith(
          bots: state.bots.where((b) => b.key != key).toList(),
          botSessions: WorkbenchNotifier._mapWithout(state.botSessions, key),
        );
        showToast('已删除 Bot「$name」');
      }, errPrefix: '删除 Bot 失败', toastOffline: true);

  void toggleSearch([bool? visible]) => state = state.copyWith(searchVisible: visible ?? !state.searchVisible, searchQuery: (visible == false) ? '' : state.searchQuery);

  void setSidebarGroupMode(String mode) {
    const valid = {'time', 'project', 'time_project', 'project_time'};
    final normalized = valid.contains(mode) ? mode : 'time';
    if (state.sidebarGroupMode != normalized) {
      state = state.copyWith(sidebarGroupMode: normalized);
      // 模式与展开态必须原子落盘：切换视图后立即同步写入，避免进程被杀时只剩旧模式。
      _scheduleUiStatePersist(immediate: true);
    }
  }

  void setSearchQuery(String q) => state = state.copyWith(searchQuery: q);

  Future<void> setVisualComponents(bool enabled) async {
    final c = _client;
    if (c == null) return;
    const profile = {'kind': 'desktop', 'capabilities': {'sidebar_preview': true, 'visual_components': false, 'supports_images': true}};
    for (final sid in state.openTabs) {
      try { await c.sendCommand(sid, {'type': 'set_entrypoint', 'profile': profile}); } catch (_) {}
    }
    showToast('桌面富视觉组件当前已永久关闭');
  }

  // ── 网关 / 移动配对按需控制 ────────────────────────────────────────────────

  ZiIpcClient _requireClient() => _client ?? (throw ZiIpcException('后端守护进程未连接'));

  Future<Map<Object?, Object?>> gatewayStatus() async => (await _client?.gatewayStatus()) ?? const {};

  Future<Map<Object?, Object?>> gatewayConnect({required String platform, required String mode, required Map<String, String> fields, bool qrLogin = false}) async {
    if (qrLogin || platform == 'wechat') _pendingQrPlatforms.add(platform);
    try {
      final res = await _requireClient().gatewayConnect(platform: platform, mode: mode, fields: fields, qrLogin: qrLogin);
      final st = res['state']?.toString();
      if (st == 'connected') {
        _pendingQrPlatforms.remove(platform);
      } else if (st == 'pairing') {
        _pendingQrPlatforms.add(platform);
      }
      return res;
    } catch (_) {
      _pendingQrPlatforms.remove(platform);
      rethrow;
    }
  }

  Future<void> gatewayDisconnect(String platform, {bool onlyIfPairing = false}) async {
    if (!onlyIfPairing) _pendingQrPlatforms.remove(platform);
    final res = await _client?.gatewayDisconnect(platform, onlyIfPairing: onlyIfPairing);
    if (!onlyIfPairing || res == null || res['cancelled'] == true || res['state'] == 'dormant') _pendingQrPlatforms.remove(platform);
  }

  Future<Map<Object?, Object?>> mobilePairStart({String? mode, String? endpoint}) async {
    _pendingQrPlatforms.add('mobile');
    try {
      return await _requireClient().mobilePairStart(mode: mode, endpoint: endpoint);
    } catch (_) {
      _pendingQrPlatforms.remove('mobile');
      rethrow;
    }
  }

  Future<void> mobilePairCancel() async {
    _pendingQrPlatforms.remove('mobile');
    await _client?.mobilePairCancel();
  }

  void markPairingPending(String platform) => _pendingQrPlatforms.add(platform);
  void markPairingCompleted(String platform) => _pendingQrPlatforms.remove(platform);

  Future<void> cancelPendingPairingIfAny([String? platform]) async {
    final targets = platform != null
        ? (_pendingQrPlatforms.contains(platform) ? <String>[platform] : const <String>[])
        : List<String>.of(_pendingQrPlatforms);
    for (final pid in targets) {
      _pendingQrPlatforms.remove(pid);
      try {
        if (pid == 'mobile') {
          await _client?.mobilePairCancel();
        } else {
          await _client?.gatewayDisconnect(pid, onlyIfPairing: true);
        }
      } catch (_) {}
    }
  }

  Future<bool> mobileDeviceRevoke(String deviceId) async => (await _client?.mobileDeviceRevoke(deviceId)) ?? false;

  Future<Map<Object?, Object?>> peerMeshList() async => (await _client?.peerMeshList()) ?? const {};
  Future<Map<Object?, Object?>> peerMeshPair(String qrPayload) => _requireClient().peerMeshPair(qrPayload);
  Future<bool> peerMeshRemove(String peer) => _requireClient().peerMeshRemove(peer);
  Future<Map<Object?, Object?>> peerMeshSyncPersonal(String peer) => _requireClient().peerMeshSyncPersonal(peer);
  Future<SessionCatalog> peerMeshRemoteSessions(String peer) => _requireClient().peerMeshRemoteSessions(peer);
  Future<Map<Object?, Object?>> peerMeshRemoteCommand({
    required String peer,
    String? sessionId,
    String? workspace,
    required String message,
  }) =>
      _requireClient().peerMeshRemoteCommand(peer: peer, sessionId: sessionId, workspace: workspace, message: message);

  // ── 右侧预览区：交互 PTY / 文档 / 本地文件读写 ─────────────────────────────

  Stream<ZiIpcPtyEvent> get ptyEvents;

  Future<({String ptyId, String shell})> ptyOpen({String? cwd, int cols = 96, int rows = 28, String? shell, String? sessionId, bool forceNew = false}) {
    final sid = sessionId ?? state.activeSessionId;
    final ws = (sid != null ? state.sessionWorkspaces[sid] : null) ?? state.workspace;
    final key = (sid != null && sid.isNotEmpty) ? 'sid:$sid:${shell ?? 'default'}' : null;
    return _requireClient().ptyOpen(cwd: cwd ?? (ws.isNotEmpty ? ws : null), cols: cols, rows: rows, shell: shell, key: key, forceNew: forceNew);
  }

  Future<void> ptyWrite(String ptyId, Uint8List data) async => await _client?.ptyWrite(ptyId, data);
  Future<void> ptyResize(String ptyId, int cols, int rows) async => await _client?.ptyResize(ptyId, cols, rows);
  Future<void> ptyClose(String ptyId) async => await _client?.ptyClose(ptyId);
  Future<({String baseUrl, String root})?> previewServeStart(String root) async {
    // 窗口启动初期客户端可能尚未连上守护，短暂重试避免上层误判托管失败（抛错同样重试，不直接冒泡）。
    for (var attempt = 0; attempt < 5; attempt++) {
      try {
        final res = await _client?.previewServeStart(root);
        if (res != null && res.baseUrl.isNotEmpty) return res;
      } catch (_) {
        // 本轮失败，继续重试
      }
      await Future<void>.delayed(const Duration(milliseconds: 700));
    }
    return null;
  }
  Future<void> previewServeStop([String? root]) async => await _client?.previewServeStop(root);
  Future<({String format, String text})> readDocumentPreview(String path) => _requireClient().readDocumentPreview(path);
  Future<List<({String title, int level, int page})>> readPdfOutline(String path) async => (await _client?.readPdfOutline(path)) ?? const [];
  Future<Map<Object?, Object?>> readTablePreview(String path, {int? sheet, int? rowOffset, int? rowLimit}) =>
      _requireClient().readTablePreview(path, sheet: sheet, rowOffset: rowOffset, rowLimit: rowLimit);
  Future<({int totalBytes, int offset, Uint8List bytes})?> readFileChunk(String path, {int offset = 0, int length = 65536}) async =>
      await _client?.readFileChunk(path, offset: offset, length: length);
  Future<({String path, String? parent, List<ZiRemoteDirEntry> entries})?> listRemoteDirectory([String? path]) async =>
      await _client?.listDirectory(path);
  Future<({bool exists, bool hasGit, bool hasAgentsMd, int savedSessions, List<String> stacks})?> probeRemoteWorkspace(String path) async =>
      await _client?.probeWorkspace(path);

  static final Map<String, ({int page, double scroll, double zoom, String viewMode, int updatedMs})> _previewPlaces = {};
  static bool _placesLoaded = false;

  void resetPreviewPlacesCache() {
    _previewPlaces.clear();
    _placesLoaded = false;
  }

  void _ensurePlacesLoaded() {
    if (_placesLoaded) return;
    _placesLoaded = true;
    final dir = DesktopLogger.resolveBackendLocalDir();
    if (dir == null) return;
    final f = File('${dir.path}${Platform.pathSeparator}previewPlaces.json');
    if (!f.existsSync()) return;
    try {
      final raw = jsonDecode(f.readAsStringSync());
      if (raw is Map) {
        for (final entry in raw.entries) {
          if (entry.value is Map) {
            final m = entry.value as Map;
            _previewPlaces[entry.key.toString()] = (
              page: (m['page'] as num?)?.toInt() ?? 0,
              scroll: (m['scroll'] as num?)?.toDouble() ?? 0.0,
              zoom: (m['zoom'] as num?)?.toDouble() ?? 1.0,
              viewMode: (m['viewMode'] ?? 'preview').toString(),
              updatedMs: (m['updatedMs'] as num?)?.toInt() ?? 0,
            );
          }
        }
      }
    } catch (_) {}
  }

  static String _previewPlaceKey(String clean) =>
      (!clean.startsWith('/') && Platform.isWindows) ? clean.toLowerCase() : clean;

  ({int page, double scroll, double zoom, String viewMode, int updatedMs})? getPreviewPlace(String? path) {
    final key = (path ?? '').trim();
    if (key.isEmpty) return null;
    _ensurePlacesLoaded();
    return _previewPlaces[_previewPlaceKey(key)];
  }

  void savePreviewPlace(String? path, {int? page, double? scroll, double? zoom, String? viewMode}) {
    final clean = (path ?? '').trim();
    if (clean.isEmpty) return;
    _ensurePlacesLoaded();
    final key = _previewPlaceKey(clean);
    final prev = _previewPlaces.remove(key);
    _previewPlaces[key] = (
      page: page ?? prev?.page ?? 0,
      scroll: scroll ?? prev?.scroll ?? 0.0,
      zoom: zoom ?? prev?.zoom ?? 1.0,
      viewMode: viewMode ?? prev?.viewMode ?? 'preview',
      updatedMs: DateTime.now().millisecondsSinceEpoch,
    );
    while (_previewPlaces.length > 200) {
      _previewPlaces.remove(_previewPlaces.keys.first);
    }
    final dir = DesktopLogger.resolveBackendLocalDir();
    if (dir == null) return;
    final f = File('${dir.path}${Platform.pathSeparator}previewPlaces.json');
    final obj = <String, Object?>{
      for (final e in _previewPlaces.entries)
        e.key: {
          'page': e.value.page,
          'scroll': e.value.scroll,
          'zoom': e.value.zoom,
          'viewMode': e.value.viewMode,
          'updatedMs': e.value.updatedMs,
        },
    };
    unawaited(f.parent.create(recursive: true).then((_) => f.writeAsString(jsonEncode(obj))).catchError((_) => f));
  }

  // 统一远端分块读取：本地优先/UNC 与远程 RPC 只在外层分流，字节拼装只有这一份实现。
Future<Uint8List?> _readRemoteBytes(String clean, {int offset = 0, required int maxBytes}) async {
  final c = _client;
  if (c == null) return null;
  try {
    final out = BytesBuilder(copy: false);
    var off = offset;
    final limit = offset + maxBytes;
    while (off < limit) {
      final chunk = await c.readFileChunk(clean, offset: off, length: 262144);
      if (chunk.bytes.isEmpty) break;
      out.add(chunk.bytes);
      off += chunk.bytes.length;
      if (off >= chunk.totalBytes) break;
    }
    final bytes = out.takeBytes();
    return bytes.isEmpty ? null : bytes;
  } catch (_) {
    return null;
  }
}

Future<Uint8List?> readRemoteOrLocalBytes(String path, {int maxBytes = 12 * 1024 * 1024}) async {
  final clean = path.trim();
  if (clean.isEmpty) return null;
  final localOrUnc = ZiBackendPath.toWindowsUnc(clean, wslDistro: _client?.wslDistro) ?? clean;
  final preferRpc = (_client?.isWslBackend == true) && ZiBackendPath.isPosixAbs(clean);
  if (!preferRpc) {
    final f = File(localOrUnc);
    if (await f.exists()) {
      final len = await f.length();
      if (len <= maxBytes) return await f.readAsBytes();
    }
  }
  final remoteBytes = await _readRemoteBytes(clean, maxBytes: maxBytes);
  if (remoteBytes != null) return remoteBytes;
  if (preferRpc) {
    final f = File(localOrUnc);
    if (await f.exists() && await f.length() <= maxBytes) {
      return await f.readAsBytes();
    }
  }
  return null;
}

  Future<(String text, bool isBinary)> _readPreviewTextFileWithPath(String path) async {
    final clean = path.trim();
    final preferRpc = (_client?.isWslBackend == true) && ZiBackendPath.isPosixAbs(clean);
    if (!preferRpc) {
      final f = File(clean);
      if (await f.exists()) {
        return _readPreviewTextFileWithKind(f);
      }
    }
    final c = _client;
    if (c != null) {
      try {
        final st = await c.statPath(clean);
        if (!st.exists || !st.isFile) return ('', false);
        final headBytes = await _readRemoteBytes(clean, maxBytes: 8192) ?? Uint8List(0);
      if (ziDecodeTextBytes(headBytes) == null) return ('', true);
      if (st.sizeBytes > 4 * 1024 * 1024) return ('', false);
      final restBytes = await _readRemoteBytes(clean, offset: headBytes.length, maxBytes: 4 * 1024 * 1024 - headBytes.length) ?? Uint8List(0);
      final decoded = ziDecodeTextBytes(Uint8List.fromList(<int>[...headBytes, ...restBytes]));
        if (decoded != null) return (decoded, false);
        try {
          return ((await readDocumentPreview(clean)).text, false);
        } catch (_) {}
        return ('', true);
      } catch (_) {}
    }
    final unc = ZiBackendPath.toWindowsUnc(clean, wslDistro: _client?.wslDistro);
    if (unc != null) {
      final f = File(unc);
      if (await f.exists()) return _readPreviewTextFileWithKind(f);
    }
    return ('', false);
  }

  Future<(String text, bool isBinary)> _readPreviewTextFileWithKind(File f) async {
    final len = await f.length();
    if (len > 4 * 1024 * 1024) {
      final raf = await f.open();
      try {
        final head = await raf.read(8192);
        if (ziDecodeTextBytes(head) == null) return ('', true);
      } finally {
        await raf.close();
      }
    }
    final bytes = await f.readAsBytes();
    final decoded = ziDecodeTextBytes(bytes);
    if (decoded != null) return (decoded, false);
    if (_client != null) {
      try { return ((await readDocumentPreview(f.path)).text, false); } catch (_) {}
    }
    return ('', true);
  }

  Future<String> _readPreviewTextFile(File f) async {
    final (txt, isBin) = await _readPreviewTextFileWithKind(f);
    return isBin ? '' : txt;
  }

  void _sendPreviewAck(String? sid, int seq, {required bool ok, String? error, String? tabId}) {
    if (seq <= 0 || sid == null || _client == null) return;
    final st = state.previews[sid] ?? state.preview;
    final hasSplitPreview = SplitSlot.values.any(
      (s) => state.split.tabsFor(s).tabs.any((p) => p.kind == SplitPaneKind.preview && (p.sessionId == sid || p.previewKey != null)),
    );
    final tabs = <Map<String, Object?>>[];
    for (final t in st.tabs) {
      final b = _previewTabBounds[t.id];
      tabs.add({
        'id': t.id,
        'kind': (t.imagePath?.isNotEmpty ?? false) ? 'image' : t.tab.name,
        'title': t.title,
        'pane': hasSplitPreview ? 'split' : 'preview',
        if ((t.filePath ?? t.imagePath)?.isNotEmpty ?? false) 'path': t.filePath ?? t.imagePath,
        if (t.browserUrl.isNotEmpty) 'url': t.browserUrl,
        'dirty': t.externalChangeConflict,
        'active': t.id == st.activeTabId,
        if (b != null) 'bounds': {'x': b.x, 'y': b.y, 'width': b.width, 'height': b.height},
      });
    }
    unawaited(
      _client!
          .sendCommand(sid, {
            'type': 'preview_ack',
            'seq': seq,
            'tab_id': ?tabId,
            'ok': ok,
            'error': ?error,
            'open_tabs': tabs,
          })
          .catchError((_) => <Object?, Object?>{}),
    );
  }

  void _sendPreviewInteraction(String? sid, String kind, {String? tabId, String? path, String? summary}) {
    if (sid == null || _client == null) return;
    unawaited(
      _client!
          .sendCommand(sid, {
            'type': 'preview_interaction',
            'kind': kind,
            'tab_id': ?tabId,
            'path': ?path,
            'summary': ?summary,
          })
          .catchError((_) => <Object?, Object?>{}),
    );
  }

  Future<void> openPreviewDirective(PreviewDirectiveView d, {String? sessionId}) async {
    final sid = sessionId ?? state.activeSessionId;
    try {
      await _openPreviewDirectiveInner(d, sessionId: sid);
      final st = (sid != null ? state.previews[sid] : null) ?? state.preview;
      _sendPreviewAck(sid, d.seq, ok: true, tabId: st.activeTabId);
    } catch (e) {
      _sendPreviewAck(sid, d.seq, ok: false, error: '$e');
    }
  }

  Future<void> _openPreviewDirectiveInner(PreviewDirectiveView d, {String? sessionId}) async {
    final kind = d.kind.toLowerCase(), sid = sessionId ?? state.activeSessionId, leaf = d.path != null ? ziPathLeaf(d.path!) : '';
    final action = (d.action ?? 'open').toLowerCase();
    if (action == 'focus' || action == 'close') {
      final st = (sid != null ? state.previews[sid] : null) ?? state.preview;
      final wantedId = (d.tabId ?? '').trim();
      final wantedPath = (d.path ?? '').trim();
      final wantedTitle = d.title.trim();
      PreviewTabState? matched;
      for (final t in st.tabs) {
        final tPath = t.filePath ?? t.imagePath ?? '';
        if ((wantedId.isNotEmpty && t.id == wantedId) ||
            (wantedPath.isNotEmpty && (tPath.toLowerCase() == wantedPath.toLowerCase() || tPath.endsWith(wantedPath))) ||
            (wantedTitle.isNotEmpty && t.title.toLowerCase() == wantedTitle.toLowerCase())) {
          matched = t;
          break;
        }
      }
      if (matched != null) {
        if (action == 'close') {
          closePreviewTab(matched.id, sessionId: sid);
        } else {
          selectPreviewTab(matched.id, sessionId: sid);
        }
      }
      return;
    }
    final target = (d.target ?? '').toLowerCase();
    final entity = (d.targetId ?? '').trim(), openKind = (d.openKind ?? '').toLowerCase();
    if (target == 'window' && entity.isNotEmpty && (kind == 'window' || const {'bot', 'group', 'session'}.contains(openKind))) {
      final flag = openKind == 'bot' || openKind == 'group' ? '--open-$openKind' : '--attach-session';
      if (!await ZiWindowBridge.spawnNewWindow(['--new-window', '$flag=$entity'])) throw StateError('无法在新窗口中打开');
      return;
    }
    final path = d.path ?? '', ext = path.contains('.') ? path.split('.').last.toLowerCase() : 'pdf';
    String title(String fallback) => d.title.isNotEmpty ? d.title : (leaf.isNotEmpty ? leaf : fallback);
    // 独立窗口只传一次完整载荷，不在源窗口再建空标签。默认/专用标签/分屏共用一次落位。
    Future<void> present(PreviewTabState tab) async {
      if (target == 'window') {
        await openPreviewTabInNewWindow(tab, sessionId: sid);
        return;
      }
      final dedicated = target == 'preview_tab';
      openOrFocusPreviewTab(
        sessionId: sid, ensureSplit: false, reuseBlankKind: dedicated ? null : tab.tab,
        match: (t) => !dedicated && t.tab == tab.tab && switch (tab.tab) {
          PreviewTabKind.terminal => d.jobId == null || t.focusedJobId == null || t.focusedJobId == d.jobId,
          PreviewTabKind.image => t.imagePath == path,
          PreviewTabKind.browser => (path.isNotEmpty && t.filePath == path) || (tab.browserUrl.isNotEmpty && t.browserUrl == tab.browserUrl),
          _ => path.isNotEmpty ? t.filePath == path : (t.filePath ?? '').isEmpty && t.title == tab.title,
        },
        create: (id) => tab.copyWith(id: id),
        update: (t) => tab.copyWith(id: t.id, writingMode: t.writingMode, autoSave: t.autoSave, splitRatio: t.splitRatio, focusedJobId: d.jobId ?? t.focusedJobId),
      );
      _ensurePreviewVisibleInSplit(sid, forceSplit: target == 'split');
    }
    if (kind == 'terminal') {
      return present(PreviewTabState(id: '', tab: PreviewTabKind.terminal, title: title('终端'), focusedJobId: d.jobId));
    }
    final pdf = kind == 'document' && ext == 'pdf' && path.isNotEmpty;
    if (pdf || kind == 'html' || kind == 'game' || kind == 'browser') {
      // 本地页面与 PDF 共用网页标签的自动静态托管，不重复启动或把二进制 PDF 当源码读。
      var html = d.content ?? '';
      if (!pdf && html.isEmpty && path.isNotEmpty) {
        try {
          final (txt, isBin) = await _readPreviewTextFileWithPath(path);
          if (!isBin) html = txt;
        } catch (_) {}
      }
      return present(PreviewTabState(id: '', tab: PreviewTabKind.browser, title: title('网页预览'), filePath: d.path, browserUrl: d.url ?? '', htmlContent: html));
    }
    if (kind == 'image' && path.isNotEmpty) {
      return present(PreviewTabState(id: '', tab: PreviewTabKind.image, title: title('图片预览'), imagePath: path));
    }
    final textDoc = kind == 'document' && const {'md', 'markdown', 'txt'}.contains(ext);
    if (kind == 'document' && !textDoc) {
      var text = d.content ?? '';
      if (path.isNotEmpty && !const {'pdf', 'xlsx', 'xlsm', 'csv', 'tsv'}.contains(ext)) {
        try { text = (await readDocumentPreview(path)).text; } catch (e) { text = '读取文档失败：$e'; }
      }
      return present(PreviewTabState(id: '', tab: PreviewTabKind.office, title: title('文档预览'), filePath: path,
          officeFormat: ext, officePage: getPreviewPlace(path)?.page ?? 0, textContent: text));
    }
    var content = d.content ?? '';
    int? modMs;
    var isBin = false;
    if (path.isNotEmpty) {
      try {
        modMs = await _previewModifiedMs(path);
        if (content.isEmpty && modMs != null) (content, isBin) = await _readPreviewTextFileWithPath(path);
      } catch (e) { content = '读取文件失败：$e'; }
    }
    final mode = isBin ? PreviewViewMode.hex : switch (getPreviewPlace(d.path)?.viewMode) {
      'split' => PreviewViewMode.split,
      'source' => PreviewViewMode.source,
      'hex' => PreviewViewMode.hex,
      _ => PreviewViewMode.preview,
    };
    return present(PreviewTabState(id: '', title: title(textDoc ? '文档预览' : '代码预览'), filePath: d.path,
        fileModifiedMs: modMs, textContent: content, language: textDoc ? ext : d.language ?? '', editMode: mode == PreviewViewMode.source, viewMode: mode));
  }

  // 统一预览文件状态查询：本地文件（含 UNC 映射）优先，WSL 远端走 RPC stat。
  Future<int?> _previewModifiedMs(String path) async {
    final clean = path.trim();
    if (clean.isEmpty) return null;
    final preferRpc = (_client?.isWslBackend == true) && ZiBackendPath.isPosixAbs(clean);
    if (!preferRpc) {
      final f = File(clean);
      if (f.existsSync()) return f.statSync().modified.millisecondsSinceEpoch;
      final unc = ZiBackendPath.toWindowsUnc(clean, wslDistro: _client?.wslDistro);
      if (unc != null) {
        final uf = File(unc);
        if (uf.existsSync()) return uf.statSync().modified.millisecondsSinceEpoch;
      }
    }
    final c = _client;
    if (c != null) {
      try {
        final st = await c.statPath(clean);
        if (st.exists && st.isFile) return st.modifiedMs;
      } catch (_) {}
    }
    return null;
  }

  Future<void> openLocalFilePreview(String path, {String? sessionId}) async {
    final clean = resolveLocalFilePath(path, sessionId: sessionId);
    if (clean.isEmpty) return;
    final leaf = clean.split(RegExp(r'[\\/]')).last;
    final dot = leaf.lastIndexOf('.');
    final ext = dot > 0 ? leaf.substring(dot + 1).toLowerCase() : '';
    const archiveExts = {'zip', '7z', 'tar', 'gz', 'tgz', 'rar', 'bz2', 'xz'};
    if (archiveExts.contains(ext)) { await _openArchiveInfoPreview(clean, ext, sessionId: sessionId); return; }
    final kind = switch (ext) {
      'html' || 'htm' => 'html',
      'pdf' || 'docx' || 'pptx' || 'epub' || 'xlsx' || 'xlsm' || 'csv' || 'tsv' => 'document',
      'png' || 'jpg' || 'jpeg' || 'webp' || 'gif' || 'bmp' || 'ico' || 'svg' => 'image',
      _ => 'code',
    };
    await openPreviewDirective(PreviewDirectiveView(seq: 0, kind: kind, title: ziPathLeaf(clean), path: clean, language: ext), sessionId: sessionId);
  }

  /// 压缩包信息页签：落右侧预览栏（不按代码文本打开，避免乱码/十六进制）。
  Future<void> _openArchiveInfoPreview(String clean, String ext, {String? sessionId}) async {
    int? size;
    int? modMs;
    final f = File(clean);
    if (f.existsSync()) {
      final st = f.statSync();
      size = st.size;
      modMs = st.modified.millisecondsSinceEpoch;
    }
    final sid = sessionId ?? state.activeSessionId;
    if (modMs == null && _client != null) {
      try {
        final st = await _client!.statPath(clean);
        modMs = st.modifiedMs;
      } catch (_) {}
    }
    final sizeText = size == null ? '未知' : '${(size / 1024).toStringAsFixed(1)} KB';
    final modText = modMs == null ? '未知' : DateTime.fromMillisecondsSinceEpoch(modMs).toString();
    _openTextPreview(
      title: ziPathLeaf(clean),
      filePath: clean,
      fileModifiedMs: modMs,
      textContent: '压缩包（$ext）\n\n文件名：${ziPathLeaf(clean)}\n完整路径：$clean\n大小：$sizeText\n修改时间：$modText\n\n本页签仅展示压缩包信息；需要解压或处理包内文件，请回到对话中交待。',
      language: ext,
      sessionId: sid,
    );
  }

  /// 正文路径点击分流：目录定位、不存在提示、可预览文件进右侧预览栏、其余定位到所在目录。
  Future<void> openPathSmart(String raw, {String? sessionId}) async {
    final clean = resolveLocalFilePath(raw, sessionId: sessionId);
    if (clean.isEmpty) return;
    final sid = sessionId ?? state.activeSessionId;
    bool? isDir;
    var exists = false;
    var checked = false;
    final preferRpc = (_client?.isWslBackend == true) && ZiBackendPath.isPosixAbs(clean);
    if (preferRpc && _client != null) {
      try {
        final st = await _client!.statPath(clean);
        exists = st.exists;
        isDir = st.exists && !st.isFile;
        checked = true;
      } catch (_) {}
    } else if (Directory(clean).existsSync()) {
      isDir = true;
      exists = true;
      checked = true;
    } else if (File(clean).existsSync()) {
      isDir = false;
      exists = true;
      checked = true;
    }
    if (checked && !exists) {
      showToast('文件不存在：${ziPathLeaf(clean)}');
      return;
    }
    if (isDir == true) {
      unawaited(ZiWindowBridge.revealInFolder(clean));
      return;
    }
    final leaf = clean.split(RegExp(r'[\\/]')).last;
    final dot = leaf.lastIndexOf('.');
    final ext = dot > 0 ? leaf.substring(dot + 1).toLowerCase() : '';
    const previewExts = {'md', 'markdown', 'txt', 'log', 'pdf', 'docx', 'pptx', 'epub', 'xlsx', 'xlsm', 'csv', 'tsv', 'html', 'htm', 'png', 'jpg', 'jpeg', 'webp', 'gif', 'bmp', 'ico', 'svg', 'zip', '7z', 'tar', 'gz', 'tgz', 'rar', 'bz2', 'xz', 'dart', 'rs', 'py', 'js', 'ts', 'json', 'yaml', 'yml', 'toml', 'xml', 'java', 'kt', 'c', 'h', 'cpp', 'hpp', 'cs', 'go', 'sh', 'ps1', 'bat', 'sql', 'css', 'scss'};
    if (previewExts.contains(ext) || !checked) {
      await openLocalFilePreview(clean, sessionId: sid);
      return;
    }
    unawaited(ZiWindowBridge.revealInFolder(clean));
  }

  Future<String?> reloadPreviewFile(String path, {String? sessionId, String? tabId, bool silent = false}) async {
    final preferRpc = (_client?.isWslBackend == true) && ZiBackendPath.isPosixAbs(path);
    final f = File(path);
    if (!preferRpc && f.existsSync()) {
      try {
        final content = await _readPreviewTextFile(f);
        final modMs = f.statSync().modified.millisecondsSinceEpoch;
        if (tabId != null) {
          updatePreview((p) => p.copyWith(filePath: path, fileModifiedMs: modMs, externalChangeConflict: false, textContent: content), sessionId: sessionId, tabId: tabId);
        } else {
          _openTextPreview(filePath: path, fileModifiedMs: modMs, textContent: content, sessionId: sessionId ?? state.activeSessionId, ensureSplit: false);
        }
        if (!silent) showToast('已从磁盘重载 ${ziPathLeaf(path)}');
        return content;
      } catch (e) { showToast('重载文件失败：$e'); return null; }
    }
    final c = _client;
    if (c != null) {
      try {
        final st = await c.statPath(path);
        if (!st.exists || !st.isFile) { showToast('文件不存在：${ziPathLeaf(path)}'); return null; }
        final (content, _) = await _readPreviewTextFileWithPath(path);
        if (tabId != null) {
          updatePreview((p) => p.copyWith(filePath: path, fileModifiedMs: st.modifiedMs, externalChangeConflict: false, textContent: content), sessionId: sessionId, tabId: tabId);
        } else {
          _openTextPreview(filePath: path, fileModifiedMs: st.modifiedMs, textContent: content, sessionId: sessionId ?? state.activeSessionId, ensureSplit: false);
        }
        if (!silent) showToast('已从后端重载 ${ziPathLeaf(path)}');
        return content;
      } catch (e) { showToast('重载文件失败：$e'); return null; }
    }
    showToast('文件不存在：${ziPathLeaf(path)}');
    return null;
  }

  /// 重新提取 Word/PPT/EPUB 等文档正文并刷新预览标签（AI 在左侧改稿后右侧实时跟随）。
  Future<String?> reloadDocumentPreview(String path, {String? sessionId, String? tabId, bool silent = false}) async {
    try {
      final text = (await readDocumentPreview(path)).text;
      int? modMs;
      try { modMs = (await _client?.statPath(path))?.modifiedMs; } catch (_) {}
      if (modMs == null) {
        try {
          final f = File(path);
          if (f.existsSync()) modMs = f.statSync().modified.millisecondsSinceEpoch;
        } catch (_) {}
      }
      updatePreview(
        (p) => p.copyWith(textContent: text, fileModifiedMs: modMs, clearFileModifiedMs: modMs == null, externalChangeConflict: false),
        sessionId: sessionId,
        tabId: tabId,
      );
      if (!silent) showToast('已重载文档正文 ${ziPathLeaf(path)}');
      return text;
    } catch (e) {
      if (!silent) showToast('重载文档失败：$e');
      return null;
    }
  }

  Future<bool> savePreviewCodeFile(String path, String content, {bool force = false, String? sessionId, String? tabId}) async {
    final sid = sessionId ?? state.activeSessionId;
    final curState = (sid != null ? state.previews[sid] : null) ?? state.preview;
    final curPrev = tabId != null
        ? curState.tabs.firstWhere((t) => t.id == tabId, orElse: () => curState.activeTab)
        : curState.activeTab;
    final preferRpc = (_client?.isWslBackend == true) && ZiBackendPath.isPosixAbs(path);
    if (preferRpc && _client != null) {
      try {
        final res = await _client!.writeTextFile(
          path,
          content,
          expectedModifiedMs: force ? null : curPrev.fileModifiedMs,
          force: force,
        );
        if (res.conflict) {
          updatePreview((p) => p.copyWith(externalChangeConflict: true), sessionId: sid, tabId: tabId);
          showToast('后端文件已被外部修改，请先重载或覆盖保存');
          return false;
        }
        updatePreview((p) => p.copyWith(textContent: content, fileModifiedMs: res.modifiedMs, externalChangeConflict: false), sessionId: sid, tabId: tabId);
        showToast('已保存 ${ziPathLeaf(path)}');
        _sendPreviewInteraction(sid, 'file_saved', tabId: tabId ?? curPrev.id, path: path);
        return true;
      } catch (e) { showToast('保存文件失败：$e'); return false; }
    }
    final f = File(path);
    try {
      if (!force && curPrev.fileModifiedMs != null && f.existsSync() && f.statSync().modified.millisecondsSinceEpoch != curPrev.fileModifiedMs) {
        updatePreview((p) => p.copyWith(externalChangeConflict: true), sessionId: sid, tabId: tabId);
        showToast('磁盘文件已被外部修改，请先重载或覆盖保存');
        return false;
      }
      await f.writeAsString(content);
      updatePreview((p) => p.copyWith(textContent: content, fileModifiedMs: f.statSync().modified.millisecondsSinceEpoch, externalChangeConflict: false), sessionId: sid, tabId: tabId);
      showToast('已保存 ${ziPathLeaf(path)}');
      _sendPreviewInteraction(sid, 'file_saved', tabId: tabId ?? curPrev.id, path: path);
      return true;
    } catch (e) { showToast('保存文件失败：$e'); return false; }
  }

  GatewayOverview _parseGatewayOverview(Map<Object?, Object?> raw, {int? connectedPeers, int? totalPeers}) {
    final platforms = [
      if (raw['platforms'] is List)
        for (final el in raw['platforms'] as List)
          if (el is Map && (el['id']?.toString().isNotEmpty ?? false))
            (id: el['id'].toString(), state: (el['state'] ?? 'dormant').toString(), mode: el['mode']?.toString(), detail: el['detail']?.toString()),
    ];
    final devices = [
      if (raw['paired_devices'] is List)
        for (final d in raw['paired_devices'] as List)
          if (d is Map) (deviceId: (d['device_id'] ?? '').toString(), name: (d['name'] ?? 'Mobile').toString()),
    ];
    final prev = state.gatewayOverview;
    return GatewayOverview(platforms: platforms, pairedDevices: devices, connectedPeers: connectedPeers ?? prev?.connectedPeers ?? 0, totalPeers: totalPeers ?? prev?.totalPeers ?? 0);
  }

  Future<void> refreshConnectionOverview() async {
    final c = _client;
    if (c == null) return;
    try {
      final res = await Future.wait([c.gatewayStatus(), c.peerMeshList().catchError((_) => const <Object?, Object?>{})]);
      final peers = (res[1]['peers'] is List) ? (res[1]['peers'] as List).whereType<Map>().toList() : const <Map>[];
      state = state.copyWith(gatewayOverview: _parseGatewayOverview(res[0], connectedPeers: peers.where((p) => p['connected'] == true).length, totalPeers: peers.length));
    } catch (_) {}
  }

  void syncPreventSleep([bool? overridePref]) {
    final enabled = overridePref ?? ref.read(themePrefsProvider).preventSleep;
    final anyBusy = state.sessions.values.any((s) => s.busy || s.subagents.any((a) => a.busy));
    unawaited(ZiWindowBridge.setPreventSleep(enabled && anyBusy));
  }

  Future<bool> checkLocalBuildHealth() async {
    final c = _client;
    if (c == null) return false;
    try { await c.ping(DateTime.now().millisecondsSinceEpoch).timeout(const Duration(seconds: 2)); return true; } catch (_) { return false; }
  }

  // ── 模型用量、单价配置与后台定时任务 ────────────────────────────────────────

  Future<void> refreshModelPricing() => _withClient((c) async => state = state.copyWith(pricingRules: await c.listModelPricing()));

  Future<void> refreshUsage({String? sort, bool forceRefresh = false}) async {
    final c = _client;
    if (c == null) return;
    final nextSort = sort ?? state.usageSort;
    state = state.copyWith(usageLoading: true, usageSort: nextSort);
    try {
      final report = await c.getUsageStats(days: 365, sort: nextSort, forceRefresh: forceRefresh);
      state = state.copyWith(usageReport: report, pricingRules: report.pricingRules, usageLoading: false);
    } catch (e) { state = state.copyWith(usageLoading: false); showToast('获取模型用量失败：$e'); }
  }

  Future<bool> _mutatePricing(Future<List<ModelPricingRuleView>> Function(ZiIpcClient c) call, String okToast, String errPrefix) async =>
      (await _withClient((c) async {
        state = state.copyWith(pricingRules: await call(c));
        await refreshUsage(forceRefresh: false);
        showToast(okToast);
        return true;
      }, errPrefix: errPrefix)) ?? false;

  Future<bool> upsertModelPricing(ModelPricingRuleView rule) => _mutatePricing((c) => c.upsertModelPricing(rule), '已保存 ${rule.pattern} 单价配置', '保存单价失败');
  Future<bool> deleteModelPricing(String pattern, {String? provider}) => _mutatePricing((c) => c.deleteModelPricing(pattern, provider: provider), '已移除 $pattern 单价规则', '移除单价失败');

  Future<void> refreshScheduleTimeline({int? rangeStartMs, int? rangeEndMs, String? project, String? status}) async {
    final c = _client;
    if (c == null) return;
    final now = DateTime.now(), day0 = DateTime(now.year, now.month, now.day);
    final sMs = rangeStartMs ?? _lastSchedStartMs ?? day0.subtract(Duration(days: now.weekday + 6)).millisecondsSinceEpoch;
    final eMs = rangeEndMs ?? _lastSchedEndMs ?? day0.add(Duration(days: 8 - now.weekday)).millisecondsSinceEpoch - 1;
    _lastSchedStartMs = sMs; _lastSchedEndMs = eMs; _lastSchedProject = project; _lastSchedStatus = status;
    state = state.copyWith(schedulesLoading: true);
    try {
      final tl = await c.getScheduleTimeline(rangeStartMs: sMs, rangeEndMs: eMs, project: (project != null && project != 'all') ? project : null, status: (status != null && status != 'all') ? status : null);
      state = state.copyWith(scheduleTimeline: tl, schedulesLoading: false);
    } catch (e) { state = state.copyWith(schedulesLoading: false); showToast('加载定时任务失败：$e'); }
  }

  Future<void> _refreshLastSchedule() => refreshScheduleTimeline(rangeStartMs: _lastSchedStartMs, rangeEndMs: _lastSchedEndMs, project: _lastSchedProject, status: _lastSchedStatus);

  Future<bool> _mutateSchedule<T>(Future<T> Function(ZiIpcClient c) call, String Function(T) okToast, String errPrefix) async =>
      (await _withClient((c) async { final res = await call(c); await _refreshLastSchedule(); showToast(okToast(res)); return true; }, errPrefix: errPrefix)) ?? false;

  Future<bool> upsertSchedule(Map<String, Object?> req) => _mutateSchedule((c) => c.upsertSchedule(req), (j) => '已保存定时任务「${j.name}」', '保存定时任务失败');
  Future<void> toggleSchedule(String jobId, bool enabled) => _mutateSchedule((c) => c.toggleSchedule(jobId, enabled), (j) => enabled ? '已启用「${j.name}」' : '已暂停「${j.name}」', '切换状态失败');
  Future<void> deleteSchedule(String jobId) => _mutateSchedule((c) => c.deleteSchedule(jobId), (_) => '已删除定时任务', '删除定时任务失败');
  Future<void> runScheduleNow(String jobId) => _mutateSchedule((c) => c.runScheduleNow(jobId), (_) => '已触发后台执行', '立即执行失败');
  Future<List<ScheduledRunView>> getScheduleRuns(String jobId) async => (await _client?.getScheduleRuns(jobId)) ?? const [];

  final Map<String, bool> _localPathExistsCache = {};

  /// 同步核验本地路径是否真实存在（供正文路径链接化防误判）：WSL 路径无法同步 stat，
  /// 放行给渲染层启发式；原生路径以文件/目录存在为准并缓存结果。
  bool localPathExists(String rawPath, {String? sessionId}) {
    final resolved = resolveLocalFilePath(rawPath, sessionId: sessionId);
    if (resolved.isEmpty) return false;
    if ((_client?.isWslBackend ?? state.isWslBackend) && ZiBackendPath.isPosixAbs(resolved)) return true;
    final cached = _localPathExistsCache[resolved];
    if (cached != null) return cached;
    final ok = File(resolved).existsSync() || Directory(resolved).existsSync();
    if (_localPathExistsCache.length > 1024) _localPathExistsCache.clear();
    _localPathExistsCache[resolved] = ok;
    return ok;
  }

  String resolveLocalFilePath(String rawPath, {String? sessionId}) {
    final clean = cleanDisplayPath(rawPath.trim());
    if (clean.isEmpty) return '';
    final isAbs = clean.startsWith('/') || clean.startsWith(r'\') || RegExp(r'^[a-zA-Z]:[\\/]').hasMatch(clean);
    if (!isAbs) {
      final sid = sessionId ?? state.activeSessionId;
      final ws = (sid != null ? state.sessionWorkspaces[sid] : null) ?? state.workspace;
      if (ws.isNotEmpty) {
        if (ws.startsWith('/')) {
          final cleanWs = ws.replaceAll(RegExp(r'/+$'), '');
          return '$cleanWs/${clean.replaceAll(r'\', '/')}';
        }
        return '$ws${Platform.pathSeparator}${clean.replaceAll('/', Platform.pathSeparator)}';
      }
    }
    return clean;
  }

  Future<void> openChangedFilePreview(FileDiffView diff, {String? sessionId}) async {
    final sid = sessionId ?? state.activeSessionId, resolved = resolveLocalFilePath(diff.path, sessionId: sid);
    if (resolved.isEmpty) return;
    final ext = resolved.contains('.') ? resolved.split('.').last.toLowerCase() : '';
    const binaryExts = {'pdf', 'docx', 'pptx', 'xlsx', 'png', 'jpg', 'jpeg', 'webp', 'gif', 'bmp', 'ico'};
    final preferRpc = (_client?.isWslBackend == true) && ZiBackendPath.isPosixAbs(resolved);
    final f = File(resolved);
    var exists = !preferRpc && f.existsSync();
    int? modMs;
    if (exists) {
      try { modMs = f.statSync().modified.millisecondsSinceEpoch; } catch (_) {}
    } else if (_client != null && ZiBackendPath.isPosixAbs(resolved)) {
      try {
        final st = await _client!.statPath(resolved);
        exists = st.exists && st.isFile;
        modMs = st.modifiedMs;
      } catch (_) {}
    }
    if (diff.hunks.isEmpty && exists) { await openLocalFilePreview(resolved, sessionId: sid); return; }
    var content = '';
    if (!binaryExts.contains(ext) && exists) {
      try {
        if (!preferRpc && f.existsSync()) {
          content = await _readPreviewTextFile(f);
        } else {
          final (txt, isBin) = await _readPreviewTextFileWithPath(resolved);
          if (!isBin) content = txt;
        }
      } catch (_) {}
    }
    if (!exists && diff.hunks.isEmpty) {
      _openTextPreview(title: ziPathLeaf(resolved), filePath: resolved, textContent: '', language: ext, diffView: diff, diffMode: true, editMode: false, sessionId: sid);
      showToast('本地文件不存在：${ziPathLeaf(resolved)}');
      return;
    }
    _openTextPreview(title: ziPathLeaf(resolved), filePath: resolved, fileModifiedMs: modMs, textContent: content, language: ext, diffView: diff, diffMode: diff.hunks.isNotEmpty, editMode: false, sessionId: sid);
  }

  void openAgentPreview(String agentId, {String? title, String? sessionId}) {
    final sid = sessionId ?? state.activeSessionId;
    final nextTitle = (title != null && title.trim().isNotEmpty) ? title.trim() : '子代理会话';
    state = state.copyWith(settingsOpen: false);
    openOrFocusPreviewTab(
      sessionId: sid,
      ensureSplit: sid != null,
      match: (t) => t.tab == PreviewTabKind.agent && t.focusedAgentId == agentId,
      create: (id) => PreviewTabState(id: id, tab: PreviewTabKind.agent, title: nextTitle, focusedAgentId: agentId),
      update: (cur) => cur.copyWith(title: nextTitle, focusedAgentId: agentId),
    );
  }

  Future<void> killJob(String jobId, {String? sessionId}) => _sendJobSteer('停止后台任务 $jobId', sessionId: sessionId);

  Future<void> _sendJobSteer(String text, {String? sessionId}) async {
    final sid = sessionId ?? state.activeSessionId;
    if (sid != null) await _client?.sendCommand(sid, {'type': 'submit', 'text': text, 'images': const [], 'mode': 'steer', 'effort': null});
  }

  void updatePreview(
    PreviewState Function(PreviewState) fn, {
    String? sessionId,
    String? tabId,
    bool ensureSplit = false,
  }) {
    var storeKey = sessionId ?? state.activeSessionId ?? '_default';
    var cur = state.previews[storeKey] ?? const PreviewState();
    final PreviewState next;
    if (tabId != null) {
      var idx = cur.tabs.indexWhere((t) => t.id == tabId);
      if (idx < 0) {
        for (final entry in state.previews.entries) {
          final hit = entry.value.tabs.indexWhere((t) => t.id == tabId);
          if (hit >= 0) {
            storeKey = entry.key;
            cur = entry.value;
            idx = hit;
            break;
          }
        }
      }
      if (idx < 0) return;
      final edited = fn(cur.forTab(cur.tabs[idx]));
      final nextTabs = List<PreviewTabState>.of(cur.tabs)..[idx] = edited.activeTab;
      next = cur.copyWith(tabs: nextTabs);
    } else {
      next = fn(cur);
    }
    state = state.copyWith(previews: WorkbenchNotifier._mapWith(state.previews, storeKey, next));
    _scheduleTabsPersist();
    if (ZiWindowBridge.isSecondaryWindow && ZiWindowBridge.launchConfig.previewSpecPath != null) unawaited(File(ZiWindowBridge.launchConfig.previewSpecPath!).writeAsString(jsonEncode(next.activeTab.toLaunchJson()))); // 独立窗预览实时回写规格
    if (ensureSplit) _ensurePreviewVisibleInSplit(sessionId ?? state.activeSessionId);
  }

  void selectPreviewTab(String tabId, {String? sessionId}) {
    final sid = sessionId ?? state.activeSessionId ?? '_default';
    final cur = state.previews[sid];
    if (cur == null || !cur.tabs.any((t) => t.id == tabId)) return;
    state = state.copyWith(
      previews: WorkbenchNotifier._mapWith(
        state.previews,
        sid,
        cur.copyWith(visible: true, activeTabId: tabId),
      ),
    );
    _scheduleTabsPersist();
  }

  void openNewPreviewTab(
    PreviewTabKind kind, {
    String? sessionId,
    String? title,
    bool ensureSplit = true,
  }) {
    final sid = sessionId ?? state.activeSessionId ?? '_default';
    final cur = state.previews[sid] ?? const PreviewState();
    final lang = ref.read(themePrefsProvider).language;
    final en = lang == 'en';
    final baseTabs = List<PreviewTabState>.of(cur.tabs);
    final countOfKind = baseTabs.where((t) => t.tab == kind).length;
    final defBase = switch (kind) {
      PreviewTabKind.terminal => en ? 'Terminal' : '终端',
      PreviewTabKind.browser => en ? 'Browser' : '网页预览',
      PreviewTabKind.office => en ? 'Document' : '文档预览',
      PreviewTabKind.image => en ? 'Image' : '图片预览',
      PreviewTabKind.text => en ? 'File Preview' : '文件预览',
      PreviewTabKind.group => en ? 'Group Tasks' : '群任务与协同',
      PreviewTabKind.agent => () {
          final sess = sid != '_default' ? state.sessions[sid] : state.activeSession;
          final subs = sess?.subagents ?? const <SubagentView>[];
          return subs.isNotEmpty ? subs.last.name : (en ? 'Agent Chat' : '子代理会话');
        }(),
    };
    final nextTitle = (title != null && title.trim().isNotEmpty)
        ? title.trim()
        : (countOfKind > 0 ? '$defBase ${countOfKind + 1}' : defBase);
    final newId = _nextPreviewTabId();
    final sess = sid != '_default' ? state.sessions[sid] : state.activeSession;
    final newTab = PreviewTabState(
      id: newId,
      tab: kind,
      title: nextTitle,
      focusedAgentId: kind == PreviewTabKind.agent ? sess?.subagents.lastOrNull?.agentId : null,
    );
    final next = cur.copyWith(
      visible: true,
      tabs: [...baseTabs, newTab],
      activeTabId: newId,
    );
    state = state.copyWith(previews: WorkbenchNotifier._mapWith(state.previews, sid, next));
    _scheduleTabsPersist();
    if (ensureSplit && sid != '_default') _ensurePreviewVisibleInSplit(sid);
  }

  void openOrFocusPreviewTab({
    required bool Function(PreviewTabState) match,
    required PreviewTabState Function(String id) create,
    PreviewTabState Function(PreviewTabState cur)? update,
    PreviewTabKind? reuseBlankKind,
    String? sessionId,
    bool ensureSplit = true,
  }) {
    final sid = sessionId ?? state.activeSessionId ?? '_default';
    final cur = state.previews[sid] ?? const PreviewState();
    final baseTabs = List<PreviewTabState>.of(cur.tabs);
    final idx = baseTabs.indexWhere(match);
    final String activeId;
    if (idx >= 0) {
      baseTabs[idx] = update != null ? update(baseTabs[idx]) : baseTabs[idx];
      activeId = baseTabs[idx].id;
    } else if (baseTabs.length == 1 &&
        (reuseBlankKind != null ? baseTabs.first.isBlankFor(reuseBlankKind) : baseTabs.first.isBlankPlaceholder)) {
      activeId = baseTabs.first.id;
      baseTabs[0] = create(activeId);
    } else {
      activeId = _nextPreviewTabId();
      baseTabs.add(create(activeId));
    }
    final next = cur.copyWith(visible: true, tabs: baseTabs, activeTabId: activeId);
    state = state.copyWith(previews: WorkbenchNotifier._mapWith(state.previews, sid, next));
    _scheduleTabsPersist();
    if (ensureSplit && sid != '_default') _ensurePreviewVisibleInSplit(sid);
  }

  void openTerminalPreview({String? title, String? focusedJobId, String? sessionId}) {
    final sid = sessionId ?? state.activeSessionId;
    openOrFocusPreviewTab(
      sessionId: sid,
      ensureSplit: sid != null,
      match: (t) => t.tab == PreviewTabKind.terminal && (focusedJobId == null || t.focusedJobId == null || t.focusedJobId == focusedJobId),
      create: (id) => PreviewTabState(id: id, tab: PreviewTabKind.terminal, title: (title != null && title.isNotEmpty) ? title : '终端', focusedJobId: focusedJobId),
      update: (cur) => cur.copyWith(title: (title != null && title.isNotEmpty) ? title : cur.title, focusedJobId: focusedJobId),
    );
  }

  void closePreviewTab(String tabId, {String? sessionId, SplitSlot? splitSlot}) {
    final sid = sessionId ?? state.activeSessionId ?? '_default';
    final cur = state.previews[sid] ?? const PreviewState();
    final baseTabs = List<PreviewTabState>.of(cur.effectiveTabs);
    final idx = baseTabs.indexWhere((t) => t.id == tabId);
    if (idx < 0) return;
    baseTabs.removeAt(idx);
    _previewTabBounds.remove(tabId);
    if (baseTabs.isEmpty) {
      if (splitSlot != null) {
        final slotTabs = state.paneTabsFor(splitSlot);
        if (slotTabs.tabs.length > 1) {
          unawaited(closeTabInSlot(splitSlot, slotTabs.safeIndex));
          return;
        }
        closeSplitSlot(splitSlot);
      }
      state = state.copyWith(
        previews: WorkbenchNotifier._mapWith(
          state.previews,
          sid,
          cur.copyWith(visible: false, expanded: false, tabs: const [], activeTabId: ''),
        ),
      );
      _scheduleTabsPersist(immediate: true);
      return;
    }
    final nextActiveId = cur.activeTabId == tabId
        ? baseTabs[idx.clamp(0, baseTabs.length - 1)].id
        : cur.activeTabId;
    state = state.copyWith(
      previews: WorkbenchNotifier._mapWith(
        state.previews,
        sid,
        cur.copyWith(tabs: baseTabs, activeTabId: nextActiveId),
      ),
    );
    _scheduleTabsPersist(immediate: true);
  }

  void reorderPreviewTab(String draggedTabId, String targetTabId, {String? sessionId}) {
    if (draggedTabId == targetTabId) return;
    final sid = sessionId ?? state.activeSessionId ?? '_default';
    final cur = state.previews[sid] ?? const PreviewState();
    final list = List<PreviewTabState>.of(cur.effectiveTabs);
    final fromIdx = list.indexWhere((t) => t.id == draggedTabId);
    final toIdx = list.indexWhere((t) => t.id == targetTabId);
    if (fromIdx < 0 || toIdx < 0) return;
    final item = list.removeAt(fromIdx);
    list.insert(toIdx, item);
    state = state.copyWith(
      previews: WorkbenchNotifier._mapWith(state.previews, sid, cur.copyWith(tabs: list)),
    );
    _scheduleTabsPersist();
  }

  void closeOtherPreviewTabs(String keepTabId, {String? sessionId}) {
    final sid = sessionId ?? state.activeSessionId ?? '_default';
    final cur = state.previews[sid] ?? const PreviewState();
    final kept = cur.effectiveTabs.where((t) => t.id == keepTabId).toList();
    if (kept.isEmpty) return;
    state = state.copyWith(
      previews: WorkbenchNotifier._mapWith(state.previews, sid, cur.copyWith(tabs: kept, activeTabId: kept.first.id)),
    );
    _scheduleTabsPersist(immediate: true);
  }

  void closePreviewTabsToRight(String tabId, {String? sessionId}) {
    final sid = sessionId ?? state.activeSessionId ?? '_default';
    final cur = state.previews[sid] ?? const PreviewState();
    final tabs = cur.effectiveTabs;
    final idx = tabs.indexWhere((t) => t.id == tabId);
    if (idx < 0 || idx + 1 >= tabs.length) return;
    final nextTabs = tabs.sublist(0, idx + 1);
    final nextActive = nextTabs.any((t) => t.id == cur.activeTabId) ? cur.activeTabId : nextTabs.last.id;
    state = state.copyWith(
      previews: WorkbenchNotifier._mapWith(state.previews, sid, cur.copyWith(tabs: nextTabs, activeTabId: nextActive)),
    );
    _scheduleTabsPersist(immediate: true);
  }

  void _openTextPreview({
    String? title, required String textContent, String? filePath, int? fileModifiedMs, String? language,
    FileDiffView? diffView, bool clearDiffView = false, bool? diffMode, bool? editMode, PreviewViewMode? viewMode, String? sessionId, bool ensureSplit = true,
  }) =>
      openOrFocusPreviewTab(
        sessionId: sessionId,
        ensureSplit: ensureSplit,
        match: (t) =>
            (filePath != null && filePath.isNotEmpty && t.filePath == filePath) ||
            (filePath == null && title != null && title.isNotEmpty && t.tab == PreviewTabKind.text && t.title == title && (t.filePath == null || t.filePath!.isEmpty)),
        create: (id) => PreviewTabState(
          id: id,
          tab: PreviewTabKind.text,
          title: title ?? '文件预览',
          filePath: filePath,
          fileModifiedMs: fileModifiedMs,
          textContent: textContent,
          language: language ?? '',
          diffView: clearDiffView ? null : diffView,
          diffMode: diffMode ?? false,
          editMode: editMode ?? false,
          viewMode: viewMode ?? PreviewViewMode.preview,
        ),
        update: (cur) => cur.copyWith(
          tab: PreviewTabKind.text,
          title: title ?? cur.title,
          filePath: filePath,
          clearFilePath: filePath == null,
          fileModifiedMs: fileModifiedMs,
          clearFileModifiedMs: fileModifiedMs == null,
          externalChangeConflict: false,
          textContent: textContent,
          language: language ?? cur.language,
          diffView: diffView,
          clearDiffView: clearDiffView,
          diffMode: diffMode,
          editMode: editMode,
          viewMode: viewMode,
        ),
      );

  Uint8List? cachedThumbnailBytesSync(DisplayAttachment att, {String? clientId, int imageIndex = 0}) {
    final hit = _thumbCache.getSync(att);
    if (hit != null) return hit;
    // 过渡兜底：全图缓存命中直接用（widget 以 cacheWidth 解码小图，内存不放大）。
    return cachedAttachmentBytesSync(att, clientId: clientId, imageIndex: imageIndex);
  }

  /// 缩略图字节：命中独立小图缓存直接返回；未命中取全图后压一份入缓存。
  Future<Uint8List?> loadThumbnailBytes(DisplayAttachment att, {String? sessionId, String? clientId, int imageIndex = 0}) async {
    final hit = _thumbCache.getSync(att);
    if (hit != null) return hit;
    final full = await loadAttachmentBytes(att, sessionId: sessionId, clientId: clientId, imageIndex: imageIndex);
    if (full == null || full.isEmpty) return null;
    final thumb = await ZiImageMediaCodec.thumbnail(full);
    if (thumb != null && thumb.isNotEmpty) {
      final key = ZiAttachmentBytesCache.cacheKey(att);
      if (key.isNotEmpty) _thumbCache.put(key, thumb);
      return thumb;
    }
    return full;
  }

  Future<Uint8List?> loadAttachmentBytes(DisplayAttachment att, {String? sessionId, String? clientId, int imageIndex = 0}) async {
    final syncHit = cachedAttachmentBytesSync(att, clientId: clientId, imageIndex: imageIndex);
    if (syncHit != null) return syncHit;
    final sid = sessionId ?? state.activeSessionId, art = att.artifact, uri = att.uri?.trim();
    if ((art == null || sid == null || _client == null) && (uri == null || uri.isEmpty)) return null;
    return _attachmentCache.loadSingleFlight(att, () async {
      Future<Uint8List> displayBytes(Uint8List raw) async {
        // 历史冷卸载产物内容是 Base64 文本而非原始字节:先还原再嗅探/转码,避免占位图。
        raw = ZiImageMediaCodec.maybeDecodeBase64Image(raw);
        final sniffed = ZiImageMediaCodec.sniffMime(raw);
        if (sniffed == 'image/png' || sniffed == 'image/jpeg' || sniffed == 'image/webp' || sniffed == 'image/gif') {
          return raw;
        }
        return (await ZiImageMediaCodec.normalize(
              raw,
              fileName: att.title ?? 'image.png',
              maxBytes: ZiImageMediaCodec.maxFallbackBytes,
            ))
                ?.bytes ??
            raw;
      }

      if (art != null && sid != null && _client != null) {
        try {
          final bytes = await _client!.readArtifact(sid, art);
          if (bytes.isNotEmpty) return await displayBytes(bytes);
          DesktopLogger.warn('attach', 'readArtifact(${att.title ?? art.sha256}) returned empty');
        } catch (e) {
          DesktopLogger.warn('attach', 'readArtifact(${att.title ?? art.sha256}) failed: $e');
        }
      }
      if (uri != null && uri.isNotEmpty) {
        // 历史用户图片以 blob:<sha256>.<ext> 形式持久化且无随附 ArtifactRef（旧投影）：
        // 先让后端按 SHA 在会话内解析 blob（不猜桌面侧路径），再本地文件兜底，
        // 避免内存缓存被回收后永久空白。
        final blobSha = ziBlobUriSha256(uri);
        if (blobSha != null && sid != null && _client != null) {
          try {
            final bytes = await _client!.readArtifact(
              sid,
              ArtifactRef(id: 'blob:$blobSha', mediaType: att.mediaType ?? 'image/png', bytes: att.sizeBytes ?? 0, sha256: blobSha),
            );
            if (bytes.isNotEmpty) return await displayBytes(bytes);
          } catch (_) {}
        }
        if (blobSha != null && sid != null) {
          var diskName = (state.sessionNames[sid] ?? '').trim();
          var diskWs = (state.sessionWorkspaces[sid] ?? '').trim();
          String? diskDir;
          if (diskName.isEmpty || diskWs.isEmpty) {
            for (final e in state.savedSessions) {
              if (e.sessionId != sid) continue;
              if (diskName.isEmpty) diskName = e.name.trim();
              if (diskWs.isEmpty) diskWs = e.workspace.trim();
              if (e.sessionDir.trim().isNotEmpty) diskDir = e.sessionDir.trim();
              break;
            }
          }
          if (diskName.isNotEmpty && !diskName.contains('/') && !diskName.contains(r'\')) {
            final sep = Platform.pathSeparator;
            final candidates = <String>[];
            if (diskDir != null) candidates.add('$diskDir${sep}files${sep}blobs${sep}$blobSha.artifact');
            final ziHome = DesktopLogger.resolveZiHomeDir();
            if (ziHome != null) candidates.add('${ziHome.path}${sep}sessions$sep$diskName${sep}files${sep}blobs$sep$blobSha.artifact');
            final ws = diskWs.isNotEmpty ? diskWs : state.workspace.trim();
            if (ws.isNotEmpty) candidates.add('$ws$sep.ziagent${sep}sessions$sep$diskName${sep}files${sep}blobs$sep$blobSha.artifact');
            for (final cand in candidates) {
              try {
                final f = File(cand);
                if (await f.exists()) {
                  final raw = await f.readAsBytes();
                  if (raw.isNotEmpty) return await displayBytes(raw);
                }
              } catch (_) {}
            }
          }
        }
        try {
          final resolved = resolveLocalFilePath(uri, sessionId: sid);
          final raw = await readRemoteOrLocalBytes(resolved, maxBytes: ZiImageMediaCodec.maxFallbackBytes);
          if (raw != null && raw.isNotEmpty) {
            return (await ZiImageMediaCodec.normalize(raw, fileName: ziPathLeaf(resolved)))?.bytes ?? raw;
          }
        } catch (e) {
          DesktopLogger.warn('attach', 'loadAttachmentBytes(${att.title ?? ZiAttachmentBytesCache.cacheKey(att)}) failed: $e');
        }
      }
      return null;
    });
  }

  void openMarkdownImagePreview(String src, String alt, Uint8List? bytes, {String? sessionId}) {
    final sid = sessionId ?? state.activeSessionId;
    final cleanSrc = src.trim();
    if (bytes != null && bytes.isNotEmpty) {
      final imgTitle = alt.trim().isNotEmpty ? alt.trim() : (cleanSrc.startsWith('data:') ? '图片预览' : ziPathLeaf(cleanSrc));
      final stagedPath = _stagePreviewImageBytes(bytes, imgTitle);
      openOrFocusPreviewTab(
        sessionId: sid,
        ensureSplit: true,
        match: (t) => t.tab == PreviewTabKind.image && t.title == imgTitle,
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
    if (cleanSrc.startsWith('http://') || cleanSrc.startsWith('https://')) {
      openOrFocusPreviewTab(
        sessionId: sid,
        ensureSplit: true,
        match: (t) => t.tab == PreviewTabKind.browser && t.browserUrl == cleanSrc,
        create: (id) => PreviewTabState(id: id, tab: PreviewTabKind.browser, title: alt.trim().isNotEmpty ? alt.trim() : cleanSrc, browserUrl: cleanSrc),
        update: (cur) => cur.copyWith(browserUrl: cleanSrc),
      );
      return;
    }
    if (cleanSrc.isNotEmpty) unawaited(openLocalFilePreview(cleanSrc, sessionId: sid));
  }
}
