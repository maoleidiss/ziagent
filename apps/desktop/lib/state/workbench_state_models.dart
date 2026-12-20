part of 'workbench_state.dart';

enum PreviewTabKind { browser, office, image, terminal, text, group, agent }

enum PreviewViewMode { preview, split, source, diff, hex }

enum SplitSlot {
tl(0, 0),
tc(1, 0),
t2(2, 0),
tr(3, 0),
ml(0, 1),
mc(1, 1),
m2(2, 1),
mr(3, 1),
bl(0, 2),
bc(1, 2),
b2(2, 2),
br(3, 2);

  const SplitSlot(this.col, this.row);
  final int col;
  final int row;
static const List<List<SplitSlot>> grid = [
[tl, ml, bl],
[tc, mc, bc],
[t2, m2, b2],
[tr, mr, br],
];

static SplitSlot at(int col, int row) => grid[col.clamp(0, 3)][row.clamp(0, 2)];
}

enum SplitPaneKind { session, agent, preview, group }

class SplitPaneContent {
  const SplitPaneContent({
    required this.kind,
    this.sessionId,
    this.agentId,
    this.groupId,
    this.previewTab,
    this.previewTabId,
    this.previewKey,
    this.title = '',
  });

  const SplitPaneContent.session(String sid) : this(kind: SplitPaneKind.session, sessionId: sid);
  const SplitPaneContent.agent(String sid, String aid, {String title = ''})
      : this(kind: SplitPaneKind.agent, sessionId: sid, agentId: aid, title: title);
  const SplitPaneContent.preview(String sid, {PreviewTabKind? tab, String? previewTabId, String? previewKey, String title = ''})
      : this(kind: SplitPaneKind.preview, sessionId: sid, previewTab: tab, previewTabId: previewTabId, previewKey: previewKey, title: title);
  const SplitPaneContent.group(String gid) : this(kind: SplitPaneKind.group, groupId: gid);

  final SplitPaneKind kind;
  final String? sessionId, agentId, groupId, previewKey, previewTabId;
  final PreviewTabKind? previewTab;
  final String title;

  String get identityKey => switch (kind) {
        SplitPaneKind.session => 'ses:${sessionId ?? ''}',
        SplitPaneKind.group => 'grp:${groupId ?? ''}',
        SplitPaneKind.agent => 'agt:${sessionId ?? ''}:${agentId ?? ''}',
        SplitPaneKind.preview => (previewTabId != null && previewTabId!.isNotEmpty)
            ? 'prv:${sessionId ?? ''}:${previewKey ?? ''}:$previewTabId'
            : 'prv:${sessionId ?? ''}:${previewKey ?? previewTab?.name ?? 'auto'}',
      };

  bool sameTarget(SplitPaneContent other) => kind == other.kind && identityKey == other.identityKey;

  Map<String, Object?> toJson() => {
        'kind': kind.name,
        if (sessionId != null && sessionId!.isNotEmpty) 'session_id': sessionId,
        if (agentId != null && agentId!.isNotEmpty) 'agent_id': agentId,
        if (groupId != null && groupId!.isNotEmpty) 'group_id': groupId,
        if (previewTab != null) 'preview_tab': previewTab!.name,
        if (previewTabId != null && previewTabId!.isNotEmpty) 'preview_tab_id': previewTabId,
        if (previewKey != null && previewKey!.isNotEmpty) 'preview_key': previewKey,
        if (title.isNotEmpty) 'title': title,
      };

  static SplitPaneContent? fromMap(Map<Object?, Object?> m, {String Function(String oldSid)? remapSessionId}) {
    final kindRaw = (m['kind'] ?? '').toString();
    final kind = SplitPaneKind.values.cast<SplitPaneKind?>().firstWhere((k) => k?.name == kindRaw, orElse: () => null);
    if (kind == null) return null;
    final rawSid = m['session_id']?.toString();
    final sid = (rawSid != null && rawSid.isNotEmpty) ? (remapSessionId != null ? remapSessionId(rawSid) : rawSid) : null;
    final aid = m['agent_id']?.toString();
    final gid = m['group_id']?.toString();
    final ptRaw = m['preview_tab']?.toString();
    final pt = ptRaw == null ? null : PreviewTabKind.values.cast<PreviewTabKind?>().firstWhere((k) => k?.name == ptRaw, orElse: () => null);
    final rawPtid = m['preview_tab_id']?.toString();
    final ptid = (rawPtid != null && rawPtid.isNotEmpty) ? rawPtid : null;
    final rawPk = m['preview_key']?.toString();
    final pk = (rawPk != null && rawPk.isNotEmpty)
        ? ((rawSid != null && rawSid.isNotEmpty && rawPk == rawSid && sid != null) ? sid : rawPk)
        : null;
    final title = (m['title'] ?? '').toString();
    if (kind == SplitPaneKind.session && (sid == null || sid.isEmpty)) return null;
    if (kind == SplitPaneKind.group && (gid == null || gid.isEmpty)) return null;
    if (kind == SplitPaneKind.agent && ((sid == null || sid.isEmpty) || (aid == null || aid.isEmpty))) return null;
    if (kind == SplitPaneKind.preview && (sid == null || sid.isEmpty) && (pk == null || pk.isEmpty)) return null;
    return SplitPaneContent(kind: kind, sessionId: sid, agentId: aid, groupId: gid, previewTab: pt, previewTabId: ptid, previewKey: pk, title: title);
  }

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is SplitPaneContent &&
          kind == other.kind &&
          sessionId == other.sessionId &&
          agentId == other.agentId &&
          groupId == other.groupId &&
          previewTab == other.previewTab &&
          previewTabId == other.previewTabId &&
          previewKey == other.previewKey &&
          title == other.title;

  @override
  int get hashCode => Object.hash(kind, sessionId, agentId, groupId, previewTab, previewTabId, previewKey, title);
}

class SplitPaneTabs {
  const SplitPaneTabs({this.tabs = const [], this.activeIndex = 0});

  factory SplitPaneTabs.single(SplitPaneContent content) => SplitPaneTabs(tabs: [content], activeIndex: 0);

  final List<SplitPaneContent> tabs;
  final int activeIndex;

  bool get isEmpty => tabs.isEmpty;
  bool get isNotEmpty => tabs.isNotEmpty;
  int get safeIndex => tabs.isEmpty ? 0 : activeIndex.clamp(0, tabs.length - 1);
  SplitPaneContent? get active => tabs.isEmpty ? null : tabs[safeIndex];

  SplitPaneTabs upsertAndActivate(SplitPaneContent content) {
    final idx = tabs.indexWhere((t) => t.sameTarget(content));
    if (idx >= 0) {
      final next = List<SplitPaneContent>.of(tabs)..[idx] = content;
      return SplitPaneTabs(tabs: next, activeIndex: idx);
    }
    return SplitPaneTabs(tabs: [...tabs, content], activeIndex: tabs.length);
  }

  SplitPaneTabs replaceActive(SplitPaneContent content) {
    if (tabs.isEmpty) return SplitPaneTabs.single(content);
    final dup = tabs.indexWhere((t) => t.sameTarget(content));
    if (dup >= 0) {
      final next = List<SplitPaneContent>.of(tabs)..[dup] = content;
      return SplitPaneTabs(tabs: next, activeIndex: dup);
    }
    final next = List<SplitPaneContent>.of(tabs)..[safeIndex] = content;
    return SplitPaneTabs(tabs: next, activeIndex: safeIndex);
  }

  SplitPaneTabs removeAt(int index) {
    if (index < 0 || index >= tabs.length) return this;
    final next = List<SplitPaneContent>.of(tabs)..removeAt(index);
    if (next.isEmpty) return const SplitPaneTabs();
    final cur = safeIndex;
    final nextIdx = index < cur ? cur - 1 : cur.clamp(0, next.length - 1);
    return SplitPaneTabs(tabs: next, activeIndex: nextIdx);
  }

  SplitPaneTabs removeWhere(bool Function(SplitPaneContent) test) {
    if (tabs.isEmpty) return this;
    final curActive = active;
    final next = [for (final t in tabs) if (!test(t)) t];
    if (next.length == tabs.length) return this;
    if (next.isEmpty) return const SplitPaneTabs();
    final idx = curActive != null ? next.indexWhere((t) => t.sameTarget(curActive)) : -1;
    return SplitPaneTabs(tabs: next, activeIndex: idx >= 0 ? idx : safeIndex.clamp(0, next.length - 1));
  }

  SplitPaneTabs reorder(int oldIndex, int newIndex) {
    if (oldIndex < 0 || oldIndex >= tabs.length) return this;
    final curActive = active;
    final next = List<SplitPaneContent>.of(tabs);
    final moved = next.removeAt(oldIndex);
    next.insert(newIndex.clamp(0, next.length), moved);
    final nextIdx = curActive != null ? next.indexWhere((t) => t.sameTarget(curActive)) : 0;
    return SplitPaneTabs(tabs: next, activeIndex: nextIdx >= 0 ? nextIdx : 0);
  }

  SplitPaneTabs copyWith({List<SplitPaneContent>? tabs, int? activeIndex}) =>
      SplitPaneTabs(tabs: tabs ?? this.tabs, activeIndex: activeIndex ?? this.activeIndex);

  Map<String, Object?> toJson() => {
        'active_index': safeIndex,
        'tabs': [for (final t in tabs) t.toJson()],
      };

  factory SplitPaneTabs.fromMap(Map<Object?, Object?> m, {String Function(String oldSid)? remapSessionId}) {
    final list = <SplitPaneContent>[];
    for (final raw in (m['tabs'] as List?) ?? const []) {
      if (raw is Map) {
        final c = SplitPaneContent.fromMap(raw, remapSessionId: remapSessionId);
        if (c != null) list.add(c);
      }
    }
    final idx = (m['active_index'] as num?)?.toInt() ?? 0;
    return SplitPaneTabs(tabs: list, activeIndex: list.isEmpty ? 0 : idx.clamp(0, list.length - 1));
  }
}

class SplitGridState {
  const SplitGridState({
this.tlTabs = const SplitPaneTabs(),
this.blTabs = const SplitPaneTabs(),
this.tcTabs = const SplitPaneTabs(),
this.bcTabs = const SplitPaneTabs(),
this.trTabs = const SplitPaneTabs(),
this.brTabs = const SplitPaneTabs(),
this.mlTabs = const SplitPaneTabs(),
this.mcTabs = const SplitPaneTabs(),
this.m2Tabs = const SplitPaneTabs(),
this.mrTabs = const SplitPaneTabs(),
this.t2Tabs = const SplitPaneTabs(),
this.b2Tabs = const SplitPaneTabs(),
this.focused = SplitSlot.tl,
this.colWeights = const [0.4, 0.3, 0.3, 0.4],
this.rowWeights = const [
[0.34, 0.33, 0.33],
[0.34, 0.33, 0.33],
[0.34, 0.33, 0.33],
[0.34, 0.33, 0.33],
],
    this.savedChats = const {},
    SplitPaneContent? trSavedChat,
    SplitPaneContent? brSavedChat,
  })  : _legacyTrSavedChat = trSavedChat,
        _legacyBrSavedChat = brSavedChat;

final SplitPaneTabs tlTabs, blTabs, tcTabs, bcTabs, trTabs, brTabs, mlTabs, mcTabs, m2Tabs, mrTabs, t2Tabs, b2Tabs;
  final Map<SplitSlot, SplitPaneContent> savedChats;
  final SplitPaneContent? _legacyTrSavedChat, _legacyBrSavedChat;
  final SplitSlot focused;
  final List<double> colWeights;
  final List<List<double>> rowWeights;

