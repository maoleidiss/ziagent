part of 'workbench_state.dart';

mixin _WorkbenchSplitPanes on Notifier<WorkbenchState> {
  ZiIpcClient? get _client;
  String _nextPreviewTabId();
  void _flushSessionDraftSync(String sid);
  void _scheduleTabsPersist({bool immediate = false});
  void _scheduleUiStatePersist({bool immediate = false});
  void _ensureVisibleSessionsAwake([Iterable<String>? extraIds]);
  void showToast(String message, {bool isError = false});
  String? _findOpenTabByName(String diskName, String? workspace);
  Future<String?> _openAndRegisterSession(
    ZiIpcClient c, {
    String? workspace,
    String? resumeName,
    String? sessionDir,
    bool activate = false,
    // ignore: unused_element_parameter
    SplitSlot? targetSlot,
  });
  Future<String?> _openAndRegisterBotSession(BotSummaryView bot);
  Future<bool> _subscribeAndStoreGroup(String groupId);
  Future<void> _detachOpenTab(
    String sessionId, {
    required bool preserveIfNonEmpty,
    required bool deleteFromDiskIfEmptyOrDeleted,
    bool unsubscribeOnly = false,
  });

  SplitGridState _moveSlot(SplitGridState sp, SplitSlot from, SplitSlot to) {
    if (from == to) return sp;
    var next = sp
        .withTabs(to, sp.tabsFor(from))
        .withTabs(from, const SplitPaneTabs())
        .withSavedChat(to, sp.savedChatFor(from))
        .withSavedChat(from, null);
    if (sp.focused == from) next = next.copyWith(focused: to);
    return next;
  }

  SplitGridState _compactColumnRows(SplitGridState sp, int col) {
  var next = sp;
  final present = [for (var r = 0; r < 3; r++) if (next.tabsFor(SplitSlot.at(col, r)).isNotEmpty) r];
  for (var i = 0; i < present.length; i++) {
    if (present[i] == i) continue;
    next = _moveSlot(next, SplitSlot.at(col, present[i]), SplitSlot.at(col, i));
  }
  return next;
  }

  SplitGridState _moveColumn(SplitGridState sp, int fromCol, int toCol) {
    if (fromCol == toCol) return sp;
    // 先经 copyWith 补齐权重表不变量（4列/4x3），直构截断表也不会在此按索引写爆。
    var next = sp.copyWith();
    for (var r = 0; r < 3; r++) {
      next = _moveSlot(next, SplitSlot.at(fromCol, r), SplitSlot.at(toCol, r));
    }
    final rw = [for (final row in next.rowWeights) List<double>.of(row)];
    rw[toCol] = List<double>.of(rw[fromCol]);
    rw[fromCol] = [0.34, 0.33, 0.33];
    final cw = List<double>.of(next.colWeights);
    cw[toCol] = cw[fromCol];
    return next.copyWith(colWeights: cw, rowWeights: rw);
  }

  /// 在逻辑列索引 [insertIndex] 处插入一列：先把现有活跃列按顺序左对齐到物理列
  /// 0..n-1，再从最右列起向右平移腾位（目标物理列此刻必为空，不会覆盖任何窗格）。
  /// 已有 3 列时调用方须自行回退，本算子不处理该情况（索引会被钳制到末尾列）。
  ({SplitGridState split, SplitSlot target}) _insertColumnAtIndex(SplitGridState sp, int insertIndex, int row) {
    final cols = sp.activeColumns;
    var next = sp;
    for (var i = 0; i < cols.length; i++) {
      if (next.activeRows(i).isEmpty) {
        next = _moveColumn(next, cols[i], i);
      }
    }
    final n = next.activeColumns.length;
    final idx = insertIndex.clamp(0, n);
    for (var c = n - 1; c >= idx; c--) {
      next = _moveColumn(next, c, c + 1);
    }
    return (split: next, target: SplitSlot.at(idx, row));
  }

  ({SplitGridState split, SplitSlot movedSlot}) _reorderColumn(
    SplitGridState sp,
    SplitSlot srcSlot,
    int targetCol,
  ) {
    // 同 _moveColumn：入口先补齐权重表，避免直构截断表按物理列索引越界。
    sp = sp.copyWith();
    final cols = sp.activeColumns;
    if (cols.length <= 1 || srcSlot.col == targetCol) {
      return (split: sp, movedSlot: srcSlot);
    }
    if (cols.length == 2) {
      final colA = cols[0], colB = cols[1];
      var next = sp;
      for (var r = 0; r < 3; r++) {
        final sA = SplitSlot.at(colA, r), sB = SplitSlot.at(colB, r);
        next = next
            .withTabs(sA, sp.tabsFor(sB))
            .withTabs(sB, sp.tabsFor(sA))
            .withSavedChat(sA, sp.savedChatFor(sB))
            .withSavedChat(sB, sp.savedChatFor(sA));
      }
      final cw = List<double>.of(sp.colWeights);
      final tmpW = cw[colA];
      cw[colA] = cw[colB];
      cw[colB] = tmpW;
      final rw = [for (final row in sp.rowWeights) List<double>.of(row)];
      final tmpR = rw[colA];
      rw[colA] = rw[colB];
      rw[colB] = tmpR;
      final destCol = srcSlot.col == colA ? colB : colA;
      final destSlot = SplitSlot.at(destCol, srcSlot.row);
      return (
        split: next.copyWith(colWeights: cw, rowWeights: rw, focused: destSlot),
        movedSlot: destSlot,
      );
    }
    final order = List<int>.of(cols);
    final fromIdx = order.indexOf(srcSlot.col);
    final toIdx = order.indexOf(targetCol);
    if (fromIdx < 0 || toIdx < 0 || fromIdx == toIdx) {
      return (split: sp, movedSlot: srcSlot);
    }
    final movedCol = order.removeAt(fromIdx);
    order.insert(toIdx, movedCol);
    var next = sp;
    final cw = List<double>.of(sp.colWeights);
    final rw = [for (final row in sp.rowWeights) List<double>.of(row)];
    for (var i = 0; i < cols.length; i++) {
      final dstCol = cols[i];
      final oldCol = order[i];
      for (var r = 0; r < 3; r++) {
        final dst = SplitSlot.at(dstCol, r);
        final src = SplitSlot.at(oldCol, r);
        next = next
            .withTabs(dst, sp.tabsFor(src))
            .withSavedChat(dst, sp.savedChatFor(src));
      }
      cw[dstCol] = sp.colWeights[oldCol];
      rw[dstCol] = List<double>.of(sp.rowWeights[oldCol]);
    }
    final destSlot = SplitSlot.at(cols[toIdx], srcSlot.row);
    return (
      split: next.copyWith(colWeights: cw, rowWeights: rw, focused: destSlot),
      movedSlot: destSlot,
    );
  }

  SplitGridState _compactGrid(SplitGridState sp) {
  var next = sp;
  for (var c = 0; c < 4; c++) {
    next = _compactColumnRows(next, c);
  }
  if (next.activeRows(0).isEmpty && next.isMultiPane) {
    for (var c = 1; c < 4; c++) {
      if (next.activeRows(c).isNotEmpty) next = _moveColumn(next, c, c - 1);
    }
  }
  // 不再把中列搬到右列：关闭右列窗格时其余窗格保持原槽位（渲染按 activeColumns 连续排布），避免他窗格跳槽被误认误删。
  return next;
  }

  SplitSlot _firstNonEmptySlot(SplitGridState sp) {
    for (final s in SplitSlot.values) {
      if (sp.tabsFor(s).isNotEmpty) return s;
    }
    return SplitSlot.tl;
  }

  SplitGridState _withSavedChat(SplitGridState sp, SplitSlot slot, SplitPaneContent? saved) =>
      sp.withSavedChat(slot, saved);

  /// 进入多分屏前，将单屏模式隐式的顶部标签栏物化到 TL 独立标签组，防止切换焦点覆盖 TL。
  SplitGridState _materializeTl(SplitGridState sp, {SplitPaneContent? excludeIfMultiple}) {
    if (sp.tlTabs.isNotEmpty) return sp;
    var tl = state.paneTabsFor(SplitSlot.tl);
    if (excludeIfMultiple != null && tl.tabs.length > 1) {
      tl = tl.removeWhere((t) => t.sameTarget(excludeIfMultiple));
    }
    return tl.isNotEmpty ? sp.copyWith(tlTabs: tl) : sp;
  }

  /// 清理空槽位；当所有额外分屏关闭仅剩 TL 时自动退回紧凑单屏模式并合并其标签回顶栏。
  void _applyNormalizedSplit(SplitGridState sp, {SplitSlot? focus, Map<String, PreviewState>? previewsOverride}) {
    var next = _compactGrid(sp);
    if (!next.isMultiPane) {
      final sole = next.tlTabs;
      final active = sole.active;
      if (sole.isEmpty || active?.kind == SplitPaneKind.session || active?.kind == SplitPaneKind.group) {
        final mergedTabs = <String>[
          for (final t in sole.tabs)
            if (t.kind == SplitPaneKind.session && t.sessionId != null) t.sessionId!,
          for (final id in state.openTabs)
            if (!sole.tabs.any((t) => t.kind == SplitPaneKind.session && t.sessionId == id)) id,
        ];
        final nextSid = active?.kind == SplitPaneKind.session
            ? active!.sessionId
            : (mergedTabs.contains(state.activeSessionId) ? state.activeSessionId : mergedTabs.firstOrNull);
        final nextGid = active?.kind == SplitPaneKind.group ? active!.groupId : null;
        state = state.copyWith(
          openTabs: mergedTabs.isNotEmpty ? mergedTabs : state.openTabs,
          activeSessionId: nextSid,
          activeGroupId: nextGid,
          clearActiveGroup: nextGid == null,
          previews: previewsOverride,
          split: const SplitGridState(),
        );
        _ensureVisibleSessionsAwake(nextSid != null ? [nextSid] : null);
        _scheduleTabsPersist(immediate: true);
        return;
      }
    }
    final targetFocus = focus ?? next.focused;
    final resolvedFocus = next.tabsFor(targetFocus).isNotEmpty ? targetFocus : _firstNonEmptySlot(next);
    final focusedContent = next.tabsFor(resolvedFocus).active;
    state = state.copyWith(
      activeSessionId: focusedContent?.kind == SplitPaneKind.session ? focusedContent!.sessionId : state.activeSessionId,
      activeGroupId: focusedContent?.kind == SplitPaneKind.group ? focusedContent!.groupId : state.activeGroupId,
      clearActiveGroup: focusedContent?.kind == SplitPaneKind.session,
      previews: previewsOverride,
      split: next.copyWith(focused: resolvedFocus),
    );
    _ensureVisibleSessionsAwake();
    _scheduleTabsPersist(immediate: true);
  }

  SplitGridState _pruneSplitForRemoved(SplitGridState split, {String? sessionId, String? groupId}) {
    bool matches(SplitPaneContent? c) =>
        c != null &&
        ((sessionId != null && c.sessionId == sessionId) ||
            (groupId != null && c.kind == SplitPaneKind.group && c.groupId == groupId));
    var next = split;
    for (final s in SplitSlot.values) {
      next = next.withTabs(s, next.tabsFor(s).removeWhere(matches));
      if (matches(next.savedChatFor(s))) next = next.withSavedChat(s, null);
    }
    next = _compactGrid(next);
    if (!next.isMultiPane && (next.tlTabs.isEmpty || next.tlTabs.active?.kind == SplitPaneKind.session)) {
      return const SplitGridState();
    }
    if (next.tabsFor(next.focused).isEmpty) {
      next = next.copyWith(focused: _firstNonEmptySlot(next));
    }
    return next;
  }

  void _ensurePreviewVisibleInSplit(String? sid, {bool forceSplit = false}) {
    // 单屏由布局自身在右侧停靠；这里仅处理真实分屏，不读取 paneContentFor 合成的 TR。
    if (sid == null || (!forceSplit && !state.split.hasAnyExtra && sid == state.activeSessionId)) return;
    var sp = _materializeTl(state.split);
    bool dock(SplitPaneContent t) => t.kind == SplitPaneKind.preview && t.previewKey == null;
    bool own(SplitPaneContent t) => dock(t) && t.sessionId == sid;
    final last = sp.activeColumns.lastOrNull ?? 0;
    final right = SplitSlot.grid[last];
    var dest = last == 0 ? null : right.where((s) => sp.tabsFor(s).tabs.any(own)).firstOrNull ??
        right.where((s) => sp.rawSlot(s) != null && dock(sp.rawSlot(s)!)).firstOrNull;
    // 迁移旧布局中的会话预览，用户手动拆出的独立 previewKey 不参与。
    for (final s in SplitSlot.values) {
      final tabs = sp.tabsFor(s);
      if (s != dest && tabs.tabs.any(own)) sp = sp.withTabs(s, tabs.removeWhere(own));
    }
    if (dest != null && sp.rawSlot(dest) != null && own(sp.rawSlot(dest)!) && identical(sp, state.split)) return;
    if (dest == null) {
      // 物理列可能稀疏（如 TL + TR）。只向左挪动空位右方的列，整列搬移保留焦点、标签与行权重。
      final gap = [1, 2, 3].where((c) => sp.activeRows(c).isEmpty).lastOrNull;
      if (gap != null) {
        for (var c = gap; c < 3; c++) { sp = _moveColumn(sp, c + 1, c); }
        dest = SplitSlot.tr;
      } else {
        final slots = SplitSlot.grid[3];
        dest = slots.where((s) => sp.tabsFor(s).isEmpty).firstOrNull ?? slots.firstWhere((s) => sp.rawSlot(s)?.sessionId != sid, orElse: () => SplitSlot.tr);
      }
    }
    final tabs = sp.tabsFor(dest), preview = SplitPaneContent.preview(sid);
    final existing = tabs.tabs.where(own).firstOrNull;
    _applyNormalizedSplit(sp.withTabs(dest, tabs.upsertAndActivate(existing ?? preview)));
  }

  /// 标记会话已查看：清除「刚完成」绿点（标签点击/分屏激活/聚焦时调用）。
  void _markSessionViewed(String? sid) {
    if (sid == null || !state.unreadDoneSids.contains(sid)) return;
    state = state.copyWith(unreadDoneSids: Set<String>.of(state.unreadDoneSids)..remove(sid));
  }

  void focusSplitSlot(SplitSlot slot) {
    final c = state.paneContentFor(slot);
    var nextActiveSid = state.activeSessionId;
    var nextActiveGid = state.activeGroupId;
    var clearGroup = false;
    if (c?.kind == SplitPaneKind.session && c?.sessionId != null) {
      nextActiveSid = c!.sessionId;
      clearGroup = true;
    } else if (c?.kind == SplitPaneKind.group && c?.groupId != null) {
      nextActiveGid = c!.groupId;
    }
    if (state.split.focused == slot &&
        nextActiveSid == state.activeSessionId &&
        nextActiveGid == state.activeGroupId &&
        !clearGroup) {
      return;
    }
    _markSessionViewed(nextActiveSid);
    state = state.copyWith(
      activeSessionId: nextActiveSid,
      activeGroupId: clearGroup ? null : nextActiveGid,
      clearActiveGroup: clearGroup,
      split: state.split.copyWith(focused: slot),
    );
    _ensureVisibleSessionsAwake();
    _scheduleTabsPersist();
  }

  void selectTabInSlot(SplitSlot slot, int index) {
    final cur = state.split.tabsFor(slot);
    if (index < 0 || index >= cur.tabs.length) return;
    final nextTabs = cur.copyWith(activeIndex: index);
    final active = nextTabs.active;
    _markSessionViewed(active?.kind == SplitPaneKind.session ? active!.sessionId : null);
    state = state.copyWith(
      settingsOpen: false,
      activeSessionId: active?.kind == SplitPaneKind.session ? active!.sessionId : state.activeSessionId,
      activeGroupId: active?.kind == SplitPaneKind.group ? active!.groupId : state.activeGroupId,
      clearActiveGroup: active?.kind == SplitPaneKind.session,
      split: state.split.withTabs(slot, nextTabs).copyWith(focused: slot),
    );
    _ensureVisibleSessionsAwake();
    _scheduleTabsPersist();
  }

  void reorderTabInSlot(SplitSlot slot, int oldIndex, int newIndex) {
    final cur = state.split.tabsFor(slot);
    if (cur.isEmpty) return;
    state = state.copyWith(split: state.split.withTabs(slot, cur.reorder(oldIndex, newIndex)));
    _scheduleTabsPersist();
  }

  bool _sessionReferencedInSplit(SplitGridState sp, String sid) {
    for (final slot in SplitSlot.values) {
      if (sp.tabsFor(slot).tabs.any((t) => t.kind == SplitPaneKind.session && t.sessionId == sid)) {
        return true;
      }
    }
    return false;
  }

  int _totalOpenTabCount() {
    if (!state.split.hasAnyExtra) {
      return state.openTabs.length + (state.activeGroupId != null ? 1 : 0);
    }
    var n = 0;
    for (final s in SplitSlot.values) {
      n += state.split.tabsFor(s).tabs.length;
    }
    return n;
  }

  bool _previewKeyReferencedInSplit(SplitGridState sp, String previewKey) {
    for (final slot in SplitSlot.values) {
      if (sp.tabsFor(slot).tabs.any((t) => t.kind == SplitPaneKind.preview && t.previewKey == previewKey)) {
        return true;
      }
    }
    return false;
  }

  Map<String, PreviewState>? _cleanupOrphanPanePreview(SplitGridState sp, SplitPaneContent? removed, Map<String, PreviewState> base) {
    final pk = removed?.previewKey;
    if (removed?.kind == SplitPaneKind.preview && pk != null && pk.startsWith('pane:') && !_previewKeyReferencedInSplit(sp, pk)) {
      if (base.containsKey(pk)) return Map<String, PreviewState>.of(base)..remove(pk);
    }
    return null;
  }

  Future<void> closeTabInSlot(SplitSlot slot, int index, {bool unsubscribeOnly = false}) async {
    final sp = state.split;
    final cur = sp.tabsFor(slot);
    if (index < 0 || index >= cur.tabs.length) return;
    final removed = cur.tabs[index];
    final nextSlotTabs = cur.removeAt(index);
    final nextSplit = sp.withTabs(slot, nextSlotTabs);
    final cleanedPrevs = _cleanupOrphanPanePreview(nextSplit, removed, state.previews);
    _applyNormalizedSplit(nextSplit, focus: slot, previewsOverride: cleanedPrevs);
    _scheduleTabsPersist(immediate: true);
    if (removed.kind == SplitPaneKind.session && removed.sessionId != null) {
      final sid = removed.sessionId!;
      if (!_sessionReferencedInSplit(state.split, sid)) {
        if (state.split.hasAnyExtra || state.openTabs.length > 1 || unsubscribeOnly) {
          await _detachOpenTab(
            sid,
            preserveIfNonEmpty: true,
            deleteFromDiskIfEmptyOrDeleted: !unsubscribeOnly,
            unsubscribeOnly: unsubscribeOnly,
          );
        }
      }
    }
  }

  Future<void> closeOtherTabsInSlot(SplitSlot slot, int keepIndex) async {
    final cur = state.split.tabsFor(slot);
    if (keepIndex < 0 || keepIndex >= cur.tabs.length) return;
    final keep = cur.tabs[keepIndex];
    final others = [for (var i = 0; i < cur.tabs.length; i++) if (i != keepIndex) cur.tabs[i]];
    _applyNormalizedSplit(state.split.withTabs(slot, SplitPaneTabs.single(keep)), focus: slot);
    for (final t in others) {
      if (t.kind == SplitPaneKind.session && t.sessionId != null && !_sessionReferencedInSplit(state.split, t.sessionId!)) {
        await _detachOpenTab(t.sessionId!, preserveIfNonEmpty: true, deleteFromDiskIfEmptyOrDeleted: true);
      }
    }
  }

  Future<void> closeOtherTopTabs(String keepSessionId) async {
    final others = [for (final id in state.openTabs) if (id != keepSessionId) id];
    for (final sid in others) {
      await _detachOpenTab(sid, preserveIfNonEmpty: true, deleteFromDiskIfEmptyOrDeleted: true);
    }
  }

  Future<void> closeActiveTab() async {
    if (state.split.hasAnyExtra) {
      final slot = state.split.focused;
      final tabs = state.split.tabsFor(slot);
      if (tabs.isNotEmpty) {
        await closeTabInSlot(slot, tabs.safeIndex);
        return;
      }
    }
    if (state.activeGroupId != null) {
      state = state.copyWith(clearActiveGroup: true);
      _scheduleTabsPersist();
      return;
    }
    final sid = state.activeSessionId;
    if (sid != null) {
      await _detachOpenTab(sid, preserveIfNonEmpty: true, deleteFromDiskIfEmptyOrDeleted: true);
    }
  }

  Future<void> newSessionInSlot(SplitSlot slot) async {
    final c = _client;
    if (c == null) return;
    final sid = await _openAndRegisterSession(c, workspace: state.workspace.trim(), activate: false);
    if (sid == null) return;
    final sp = _materializeTl(state.split);
    final nextTabs = sp.tabsFor(slot).upsertAndActivate(SplitPaneContent.session(sid));
    _applyNormalizedSplit(sp.withTabs(slot, nextTabs), focus: slot);
  }

  void openPreviewTabInSlot(SplitSlot slot, {PreviewTabKind? tab, String? sessionId}) {
    final cur = state.paneContentFor(slot);
    final sid = sessionId ?? cur?.sessionId ?? state.activeSessionId ?? state.openTabs.firstOrNull;
    if (sid == null) return;
    final curPrev = state.previews[sid] ?? const PreviewState();
    final nextPrev = curPrev.copyWith(visible: true, tab: tab ?? curPrev.tab);
    final sp = _materializeTl(state.split);
    final content = SplitPaneContent.preview(sid, tab: tab);
    final nextTabs = sp.tabsFor(slot).upsertAndActivate(content);
    _applyNormalizedSplit(
      sp.withTabs(slot, nextTabs),
      focus: slot,
      previewsOverride: Map<String, PreviewState>.of(state.previews)..[sid] = nextPrev,
    );
  }

  void splitContentToSlot(SplitPaneContent content, SplitSlot targetSlot, {SplitSlot? removeFromSlot, int? removeFromIndex}) {
    var sp = _materializeTl(state.split, excludeIfMultiple: removeFromSlot == null ? content : null);
    final prevCols = sp.activeColumns.length;
    final prevRows = sp.activeRows(targetSlot.col).length;
    if (removeFromSlot != null && removeFromIndex != null) {
      final src = sp.tabsFor(removeFromSlot);
      if (src.tabs.length > 1 && removeFromIndex >= 0 && removeFromIndex < src.tabs.length) {
        sp = sp.withTabs(removeFromSlot, src.removeAt(removeFromIndex));
      }
    }
    final dstTabs = sp.tabsFor(targetSlot).upsertAndActivate(content);
    sp = sp.withTabs(targetSlot, dstTabs);
    sp = _rebalanceNewSplitWeights(sp, targetSlot, prevCols: prevCols, prevRows: prevRows);
    _applyNormalizedSplit(sp, focus: targetSlot);
  }

  SplitGridState _rebalanceNewSplitWeights(
    SplitGridState sp,
    SplitSlot targetSlot, {
    required int prevCols,
    required int prevRows,
  }) {
    var next = sp;
    final nowCols = next.activeColumns.length;
    final activeCols = next.activeColumns;
    // colWeights 按物理列索引恒4项：按活跃列位置赋权、非活跃列留默认0.34。
    // 旧实现写死3项表([1/3,1/3,1/3]/[0.54,0.34,0.46])，再增加第4列时
    // normalizedColWeights 索引3越界抛错 -> 内容区整片灰屏。
    if (prevCols < 3 && nowCols == 3) {
      next = next.copyWith(colWeights: [
        for (var c = 0; c < 4; c++) activeCols.contains(c) ? 1.0 / 3.0 : 0.34,
      ]);
    } else if (prevCols < 2 && nowCols == 2) {
      next = next.copyWith(colWeights: [
        for (var c = 0; c < 4; c++)
          !activeCols.contains(c) ? 0.34 : (activeCols.first == c ? 0.54 : 0.46),
      ]);
    }
    final c = targetSlot.col;
    final nowRows = next.activeRows(c).length;
    if (nowRows != prevRows && nowRows >= 2) {
      final rw = [for (final row in next.rowWeights) List<double>.of(row)];
      rw[c] = [0.5, 0.5, 0.34];
      next = next.copyWith(rowWeights: rw);
    }
    return next;
  }

  void splitRightFrom(SplitSlot slot, SplitPaneContent content, {SplitSlot? removeFromSlot, int? removeFromIndex}) {
    var sp = _materializeTl(state.split);
    final prevCols = sp.activeColumns.length;
    if (removeFromSlot != null && removeFromIndex != null) {
      final src = sp.tabsFor(removeFromSlot);
      if (src.tabs.length > 1 && removeFromIndex >= 0 && removeFromIndex < src.tabs.length) {
        sp = sp.withTabs(removeFromSlot, src.removeAt(removeFromIndex));
      }
    }
    late final SplitSlot target;
    var prevRows = 0;
    final logicalIdx = sp.activeColumns.indexOf(slot.col);
    if (sp.activeColumns.length < 4 && logicalIdx >= 0) {
      final inserted = _insertColumnAtIndex(sp, logicalIdx + 1, slot.row);
      sp = inserted.split;
      target = inserted.target;
      prevRows = 0;
    } else {
      target = SplitSlot.at(3, slot.row);
      prevRows = sp.activeRows(target.col).length;
    }
    sp = sp.withTabs(target, sp.tabsFor(target).upsertAndActivate(content));
    sp = _rebalanceNewSplitWeights(sp, target, prevCols: prevCols, prevRows: prevRows);
    _applyNormalizedSplit(sp, focus: target);
  }

  void splitDownFrom(SplitSlot slot, SplitPaneContent content, {SplitSlot? removeFromSlot, int? removeFromIndex}) {
    var sp = _materializeTl(state.split);
    final prevCols = sp.activeColumns.length;
    if (removeFromSlot != null && removeFromIndex != null) {
      final src = sp.tabsFor(removeFromSlot);
      if (src.tabs.length > 1 && removeFromIndex >= 0 && removeFromIndex < src.tabs.length) {
        sp = sp.withTabs(removeFromSlot, src.removeAt(removeFromIndex));
      }
    }
    final c = slot.col;
    final prevRows = sp.activeRows(c).length;
    final target = SplitSlot.at(c, (slot.row + 1).clamp(0, 2));
    sp = sp.withTabs(target, sp.tabsFor(target).upsertAndActivate(content));
    sp = _rebalanceNewSplitWeights(sp, target, prevCols: prevCols, prevRows: prevRows);
    _applyNormalizedSplit(sp, focus: target);
  }

  void setSplitRatios({double? colRatio, double? leftRowRatio, double? rightRowRatio}) {
    state = state.copyWith(
      split: state.split.copyWith(colRatio: colRatio?.clamp(0.15, 0.85), leftRowRatio: leftRowRatio?.clamp(0.15, 0.85), rightRowRatio: rightRowRatio?.clamp(0.15, 0.85)),
    );
    _scheduleTabsPersist();
  }

  void setSplitColWeights(List<double> weights) {
    if (weights.length == 4) {
      state = state.copyWith(split: state.split.copyWith(colWeights: List<double>.unmodifiable(weights)));
      _scheduleTabsPersist();
    }
  }

  void setSplitRowWeights(int col, List<double> weights) {
    if (col < 0 || col > 3 || weights.length != 3) return;
    final rw = [for (final r in state.split.rowWeights) List<double>.of(r)]..[col] = List<double>.of(weights);
    state = state.copyWith(split: state.split.copyWith(rowWeights: rw));
    _scheduleTabsPersist();
  }

  void openAgentInSplit(String sessionId, String agentId, {String? title, SplitSlot slot = SplitSlot.tr}) {
    final sp = _materializeTl(state.split), item = SplitPaneContent.agent(sessionId, agentId, title: (title ?? '').trim());
    state = state.copyWith(settingsOpen: false);
    _applyNormalizedSplit(sp.withTabs(slot, sp.tabsFor(slot).upsertAndActivate(item)), focus: slot);
  }

  void toggleRightSlotMode(SplitSlot slot) {
    final cols = state.split.activeColumns;
    if (slot.col <= 0 || (cols.isNotEmpty && slot.col != cols.last)) return;
    final cur = state.paneContentFor(slot);
    if (cur == null) return;
    final sp = _materializeTl(state.split), targetSid = cur.sessionId ?? state.activeSessionId;
    if (cur.kind == SplitPaneKind.preview) {
      final alt = state.openTabs.where((id) => id != targetSid).firstOrNull ?? targetSid;
      final fallback = sp.savedChatFor(slot) ?? (alt != null ? SplitPaneContent.session(alt) : null);
      if (fallback == null) return closeSplitSlot(slot);
      _applyNormalizedSplit(_withSavedChat(sp.withTabs(slot, sp.tabsFor(slot).replaceActive(fallback)), slot, null), focus: slot);
    } else if (targetSid != null) {
      final curPrev = state.previews[targetSid] ?? const PreviewState();
      final next = _withSavedChat(sp.withTabs(slot, sp.tabsFor(slot).replaceActive(SplitPaneContent.preview(targetSid))), slot, cur);
      _applyNormalizedSplit(next, focus: slot, previewsOverride: Map<String, PreviewState>.of(state.previews)..[targetSid] = curPrev.copyWith(visible: true));
    }
  }

  void closeSplitSlot(SplitSlot slot) {
    final sp = state.split, cur = state.paneContentFor(slot);
    final nextSplit = sp.withTabs(slot, const SplitPaneTabs()).withSavedChat(slot, null);
    var nextPrevs = _cleanupOrphanPanePreview(nextSplit, cur, state.previews);
    if (slot.col > 0 && cur?.kind == SplitPaneKind.preview && (cur?.previewKey == null) && !SplitSlot.values.any((s) => s != slot && sp.tabsFor(s).active?.kind == SplitPaneKind.preview)) {
      final sid = cur?.sessionId ?? state.activeSessionId, prev = sid != null ? state.previews[sid] : null;
      if (sid != null && prev?.visible == true) {
        nextPrevs = (nextPrevs ?? Map<String, PreviewState>.of(state.previews))
          ..[sid] = prev!.copyWith(visible: false, expanded: false);
      }
    }
    _applyNormalizedSplit(nextSplit, focus: sp.focused == slot ? null : sp.focused, previewsOverride: nextPrevs);
  }

  Future<SplitPaneContent?> _resolveDroppedPane(ZiPaneDragPayload payload) async {
    switch (payload.kind) {
      case 'tab' when payload.content != null: return payload.content;
      case 'session' when payload.sessionId != null:
        final sid = payload.sessionId!;
        if (!state.openTabs.contains(sid)) { try { await _client?.subscribe(sid); } catch (_) {} state = state.copyWith(openTabs: [...state.openTabs, sid]); }
        return SplitPaneContent.session(sid);
      case 'saved' when payload.savedName != null:
        final existing = _findOpenTabByName(payload.savedName!, payload.workspace);
        if (existing != null) return SplitPaneContent.session(existing);
        final c = _client, targetWs = (payload.workspace?.isNotEmpty == true) ? payload.workspace! : state.workspace.trim();
        final sid = c == null ? null : await _openAndRegisterSession(c, workspace: targetWs, resumeName: payload.sessionDir?.isNotEmpty == true ? null : payload.savedName, sessionDir: payload.sessionDir);
        return sid != null ? SplitPaneContent.session(sid) : null;
      case 'workspace' when payload.workspace != null:
        final c = _client;
        final sid = c == null ? null : await _openAndRegisterSession(c, workspace: payload.workspace!, activate: false);
        return sid != null ? SplitPaneContent.session(sid) : null;
      case 'bot' when payload.botKey != null:
        final existing = state.openTabs.where((id) => state.botSessionKeys[id] == payload.botKey).firstOrNull;
        if (existing != null) return SplitPaneContent.session(existing);
        final bot = state.findBotByKey(payload.botKey!), sid = (bot != null && _client != null) ? await _openAndRegisterBotSession(bot) : null;
        return sid != null ? SplitPaneContent.session(sid) : null;
      case 'group' when payload.groupId != null:
        final gid = payload.groupId!;
        if (state.groupViews[gid] == null && !(await _subscribeAndStoreGroup(gid))) return null;
        return SplitPaneContent.group(gid);
      case 'subagent' when payload.sessionId != null && payload.agentId != null:
        return SplitPaneContent.agent(payload.sessionId!, payload.agentId!, title: payload.title);
      default: return null;
    }
  }

  Future<void> dropToSplitSlot(
    SplitSlot slot,
    ZiPaneDragPayload payload, {
    int? insertAtIndex,
    bool insertRightCol = false,
    bool insertTopRow = false,
    bool moveColumn = false,
    int? insertColumnIndex,
  }) async {
    state = state.copyWith(settingsOpen: false);
    if (payload.kind == 'preview_tab' && payload.previewTab != null) {
      await _dropPreviewTabToSplit(
        slot,
        payload,
        insertAtIndex: insertAtIndex,
        insertRightCol: insertRightCol,
        insertTopRow: insertTopRow,
        insertColumnIndex: insertColumnIndex,
      );
      return;
    }
    if (payload.kind == 'slot' && payload.sourceSlot != null) {
      final srcSlot = payload.sourceSlot!;
      // 缝隙插入新列时落点 slot 指向缝隙右侧已有窗格：源窗格恰是右邻窗格时
      // srcSlot == slot，若不豁免 insertColumnIndex 会被当作原地放下直接吞掉
      // （从右窗格向中间插入无效、左缘/右缘却正常）。
      if (srcSlot == slot && !insertRightCol && !insertTopRow && !moveColumn && insertColumnIndex == null) return;
      var sp = _materializeTl(state.split);
      final srcTabs = sp.tabsFor(srcSlot);
      if (srcTabs.isEmpty) return;
      if (moveColumn) {
        final moved = _reorderColumn(sp, srcSlot, slot.col);
        _applyNormalizedSplit(moved.split, focus: moved.movedSlot);
        return;
      }
      final srcSaved = sp.savedChatFor(srcSlot);
      final prevCols = sp.activeColumns.length;
      if (insertColumnIndex != null) {
        sp = sp.withTabs(srcSlot, const SplitPaneTabs()).withSavedChat(srcSlot, null);
        if (sp.activeColumns.length < 4) {
          final inserted = _insertColumnAtIndex(sp, insertColumnIndex, slot.row);
          sp = _withSavedChat(inserted.split.withTabs(inserted.target, srcTabs), inserted.target, srcSaved);
          sp = _rebalanceNewSplitWeights(sp, inserted.target, prevCols: prevCols, prevRows: 0);
          _applyNormalizedSplit(sp, focus: inserted.target);
        } else {
          final next = _withSavedChat(
            _withSavedChat(sp.withTabs(slot, srcTabs).withTabs(srcSlot, sp.tabsFor(slot)), slot, srcSaved),
            srcSlot,
            sp.savedChatFor(slot),
          );
          final rebalanced = _rebalanceNewSplitWeights(next, slot, prevCols: prevCols, prevRows: sp.activeRows(slot.col).length);
          _applyNormalizedSplit(rebalanced, focus: slot);
        }
        return;
      }
      if (insertRightCol) {
        sp = sp.withTabs(srcSlot, const SplitPaneTabs()).withSavedChat(srcSlot, null);
        if (sp.activeRows(2).isEmpty) sp = _moveColumn(sp, 3, 2);
        final prevRows = sp.activeRows(3).length;
        sp = _withSavedChat(sp.withTabs(SplitSlot.tr, srcTabs), SplitSlot.tr, srcSaved);
        sp = _rebalanceNewSplitWeights(sp, SplitSlot.tr, prevCols: prevCols, prevRows: prevRows);
        _applyNormalizedSplit(sp, focus: SplitSlot.tr);
        return;
      }
      if (insertTopRow) {
        sp = sp.withTabs(srcSlot, const SplitPaneTabs()).withSavedChat(srcSlot, null);
        final c = slot.col;
        final prevRows = sp.activeRows(c).length;
        final top = SplitSlot.at(c, 0);
        for (var r = 2; r >= 1; r--) {
          final srcR = SplitSlot.at(c, r - 1), dstR = SplitSlot.at(c, r);
          if (sp.tabsFor(dstR).isEmpty && sp.tabsFor(srcR).isNotEmpty) sp = _moveSlot(sp, srcR, dstR);
        }
        sp = _withSavedChat(sp.withTabs(top, srcTabs), top, srcSaved);
        sp = _rebalanceNewSplitWeights(sp, top, prevCols: prevCols, prevRows: prevRows);
        _applyNormalizedSplit(sp, focus: top);
        return;
      }
      final prevRows = sp.activeRows(slot.col).length;
      final next = _withSavedChat(
        _withSavedChat(sp.withTabs(slot, srcTabs).withTabs(srcSlot, sp.tabsFor(slot)), slot, srcSaved),
        srcSlot,
        sp.savedChatFor(slot),
      );
      final rebalanced = _rebalanceNewSplitWeights(next, slot, prevCols: prevCols, prevRows: prevRows);
      _applyNormalizedSplit(rebalanced, focus: slot);
      return;
    }
    if (payload.kind == 'tab' && payload.sourceSlot != null && payload.content != null) {
      final srcSlot = payload.sourceSlot!, item = payload.content!;
      // 同上：中缝落点的 slot 是缝隙右邻窗格，源标签来自该窗格时 srcSlot == slot，
      // 必须先插入新列再落位，不能走同窗格标签重排的早返回（视频复现：右窗格标签
      // 放中缝无反应，放左缘却能新建最左列）。
      if (srcSlot == slot && !insertRightCol && !insertTopRow && insertColumnIndex == null) {
        if (payload.tabIndex != null) {
          final targetIdx = insertAtIndex ?? (state.split.tabsFor(slot).tabs.length - 1);
          if (targetIdx >= 0 && payload.tabIndex != targetIdx) {
            reorderTabInSlot(slot, payload.tabIndex!, targetIdx);
          }
        }
        return;
      }
      var sp = _materializeTl(state.split);
      final prevCols = sp.activeColumns.length, srcTabs = sp.tabsFor(srcSlot);
      final rmIdx = payload.tabIndex != null && payload.tabIndex! >= 0 && payload.tabIndex! < srcTabs.tabs.length && srcTabs.tabs[payload.tabIndex!].sameTarget(item)
          ? payload.tabIndex!
          : srcTabs.tabs.indexWhere((t) => t.sameTarget(item));
      if (rmIdx >= 0) sp = sp.withTabs(srcSlot, srcTabs.removeAt(rmIdx));
      late final SplitSlot targetSlot;
      if (insertColumnIndex != null && sp.activeColumns.length < 4) {
        final inserted = _insertColumnAtIndex(sp, insertColumnIndex, slot.row);
        sp = inserted.split;
        targetSlot = inserted.target;
      } else if (insertRightCol && sp.activeRows(1).isEmpty) {
        sp = _moveColumn(sp, 2, 1);
        targetSlot = slot;
      } else if (insertTopRow) {
        final c = slot.col;
        for (var r = 2; r >= 1; r--) {
          final srcR = SplitSlot.at(c, r - 1), dstR = SplitSlot.at(c, r);
          if (sp.tabsFor(dstR).isEmpty && sp.tabsFor(srcR).isNotEmpty) sp = _moveSlot(sp, srcR, dstR);
        }
        targetSlot = SplitSlot.at(slot.col, 0);
      } else {
        targetSlot = slot;
      }
      final prevRows = sp.activeRows(targetSlot.col).length;
      var dstTabs = sp.tabsFor(targetSlot).upsertAndActivate(item);
      if (insertAtIndex != null) dstTabs = dstTabs.reorder(dstTabs.safeIndex, insertAtIndex);
      sp = _rebalanceNewSplitWeights(sp.withTabs(targetSlot, dstTabs), targetSlot, prevCols: prevCols, prevRows: prevRows);
      _applyNormalizedSplit(sp, focus: targetSlot);
      return;
    }
    final resolved = await _resolveDroppedPane(payload);
    if (resolved == null) return;
    final fromSinglePaneSplit = !state.split.hasAnyExtra && (slot != SplitSlot.tl || insertTopRow);
    var sp = _materializeTl(state.split, excludeIfMultiple: fromSinglePaneSplit ? resolved : null);
    final prevCols = sp.activeColumns.length;
    // insertColumnIndex（缝隙插入新列/左缘新增）此前在本通用分支被忽略：落点 slot
    // 指向已有窗格时直接 upsert 为其新标签（如两列时放中缝 -> 变成右窗格的标签，
    // 看起来"放中间无效"）。与 tab/preview_tab 分支一致，先插入新列再落位。
    late final SplitSlot targetSlot;
    if (insertColumnIndex != null && sp.activeColumns.length < 4) {
      final inserted = _insertColumnAtIndex(sp, insertColumnIndex, slot.row);
      sp = inserted.split;
      targetSlot = inserted.target;
    } else if (insertRightCol && sp.activeRows(1).isEmpty) {
      sp = _moveColumn(sp, 2, 1);
      targetSlot = slot;
    } else if (insertTopRow) {
      final c = slot.col;
      for (var r = 2; r >= 1; r--) {
        final srcR = SplitSlot.at(c, r - 1), dstR = SplitSlot.at(c, r);
        if (sp.tabsFor(dstR).isEmpty && sp.tabsFor(srcR).isNotEmpty) sp = _moveSlot(sp, srcR, dstR);
      }
      targetSlot = SplitSlot.at(slot.col, 0);
    } else {
      targetSlot = slot;
    }
    final prevRows = sp.activeRows(targetSlot.col).length;
    var dstTabs = sp.tabsFor(targetSlot).upsertAndActivate(resolved);
    if (insertAtIndex != null) dstTabs = dstTabs.reorder(dstTabs.safeIndex, insertAtIndex);
    sp = _rebalanceNewSplitWeights(sp.withTabs(targetSlot, dstTabs), targetSlot, prevCols: prevCols, prevRows: prevRows);
    _applyNormalizedSplit(sp, focus: targetSlot);
  }

  void movePreviewTabToStore(
    PreviewTabState tab, {
    required String fromKey,
    required String toKey,
    SplitSlot? sourceSlot,
    String? insertBeforeTabId,
  }) {
    if (fromKey == toKey) return;
    final src = state.previews[fromKey] ?? const PreviewState();
    final dst = state.previews[toKey] ?? const PreviewState();
    final srcTabs = src.effectiveTabs.where((t) => t.id != tab.id).toList();
    final movedId = tab.id == 'tab_0' ? _nextPreviewTabId() : tab.id;
    final moved = tab.id == movedId ? tab : tab.copyWith(id: movedId);
    final dstTabs = List<PreviewTabState>.of(dst.tabs.where((t) => t.id != moved.id));
    final insertIdx = insertBeforeTabId != null ? dstTabs.indexWhere((t) => t.id == insertBeforeTabId) : -1;
    if (insertIdx >= 0) {
      dstTabs.insert(insertIdx, moved);
    } else {
      dstTabs.add(moved);
    }

    final prevs = Map<String, PreviewState>.of(state.previews);
    var sp = state.split;
    if (srcTabs.isEmpty) {
      if (fromKey.startsWith('pane:')) {
        prevs.remove(fromKey);
      } else {
        prevs[fromKey] = src.copyWith(visible: false, expanded: false, tabs: const [], activeTabId: '');
      }
      if (sourceSlot != null) {
        final slotTabs = sp.tabsFor(sourceSlot);
        final rmIdx = slotTabs.tabs.indexWhere((c) => c.kind == SplitPaneKind.preview && (c.previewKey ?? c.sessionId ?? '_default') == fromKey);
        if (rmIdx >= 0) sp = sp.withTabs(sourceSlot, slotTabs.removeAt(rmIdx));
      }
    } else {
      final nextSrcActive = src.activeTabId == tab.id ? srcTabs.first.id : src.activeTabId;
      prevs[fromKey] = src.copyWith(tabs: srcTabs, activeTabId: nextSrcActive);
    }
    prevs[toKey] = dst.copyWith(visible: true, tabs: dstTabs, activeTabId: moved.id);
    _applyNormalizedSplit(sp, previewsOverride: prevs);
  }

  Future<void> _dropPreviewTabToSplit(
    SplitSlot slot,
    ZiPaneDragPayload payload, {
    int? insertAtIndex,
    bool insertRightCol = false,
    bool insertTopRow = false,
    int? insertColumnIndex,
  }) async {
    final tab = payload.previewTab!;
    final sid = (payload.sessionId != null && payload.sessionId != '_default')
        ? payload.sessionId!
        : (state.activeSessionId ?? '_default');
    final sourceStoreKey = payload.previewStoreKey ?? sid;
    final sourceSlot = payload.sourceSlot;
    final srcPr = state.previews[sourceStoreKey] ?? const PreviewState();
    final remainingTabs = srcPr.effectiveTabs.where((t) => t.id != tab.id).toList();

    // 同一单标签预览窗格原地放下时不产生无意义拆分（插入新列不算原地放下）
    if (sourceSlot != null && remainingTabs.isEmpty && sourceSlot == slot && !insertRightCol && !insertTopRow && insertColumnIndex == null && state.split.tabsFor(sourceSlot).tabs.length <= 1) {
      return;
    }

    var sp = _materializeTl(state.split);
    final prevs = Map<String, PreviewState>.of(state.previews);
    final wasSinglePaneWithDockedPreview = !state.split.hasAnyExtra && sourceSlot == null && srcPr.visible;

    final SplitPaneContent item;
    if (tab.tab == PreviewTabKind.agent && (tab.focusedAgentId?.isNotEmpty ?? false) && sid != '_default') {
      item = SplitPaneContent.agent(sid, tab.focusedAgentId!, title: tab.title);
      if (remainingTabs.isEmpty) {
        if (sourceStoreKey.startsWith('pane:')) {
          prevs.remove(sourceStoreKey);
        } else {
          prevs[sourceStoreKey] = srcPr.copyWith(visible: false, expanded: false, tabs: const [], activeTabId: '');
        }
        if (sourceSlot != null) {
          final srcTabs = sp.tabsFor(sourceSlot);
          final rmIdx = srcTabs.tabs.indexWhere((c) => c.kind == SplitPaneKind.preview && (c.previewKey ?? c.sessionId ?? '_default') == sourceStoreKey);
          if (rmIdx >= 0) sp = sp.withTabs(sourceSlot, srcTabs.removeAt(rmIdx));
        }
      } else {
        final nextSrcActive = srcPr.activeTabId == tab.id ? remainingTabs.first.id : srcPr.activeTabId;
        prevs[sourceStoreKey] = srcPr.copyWith(tabs: remainingTabs, activeTabId: nextSrcActive);
        if (wasSinglePaneWithDockedPreview && sid != '_default') {
          final dockedSlot = (slot == SplitSlot.tr && !insertRightCol && !insertTopRow) ? SplitSlot.tc : SplitSlot.tr;
          sp = sp.withTabs(
            dockedSlot,
            sp.tabsFor(dockedSlot).upsertAndActivate(
                  SplitPaneContent.preview(
                    sid,
                    previewKey: sourceStoreKey == sid ? null : sourceStoreKey,
                    title: remainingTabs.first.title,
                  ),
                ),
          );
        }
      }
    } else if (wasSinglePaneWithDockedPreview && remainingTabs.isEmpty && slot == SplitSlot.tr && !insertRightCol && !insertTopRow && sid != '_default') {
      item = SplitPaneContent.preview(
        sid,
        tab: tab.tab,
        previewKey: sourceStoreKey == sid ? null : sourceStoreKey,
        title: tab.title,
      );
    } else {
      final detachedId = tab.id == 'tab_0' ? _nextPreviewTabId() : tab.id;
      final detachedTab = tab.id == detachedId ? tab : tab.copyWith(id: detachedId);
      final newKey = 'pane:$detachedId';
      prevs[newKey] = PreviewState(visible: true, tabs: [detachedTab], activeTabId: detachedId);

      if (sourceStoreKey != '__cross_window__') {
        if (remainingTabs.isEmpty) {
          if (sourceStoreKey.startsWith('pane:')) {
            prevs.remove(sourceStoreKey);
          } else {
            prevs[sourceStoreKey] = srcPr.copyWith(visible: false, expanded: false, tabs: const [], activeTabId: '');
          }
          if (sourceSlot != null) {
            final srcTabs = sp.tabsFor(sourceSlot);
            final rmIdx = srcTabs.tabs.indexWhere((c) => c.kind == SplitPaneKind.preview && (c.previewKey ?? c.sessionId ?? '_default') == sourceStoreKey);
            if (rmIdx >= 0) sp = sp.withTabs(sourceSlot, srcTabs.removeAt(rmIdx));
          }
        } else {
          final nextSrcActive = srcPr.activeTabId == tab.id ? remainingTabs.first.id : srcPr.activeTabId;
          prevs[sourceStoreKey] = srcPr.copyWith(tabs: remainingTabs, activeTabId: nextSrcActive);
          if (wasSinglePaneWithDockedPreview && sid != '_default') {
            final dockedSlot = (slot == SplitSlot.tr && !insertRightCol && !insertTopRow) ? SplitSlot.tc : SplitSlot.tr;
            sp = sp.withTabs(
              dockedSlot,
              sp.tabsFor(dockedSlot).upsertAndActivate(
                    SplitPaneContent.preview(
                      sid,
                      previewKey: sourceStoreKey == sid ? null : sourceStoreKey,
                      title: remainingTabs.first.title,
                    ),
                  ),
            );
          }
        }
      }
      item = SplitPaneContent.preview(sid, tab: detachedTab.tab, previewKey: newKey, title: detachedTab.title);
    }

    final prevCols = sp.activeColumns.length;
    late final SplitSlot targetSlot;
    if (insertColumnIndex != null && sp.activeColumns.length < 4) {
      final inserted = _insertColumnAtIndex(sp, insertColumnIndex, slot.row);
      sp = inserted.split;
      targetSlot = inserted.target;
    } else if (insertRightCol && sp.activeRows(1).isEmpty) {
      sp = _moveColumn(sp, 2, 1);
      targetSlot = slot;
    } else if (insertTopRow) {
      final c = slot.col;
      for (var r = 2; r >= 1; r--) {
        final srcR = SplitSlot.at(c, r - 1), dstR = SplitSlot.at(c, r);
        if (sp.tabsFor(dstR).isEmpty && sp.tabsFor(srcR).isNotEmpty) sp = _moveSlot(sp, srcR, dstR);
      }
      targetSlot = SplitSlot.at(slot.col, 0);
    } else {
      targetSlot = slot;
    }
    final prevRows = sp.activeRows(targetSlot.col).length;
    var dstTabs = sp.tabsFor(targetSlot).upsertAndActivate(item);
    if (insertAtIndex != null) dstTabs = dstTabs.reorder(dstTabs.safeIndex, insertAtIndex);
    sp = _rebalanceNewSplitWeights(sp.withTabs(targetSlot, dstTabs), targetSlot, prevCols: prevCols, prevRows: prevRows);
    _applyNormalizedSplit(sp, focus: targetSlot, previewsOverride: prevs);
  }

  Future<void> splitPreviewTab(
    PreviewTabState tab, {
    required bool right,
    String? sessionId,
    String? previewStoreKey,
    SplitSlot? sourceSlot,
  }) async {
    final sid = (sessionId != null && sessionId != '_default') ? sessionId : (state.activeSessionId ?? '_default');
    final payload = ZiPaneDragPayload.previewTab(
      sid,
      tab,
      previewStoreKey: previewStoreKey ?? sid,
      sourceSlot: sourceSlot,
    );
    if (sourceSlot == null) {
      if (right) {
        final srcPr = state.previews[previewStoreKey ?? sid] ?? const PreviewState();
        final multi = srcPr.effectiveTabs.length > 1;
        await _dropPreviewTabToSplit(
          SplitSlot.tr,
          payload,
          insertRightCol: multi && state.split.activeColumns.length >= 2,
        );
      } else {
        await _dropPreviewTabToSplit(SplitSlot.bl, payload);
      }
      return;
    }
    final sp = _materializeTl(state.split);
    if (right) {
      final logicalIdx = sp.activeColumns.indexOf(sourceSlot.col);
      if (sp.activeColumns.length < 4 && logicalIdx >= 0) {
        await _dropPreviewTabToSplit(sourceSlot, payload, insertColumnIndex: logicalIdx + 1);
      } else {
        // 三列已满或源列不在活跃列中：回退到既有空位优先落点（含 insertRightCol 语义）。
        late final SplitSlot target;
        var insertRightCol = false;
        var found = SplitSlot.at(3, sourceSlot.row);
        for (var c = 0; c < 4; c++) {
          if (c != sourceSlot.col && sp.activeRows(c).isEmpty) {
            found = SplitSlot.at(c, sourceSlot.row);
            break;
          }
        }
        target = found;
        await _dropPreviewTabToSplit(target, payload, insertRightCol: insertRightCol);
      }
    } else {
      await _dropPreviewTabToSplit(SplitSlot.at(sourceSlot.col, (sourceSlot.row + 1).clamp(0, 2)), payload);
    }
  }

  Future<void> openPreviewTabInNewWindow(
    PreviewTabState tab, {
    String? sessionId,
    String? previewStoreKey,
    SplitSlot? sourceSlot,
    bool detachFromCurrent = false,
  }) async {
    final sid = (sessionId != null && sessionId != '_default') ? sessionId : state.activeSessionId;
    if (tab.tab == PreviewTabKind.agent && (tab.focusedAgentId?.isNotEmpty ?? false) && sid != null) {
      final args = <String>[
        '--new-window',
        '--open-agent=$sid:${tab.focusedAgentId!}',
        if (tab.title.isNotEmpty) '--title=${tab.title}',
      ];
      if (!await ZiWindowBridge.spawnNewWindow(args)) {
        showToast('无法在新窗口中打开');
        return;
      }
    } else {
      String? specPath;
      try {
        final f = File('${Directory.systemTemp.path}${Platform.pathSeparator}ziagent_preview_${DateTime.now().microsecondsSinceEpoch}.json');
        await f.writeAsString(jsonEncode(tab.toLaunchJson()));
        specPath = f.path;
      } catch (_) {}
      final args = <String>[
        '--new-window',
        '--open-preview=${tab.tab.name}',
        if (sid != null) '--session=$sid',
        if (tab.title.isNotEmpty) '--title=${tab.title}',
        if (specPath != null) '--preview-spec=$specPath',
      ];
      if (!await ZiWindowBridge.spawnNewWindow(args)) {
        if (specPath != null) {
          try { await File(specPath).delete(); } catch (_) {}
        }
        showToast('无法在新窗口中打开');
        return;
      }
    }
    if (!detachFromCurrent) return;
    final storeKey = previewStoreKey ?? sid ?? '_default';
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
      if (sourceSlot != null) {
        final slotTabs = sp.tabsFor(sourceSlot);
        final rmIdx = slotTabs.tabs.indexWhere((c) => c.kind == SplitPaneKind.preview && (c.previewKey ?? c.sessionId ?? '_default') == storeKey);
        if (rmIdx >= 0) sp = sp.withTabs(sourceSlot, slotTabs.removeAt(rmIdx));
      }
    } else {
      final nextActive = src.activeTabId == tab.id ? rem.first.id : src.activeTabId;
      prevs[storeKey] = src.copyWith(tabs: rem, activeTabId: nextActive);
    }
    _applyNormalizedSplit(sp, previewsOverride: prevs);
  }

  Future<void> openNewBlankWindow() async { if (!await ZiWindowBridge.spawnNewWindow(const ['--new-window', '--fresh'])) showToast('无法打开新窗口'); }

  Future<void> openTabInNewWindow(SplitPaneContent content, {SplitSlot? sourceSlot, int? tabIndex, bool detachFromCurrent = false}) async {
    if (content.kind == SplitPaneKind.preview) {
      final storeKey = content.previewKey ?? content.sessionId ?? state.activeSessionId ?? '_default';
      final pr = state.previews[storeKey];
      if (pr != null && pr.tabs.isNotEmpty) {
        await openPreviewTabInNewWindow(
          pr.activeTab,
          sessionId: content.sessionId,
          previewStoreKey: storeKey,
          sourceSlot: sourceSlot,
          detachFromCurrent: detachFromCurrent && (pr.tabs.length > 1 || _totalOpenTabCount() > 1 || sourceSlot != null),
        );
        return;
      }
    }
    final args = <String>['--new-window'];
    switch (content.kind) {
      case SplitPaneKind.session when content.sessionId != null: _flushSessionDraftSync(content.sessionId!); args.add('--attach-session=${content.sessionId!}');
      case SplitPaneKind.group when content.groupId != null: args.add('--open-group=${content.groupId!}');
      case SplitPaneKind.agent when content.sessionId != null && content.agentId != null: args.add('--open-agent=${content.sessionId!}:${content.agentId!}'); if (content.title.isNotEmpty) args.add('--title=${content.title}');
      case SplitPaneKind.preview when content.sessionId != null: final tab = content.previewTab ?? state.previews[content.sessionId!]?.tab ?? PreviewTabKind.terminal; args.addAll(['--open-preview=${tab.name}', '--session=${content.sessionId!}']);
      default: args.add('--fresh');
    }
    if (!await ZiWindowBridge.spawnNewWindow(args)) { showToast('无法在新窗口中打开'); return; }
    if (!detachFromCurrent || _totalOpenTabCount() <= 1) return;
    if (sourceSlot != null && tabIndex != null && state.split.hasAnyExtra) { await closeTabInSlot(sourceSlot, tabIndex, unsubscribeOnly: true); }
    else if (content.kind == SplitPaneKind.session && content.sessionId != null) { await _detachOpenTab(content.sessionId!, preserveIfNonEmpty: true, deleteFromDiskIfEmptyOrDeleted: false, unsubscribeOnly: true); }
    else if (content.kind == SplitPaneKind.group && state.activeGroupId == content.groupId) { state = state.copyWith(clearActiveGroup: true); }
  }

  Future<void> openSavedInNewWindow(SavedSessionEntry entry) async {
    final args = <String>['--new-window', if (entry.sessionId != null && entry.sessionId!.isNotEmpty) '--attach-session=${entry.sessionId!}' else ...['--open-saved=${entry.name}', if (entry.workspace.isNotEmpty) '--workspace=${entry.workspace}', if (entry.sessionDir.isNotEmpty) '--session-dir=${entry.sessionDir}']];
    if (!await ZiWindowBridge.spawnNewWindow(args)) showToast('无法在新窗口中打开历史会话');
  }

  Future<void> openBotInNewWindow(BotSummaryView bot) async { if (!await ZiWindowBridge.spawnNewWindow(['--new-window', '--open-bot=${bot.key}'])) showToast('无法在新窗口中打开 Bot'); }
  Future<void> openGroupInNewWindow(String groupId) async { if (!await ZiWindowBridge.spawnNewWindow(['--new-window', '--open-group=$groupId'])) showToast('无法在新窗口中打开群聊'); }
}
