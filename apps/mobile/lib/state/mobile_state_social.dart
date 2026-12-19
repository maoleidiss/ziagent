part of 'mobile_state.dart';

extension MobileNotifierSocialActions on MobileNotifier {
  void _syncAndReconcile() {
    _syncFromStore();
    if (_st.isPaired) {
      unawaited(_reconcileCurrentHost().then((_) => _syncFromStore()).catchError((_) {}));
    }
  }

  // ── Page 2: Bot & Group Orchestrator ────────────────────────────────────

  Future<void> refreshBotsAndGroups() async {
    try {
      final res = await client.listBots();
      final groups = await client.listGroups();
      if (_disposed) return;
      _emit(_st.copyWith(bots: res.bots, botSettings: res.settings, groups: groups));
      final hid = _activeHostId;
      if (hid != null) unawaited(hostCache.saveHostMeta(hid, bots: res.bots, botSettings: res.settings, groups: groups));
    } catch (_) {}
  }

  Future<void> deleteBot(String scope, String name) async {
    try {
      await client.deleteBot(scope, name);
      await refreshBotsAndGroups();
      if (!_disposed && _st.activeBotScope == scope && _st.activeBotName == name) {
        _emit(_st.copyWith(clearActiveBot: true));
      }
      showToast('已删除 Bot $name');
    } catch (e) {
      if (!_disposed) showToast('删除 Bot 失败：$e');
    }
  }

  Future<SessionStateView> _resolveOpenedView(
    ({SessionSummary summary, SessionStateView? view}) opened, {
    SessionStateView? cached,
  }) async {
    final view = opened.view ??
        await client.subscribeSession(opened.summary.sessionId, knownRev: cached?.eventRevision, cached: cached);
    if (opened.view != null) {
      unawaited(client.subscribePushOnly(opened.summary.sessionId, knownRev: opened.view!.eventRevision).catchError((_) {}));
    }
    return view;
  }

  Future<void> refreshBotSessions(String scope, String name, {bool includeArchived = true}) async {
    try {
      final list = await client.listBotSessions(scope, name, includeArchived: includeArchived);
      if (_disposed) return;
      final key = '$scope:$name';
      _emit(_st.copyWith(botSessions: Map<String, List<BotSessionEntryView>>.of(_st.botSessions)..[key] = list));
    } catch (_) {}
  }

  Future<void> renameBotSession(String scope, String name, String topic, String title) async {
    try {
      final list = await client.renameBotSession(scope, name, topic, title);
      if (_disposed) return;
      _emit(_st.copyWith(botSessions: Map<String, List<BotSessionEntryView>>.of(_st.botSessions)..['$scope:$name'] = list));
      await refreshBotsAndGroups();
    } catch (e) {
      if (!_disposed) showToast('重命名话题失败：$e');
    }
  }

  Future<void> archiveBotSession(String scope, String name, String topic, bool archived) async {
    try {
      final list = await client.archiveBotSession(scope, name, topic, archived);
      if (_disposed) return;
      _emit(_st.copyWith(botSessions: Map<String, List<BotSessionEntryView>>.of(_st.botSessions)..['$scope:$name'] = list));
      await refreshBotsAndGroups();
      showToast(archived ? '已收纳话题' : '已恢复话题');
    } catch (e) {
      if (!_disposed) showToast('${archived ? '收纳' : '恢复'}话题失败：$e');
    }
  }

  Future<void> deleteBotSession(String scope, String name, String topic) async {
    try {
      final ok = await client.deleteBotSession(scope, name, topic);
      if (_disposed || !ok) return;
      final key = '$scope:$name';
      final cur = _st.botSessions[key] ?? const [];
      _emit(_st.copyWith(
        botSessions: Map<String, List<BotSessionEntryView>>.of(_st.botSessions)
          ..[key] = [for (final s in cur) if (s.topic != topic) s],
      ));
      await refreshBotsAndGroups();
      showToast('已删除 Bot 话题');
    } catch (e) {
      if (!_disposed) showToast('删除 Bot 话题失败：$e');
    }
  }