  SplitPaneContent? get tl => tlTabs.active;
  SplitPaneContent? get bl => blTabs.active;
  SplitPaneContent? get tc => tcTabs.active;
  SplitPaneContent? get bc => bcTabs.active;
  SplitPaneContent? get tr => trTabs.active;
  SplitPaneContent? get br => brTabs.active;
SplitPaneContent? get ml => mlTabs.active;
SplitPaneContent? get mc => mcTabs.active;
SplitPaneContent? get m2 => m2Tabs.active;
SplitPaneContent? get mr => mrTabs.active;
SplitPaneContent? get t2 => t2Tabs.active;
SplitPaneContent? get b2 => b2Tabs.active;
  SplitPaneContent? get trSavedChat => savedChatFor(SplitSlot.tr);
  SplitPaneContent? get brSavedChat => savedChatFor(SplitSlot.br);

List<int> activeRows(int col) {
final c = col.clamp(0, 3);
return [for (var r = 0; r < 3; r++) if (tabsFor(SplitSlot.at(c, r)).isNotEmpty) r];
}

  List<int> get activeColumns => [for (var c = 0; c < 4; c++) if (activeRows(c).isNotEmpty) c];

  List<double> normalizedColWeights([List<int>? cols]) {
    final active = cols ?? activeColumns;
    if (active.isEmpty) return const [1.0];
    // 防御截断表：第4列激活而 colWeights 仅3项(colWeights[3])曾在 LayoutBuilder 内抛
    // RangeError，被 Flutter 替换为 release ErrorWidget -> 内容区整片灰屏(2026-12-12 实测)。
    final raw = [
      for (final c in active)
        ((c >= 0 && c < colWeights.length) ? colWeights[c] : 0.34).clamp(0.12, 0.88)
    ];
    final sum = raw.fold<double>(0.0, (a, b) => a + b);
    if (sum <= 0.001) return List<double>.filled(active.length, 1.0 / active.length);
    return [for (final w in raw) w / sum];
  }

  List<double> normalizedRowWeights(int col, [List<int>? rows]) {
    final c = col.clamp(0, 3);
    final active = rows ?? activeRows(c);
    if (active.isEmpty) return const [1.0];
    final raw = [
      for (final r in active)
        ((c >= 0 && c < rowWeights.length && r >= 0 && r < rowWeights[c].length) ? rowWeights[c][r] : 0.34).clamp(0.12, 0.88)
    ];
    final sum = raw.fold<double>(0.0, (a, b) => a + b);
    if (sum <= 0.001) return List<double>.filled(active.length, 1.0 / active.length);
    return [for (final w in raw) w / sum];
  }

double get colRatio {
final cols = activeColumns;
if (cols.length >= 2) return normalizedColWeights(cols)[0];
if (colWeights.length < 2) return 0.54;
final s = colWeights[0] + colWeights[colWeights.length - 1];
return s > 0.001 ? (colWeights[0] / s).clamp(0.15, 0.85) : 0.54;
}

  double get leftRowRatio => normalizedRowWeights(0)[0];
  double get rightRowRatio => normalizedRowWeights(3)[0];

  bool get hasExplicitRight => activeColumns.any((c) => c > 0);
  bool get hasAnyExtra {
    for (final s in SplitSlot.values) {
      if (tabsFor(s).isNotEmpty) return true;
    }
    return false;
  }

  bool get isMultiPane {
    var count = 0;
    for (final s in SplitSlot.values) {
      if (tabsFor(s).isNotEmpty) {
        count++;
        if (count > 1) return true;
        if (s != SplitSlot.tl) return true;
      }
    }
    return false;
  }

  int get paneCount {
    var n = 0;
    for (final s in SplitSlot.values) {
      if (tabsFor(s).isNotEmpty) n++;
    }
    return n == 0 ? 1 : n;
  }

  SplitPaneTabs tabsFor(SplitSlot slot) => switch (slot) {
        SplitSlot.tl => tlTabs,
        SplitSlot.bl => blTabs,
        SplitSlot.tc => tcTabs,
        SplitSlot.bc => bcTabs,
        SplitSlot.tr => trTabs,
        SplitSlot.br => brTabs,
        SplitSlot.ml => mlTabs,
        SplitSlot.mc => mcTabs,
        SplitSlot.m2 => m2Tabs,
        SplitSlot.mr => mrTabs,
        SplitSlot.t2 => t2Tabs,
        SplitSlot.b2 => b2Tabs,
      };

  SplitPaneContent? rawSlot(SplitSlot slot) => tabsFor(slot).active;

  /// 解析「新建对话」应落入的分屏：优先点击瞬间锁定的 [preferred] 窗格
  /// （调用方须在任何 await 之前捕获，不能等会话创建完成后才读当前焦点，
  /// 否则等待期间任何焦点重置都会把新对话误投到首窗）。
  /// 仅当首选窗格已为空（等待期间被关闭）时，才依次回退到当前活跃会话
  /// 所在窗格、当前焦点窗格。
  SplitSlot resolveNewChatSlot({SplitSlot? preferred, String? activeSessionId}) {
    bool usable(SplitSlot s) => tabsFor(s).isNotEmpty;
    if (preferred != null && usable(preferred)) return preferred;
    if (activeSessionId != null && activeSessionId.isNotEmpty) {
      for (final s in SplitSlot.values) {
        if (tabsFor(s).tabs.any((t) => t.kind == SplitPaneKind.session && t.sessionId == activeSessionId)) return s;
      }
    }
    if (usable(focused)) return focused;
    return preferred ?? focused;
  }

  SplitPaneContent? savedChatFor(SplitSlot slot) =>
      savedChats[slot] ??
      switch (slot) {
        SplitSlot.tr => _legacyTrSavedChat,
        SplitSlot.br => _legacyBrSavedChat,
        _ => null,
      };

  SplitGridState withTabs(SplitSlot slot, SplitPaneTabs next) => switch (slot) {
        SplitSlot.tl => copyWith(tlTabs: next),
        SplitSlot.bl => copyWith(blTabs: next),
        SplitSlot.tc => copyWith(tcTabs: next),
        SplitSlot.bc => copyWith(bcTabs: next),
        SplitSlot.tr => copyWith(trTabs: next),
        SplitSlot.br => copyWith(brTabs: next),
        SplitSlot.ml => copyWith(mlTabs: next),
        SplitSlot.mc => copyWith(mcTabs: next),
        SplitSlot.m2 => copyWith(m2Tabs: next),
        SplitSlot.mr => copyWith(mrTabs: next),
        SplitSlot.t2 => copyWith(t2Tabs: next),
        SplitSlot.b2 => copyWith(b2Tabs: next),
      };

  SplitGridState withSavedChat(SplitSlot slot, SplitPaneContent? saved) {
    final next = Map<SplitSlot, SplitPaneContent>.of(savedChats);
    if (_legacyTrSavedChat != null) next.putIfAbsent(SplitSlot.tr, () => _legacyTrSavedChat);
    if (_legacyBrSavedChat != null) next.putIfAbsent(SplitSlot.br, () => _legacyBrSavedChat);
    if (saved == null) {
      next.remove(slot);
    } else {
      next[slot] = saved;
    }
    return copyWith(
      savedChats: Map.unmodifiable(next),
      clearTrSavedChat: slot == SplitSlot.tr && saved == null,
      clearBrSavedChat: slot == SplitSlot.br && saved == null,
    );
  }

  SplitGridState copyWith({
    SplitPaneTabs? tlTabs, SplitPaneContent? tl, bool clearTl = false,
    SplitPaneTabs? blTabs, SplitPaneContent? bl, bool clearBl = false,
    SplitPaneTabs? tcTabs, SplitPaneContent? tc, bool clearTc = false,
    SplitPaneTabs? bcTabs, SplitPaneContent? bc, bool clearBc = false,
    SplitPaneTabs? trTabs, SplitPaneContent? tr, bool clearTr = false,
    SplitPaneTabs? brTabs, SplitPaneContent? br, bool clearBr = false,
    SplitPaneTabs? mlTabs, SplitPaneContent? ml, bool clearMl = false,
    SplitPaneTabs? mcTabs, SplitPaneContent? mc, bool clearMc = false,
    SplitPaneTabs? m2Tabs, SplitPaneContent? m2, bool clearM2 = false,
    SplitPaneTabs? mrTabs, SplitPaneContent? mr, bool clearMr = false,
    SplitPaneTabs? t2Tabs, SplitPaneContent? t2, bool clearT2 = false,
    SplitPaneTabs? b2Tabs, SplitPaneContent? b2, bool clearB2 = false,
    SplitSlot? focused,
    List<double>? colWeights,
    List<List<double>>? rowWeights,
    double? colRatio,
    double? leftRowRatio,
    double? rightRowRatio,
    Map<SplitSlot, SplitPaneContent>? savedChats,
    SplitPaneContent? trSavedChat, bool clearTrSavedChat = false,
    SplitPaneContent? brSavedChat, bool clearBrSavedChat = false,
  }) {
    SplitPaneTabs resolve(SplitPaneTabs cur, SplitPaneTabs? nextTabs, SplitPaneContent? nextItem, bool clear) =>
        clear ? const SplitPaneTabs() : (nextTabs ?? (nextItem != null ? cur.upsertAndActivate(nextItem) : cur));

    var nextColW = colWeights ?? this.colWeights;
    // 不变量：colWeights 恒4项(物理列0..3)、rowWeights 恒4行x3项。历史路径
    // (_rebalanceNewSplitWeights 旧3项权重等)或直构截断表若原样保留，第4列/第3行
    // 激活时索引越界 -> 内容区整片灰屏。此处统一补齐，保证任何入口不再产生残缺表。
    nextColW = List<double>.unmodifiable([
      for (var i = 0; i < 4; i++) i < nextColW.length ? nextColW[i].clamp(0.12, 0.88).toDouble() : 0.34,
    ]);
    if (colRatio != null) {
      final cr = colRatio.clamp(0.15, 0.85);
      nextColW = nextColW.length >= 2 ? [cr, for (var i = 1; i < nextColW.length - 1; i++) nextColW[i], 1.0 - cr] : [cr, 1.0 - cr];
    }
    var nextRowW = rowWeights ?? this.rowWeights;
    nextRowW = List<List<double>>.unmodifiable([
      for (var ci = 0; ci < 4; ci++)
        List<double>.unmodifiable([
          for (var ri = 0; ri < 3; ri++)
            (ci < nextRowW.length && ri < nextRowW[ci].length)
                ? nextRowW[ci][ri].clamp(0.12, 0.88).toDouble()
                : (ri == 0 ? 0.34 : 0.33),
        ]),
    ]);
    if (leftRowRatio != null || rightRowRatio != null) {
      nextRowW = [for (final r in nextRowW) List<double>.of(r)];
      if (leftRowRatio != null) {
        final lr = leftRowRatio.clamp(0.15, 0.85);
        nextRowW[0] = [lr, (1.0 - lr) / 2, (1.0 - lr) / 2];
      }
      if (rightRowRatio != null) {
        final rr = rightRowRatio.clamp(0.15, 0.85);
        nextRowW[nextRowW.length - 1] = [rr, (1.0 - rr) / 2, (1.0 - rr) / 2];
      }
    }
    Map<SplitSlot, SplitPaneContent> nextSaved = savedChats ??
        {
          if (_legacyTrSavedChat != null) SplitSlot.tr: _legacyTrSavedChat,
          if (_legacyBrSavedChat != null) SplitSlot.br: _legacyBrSavedChat,
          ...this.savedChats,
        };
    if (trSavedChat != null || clearTrSavedChat || brSavedChat != null || clearBrSavedChat) {
      final m = Map<SplitSlot, SplitPaneContent>.of(nextSaved);
      if (clearTrSavedChat) {
        m.remove(SplitSlot.tr);
      } else if (trSavedChat != null) {
        m[SplitSlot.tr] = trSavedChat;
      }
      if (clearBrSavedChat) {
        m.remove(SplitSlot.br);
      } else if (brSavedChat != null) {
        m[SplitSlot.br] = brSavedChat;
      }
      nextSaved = Map.unmodifiable(m);
    }

    return SplitGridState(
      tlTabs: resolve(this.tlTabs, tlTabs, tl, clearTl),
      blTabs: resolve(this.blTabs, blTabs, bl, clearBl),
      tcTabs: resolve(this.tcTabs, tcTabs, tc, clearTc),
      bcTabs: resolve(this.bcTabs, bcTabs, bc, clearBc),
      trTabs: resolve(this.trTabs, trTabs, tr, clearTr),
      brTabs: resolve(this.brTabs, brTabs, br, clearBr),
      mlTabs: resolve(this.mlTabs, mlTabs, ml, clearMl),
      mcTabs: resolve(this.mcTabs, mcTabs, mc, clearMc),
      m2Tabs: resolve(this.m2Tabs, m2Tabs, m2, clearM2),
      mrTabs: resolve(this.mrTabs, mrTabs, mr, clearMr),
      t2Tabs: resolve(this.t2Tabs, t2Tabs, t2, clearT2),
      b2Tabs: resolve(this.b2Tabs, b2Tabs, b2, clearB2),
      focused: focused ?? this.focused,
      colWeights: nextColW,
      rowWeights: nextRowW,
      savedChats: nextSaved,
    );
  }

  Map<String, Object?> toJson() => {
        'focused': focused.name,
        'col_weights': colWeights,
        'row_weights': rowWeights,
        'slots': {
          for (final s in SplitSlot.values)
            if (tabsFor(s).isNotEmpty) s.name: tabsFor(s).toJson(),
        },
        if (savedChats.isNotEmpty || _legacyTrSavedChat != null || _legacyBrSavedChat != null)
          'saved_chats': {
            for (final s in SplitSlot.values)
              if (savedChatFor(s) case final c?) s.name: c.toJson(),
          },
      };

  factory SplitGridState.fromMap(Map<Object?, Object?> m, {String Function(String oldSid)? remapSessionId}) {
    final rawSlots = m['slots'] is Map ? (m['slots'] as Map) : const <Object?, Object?>{};
    // 旧版 3x2 网格存档（v0.42.1 扩到 4x3 之前）按旧槽位名书写：bl=(0,1)、bc=(1,1)、
    // tr=(2,0)、br=(2,1)；新版同名槽位坐标已变（bl=(0,2)、bc=(1,2)、tr=(3,0)、br=(3,2)），
    // 按名直读会把右列挤进第 4 列、底行错位，compact 时两窗格还会互相覆盖丢失其一。
    // 旧存档的权重表签名是 col 3 项 + 每行 2 项（新存档恒 4 项 / 4x3），据此识别并
    // 按旧 (col,row) 语义把每个旧槽位映射到语义等价的新槽位：bl->ml、bc->mc、tr->t2、br->m2。
    final rawCwForLegacy = m['col_weights'] is List ? m['col_weights'] as List : const [];
    final rawRwForLegacy = m['row_weights'] is List ? m['row_weights'] as List : const [];
    final legacyGrid = rawCwForLegacy.length == 3 &&
        rawRwForLegacy.length == 3 &&
        rawRwForLegacy.every((r) => r is List && r.length == 2);
    const legacySlotFor = <SplitSlot, String>{
      SplitSlot.tl: 'tl',
      SplitSlot.ml: 'bl',
      SplitSlot.tc: 'tc',
      SplitSlot.mc: 'bc',
      SplitSlot.t2: 'tr',
      SplitSlot.m2: 'br',
    };
    SplitSlot mapLegacyFocused(String raw) => switch (raw) {
          'bl' => SplitSlot.ml,
          'bc' => SplitSlot.mc,
          'tr' => SplitSlot.t2,
          'br' => SplitSlot.m2,
          _ => SplitSlot.values.cast<SplitSlot?>().firstWhere((s) => s?.name == raw, orElse: () => null) ?? SplitSlot.tl,
        };
    SplitPaneTabs parseSlot(SplitSlot s) {
      if (legacyGrid && !legacySlotFor.containsKey(s)) return const SplitPaneTabs();
      final key = legacyGrid ? (legacySlotFor[s] ?? s.name) : s.name;
      final raw = rawSlots[key];
      return raw is Map ? SplitPaneTabs.fromMap(raw, remapSessionId: remapSessionId) : const SplitPaneTabs();
    }
    final focusedRaw = (m['focused'] ?? '').toString();
    final focused = legacyGrid
        ? mapLegacyFocused(focusedRaw)
        : (SplitSlot.values.cast<SplitSlot?>().firstWhere((s) => s?.name == focusedRaw, orElse: () => null) ?? SplitSlot.tl);
final rawCw = m['col_weights'] is List ? (m['col_weights'] as List) : const [];
final cwBase = [for (final v in rawCw.take(4)) ((v as num?)?.toDouble() ?? 0.34).clamp(0.12, 0.88)];
final cw = List<double>.unmodifiable([...cwBase, for (var i = cwBase.length; i < 4; i++) 0.34]);
final rawRw = m['row_weights'] is List ? (m['row_weights'] as List) : const [];
final rwBase = <List<double>>[
for (final row in rawRw.take(4))
row is List
? List<double>.unmodifiable([for (var i = 0; i < 3; i++) i < row.length ? ((row[i] as num?)?.toDouble() ?? 0.34).clamp(0.12, 0.88) : 0.34])
: const <double>[0.34, 0.33, 0.33],
];
final rw = List<List<double>>.unmodifiable([...rwBase, for (var i = rwBase.length; i < 4; i++) const <double>[0.34, 0.33, 0.33]]);
    final rawSaved = m['saved_chats'] is Map ? (m['saved_chats'] as Map) : const <Object?, Object?>{};
    final saved = <SplitSlot, SplitPaneContent>{};
    for (final s in SplitSlot.values) {
      if (legacyGrid && !legacySlotFor.containsKey(s)) continue;
      final key = legacyGrid ? (legacySlotFor[s] ?? s.name) : s.name;
      final r = rawSaved[key];
      if (r is Map) {
        final c = SplitPaneContent.fromMap(r, remapSessionId: remapSessionId);
        if (c != null) saved[s] = c;
      }
    }
    return SplitGridState(
      tlTabs: parseSlot(SplitSlot.tl),
      blTabs: parseSlot(SplitSlot.bl),
      tcTabs: parseSlot(SplitSlot.tc),
      bcTabs: parseSlot(SplitSlot.bc),
      trTabs: parseSlot(SplitSlot.tr),
      brTabs: parseSlot(SplitSlot.br),
      mlTabs: parseSlot(SplitSlot.ml),
      mcTabs: parseSlot(SplitSlot.mc),
      m2Tabs: parseSlot(SplitSlot.m2),
      mrTabs: parseSlot(SplitSlot.mr),
      t2Tabs: parseSlot(SplitSlot.t2),
      b2Tabs: parseSlot(SplitSlot.b2),
      focused: focused,
      colWeights: cw,
      rowWeights: rw,
      savedChats: Map.unmodifiable(saved),
    );
  }
}

class ZiPaneDragPayload {
  const ZiPaneDragPayload._({
    required this.kind,
    this.sessionId, this.savedName, this.workspace, this.sessionDir, this.botKey, this.groupId, this.agentId,
    this.sourceSlot, this.tabIndex, this.content, this.previewStoreKey, this.previewTab,
    this.title = '',
    this.fromTabBar = false,
  });

  const ZiPaneDragPayload.session(String sessionId, {String title = '', bool fromTabBar = false})
      : this._(kind: 'session', sessionId: sessionId, title: title, fromTabBar: fromTabBar);
  const ZiPaneDragPayload.saved(String savedName, {String title = '', String? workspace, String? sessionDir})
      : this._(kind: 'saved', savedName: savedName, title: title, workspace: workspace, sessionDir: sessionDir);
  const ZiPaneDragPayload.workspace(String workspace, {String title = ''})
      : this._(kind: 'workspace', workspace: workspace, title: title);
  const ZiPaneDragPayload.bot(String botKey, {String title = ''}) : this._(kind: 'bot', botKey: botKey, title: title);
  const ZiPaneDragPayload.group(String groupId, {String title = '', bool fromTabBar = false})
      : this._(kind: 'group', groupId: groupId, title: title, fromTabBar: fromTabBar);
  const ZiPaneDragPayload.subagent(String sessionId, String agentId, {String title = ''})
      : this._(kind: 'subagent', sessionId: sessionId, agentId: agentId, title: title);
  const ZiPaneDragPayload.slot(SplitSlot slot, {String title = ''}) : this._(kind: 'slot', sourceSlot: slot, title: title);
  ZiPaneDragPayload.previewTab(
    String sessionId,
    PreviewTabState tab, {
    String? previewStoreKey,
    SplitSlot? sourceSlot,
    bool fromTabBar = true,
  }) : this._(
          kind: 'preview_tab',
          sessionId: sessionId,
          previewStoreKey: previewStoreKey,
          previewTab: tab,
          sourceSlot: sourceSlot,
          title: tab.title,
          fromTabBar: fromTabBar,
        );
  ZiPaneDragPayload.tab(SplitSlot slot, int tabIndex, SplitPaneContent content, {String title = ''})
      : this._(
          kind: 'tab',
          sourceSlot: slot,
          tabIndex: tabIndex,
          content: content,
          sessionId: content.sessionId,
          groupId: content.groupId,
          agentId: content.agentId,
          title: title,
          fromTabBar: true,
        );

  final String kind, title; // session | saved | workspace | bot | group | subagent | slot | tab | preview_tab
  final String? sessionId, savedName, workspace, sessionDir, botKey, groupId, agentId, previewStoreKey;
  final SplitSlot? sourceSlot;
  final int? tabIndex;
  final SplitPaneContent? content;
  final PreviewTabState? previewTab;
  final bool fromTabBar;