  Future<void> openBotChat(String scope, String name, {bool newTopic = false, String? topic}) async {
    final targetBot = _st.bots.cast<BotSummaryView?>().firstWhere((b) => b!.scope == scope && b.name == name, orElse: () => null);
    final liveSid = (!newTopic && topic == null) ? targetBot?.activeSessionId : null;
    _emit(_st.copyWith(
      tab: MobileTab.sessions,
      botChatOpen: true,
      activeBotScope: scope,
      activeBotName: name,
      activeBotSessionId: (liveSid != null && _st.sessions.containsKey(liveSid)) ? liveSid : null,
      clearActiveGroup: true,
    ));
    try {
      final opened = await client.openBotWithView(scope, name, newTopic: newTopic, topic: topic);
      final cached = (newTopic || topic != null) ? null : _st.sessions[opened.summary.sessionId];
      final view = await _resolveOpenedView(opened, cached: cached);
      if (_disposed) return;
      final map = _upsertAndPruneSessions(_st.sessions, opened.summary.sessionId, view, nextBotId: opened.summary.sessionId);
      _emit(_st.copyWith(tab: MobileTab.sessions, botChatOpen: true, activeBotScope: scope, activeBotName: name, activeBotSessionId: opened.summary.sessionId, clearActiveGroup: true, sessions: map));
      unawaited(refreshBotSessions(scope, name));
      unawaited(refreshBotsAndGroups());
      if (newTopic) showToast('已为「${targetBot?.label ?? name}」开启新话题');
    } catch (e) {
      if (!_disposed) showToast('打开 Bot 失败：$e');
    }
  }

  Map<String, Object?> _groupBody(String name, List<BotRefView> members, BotRefView coordinator, int autoRoundLimit, {bool? paused}) => {
        'name': name,
        'members': [for (final m in members) m.toMap()],
        'coordinator': coordinator.toMap(),
        'auto_round_limit': autoRoundLimit,
        'paused': ?paused,
      };

  Future<void> _updateGroupState(
    Future<GroupViewState> Function() op, {
    String? toast,
    String errPrefix = '操作失败',
    bool clearActiveBot = false,
    bool onlyIfActiveIdMatches = false,
    bool refreshList = false,
  }) async {
    try {
      final grp = await op();
      if (_disposed) return;
      if (!onlyIfActiveIdMatches || _st.activeGroup?.group.id == grp.group.id) {
        _emit(_st.copyWith(activeGroup: grp, clearActiveBot: clearActiveBot));
      }
      if (refreshList) await refreshBotsAndGroups();
      if (!_disposed && toast != null) showToast(toast);
    } catch (e) {
      if (!_disposed) showToast('$errPrefix：$e');
    }
  }

  Future<void> createGroupChat({
    required String name,
    required List<BotRefView> members,
    required BotRefView coordinator,
    int autoRoundLimit = 32,
  }) =>
      _updateGroupState(
        () => client.createGroup(_groupBody(name, members, coordinator, autoRoundLimit)),
        errPrefix: '创建群聊失败',
        clearActiveBot: true,
        refreshList: true,
      );

  Future<void> updateGroupChat(
    String groupId, {
    required String name,
    required List<BotRefView> members,
    required BotRefView coordinator,
    int autoRoundLimit = 32,
    bool paused = false,
  }) =>
      _updateGroupState(
        () => client.updateGroup(groupId, _groupBody(name, members, coordinator, autoRoundLimit, paused: paused)),
        toast: '已更新群聊「$name」',
        errPrefix: '更新群聊失败',
        clearActiveBot: true,
        refreshList: true,
      );

  Future<void> deleteGroupChat(String groupId) async {
    try {
      await client.deleteGroup(groupId);
      await refreshBotsAndGroups();
      if (!_disposed && _st.activeGroup?.group.id == groupId) _emit(_st.copyWith(clearActiveGroup: true));
      showToast('已删除群聊');
    } catch (e) {
      if (!_disposed) showToast('删除群聊失败：$e');
    }
  }

  Future<void> openGroupChat(String groupId) async {
    _emit(_st.copyWith(tab: MobileTab.sessions, botChatOpen: true));
    final prevGroupId = _st.activeGroup?.group.id;
    if (prevGroupId != null && prevGroupId != groupId) {
      unawaited(client.unsubscribeGroup(prevGroupId).catchError((_) {}));
    }
    unawaited(client.subscribeGroup(groupId).catchError((_) {}));
    await _updateGroupState(() => client.getGroup(groupId), errPrefix: '打开群聊失败', clearActiveBot: true);
  }

  Future<void> refreshActiveGroup(String groupId) async {
    try {
      final grp = await client.getGroup(groupId);
      if (!_disposed && _st.activeGroup?.group.id == groupId) _emit(_st.copyWith(activeGroup: grp));
    } catch (_) {}
  }

  Future<void> togglePauseGroup(String groupId, bool paused) =>
      _updateGroupState(() => client.pauseGroup(groupId, paused: paused), refreshList: true);

  Future<void> continueGroupChat(String groupId) =>
      _updateGroupState(() => client.continueGroup(groupId), errPrefix: '继续群聊失败');

  Future<void> clearGroupChat(String groupId) =>
      _updateGroupState(() => client.clearGroup(groupId), toast: '已清空群聊记录', errPrefix: '清空失败');

  Future<void> stopGroupMember(String groupId, String botKey) =>
      _updateGroupState(() => client.stopGroupMember(groupId, botKey), errPrefix: '停止成员失败', onlyIfActiveIdMatches: true);