  bool get isCrossWindowTabEligible => fromTabBar && kind != 'slot';

  Map<String, Object?> toWireMap({
    String? sessionName,
    String? sessionWorkspace,
    String? sessionBotKey,
    String? backendId,
  }) => {
        'kind': kind,
        'title': title,
        'from_tab_bar': fromTabBar,
        if (sessionId != null) 'session_id': sessionId,
        if (savedName != null) 'saved_name': savedName,
        if (workspace != null) 'workspace': workspace,
        if (sessionDir != null) 'session_dir': sessionDir,
        if (botKey != null) 'bot_key': botKey,
        if (groupId != null) 'group_id': groupId,
        if (agentId != null) 'agent_id': agentId,
        if (previewStoreKey != null) 'preview_store_key': previewStoreKey,
        if (sourceSlot != null) 'source_slot': sourceSlot!.name,
        if (tabIndex != null) 'tab_index': tabIndex,
        if (content != null) 'content': content!.toJson(),
        if (previewTab != null) 'preview_tab': previewTab!.toLaunchJson(),
        if (sessionName != null && sessionName.isNotEmpty) 'session_name': sessionName,
        if (sessionWorkspace != null && sessionWorkspace.isNotEmpty) 'session_workspace': sessionWorkspace,
        if (sessionBotKey != null && sessionBotKey.isNotEmpty) 'session_bot_key': sessionBotKey,
        if (backendId != null && backendId.isNotEmpty) 'backend_id': backendId,
      };

  static ZiPaneDragPayload? fromWireMap(Map<Object?, Object?> m) {
    final kind = (m['kind'] ?? '').toString();
    if (kind.isEmpty || kind == 'slot') return null;
    final rawSlot = m['source_slot']?.toString();
    final slot = rawSlot == null ? null : SplitSlot.values.cast<SplitSlot?>().firstWhere((s) => s?.name == rawSlot, orElse: () => null);
    final rawContent = m['content'] is Map ? SplitPaneContent.fromMap(m['content'] as Map) : null;
    PreviewTabState? rawPreviewTab;
    if (m['preview_tab'] is Map) {
      rawPreviewTab = PreviewTabState.fromLaunchJson(Map<String, dynamic>.from(m['preview_tab'] as Map));
    }
    return ZiPaneDragPayload._(
      kind: kind,
      title: (m['title'] ?? '').toString(),
      fromTabBar: m['from_tab_bar'] == true,
      sessionId: m['session_id']?.toString(),
      savedName: m['saved_name']?.toString(),
      workspace: m['workspace']?.toString(),
      sessionDir: m['session_dir']?.toString(),
      botKey: m['bot_key']?.toString(),
      groupId: m['group_id']?.toString(),
      agentId: m['agent_id']?.toString(),
      previewStoreKey: m['preview_store_key']?.toString(),
      sourceSlot: slot,
      tabIndex: (m['tab_index'] as num?)?.toInt(),
      content: rawContent,
      previewTab: rawPreviewTab,
    );
  }
}

/// 一次性粘贴文本达到该字符数即收纳为顶部附件(粘贴瞬间的快照,后续输入不合并进附件)。
const int ziPastedLongTextThreshold = 10000;

bool ziIsLongPastedText(String text) => text.runes.length >= ziPastedLongTextThreshold;

String ziPastedTextAttachmentTitle(String text) {
  for (final line in text.split('\n')) {
    final t = line.trim().replaceAll(RegExp(r'\s+'), ' ');
    if (t.isNotEmpty) {
      return t.runes.length > 64 ? String.fromCharCodes(t.runes.take(64)) : t;
    }
  }
  return '粘贴的文本';
}

class PendingLocalAttachment {
  const PendingLocalAttachment({
    required this.id,
    required this.title,
    required this.kind, // image | file | folder | skill
    this.wireKind, // image | text | document | audio | video | folder | file
    this.path,
    this.mediaType,
    this.base64Data,
    this.imageBytes,
    this.textContent,
    this.sizeBytes,
  });

  final String id;
  final String title;
  final String kind;
  final String? wireKind;
  final String? path;
  final String? mediaType;
  final String? base64Data;
  final Uint8List? imageBytes;
  /// 一次性粘贴的纯文本快照(无盘文件路径,发送时经 text 字段内联)。
  final String? textContent;
  final int? sizeBytes;

  factory PendingLocalAttachment.pastedText(String text, {String? id}) {
    return PendingLocalAttachment(
      id: id ?? 'paste-${DateTime.now().microsecondsSinceEpoch}',
      title: ziPastedTextAttachmentTitle(text),
      kind: 'file',
      wireKind: 'text',
      mediaType: 'text/plain',
      textContent: text,
      sizeBytes: utf8.encode(text).length,
    );
  }

  static Future<List<PendingLocalAttachment>> fromPaths(
    List<String> paths, {
    String prefix = 'att',
    bool targetIsWsl = false,
    String? wslDistro,
  }) async {
    final out = <PendingLocalAttachment>[];
    final ts = DateTime.now().microsecondsSinceEpoch;
    for (final raw in paths) {
      final wirePath = targetIsWsl
          ? ZiBackendPath.toBackendPath(raw, targetIsWsl: true, wslDistro: wslDistro)
          : raw;
      if (Directory(raw).existsSync()) {
        out.add(PendingLocalAttachment(
          id: '$prefix-$ts-${out.length}',
          title: ziPathLeaf(raw),
          kind: 'folder',
          wireKind: 'folder',
          path: wirePath,
        ));
        continue;
      }
      final f = File(raw);
      if (!f.existsSync()) continue;
      final name = ziPathLeaf(raw);
      final size = f.lengthSync();
      Uint8List head = Uint8List(0);
      try {
        final raf = await f.open();
        try {
          head = await raf.read(8192);
        } finally {
          await raf.close();
        }
      } catch (_) {}
      final cls = ziClassifyFileAttachment(name, headBytes: head);
      if (cls.kind == 'image') {
        if (size <= ZiImageMediaCodec.maxFallbackBytes) {
          try {
            final bytes = await f.readAsBytes();
            final norm = await ZiImageMediaCodec.normalize(bytes, fileName: name);
            if (norm != null) {
              out.add(PendingLocalAttachment(
                id: '$prefix-$ts-${out.length}',
                title: norm.fileName,
                kind: 'image',
                wireKind: 'image',
                path: wirePath,
                mediaType: norm.mediaType,
                base64Data: base64Encode(norm.bytes),
                imageBytes: norm.bytes,
                sizeBytes: norm.bytes.length,
              ));
              continue;
            }
          } catch (_) {}
        }
        final isValidHeader = ZiImageMediaCodec.sniffMime(head) != null;
        out.add(PendingLocalAttachment(
          id: '$prefix-$ts-${out.length}',
          title: name,
          kind: 'file',
          wireKind: isValidHeader ? 'image' : 'file',
          path: wirePath,
          mediaType: isValidHeader ? cls.mediaType : null,
          sizeBytes: size,
        ));
        continue;
      }
      out.add(PendingLocalAttachment(
        id: '$prefix-$ts-${out.length}',
        title: name,
        kind: 'file',
        wireKind: cls.kind,
        path: wirePath,
        mediaType: cls.mediaType,
        sizeBytes: size,
      ));
    }
    return out;
  }
}

class PreviewTabState {
  const PreviewTabState({
    required this.id,
    this.tab = PreviewTabKind.text,
    this.title = '',
    this.filePath,
    this.fileModifiedMs,
    this.externalChangeConflict = false,
    this.writingMode = false,
    this.autoSave,
    this.textContent = '',
    this.htmlContent = '',
    this.language = '',
    this.diffView,
    this.diffMode = false,
    this.editMode = false,
    this.viewMode = PreviewViewMode.preview,
    this.splitRatio = 0.48,
    this.imagePath,
    this.imageBytes,
    this.focusedJobId,
    this.focusedAgentId,
    this.officeFormat = 'docx',
    this.officePage = 0,
    this.browserUrl = '',
  });

  final String id;
  final PreviewTabKind tab;
  final String title, textContent, htmlContent, language, officeFormat, browserUrl;
  final FileDiffView? diffView;
  final String? filePath, imagePath, focusedJobId, focusedAgentId;
  final int? fileModifiedMs;
  final Uint8List? imageBytes;
  final int officePage;
  final bool externalChangeConflict, diffMode, editMode;
  /// 小说/文字写作模式（正文宽行距排版）；autoSave 为 null 时按文件类型默认（散文类开、代码类关）。
  final bool writingMode;
  final bool? autoSave;
  final PreviewViewMode viewMode;
  final double splitRatio;

  bool get isBlankPlaceholder =>
      tab == PreviewTabKind.text &&
      title.isEmpty &&
      (filePath == null || filePath!.isEmpty) &&
      textContent.isEmpty &&
      diffView == null;

  bool isBlankFor(PreviewTabKind targetKind) {
    if (isBlankPlaceholder) return true;
    if (tab != targetKind) return false;
    return switch (targetKind) {
      PreviewTabKind.image => (imagePath == null || imagePath!.isEmpty) && imageBytes == null,
      PreviewTabKind.office => (filePath == null || filePath!.isEmpty) && textContent.isEmpty,
      PreviewTabKind.browser => (filePath == null || filePath!.isEmpty) && browserUrl.isEmpty && htmlContent.isEmpty,
      PreviewTabKind.text => (filePath == null || filePath!.isEmpty) && textContent.isEmpty && diffView == null,
      _ => false,
    };
  }

  PreviewTabState copyWith({
    String? id,
    PreviewTabKind? tab,
    String? title,
    String? filePath,
    bool clearFilePath = false,
    int? fileModifiedMs,
    bool clearFileModifiedMs = false,
    bool? externalChangeConflict,
    bool? writingMode,
    bool? autoSave,
    bool clearAutoSave = false,
    String? textContent,
    String? htmlContent,
    String? language,
    FileDiffView? diffView,
    bool clearDiffView = false,
    bool? diffMode,
    bool? editMode,
    PreviewViewMode? viewMode,
    double? splitRatio,
    String? imagePath,
    bool clearImagePath = false,
    Uint8List? imageBytes,
    bool clearImageBytes = false,
    String? focusedJobId,
    bool clearFocusedJobId = false,
    String? focusedAgentId,
    String? officeFormat,
    int? officePage,
    String? browserUrl,
  }) =>
      PreviewTabState(
        id: id ?? this.id,
        tab: tab ?? this.tab,
        title: title ?? this.title,
        filePath: clearFilePath ? null : (filePath ?? this.filePath),
        fileModifiedMs: clearFileModifiedMs ? null : (fileModifiedMs ?? this.fileModifiedMs),
        externalChangeConflict: externalChangeConflict ?? this.externalChangeConflict,
        writingMode: writingMode ?? this.writingMode,
        autoSave: clearAutoSave ? null : (autoSave ?? this.autoSave),
        textContent: textContent ?? this.textContent,
        htmlContent: htmlContent ?? this.htmlContent,
        language: language ?? this.language,
        diffView: clearDiffView ? null : (diffView ?? this.diffView),
        diffMode: diffMode ?? this.diffMode,
        editMode: editMode ?? this.editMode,
        viewMode: viewMode ?? this.viewMode,
        splitRatio: splitRatio ?? this.splitRatio,
        imagePath: clearImagePath ? null : (imagePath ?? this.imagePath),
        imageBytes: clearImageBytes ? null : (imageBytes ?? this.imageBytes),
        focusedJobId: clearFocusedJobId ? null : (focusedJobId ?? this.focusedJobId),
        focusedAgentId: focusedAgentId ?? this.focusedAgentId,
        officeFormat: officeFormat ?? this.officeFormat,
        officePage: officePage ?? this.officePage,
        browserUrl: browserUrl ?? this.browserUrl,
      );

  Map<String, dynamic> toLaunchJson() => {
        'id': id,
        'tab': tab.name,
        'title': title,
        if (filePath != null) 'file_path': filePath,
        if (fileModifiedMs != null) 'file_modified_ms': fileModifiedMs,
        if (textContent.isNotEmpty) 'text_content': textContent,
        if (htmlContent.isNotEmpty) 'html_content': htmlContent,
        if (language.isNotEmpty) 'language': language,
        if (diffMode) 'diff_mode': diffMode,
        if (editMode) 'edit_mode': editMode,
        if (writingMode) 'writing_mode': writingMode,
        if (autoSave != null) 'auto_save': autoSave,
        'view_mode': viewMode.name,
        'split_ratio': splitRatio,
        if (imagePath != null) 'image_path': imagePath,
        if (imageBytes != null && imageBytes!.isNotEmpty) 'image_bytes_b64': base64Encode(imageBytes!),
        if (focusedJobId != null) 'focused_job_id': focusedJobId,
        if (focusedAgentId != null) 'focused_agent_id': focusedAgentId,
        'office_format': officeFormat,
        'office_page': officePage,
        if (browserUrl.isNotEmpty) 'browser_url': browserUrl,
      };

  static PreviewTabState? fromLaunchJson(Map<String, dynamic> raw, {String? fallbackId}) {
    final kindName = (raw['tab'] ?? '').toString();
    final kind = PreviewTabKind.values.cast<PreviewTabKind?>().firstWhere(
          (k) => k?.name == kindName,
          orElse: () => null,
        );
    if (kind == null) return null;
    final viewName = (raw['view_mode'] ?? '').toString();
    final viewMode = PreviewViewMode.values.cast<PreviewViewMode?>().firstWhere(
          (v) => v?.name == viewName,
          orElse: () => null,
        ) ??
        PreviewViewMode.preview;
    Uint8List? imgBytes;
    final b64 = (raw['image_bytes_b64'] ?? '').toString();
    if (b64.isNotEmpty) {
      try {
        imgBytes = Uint8List.fromList(base64Decode(b64));
      } catch (_) {}
    }
    return PreviewTabState(
      id: (raw['id'] ?? '').toString().isNotEmpty ? raw['id'].toString() : (fallbackId ?? 'ptab_launch'),
      tab: kind,
      title: (raw['title'] ?? '').toString(),
      filePath: (raw['file_path'] as String?)?.isNotEmpty == true ? raw['file_path'] as String : null,
      fileModifiedMs: (raw['file_modified_ms'] as num?)?.toInt(),
      textContent: (raw['text_content'] ?? '').toString(),
      htmlContent: (raw['html_content'] ?? '').toString(),
      language: (raw['language'] ?? '').toString(),
      diffMode: raw['diff_mode'] == true,
      editMode: raw['edit_mode'] == true,
      writingMode: raw['writing_mode'] == true,
      autoSave: raw['auto_save'] as bool?,
      viewMode: viewMode,
      splitRatio: (raw['split_ratio'] as num?)?.toDouble() ?? 0.48,
      imagePath: (raw['image_path'] as String?)?.isNotEmpty == true ? raw['image_path'] as String : null,
      imageBytes: imgBytes,
      focusedJobId: (raw['focused_job_id'] as String?)?.isNotEmpty == true ? raw['focused_job_id'] as String : null,
      focusedAgentId: (raw['focused_agent_id'] as String?)?.isNotEmpty == true ? raw['focused_agent_id'] as String : null,
      officeFormat: (raw['office_format'] ?? 'docx').toString(),
      officePage: (raw['office_page'] as num?)?.toInt() ?? 0,
      browserUrl: (raw['browser_url'] ?? '').toString(),
    );
  }

  Map<String, Object?> toPersistJson() => {
        'id': id,
        'tab': tab.name,
        if (title.isNotEmpty) 'title': title,
        if (filePath != null && filePath!.isNotEmpty) 'file_path': filePath,
        if (language.isNotEmpty) 'language': language,
        'diff_mode': diffMode,
        'edit_mode': editMode,
        if (writingMode) 'writing_mode': writingMode,
        if (autoSave != null) 'auto_save': autoSave,
        'view_mode': viewMode.name,
        'split_ratio': splitRatio,
        if (imagePath != null && imagePath!.isNotEmpty) 'image_path': imagePath,
        if (focusedJobId != null && focusedJobId!.isNotEmpty) 'focused_job_id': focusedJobId,
        if (focusedAgentId != null && focusedAgentId!.isNotEmpty) 'focused_agent_id': focusedAgentId,
        if (officeFormat.isNotEmpty) 'office_format': officeFormat,
        if (officePage != 0) 'office_page': officePage,
        if (browserUrl.isNotEmpty) 'browser_url': browserUrl,
      };

  factory PreviewTabState.fromPersistMap(Map<Object?, Object?> m) {
    final tabRaw = (m['tab'] ?? '').toString();
    final kind = PreviewTabKind.values.cast<PreviewTabKind?>().firstWhere((k) => k?.name == tabRaw, orElse: () => null) ?? PreviewTabKind.text;
    final vmRaw = (m['view_mode'] ?? '').toString();
    final vm = PreviewViewMode.values.cast<PreviewViewMode?>().firstWhere((v) => v?.name == vmRaw, orElse: () => null) ?? PreviewViewMode.preview;
    return PreviewTabState(
      id: (m['id'] ?? 'tab_0').toString(),
      tab: kind,
      title: (m['title'] ?? '').toString(),
      filePath: (m['file_path']?.toString().isNotEmpty ?? false) ? m['file_path']?.toString() : null,
      language: (m['language'] ?? '').toString(),
      diffMode: m['diff_mode'] == true,
      editMode: m['edit_mode'] == true || vm == PreviewViewMode.source,
      writingMode: m['writing_mode'] == true,
      autoSave: m['auto_save'] as bool?,
      viewMode: vm,
      splitRatio: ((m['split_ratio'] as num?)?.toDouble() ?? 0.48).clamp(0.15, 0.85),
      imagePath: (m['image_path']?.toString().isNotEmpty ?? false) ? m['image_path']?.toString() : null,
      focusedJobId: (m['focused_job_id']?.toString().isNotEmpty ?? false) ? m['focused_job_id']?.toString() : null,
      focusedAgentId: (m['focused_agent_id']?.toString().isNotEmpty ?? false) ? m['focused_agent_id']?.toString() : null,
      officeFormat: (m['office_format'] ?? 'docx').toString(),
      officePage: (m['office_page'] as num?)?.toInt() ?? 0,
      browserUrl: (m['browser_url'] ?? '').toString(),
    );
  }
}

class PreviewState {
  const PreviewState({
    this.visible = false,
    this.expanded = false,
    this.fraction = 0.32,
    this.lastDirectiveSeq = 0,
    this.tabs = const [],
    this.activeTabId = '',
  });

  final bool visible, expanded;
  final double fraction;
  final int lastDirectiveSeq;
  final List<PreviewTabState> tabs;
  final String activeTabId;

  List<PreviewTabState> get effectiveTabs =>
      tabs.isNotEmpty ? tabs : const [PreviewTabState(id: 'tab_0')];

  int get activeIndex {
    if (tabs.isEmpty) return 0;
    final idx = tabs.indexWhere((t) => t.id == activeTabId);
    return idx >= 0 ? idx : 0;
  }

  PreviewTabState get activeTab =>
      tabs.isEmpty ? const PreviewTabState(id: 'tab_0') : tabs[activeIndex];

  PreviewState forTab(PreviewTabState t) => PreviewState(
        visible: visible,
        expanded: expanded,
        fraction: fraction,
        lastDirectiveSeq: lastDirectiveSeq,
        tabs: [t],
        activeTabId: t.id,
      );

  PreviewTabKind get tab => activeTab.tab;
  String get title => activeTab.title;
  String? get filePath => activeTab.filePath;
  int? get fileModifiedMs => activeTab.fileModifiedMs;
  bool get externalChangeConflict => activeTab.externalChangeConflict;
  bool get writingMode => activeTab.writingMode;
  bool? get autoSave => activeTab.autoSave;
  String get textContent => activeTab.textContent;
  String get htmlContent => activeTab.htmlContent;
  String get language => activeTab.language;
  FileDiffView? get diffView => activeTab.diffView;
  bool get diffMode => activeTab.diffMode;
  bool get editMode => activeTab.editMode;
  PreviewViewMode get viewMode => activeTab.viewMode;
  double get splitRatio => activeTab.splitRatio;
  String? get imagePath => activeTab.imagePath;
  Uint8List? get imageBytes => activeTab.imageBytes;
  String? get focusedJobId => activeTab.focusedJobId;
  String? get focusedAgentId => activeTab.focusedAgentId;
  String get officeFormat => activeTab.officeFormat;
  int get officePage => activeTab.officePage;
  String get browserUrl => activeTab.browserUrl;