  GroupViewState _withGroupMsgs(GroupViewState g, List<GroupMessageView> msgs) => GroupViewState(
        group: g.group,
        messages: msgs,
        tasks: g.tasks,
        cycle: g.cycle,
        activeMembers: g.activeMembers,
      );

  Future<void> sendGroupMessage(
    String groupId,
    String text, {
    List<Map<String, String>> mentions = const [],
    String? replyToId,
  }) async {
    final clean = text.trim();
    if (clean.isEmpty) return;
    final curGrp = _st.activeGroup;
    final optId = 'opt-grp-${DateTime.now().microsecondsSinceEpoch}-${_optSeq++}';
    if (curGrp != null && curGrp.group.id == groupId) {
      final nick = _st.profile.nickname.trim();
      final optMsg = GroupMessageView(
        id: optId,
        senderKind: 'user',
        senderLabel: nick.isNotEmpty ? nick : '我',
        kind: 'message',
        content: clean,
        createdAtMs: DateTime.now().millisecondsSinceEpoch,
      );
      _emit(_st.copyWith(activeGroup: _withGroupMsgs(curGrp, [...curGrp.messages, optMsg])));
    }
    try {
      await client.sendGroupMessage(groupId, clean, mentions: mentions, replyToId: replyToId);
      await refreshActiveGroup(groupId);
    } catch (_) {
      final cur = _st.activeGroup;
      if (!_disposed && cur != null && cur.group.id == groupId && cur.messages.any((m) => m.id == optId)) {
        _emit(_st.copyWith(activeGroup: _withGroupMsgs(cur, [for (final m in cur.messages) if (m.id != optId) m])));
      }
      rethrow;
    }
  }

  void closeBotDetail() {
    final prevGroupId = _st.activeGroup?.group.id;
    if (prevGroupId != null) unawaited(client.unsubscribeGroup(prevGroupId).catchError((_) {}));
    _emit(_st.copyWith(clearActiveBot: true, clearActiveGroup: true, botChatOpen: false));
  }

  // ── Page 3: Personal Companion (Single Continuous Thread) ───────────────

  Future<void> ensurePersonalCompanion() async {
    try {
      final opened = await client.openPersonalCompanionWithView(formFactor: _st.formFactor);
      final view = await _resolveOpenedView(opened, cached: _st.sessions[opened.summary.sessionId]);
      if (_disposed) return;
      final map = _upsertAndPruneSessions(_st.sessions, opened.summary.sessionId, view, nextCompanionId: opened.summary.sessionId);
      _emit(_st.copyWith(companionSessionId: opened.summary.sessionId, sessions: map));
      await refreshPersonalStatus();
    } catch (e) {
      if (!_disposed) showToast('唤醒个人智能失败：$e');
    }
  }

  Future<void> refreshPersonalStatus() async {
    try {
      final res = await client.fetchPersonalStatus();
      if (!_disposed) _emit(_st.copyWith(companionStatus: res.status, delegations: res.delegations));
    } catch (_) {}
  }

  Future<({List<String> tags, String category, bool fromLlm})> classifyPersonalEntry({
    required String kind,
    String? title,
    required String text,
    List<String> existingTags = const [],
  }) async {
    final corpus = '${title ?? ''} $text'.trim();
    if (_st.isPaired && corpus.isNotEmpty) {
      try {
        final res = await client.classifyPersonalEntry(kind: kind, title: title, text: text, tags: existingTags);
        if (res.tags.isNotEmpty) return (tags: res.tags, category: res.category, fromLlm: res.source == 'llm');
      } catch (_) {}
    }
    return (tags: PersonalLocalStore.autoExtractTagsFromText(corpus), category: kind == 'note' ? '生活备忘' : 'life', fromLlm: false);
  }

  Future<void> reactMomentNow(String postId) async {
    if (!_st.isPaired) {
      showToast('请先连接 PC 工作站');
      return;
    }
    try {
      await _reconcileCurrentHost();
      final queued = await client.reactMomentNow(postId);
      if (!_disposed) showToast(queued ? '已通知个人智能马上来看' : '个人智能已经回复过这条动态啦');
    } catch (e) {
      if (!_disposed) showToast('触发回应失败：$e');
    }
  }

  Future<void> jumpToDelegatedBot(DelegationRecordView rec) async {
    if (rec.groupId != null && rec.groupId!.isNotEmpty) {
      await openGroupChat(rec.groupId!);
    } else if (rec.botName.isNotEmpty) {
      await openBotChat(rec.botScope.isEmpty ? 'global' : rec.botScope, rec.botName);
    }
  }

  // ── Page 4: Moments & Notes (Local-First + Sync) ────────────────────────