  PreviewState copyWith({
    bool? visible,
    bool? expanded,
    double? fraction,
    int? lastDirectiveSeq,
    List<PreviewTabState>? tabs,
    String? activeTabId,
    String? targetTabId,
    PreviewTabKind? tab,
    String? title,
    String? filePath,
    bool clearFilePath = false,
    int? fileModifiedMs,
    bool clearFileModifiedMs = false,
    bool? externalChangeConflict,
    bool? writingMode,
    bool? autoSave,
    bool clearAutoSave = false,
    String? textContent,
    String? htmlContent,
    String? language,
    FileDiffView? diffView,
    bool clearDiffView = false,
    bool? diffMode,
    bool? editMode,
    PreviewViewMode? viewMode,
    double? splitRatio,
    String? imagePath,
    bool clearImagePath = false,
    Uint8List? imageBytes,
    bool clearImageBytes = false,
    String? focusedJobId,
    bool clearFocusedJobId = false,
    String? focusedAgentId,
    String? officeFormat,
    int? officePage,
    String? browserUrl,
  }) {
    final hasTabPatch = tab != null ||
        title != null ||
        filePath != null ||
        clearFilePath ||
        fileModifiedMs != null ||
        clearFileModifiedMs ||
        externalChangeConflict != null ||
        writingMode != null ||
        autoSave != null ||
        clearAutoSave ||
        textContent != null ||
        htmlContent != null ||
        language != null ||
        diffView != null ||
        clearDiffView ||
        diffMode != null ||
        editMode != null ||
        viewMode != null ||
        splitRatio != null ||
        imagePath != null ||
        clearImagePath ||
        imageBytes != null ||
        clearImageBytes ||
        focusedJobId != null ||
        clearFocusedJobId ||
        focusedAgentId != null ||
        officeFormat != null ||
        officePage != null ||
        browserUrl != null;

    var nextTabs = tabs ?? List<PreviewTabState>.of(this.tabs);
    if (tabs == null) {
      if (nextTabs.isEmpty && (hasTabPatch || visible == true)) {
        nextTabs = [const PreviewTabState(id: 'tab_0')];
      }
      if (hasTabPatch && nextTabs.isNotEmpty) {
        final idx = targetTabId != null
            ? nextTabs.indexWhere((t) => t.id == targetTabId)
            : activeIndex;
        if (idx >= 0 && idx < nextTabs.length) {
          nextTabs[idx] = nextTabs[idx].copyWith(
            tab: tab,
            title: title,
            filePath: filePath,
            clearFilePath: clearFilePath,
            fileModifiedMs: fileModifiedMs,
            clearFileModifiedMs: clearFileModifiedMs,
            externalChangeConflict: externalChangeConflict,
            writingMode: writingMode,
            autoSave: autoSave,
            clearAutoSave: clearAutoSave,
            textContent: textContent,
            htmlContent: htmlContent,
            language: language,
            diffView: diffView,
            clearDiffView: clearDiffView,
            diffMode: diffMode,
            editMode: editMode,
            viewMode: viewMode,
            splitRatio: splitRatio,
            imagePath: imagePath,
            clearImagePath: clearImagePath,
            imageBytes: imageBytes,
            clearImageBytes: clearImageBytes,
            focusedJobId: focusedJobId,
            clearFocusedJobId: clearFocusedJobId,
            focusedAgentId: focusedAgentId,
            officeFormat: officeFormat,
            officePage: officePage,
            browserUrl: browserUrl,
          );
        }
      }
    }
    final nextVisible = visible ?? this.visible;
    final requestedId = activeTabId ?? this.activeTabId;
    // 先按未消毒列表算出实际生效的活跃标签（消毒不增删标签），供非活跃标签图片字节回收判断。
    final effectiveActiveId = nextTabs.isEmpty
        ? ''
        : (requestedId.isNotEmpty && nextTabs.any((t) => t.id == requestedId) ? requestedId : nextTabs.first.id);
    final sanitizedTabs = <PreviewTabState>[
      for (final t in nextTabs)
        // 仅回收「有路径可重载」的图片字节；纯字节图片标签（对话点击打开、无路径）
        // 必须保活字节，否则隐藏后重开永远空白且无法回源。预览不可见或标签非活跃
        // （被切换隐藏）时回收，留待重开时按 imagePath 由预览控件重新读图解码；
        // 活跃图片标签保活字节，避免当前显示的位图被无谓释放。
        if ((!nextVisible || t.tab != PreviewTabKind.image || t.id != effectiveActiveId) && t.imageBytes != null && (t.imagePath ?? '').isNotEmpty)
          t.copyWith(clearImageBytes: true)
        else
          t,
    ];
    final nextActiveId = effectiveActiveId;

    return PreviewState(
      visible: nextVisible,
      expanded: expanded ?? this.expanded,
      fraction: fraction ?? this.fraction,
      lastDirectiveSeq: lastDirectiveSeq ?? this.lastDirectiveSeq,
      tabs: sanitizedTabs,
      activeTabId: nextActiveId,
    );
  }

  Map<String, Object?> toPersistJson() => {
        'visible': visible,
        'expanded': expanded,
        'fraction': fraction,
        'active_tab_id': activeTabId,
        'tabs': [for (final t in tabs) t.toPersistJson()],
      };

  factory PreviewState.fromPersistMap(Map<Object?, Object?> m) {
    final list = <PreviewTabState>[
      for (final item in (m['tabs'] as List?) ?? const [])
        if (item is Map) PreviewTabState.fromPersistMap(item),
    ];
    return PreviewState(
      visible: m['visible'] == true,
      expanded: m['expanded'] == true,
      fraction: ((m['fraction'] as num?)?.toDouble() ?? 0.32).clamp(0.20, 0.65),
      tabs: list,
      activeTabId: (m['active_tab_id'] ?? '').toString(),
    );
  }
}

class OptimisticInput {
  const OptimisticInput({
    required this.clientId,
    required this.text,
    required this.mode,
    required this.createdMs,
    this.attachments = const [],
    this.modes = const [],
  });

  final String clientId, text, mode;
  final int createdMs;
  final List<PendingLocalAttachment> attachments;
  final List<String> modes;
}

class GatewayOverview {
  const GatewayOverview({this.platforms = const [], this.pairedDevices = const [], this.connectedPeers = 0, this.totalPeers = 0});
  final List<({String id, String state, String? mode, String? detail})> platforms;
  final List<({String deviceId, String name})> pairedDevices;
  final int connectedPeers, totalPeers;

  int get connectedChannels => platforms.where((p) => p.state == 'connected').length;
  bool get hasError => platforms.any((p) => p.state == 'error');
  bool get hasActiveLink => connectedChannels > 0 || pairedDevices.isNotEmpty || connectedPeers > 0;
}

class WorkbenchState {
  const WorkbenchState({
    this.connected = false,
    this.connecting = false,
    this.transportName = 'offline',
    this.connectionError,
    this.activeBackendId = 'local',
    this.availableBackends = const [ZiBackendProfile(id: 'local', kind: 'local', daemonReady: true)],
    this.switchingBackend = false,
    this.workspace = '',
    this.defaultWorkspace = '',
    this.hasCustomWorkspace = false,
    this.recentWorkspaces = const [],
    this.openTabs = const [],
    this.activeSessionId,
    this.sessions = const {},
    this.freshNewSessionIds = const {},
    this.unreadDoneSids = const {},
    this.knownSessionTitles = const {},
    this.hibernatedTitles = const {},
    this.sessionNames = const {},
    this.sessionWorkspaces = const {},
    this.sessionUpdatedMs = const {},
    this.savedSessions = const [],
    this.archivedSessions = const [],
    this.sidebarVisible = true,
    this.sidebarWidth = 232.0,
    this.sidebarNavMode = 'sessions',
    this.settingsOpen = false,
    this.modelGuide = false,
    this.settingsSection = 'general',
    this.searchQuery = '',
    this.searchVisible = false,
    this.botSearchVisible = false,
    this.sidebarGroupMode = 'time',
    this.sidebarGroupExpanded = const {},
    this.pinnedSessionKeys = const {},
    this.hiddenProjectWorkspaces = const {},
    this.bots = const [],
    this.botSettings,
    this.botSessions = const {},
    this.expandedBotKeys = const {},
    this.expandedBotArchiveKeys = const {},
    this.groups = const [],
    this.activeGroupId,
    this.groupViews = const {},
    this.botSessionKeys = const {},
    this.botModalOpen = false,
    this.botModalEditBot,
    this.groupModalOpen = false,
    this.groupModalEditId,
    this.groupModalPreselectBot,
    this.projectModalOpen = false,
    this.toastMessage,
    this.toastIsError = false,
    this.previews = const {},
    this.drafts = const {},
    this.activeCommands = const {},
    this.attachments = const {},
    this.optimisticInputs = const {},
    this.sessionRetryErrors = const {},
    this.settledAgentSignatures = const {},
    this.split = const SplitGridState(),
    this.usageReport,
    this.usageLoading = false,
    this.usageSort = 'tokens_desc',
    this.pricingRules = const [],
    this.scheduleTimeline,
    this.schedulesLoading = false,
    this.gatewayOverview,
    this.defaultModel = '',
    this.defaultModelCatalog = const [],
    this.defaultProviders = const [],
    this.adminProviders = const [],
    this.modelCatalogRevision = 0,
    this.adminDefaultContextWindow = 400000,
    this.adminCompactionSummaryPercent = 95,
    this.adminCompactionKeepPercent = 8,
    this.adminGlobalEffort = 'max',
    this.adminImageModel,
    this.adminModelsDevCount = 0,
    this.adminModelsDevCached = false,
    this.adminLoaded = false,
    this.adminLoading = false,
    this.fetchingProviderIds = const {},
  });

  final bool connected, connecting, switchingBackend, hasCustomWorkspace, sidebarVisible, settingsOpen, searchVisible, botSearchVisible;
  final bool modelGuide;

  bool canOfferModelGuide({required bool seen, required bool targeted}) =>
      !seen && !targeted && connected && activeBackendId == 'local' &&
      !settingsOpen && !searchVisible && !switchingBackend && savedSessions.isEmpty &&
      defaultModel.trim().isEmpty && defaultProviders.isEmpty && adminProviders.isEmpty;
  final bool botModalOpen, groupModalOpen, projectModalOpen, usageLoading, schedulesLoading, adminLoaded, adminLoading, adminModelsDevCached, toastIsError;
  final int adminDefaultContextWindow, adminCompactionSummaryPercent, adminCompactionKeepPercent, adminModelsDevCount;
  final String? adminGlobalEffort, adminImageModel;
  final String transportName, activeBackendId, workspace, defaultWorkspace, sidebarNavMode, settingsSection, searchQuery, sidebarGroupMode, usageSort, defaultModel;
  final Map<String, bool> sidebarGroupExpanded;
  /// 置顶键集合：打开会话用 sessionId，纯保存条目用 'saved:uniqueKey'（左栏置顶组 + 顶栏标签靠前共用）。
  final Set<String> pinnedSessionKeys;
  /// 已从左侧项目列表删除的项目工作区（规范化键集合）：仅隐藏项目分组，会话记录保留在磁盘，时间模式仍可见。
  final Set<String> hiddenProjectWorkspaces;
  final List<ZiBackendProfile> availableBackends;
  final String? connectionError, activeSessionId, activeGroupId, groupModalEditId, toastMessage;
  final double sidebarWidth;
  final List<String> recentWorkspaces, openTabs;
  final Map<String, SessionStateView> sessions;
  final Set<String> freshNewSessionIds;
  /// 刚完成一轮回复、用户尚未查看的会话集合（顶部标签最左侧绿点提示；激活/聚焦该会话后清除）。
  final Set<String> unreadDoneSids;
  final Map<String, String> knownSessionTitles;
  final Map<String, String> hibernatedTitles;
  final Map<String, String> sessionNames, sessionWorkspaces, botSessionKeys, drafts, sessionRetryErrors;
  final Map<String, int> sessionUpdatedMs;
  final List<SavedSessionEntry> savedSessions;
  final List<SessionSummary> archivedSessions;
  final List<BotSummaryView> bots;
  final BotGlobalSettingsView? botSettings;
  final Map<String, List<BotSessionEntryView>> botSessions;
  final Set<String> expandedBotKeys;
  final Set<String> expandedBotArchiveKeys;
  final List<GroupSummaryView> groups;
  final Map<String, GroupViewState> groupViews;
  final BotSummaryView? botModalEditBot;
  final BotRefView? groupModalPreselectBot;
  final Map<String, PreviewState> previews;
  final Map<String, List<String>> activeCommands;
  final Map<String, List<PendingLocalAttachment>> attachments;
  final Map<String, List<OptimisticInput>> optimisticInputs;
  final Map<String, Map<String, String>> settledAgentSignatures;
  final SplitGridState split;
  final UsageReportView? usageReport;
  final List<ModelPricingRuleView> pricingRules;
  final ScheduleTimelineView? scheduleTimeline;
  final GatewayOverview? gatewayOverview;
  final List<ModelCatalogEntry> defaultModelCatalog;
  final List<ProviderCatalogEntry> defaultProviders;
  final List<ModelProviderAdminView> adminProviders;
  final int modelCatalogRevision;
  final Set<String> fetchingProviderIds;

  bool get isWslBackend => activeBackendId.startsWith('wsl:');
  String? get activeWslDistro => isWslBackend ? activeBackendId.substring(4) : null;
  ZiBackendProfile get activeBackendProfile => availableBackends.firstWhere(
        (b) => b.id == activeBackendId,
        orElse: () => ZiBackendProfile(
          id: activeBackendId,
          kind: isWslBackend ? 'wsl' : 'local',
          distro: activeWslDistro,
          daemonReady: connected,
        ),
      );

  String effectiveModelFor([SessionStateView? s]) => (s?.model.trim().isNotEmpty == true) ? s!.model : defaultModel;
  List<ModelCatalogEntry> effectiveCatalogFor([SessionStateView? s]) =>
      (s != null && s.modelCatalog.isNotEmpty) ? s.modelCatalog : defaultModelCatalog;
  List<ProviderCatalogEntry> effectiveProvidersFor([SessionStateView? s]) =>
      (s != null && s.configuredProviders.isNotEmpty) ? s.configuredProviders : defaultProviders;
  ModelCatalogEntry? resolveModelEntryFor([SessionStateView? s]) {
    final cat = effectiveCatalogFor(s);
    final ref = s?.modelReference?.trim();
    if (ref != null && ref.isNotEmpty) {
      final byRef = ziResolveCatalogEntry(cat, ref);
      if (byRef != null) return byRef;
    }
    return ziResolveCatalogEntry(cat, effectiveModelFor(s));
  }

  SplitPaneTabs paneTabsFor(SplitSlot slot) {
    final raw = split.tabsFor(slot);
    if (raw.isNotEmpty) return raw;
    if (slot == SplitSlot.tl) {
      final list = <SplitPaneContent>[
        for (final id in openTabs) SplitPaneContent.session(id),
        if (activeGroupId != null) SplitPaneContent.group(activeGroupId!),
      ];
      if (list.isEmpty) return const SplitPaneTabs();
      var idx = 0;
      if (activeGroupId != null) {
        idx = list.length - 1;
      } else if (activeSessionId != null) {
        final found = openTabs.indexOf(activeSessionId!);
        if (found >= 0) idx = found;
      }
      return SplitPaneTabs(tabs: list, activeIndex: idx);
    }
    if (slot == SplitSlot.tr && preview.visible && activeSessionId != null) {
      return SplitPaneTabs.single(SplitPaneContent.preview(activeSessionId!));
    }
    return const SplitPaneTabs();
  }

  SplitPaneContent? paneContentFor(SplitSlot slot) => paneTabsFor(slot).active;

  /// 返回当前屏幕中至少在一个可见窗格内呈现的全部会话 ID（含对话、子代理与预览窗格）。
  /// 只有完全不在此集合中的标签页，才视为“完全隐藏”，允许触发后台空闲自动退订休眠。
  Set<String> visibleSessionIds() {
    final ids = <String>{};
    if (split.hasAnyExtra) {
      for (final slot in SplitSlot.values) {
        final content = paneContentFor(slot);
        final sid = content?.sessionId;
        if (sid != null && sid.isNotEmpty) ids.add(sid);
      }
    } else if (activeGroupId == null && activeSessionId != null && activeSessionId!.isNotEmpty) {
      ids.add(activeSessionId!);
    }
    return ids;
  }

  SessionStateView? get activeSession => activeSessionId != null ? sessions[activeSessionId] : null;

  GroupViewState? get activeGroupView => activeGroupId != null ? groupViews[activeGroupId] : null;

  BotSummaryView? findBotByKey(String key) =>
      bots.cast<BotSummaryView?>().firstWhere((b) => b != null && b.key == key, orElse: () => null);

  BotSummaryView? botForSession(String? sessionId) {
    final bkey = sessionId != null ? botSessionKeys[sessionId] : null;
    return bkey != null ? findBotByKey(bkey) : null;
  }

  PreviewState get preview => (activeSessionId != null ? previews[activeSessionId!] : null) ?? const PreviewState();

  /// 判断某个打开中的会话是否仍为尚未发起对话的“新建对话”（无显式标题、消息、任务或目标记录）。
  /// 注意：当 `sessions[sessionId] == null`（例如历史会话的大快照正在后台 Isolate 解码尚未落地）时，
  /// 绝不误判为“新会话”，仅显式登记在 `freshNewSessionIds` 中的新建标签才视为新鲜空白会话。
  bool isFreshNewSession(String sessionId) {
    if (hibernatedTitles.containsKey(sessionId)) return false;
    final s = sessions[sessionId];
    if (s == null) return freshNewSessionIds.contains(sessionId);
    if (s.sessionTitle.trim().isNotEmpty ||
        s.busy ||
        s.partialText.trim().isNotEmpty ||
        s.goal != null ||
        (s.todo != null && s.todo!.flatSteps.isNotEmpty) ||
        s.itemsOffset > 0 ||
        s.totalItems > 0 ||
        s.sessionTokens > 0 ||
        s.lastRequestMs > 0 ||
        (s.outcome != null && s.outcome!.trim().isNotEmpty)) {
      return false;
    }
    return !s.items.any((it) => it.kind == 'user' || it.kind == 'assistant' || it.kind == 'tool');
  }

  /// 判断离开该会话时是否可安全自动关闭并删除（未发送过请求/未实际使用，且排除草稿、附件、斜杠胶囊、Bot 与活跃分屏）。
  bool isDisposableEmptyNewSession(String sessionId) {
    if (!openTabs.contains(sessionId) || split.hasAnyExtra) return false;
    if (botSessionKeys.containsKey(sessionId) || sessionNames[sessionId] == 'personal_companion') return false;
    if ((drafts[sessionId] ?? '').trim().isNotEmpty ||
        (attachments[sessionId] ?? const []).isNotEmpty ||
        (activeCommands[sessionId] ?? const []).isNotEmpty ||
        (optimisticInputs[sessionId] ?? const []).isNotEmpty ||
        previews[sessionId]?.visible == true) {
      return false;
    }
    final s = sessions[sessionId];
    if (s == null) return false;
    if (!isFreshNewSession(sessionId)) return false;
    return s.items.isEmpty &&
        s.pendingInputs.isEmpty &&
        s.activeJobs.isEmpty &&
        s.subagents.isEmpty &&
        s.activeTools.isEmpty &&
        s.planningTools.isEmpty &&
        s.pendingQuestion == null &&
        s.modes.every((m) => m == 'Normal');
  }

  static final _lineBreakRe = RegExp(r'\r?\n');

  /// 返回会话在标签页与侧边栏中应呈现的真实名称：
  /// 优先后端 `session_title` -> 首条用户文本 -> 顺序化的「新会话 / 新会话 N」（绝不回退裸 UUID）。
  String displayTitleFor(String sessionId, String lang) {
    final bot = botForSession(sessionId);
    final s = sessions[sessionId];
    final explicit = s?.sessionTitle.trim() ?? '';
    if (explicit.isNotEmpty) return explicit;
    final hibernated = hibernatedTitles[sessionId]?.trim() ?? '';
    if (hibernated.isNotEmpty) return hibernated;
    if (bot != null) return bot.label;
    if (s == null) {
      final known = knownSessionTitles[sessionId]?.trim() ?? '';
      if (known.isNotEmpty) return known;
      final diskName = sessionNames[sessionId];
      for (final e in savedSessions) {
        if (e.sessionId == sessionId || (diskName != null && diskName.isNotEmpty && e.name == diskName)) {
          final st = e.title.trim();
          if (st.isNotEmpty) return st;
        }
      }
      if (!freshNewSessionIds.contains(sessionId) && (diskName ?? '').isNotEmpty) {
        return lang == 'en' ? 'Loading…' : '加载中…';
      }
    }
    if (s != null) {
      for (final item in s.items) {
        if (item.kind == 'user') {
          final firstLine = item.text
              .split(_lineBreakRe)
              .map((l) => l.trim())
              .firstWhere((l) => l.isNotEmpty, orElse: () => '');
          if (firstLine.isNotEmpty) {
            return firstLine.length > 32 ? '${firstLine.substring(0, 32)}…' : firstLine;
          }
          if (item.attachments.isNotEmpty) {
            final attTitle = (item.attachments.first.title ?? item.attachments.first.uri ?? item.attachments.first.kind).trim();
            if (attTitle.isNotEmpty) {
              return attTitle.length > 32 ? '${attTitle.substring(0, 32)}…' : attTitle;
            }
          }
        }
      }
    }
    var untitledRank = 0;
    for (final id in openTabs) {
      final candidate = sessions[id];
      final hasExplicit = (candidate?.sessionTitle.trim().isNotEmpty ?? false) ||
          (candidate?.items.any((it) => it.kind == 'user' && (it.text.trim().isNotEmpty || it.attachments.isNotEmpty)) ?? false);
      if (!hasExplicit) {
        untitledRank++;
      }
      if (id == sessionId) {
        return untitledRank <= 1
            ? ZiStrings.tr(lang, 'session.newBase')
            : ZiStrings.tr(lang, 'session.newNumbered', {'n': untitledRank});
      }
    }
    return ZiStrings.tr(lang, 'session.newBase');
  }