  void setMomentsSubTab(String subTab) => _emit(_st.copyWith(momentsSubTab: subTab));
  void setMomentsCategory(String cat) => _emit(_st.copyWith(momentsCategory: cat));
  void setMomentsPostFilter(String filter) => _emit(_st.copyWith(momentsPostFilter: filter));
  void setMomentsTag(String? tag) => _emit(tag == null ? _st.copyWith(clearMomentsTag: true) : _st.copyWith(momentsTag: tag));
  void setPostsSearchQuery(String q) => _emit(_st.copyWith(postsSearchQuery: q));
  void setNotesSearchQuery(String q) => _emit(_st.copyWith(notesSearchQuery: q));

  Future<void> updatePostTags(String postId, List<String> tags) async {
    await store.updatePostTags(postId, tags);
    _syncAndReconcile();
  }

  Future<void> updateNoteTags(String noteId, {required List<String> tags, String? category}) async {
    await store.updateNoteTags(noteId, tags: tags, category: category);
    _syncAndReconcile();
  }

  Future<void> saveAssistantTextToMoments(String text) async {
    final clean = text.trim();
    if (clean.isEmpty) return;
    await createMomentPost(text: clean, tags: const ['个人智能摘录'], category: 'idea');
    showToast('已原样存入「动态」并分类打标');
  }

  Future<List<MomentMediaView>> _stageRawMedia(
    List<({Uint8List bytes, String kind, String mime, int width, int height})> items,
  ) async {
    final out = <MomentMediaView>[];
    for (final item in items) {
      out.add(await store.stageLocalMedia(bytes: item.bytes, kind: item.kind, mime: item.mime, width: item.width, height: item.height));
    }
    return out;
  }

  Future<void> createMomentPost({
    required String text,
    List<String> tags = const [],
    List<({Uint8List bytes, String kind, String mime, int width, int height})> mediaBytes = const [],
    String category = 'life',
  }) async {
    await store.createPost(text: text, tags: tags, media: await _stageRawMedia(mediaBytes), category: category);
    _syncAndReconcile();
  }

  Future<void> togglePostLike(String postId) async {
    await store.togglePostLike(postId);
    _syncAndReconcile();
  }

  Future<void> replyToPost(String postId, String text) async {
    await store.appendUserReply(postId, text);
    _syncAndReconcile();
  }

  Future<void> deletePost(String postId) async {
    await store.deletePost(postId);
    _syncAndReconcile();
  }

  Future<void> saveNote({
    String? id,
    String title = '',
    required String body,
    String category = '生活备忘',
    List<String> tags = const [],
    List<MomentMediaView> existingMedia = const [],
    List<({Uint8List bytes, String kind, String mime, int width, int height})> mediaBytes = const [],
    bool replaceMedia = false,
  }) async {
    final media = <MomentMediaView>[...existingMedia, ...await _stageRawMedia(mediaBytes)];
    await store.upsertNote(
      id: id,
      title: title,
      body: body,
      category: category,
      tags: tags,
      media: media,
      replaceMedia: replaceMedia || mediaBytes.isNotEmpty,
    );
    _syncAndReconcile();
  }

  Future<void> toggleNotePin(String noteId) async {
    await store.toggleNotePin(noteId);
    _syncAndReconcile();
  }

  Future<void> deleteNote(String noteId) async {
    await store.deleteNote(noteId);
    _syncAndReconcile();
  }

  /// 「深聊」一键跳转第 3 页个人智能，并把原文完整带入对话输入/消息。
  void deepChatFromItem({
    required String sourceKind,
    required String body,
    String? title,
    List<String> tags = const [],
    List<MomentReplyView> replies = const [],
  }) {
    final tagLine = tags.isNotEmpty ? '（${tags.map((t) => '#$t').join(' ')}）' : '';
    final recentReplies = replies.length > 2 ? replies.sublist(replies.length - 2) : replies;
    final replySummary = recentReplies.map((r) => r.text).join('\n');
    final header = sourceKind == 'note'
        ? '我想深聊我记下的这篇笔记${title != null && title.isNotEmpty ? '《$title》' : ''}$tagLine：'
        : '结合这条动态记录继续聊聊$tagLine：';
    final payload = sourceKind == 'note'
        ? '$header\n$body'
        : '$header\n「$body」${replySummary.isNotEmpty ? '\n\n已有回复：\n$replySummary' : ''}';
    _emit(_st.copyWith(tab: MobileTab.home, hideNavDock: false, deepChatDraft: payload));
    if (_st.companionSessionId == null && _st.isPaired) unawaited(ensurePersonalCompanion());
  }

  void consumeDeepChatDraft() => _emit(_st.copyWith(clearDeepChatDraft: true));
  void clearMomentComposeRequest() => _emit(_st.copyWith(openMomentComposeRequested: false));

  Future<void> updateProfile(PersonalProfileView next) async {
    await store.updateProfileLocal(next);
    _syncAndReconcile();
  }
}