  WorkbenchState copyWith({
    bool? connected,
    bool? connecting,
    bool? switchingBackend,
    String? transportName,
    String? activeBackendId,
    List<ZiBackendProfile>? availableBackends,
    String? connectionError,
    bool clearConnectionError = false,
    String? workspace,
    String? defaultWorkspace,
    bool? hasCustomWorkspace,
    List<String>? recentWorkspaces,
    List<String>? openTabs,
    String? activeSessionId,
    bool clearActiveSession = false,
    Map<String, SessionStateView>? sessions,
    Set<String>? freshNewSessionIds,
    Set<String>? unreadDoneSids,
    Map<String, String>? knownSessionTitles,
    Map<String, String>? hibernatedTitles,
    Map<String, String>? sessionNames,
    Map<String, String>? sessionWorkspaces,
    Map<String, int>? sessionUpdatedMs,
    List<SavedSessionEntry>? savedSessions,
    List<SessionSummary>? archivedSessions,
    bool? sidebarVisible,
    double? sidebarWidth,
    String? sidebarNavMode,
    bool? settingsOpen,
    bool? modelGuide,
    String? settingsSection,
    String? searchQuery,
    bool? searchVisible,
    bool? botSearchVisible,
    String? sidebarGroupMode,
    Map<String, bool>? sidebarGroupExpanded,
    Set<String>? pinnedSessionKeys,
    Set<String>? hiddenProjectWorkspaces,
    List<BotSummaryView>? bots,
    BotGlobalSettingsView? botSettings,
    Map<String, List<BotSessionEntryView>>? botSessions,
    Set<String>? expandedBotKeys,
    Set<String>? expandedBotArchiveKeys,
    List<GroupSummaryView>? groups,
    String? activeGroupId,
    bool clearActiveGroup = false,
    Map<String, GroupViewState>? groupViews,
    Map<String, String>? botSessionKeys,
    bool? botModalOpen,
    BotSummaryView? botModalEditBot,
    bool clearBotModalEditBot = false,
    bool? groupModalOpen,
    String? groupModalEditId,
    bool clearGroupModalEditId = false,
    BotRefView? groupModalPreselectBot,
    bool clearGroupModalPreselectBot = false,
    bool? projectModalOpen,
    String? toastMessage,
    bool? toastIsError,
    bool clearToast = false,
    Map<String, PreviewState>? previews,
    Map<String, String>? drafts,
    Map<String, List<String>>? activeCommands,
    Map<String, List<PendingLocalAttachment>>? attachments,
    Map<String, List<OptimisticInput>>? optimisticInputs,
    Map<String, String>? sessionRetryErrors,
    Map<String, Map<String, String>>? settledAgentSignatures,
    SplitGridState? split,
    UsageReportView? usageReport,
    bool? usageLoading,
    String? usageSort,
    List<ModelPricingRuleView>? pricingRules,
    ScheduleTimelineView? scheduleTimeline,
    bool? schedulesLoading,
    GatewayOverview? gatewayOverview,
    String? defaultModel,
    List<ModelCatalogEntry>? defaultModelCatalog,
    List<ProviderCatalogEntry>? defaultProviders,
    List<ModelProviderAdminView>? adminProviders,
    int? modelCatalogRevision,
    int? adminDefaultContextWindow,
    int? adminCompactionSummaryPercent,
    int? adminCompactionKeepPercent,
    String? adminGlobalEffort,
    bool clearAdminGlobalEffort = false,
    String? adminImageModel,
    bool clearAdminImageModel = false,
    int? adminModelsDevCount,
    bool? adminModelsDevCached,
    bool? adminLoaded,
    bool? adminLoading,
    Set<String>? fetchingProviderIds,
  }) => WorkbenchState(
    connected: connected ?? this.connected,
    connecting: connecting ?? this.connecting,
    switchingBackend: switchingBackend ?? this.switchingBackend,
    transportName: transportName ?? this.transportName,
    activeBackendId: activeBackendId ?? this.activeBackendId,
    availableBackends: availableBackends ?? this.availableBackends,
    connectionError: clearConnectionError ? null : (connectionError ?? this.connectionError),
    workspace: workspace ?? this.workspace,
    defaultWorkspace: defaultWorkspace ?? this.defaultWorkspace,
    hasCustomWorkspace: hasCustomWorkspace ?? this.hasCustomWorkspace,
    recentWorkspaces: recentWorkspaces ?? this.recentWorkspaces,
    openTabs: openTabs ?? this.openTabs,
    activeSessionId: clearActiveSession ? null : (activeSessionId ?? this.activeSessionId),
    sessions: sessions ?? this.sessions,
    freshNewSessionIds: freshNewSessionIds ?? this.freshNewSessionIds,
    unreadDoneSids: unreadDoneSids ?? this.unreadDoneSids,
    knownSessionTitles: knownSessionTitles ?? this.knownSessionTitles,
    hibernatedTitles: hibernatedTitles ?? this.hibernatedTitles,
    sessionNames: sessionNames ?? this.sessionNames,
    sessionWorkspaces: sessionWorkspaces ?? this.sessionWorkspaces,
    sessionUpdatedMs: sessionUpdatedMs ?? this.sessionUpdatedMs,
    savedSessions: savedSessions ?? this.savedSessions,
    archivedSessions: archivedSessions ?? this.archivedSessions,
    sidebarVisible: sidebarVisible ?? this.sidebarVisible,
    sidebarWidth: sidebarWidth ?? this.sidebarWidth,
    sidebarNavMode: sidebarNavMode ?? this.sidebarNavMode,
    settingsOpen: settingsOpen ?? this.settingsOpen,
    modelGuide: modelGuide ?? (this.modelGuide && settingsOpen != false && (settingsSection == null || settingsSection == 'models')),
    settingsSection: settingsSection ?? this.settingsSection,
    searchQuery: searchQuery ?? this.searchQuery,
    searchVisible: searchVisible ?? this.searchVisible,
    botSearchVisible: botSearchVisible ?? this.botSearchVisible,
    sidebarGroupMode: sidebarGroupMode ?? this.sidebarGroupMode,
    sidebarGroupExpanded: sidebarGroupExpanded ?? this.sidebarGroupExpanded,
    pinnedSessionKeys: pinnedSessionKeys ?? this.pinnedSessionKeys,
    hiddenProjectWorkspaces: hiddenProjectWorkspaces ?? this.hiddenProjectWorkspaces,
    bots: bots ?? this.bots,
    botSettings: botSettings ?? this.botSettings,
    botSessions: botSessions ?? this.botSessions,
    expandedBotKeys: expandedBotKeys ?? this.expandedBotKeys,
    expandedBotArchiveKeys: expandedBotArchiveKeys ?? this.expandedBotArchiveKeys,
    groups: groups ?? this.groups,
    activeGroupId: clearActiveGroup ? null : (activeGroupId ?? this.activeGroupId),
    groupViews: groupViews ?? this.groupViews,
    botSessionKeys: botSessionKeys ?? this.botSessionKeys,
    botModalOpen: botModalOpen ?? this.botModalOpen,
    botModalEditBot: clearBotModalEditBot ? null : (botModalEditBot ?? this.botModalEditBot),
    groupModalOpen: groupModalOpen ?? this.groupModalOpen,
    groupModalEditId: clearGroupModalEditId ? null : (groupModalEditId ?? this.groupModalEditId),
    groupModalPreselectBot: clearGroupModalPreselectBot ? null : (groupModalPreselectBot ?? this.groupModalPreselectBot),
    projectModalOpen: projectModalOpen ?? this.projectModalOpen,
    toastMessage: clearToast ? null : (toastMessage ?? this.toastMessage),
    toastIsError: clearToast ? false : (toastIsError ?? this.toastIsError),
    previews: previews ?? this.previews,
    drafts: drafts ?? this.drafts,
    activeCommands: activeCommands ?? this.activeCommands,
    attachments: attachments ?? this.attachments,
    optimisticInputs: optimisticInputs ?? this.optimisticInputs,
    sessionRetryErrors: sessionRetryErrors ?? this.sessionRetryErrors,
    settledAgentSignatures: settledAgentSignatures ?? this.settledAgentSignatures,
    split: split ?? this.split,
    usageReport: usageReport ?? this.usageReport,
    usageLoading: usageLoading ?? this.usageLoading,
    usageSort: usageSort ?? this.usageSort,
    pricingRules: pricingRules ?? this.pricingRules,
    scheduleTimeline: scheduleTimeline ?? this.scheduleTimeline,
    schedulesLoading: schedulesLoading ?? this.schedulesLoading,
    gatewayOverview: gatewayOverview ?? this.gatewayOverview,
    defaultModel: defaultModel ?? this.defaultModel,
    defaultModelCatalog: defaultModelCatalog ?? this.defaultModelCatalog,
    defaultProviders: defaultProviders ?? this.defaultProviders,
    adminProviders: adminProviders ?? this.adminProviders,
    modelCatalogRevision: modelCatalogRevision ?? this.modelCatalogRevision,
    adminDefaultContextWindow: adminDefaultContextWindow ?? this.adminDefaultContextWindow,
    adminCompactionSummaryPercent: adminCompactionSummaryPercent ?? this.adminCompactionSummaryPercent,
    adminCompactionKeepPercent: adminCompactionKeepPercent ?? this.adminCompactionKeepPercent,
    adminGlobalEffort: clearAdminGlobalEffort ? null : (adminGlobalEffort ?? this.adminGlobalEffort),
    adminImageModel: clearAdminImageModel ? null : (adminImageModel ?? this.adminImageModel),
    adminModelsDevCount: adminModelsDevCount ?? this.adminModelsDevCount,
    adminModelsDevCached: adminModelsDevCached ?? this.adminModelsDevCached,
    adminLoaded: adminLoaded ?? this.adminLoaded,
    adminLoading: adminLoading ?? this.adminLoading,
    fetchingProviderIds: fetchingProviderIds ?? this.fetchingProviderIds,
  );
}

final themePrefsProvider =
    NotifierProvider<ThemePrefsNotifier, ZiThemePrefs>(ThemePrefsNotifier.new);

class ThemePrefsNotifier extends Notifier<ZiThemePrefs> {
  WindowSettings? _store;
  bool _ready = false;

  File? get preferencesFile => ZiThemePrefs.prefsFile();

  @override
  ZiThemePrefs build() {
    final file = preferencesFile;
    if (file != null) {
      final store = _store = WindowSettings(file, (raw) {
        if (!ref.mounted) return;
        final next = ZiThemePrefs.fromJsonMap(raw);
        _apply(next, initial: !_ready);
        _ready = true;
      });
      final focus = ZiWindowBridge.onFocusChanged.distinct().listen((active) {
        unawaited(active ? store.refresh() : store.flush());
      });
      ref.onDispose(() { unawaited(focus.cancel()); store.dispose(); });
      unawaited(store.start());
    }
    return const ZiThemePrefs();
  }

  void _apply(ZiThemePrefs next, {bool initial = false}) {
    final prev = state;
    if (initial || prev.resolvePalette().isDark != next.resolvePalette().isDark) {
      unawaited(ZiWindowBridge.setDarkMode(next.resolvePalette().isDark));
    }
    if (initial || prev.autoStart != next.autoStart) {
      unawaited(ZiWindowBridge.syncAutoStart(next.autoStart));
    }
    if (jsonEncode(prev.toJsonMap()) != jsonEncode(next.toJsonMap())) state = next;
  }

  void update(ZiThemePrefs Function(ZiThemePrefs) transform) {
    final prev = state, next = transform(state);
    _apply(next);
    _store?.change(prev.toJsonMap(), next.toJsonMap(), immediate: prev.preset != next.preset || prev.autoStart != next.autoStart);
  }

  void flushSave() => unawaited(_store?.flush());

  bool adjustFontScale(double delta) {
    final prev = state.fontScale;
    final clamped = (((prev + delta) * 20).round() / 20.0).clamp(0.80, 1.45);
    if ((clamped - prev).abs() < 0.001) return false;
    update((p) => p.copyWith(fontScale: clamped));
    return true;
  }

  bool resetFontScale() {
    if ((state.fontScale - 1.0).abs() < 0.001) return false;
    update((p) => p.copyWith(fontScale: 1.0));
    return true;
  }
}
