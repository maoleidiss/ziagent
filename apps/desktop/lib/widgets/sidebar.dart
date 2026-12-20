import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../l10n/strings.g.dart';
import '../platform/window_bridge.dart';
import '../protocol/models.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'bot_avatar.dart';
import 'bot_panel.dart';
import 'brand_avatar.dart';
import 'selectable_area.dart';
import 'sidebar_bottom_bar.dart';
import 'zi_controls.dart';
import 'zi_hover_track.dart';

final RegExp _uuidSessionRe = RegExp(
  r'^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$',
  caseSensitive: false,
);

typedef _TimeItem = ({
  bool isOpen,
  String? sid,
  SavedSessionEntry? saved,
  bool isFresh,
  int updatedMs,
  int order,
});

typedef _GroupEntry = ({bool isOpen, String? sid, SavedSessionEntry? saved});

int _compareSidebarSessionItems(_TimeItem a, _TimeItem b) {
  if (a.isFresh != b.isFresh) return a.isFresh ? -1 : 1;
  final byTime = b.updatedMs.compareTo(a.updatedMs);
  if (byTime != 0) return byTime;
  if (a.isOpen != b.isOpen) return a.isOpen ? -1 : 1;
  return a.isOpen ? b.order.compareTo(a.order) : a.order.compareTo(b.order);
}

typedef _SidebarRow = ({
  String kind, // empty | section | group
  String? groupType, // project | time
  String sectionTag, // time | proj
  String? label,
  String? keyStr,
  String? workspace,
  int count,
  bool collapsed,
  double topGap,
  List<_GroupEntry> entries,
});

/// 1:1 Open Design Rev 28 液态玻璃侧边栏：
/// - 正常态显示品牌字标、动画搜索框、会话列表（旋转流式态、`⋮` 90° 旋转动画与弹簧弹出菜单）与底部设置入口
/// - 打开设置时平滑切换为设置导航面板（悬停左箭头微滑）
class ZiSidebar extends ConsumerStatefulWidget {
  const ZiSidebar({
    super.key,
    required this.palette,
    required this.prefs,
    this.maxWidth,
  });

  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final double? maxWidth;

  @override
  ConsumerState<ZiSidebar> createState() => _ZiSidebarState();
}

class _ZiSidebarState extends ConsumerState<ZiSidebar> {
  final TextEditingController _searchCtrl = TextEditingController();
  final FocusNode _searchFocus = FocusNode();
  final TextEditingController _renameCtrl = TextEditingController();
  final FocusNode _renameFocus = FocusNode();
  final Map<String, LayerLink> _menuLinks = {};
  final Map<String, GlobalKey> _menuAnchorKeys = {};
  final OverlayPortalController _sessionMenuPortal = OverlayPortalController();
  late final ZiSteppedSpinAnimation _spin;
  String? _renamingId;
  String? _menuOpenId;
  String? _lastMenuAnchorId;
  bool _menuOpenBelow = true;
  Offset _menuOffset = const Offset(8, -2);
  Offset _menuInitialOffset = const Offset(-6, 0);
  bool _menuConfirmDelete = false;
  bool _groupMenuOpen = false;
  bool _searchFocused = false;

  LayerLink _menuLinkFor(String sid) => _menuLinks.putIfAbsent(sid, LayerLink.new);
  GlobalKey _menuKeyFor(String sid) => _menuAnchorKeys.putIfAbsent(sid, GlobalKey.new);

  @override
  void initState() {
    super.initState();
    _spin = ZiSteppedSpinAnimation(periodMs: 1100);
    _searchFocus.addListener(_onSearchFocusChange);
  }

  void _onSearchFocusChange() {
    if (mounted && _searchFocused != _searchFocus.hasFocus) {
      setState(() => _searchFocused = _searchFocus.hasFocus);
    }
  }

  @override
  void dispose() {
    _searchFocus.removeListener(_onSearchFocusChange);
    _spin.dispose();
    _searchCtrl.dispose();
    _searchFocus.dispose();
    _renameCtrl.dispose();
    _renameFocus.dispose();
    super.dispose();
  }

  void _closeSessionMenu() => setState(() {
        _menuOpenId = null;
        _menuConfirmDelete = false;
      });

  @override
  Widget build(BuildContext context) {
    final rawWidth = ref.watch(workbenchProvider.select((s) => s.sidebarWidth));
    final sidebarWidth = widget.maxWidth != null ? rawWidth.clamp(176.0, widget.maxWidth!) : rawWidth;
    final settingsOpen = ref.watch(workbenchProvider.select((s) => s.settingsOpen));
    final anyBusy = ref.watch(workbenchProvider.select((s) => s.sessions.values.any((x) => x.busy)));
    final p = widget.palette;
    if (anyBusy) {
      _spin.start();
    } else {
      _spin.stop();
    }

    return SizedBox(
      width: sidebarWidth,
      child: Padding(
        padding: const EdgeInsets.fromLTRB(4, 0, 2, 4),
        child: ZiCrossfadeEntrance(
          key: ValueKey('sidebar-$settingsOpen'),
          offsetY: 0,
          duration: const Duration(milliseconds: 180),
          child: settingsOpen ? _buildSettingsNav(p) : _buildSessionsPane(p),
        ),
      ),
    );
  }

  Widget _buildSessionsPane(ZiDesignPalette p) {
    final lang = widget.prefs.language;
    ref.watch(workbenchProvider.select((s) => (s.savedSessions, s.pinnedSessionKeys, s.archivedSessions)));
    ref.watch(workbenchProvider.select((s) => [
          s.activeSessionId ?? '',
          s.activeSession?.busy == true,
          s.sidebarNavMode,
          s.searchVisible,
          s.botSearchVisible,
          s.searchQuery,
          s.sidebarGroupMode,
          for (final e in s.sidebarGroupExpanded.entries) '${e.key}:${e.value}',
          s.workspace,
          for (final id in s.openTabs)
            '$id:${s.sessionNames[id] ?? ''}:${s.sessionWorkspaces[id] ?? ''}:${s.sessionUpdatedMs[id] ?? 0}:${s.sessions[id]?.lastRequestMs ?? 0}:${s.displayTitleFor(id, lang)}:${s.sessions[id]?.busy == true}:${s.sessions[id]?.error != null}:${s.isFreshNewSession(id)}',
        ].join('\n')));
    final wb = ref.read(workbenchProvider);
    final notifier = ref.read(workbenchProvider.notifier);
    final query = wb.searchQuery.trim().toLowerCase();
    final isBotsMode = wb.sidebarNavMode == 'bots';

    final openIds = wb.openTabs.where((id) {
      if (query.isEmpty) return true;
      return wb.displayTitleFor(id, lang).toLowerCase().contains(query) || id.toLowerCase().contains(query);
    }).toList();

    bool isSameOpenOrArchived(String name, String entryWs) {
      for (final id in wb.openTabs) {
        if (wb.sessionNames[id] != name) continue;
        final openWs = wb.sessionWorkspaces[id] ?? '';
        if (entryWs.isEmpty || openWs.isEmpty || _sameWs(openWs, entryWs)) return true;
      }
      for (final a in wb.archivedSessions) {
        if (a.name != name) continue;
        if (entryWs.isEmpty || a.workspace.isEmpty || _sameWs(a.workspace, entryWs)) return true;
      }
      return false;
    }

    final savedFiltered = wb.savedSessions.where((entry) {
      // Another window owning a live session is not a reason to hide it here.
      if ((entry.sessionId != null && wb.openTabs.contains(entry.sessionId)) ||
          isSameOpenOrArchived(entry.name, entry.workspace)) {
        return false;
      }
      if (_uuidSessionRe.hasMatch(entry.name) &&
          entry.title.trim().isEmpty &&
          entry.updatedMs == 0 &&
          !notifier.hasPersistedDraftForSavedEntry(entry)) {
        return false;
      }
      if (query.isEmpty) return true;
      return entry.displayTitle.toLowerCase().contains(query) || entry.name.toLowerCase().contains(query) || entry.summary.toLowerCase().contains(query);
    }).toList();

    final activeMenuKeys = <String>{
      for (final id in wb.openTabs) ...[id, 'time::$id', 'proj::$id', 'chan::$id', 'pinned::$id'],
      for (final entry in savedFiltered) ...[
        'saved:${entry.uniqueKey}',
        'time::saved:${entry.uniqueKey}',
        'proj::saved:${entry.uniqueKey}',
        'chan::saved:${entry.uniqueKey}',
        'pinned::saved:${entry.uniqueKey}',
      ],
    };
    _menuLinks.removeWhere((k, _) => !activeMenuKeys.contains(k));
    _menuAnchorKeys.removeWhere((k, _) => !activeMenuKeys.contains(k));

    final content = Column(
      key: const ValueKey('sidebar-sessions'),
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(12, 10, 8, 6),
          child: Row(children: [
            const ZiBrandAvatar(size: 28),
            const SizedBox(width: 9),
            Expanded(
              child: Text(
                'ZiAgent',
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(fontSize: 18.5, fontWeight: FontWeight.w800, letterSpacing: -0.1, color: p.wordmarkColor),
              ),
            ),
            ZiIconButton(icon: 'sidebar', palette: p, size: 28, iconSize: 16.5, radius: 7.5, pressScale: 0.92, onTap: notifier.toggleSidebar),
          ]),
        ),
        Padding(
          padding: const EdgeInsets.fromLTRB(8, 4, 8, 4),
          child: Row(children: [
            Expanded(
              child: Row(mainAxisSize: MainAxisSize.min, children: [
                Flexible(child: _SidebarHeadingTab(label: ZiStrings.tr(lang, 'sidebar.heading'), selected: !isBotsMode, palette: p, onTap: () { setState(() => _groupMenuOpen = false); notifier.setSidebarNavMode('sessions'); })),
                const SizedBox(width: 6),
                Flexible(child: _SidebarHeadingTab(label: 'Bot', selected: isBotsMode, palette: p, onTap: () { setState(() { _groupMenuOpen = false; _menuOpenId = null; }); notifier.setSidebarNavMode('bots'); })),
              ]),
            ),
            if (isBotsMode) ...[
              ZiIconButton(icon: 'search', palette: p, active: wb.botSearchVisible, onTap: notifier.toggleBotSearch),
              const SizedBox(width: 2),
              ZiIconButton(icon: 'plus', palette: p, onTap: () => notifier.openBotModal()),
            ] else ...[
              ZiIconButton(
                icon: 'search', palette: p, active: wb.searchVisible,
                onTap: () {
                  setState(() => _groupMenuOpen = false);
                  notifier.toggleSearch();
                  if (!wb.searchVisible) { Future.microtask(() => _searchFocus.requestFocus()); } else { _searchCtrl.clear(); }
                },
              ),
              const SizedBox(width: 2),
              _buildGroupFilterTrigger(wb, p, lang),
              const SizedBox(width: 2),
              Semantics(
                label: ZiStrings.tr(lang, (wb.sidebarGroupMode == 'project' || wb.sidebarGroupMode == 'project_time') ? 'sidebar.newProject' : 'sidebar.newSession'),
                child: ZiHoverTooltip(
                  tooltip: ZiStrings.tr(lang, (wb.sidebarGroupMode == 'project' || wb.sidebarGroupMode == 'project_time') ? 'sidebar.newProject' : 'sidebar.newSession'),
                  palette: p,
                  child: ZiIconButton(
                    icon: (wb.sidebarGroupMode == 'project' || wb.sidebarGroupMode == 'project_time') ? 'plus' : 'new-chat',
                    animateSwitch: true,
                    palette: p,
                    onTap: () {
                      setState(() => _groupMenuOpen = false);
                      if (wb.sidebarGroupMode == 'project' || wb.sidebarGroupMode == 'project_time') {
                        notifier.openProjectModal();
                      } else {
                        notifier.newSession();
                      }
                    },
                  ),
                ),
              ),
            ],
          ]),
        ),
        Expanded(
          child: ClipRect(
            child: AnimatedSwitcher(
              duration: const Duration(milliseconds: 210),
              switchInCurve: ZiMotion.out,
              switchOutCurve: ZiMotion.out,
              layoutBuilder: (currentChild, previousChildren) => Stack(
                fit: StackFit.expand,
                children: [...previousChildren, ?currentChild],
              ),
              transitionBuilder: (child, animation) {
                final isBotsChild = child.key == const ValueKey('nav-bots-body');
                final offset = isBotsChild ? const Offset(0.08, 0) : const Offset(-0.08, 0);
                return FadeTransition(
                  opacity: animation,
                  child: SlideTransition(
                    position: animation.drive(Tween<Offset>(begin: offset, end: Offset.zero)),
                    child: child,
                  ),
                );
              },
              child: isBotsMode
                  ? KeyedSubtree(
                      key: const ValueKey('nav-bots-body'),
                      child: ZiBotSidebarView(palette: p, prefs: widget.prefs, lang: lang),
                    )
                  : KeyedSubtree(
                      key: const ValueKey('nav-sessions-body'),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: [
                          ZiAnimatedSearchField(
                            visible: wb.searchVisible,
                            controller: _searchCtrl,
                            focusNode: _searchFocus,
                            palette: p,
                            placeholder: ZiStrings.tr(lang, 'sidebar.searchPlaceholder'),
                            backgroundColor: p.surface.withValues(
                              alpha: _searchFocused ? (p.isDark ? 0.68 : 0.80) : (p.isDark ? 0.48 : 0.62),
                            ),
                            borderColor: _searchFocused ? p.ink.withValues(alpha: p.isDark ? 0.28 : 0.18) : p.glassBorder,
                            onChanged: (v) {
                              notifier.setSearchQuery(v);
                              setState(() {});
                            },
                            onClear: () {
                              _searchCtrl.clear();
                              notifier.setSearchQuery('');
                              setState(() {});
                            },
                          ),
                          Expanded(
                            child: Builder(
                              builder: (_) {
                                final rows = _buildGroupedSessionRows(wb, openIds, savedFiltered, query.isNotEmpty, lang);
                                return ZiSlidingHoverScope(
                                  palette: p,
                                  child: CustomScrollView(
                                    slivers: [
                                      for (final row in rows) ..._buildSidebarRowSlivers(row, wb, p, lang),
                                    ],
                                  ),
                                );
                              },
                            ),
                          ),
                        ],
                      ),
                    ),
            ),
          ),
        ),
        ZiSidebarBottomBar(palette: p, prefs: widget.prefs),
      ],
    );

    final menuSid = _menuOpenId ?? _lastMenuAnchorId;
    final menuLink = menuSid != null ? _menuLinks[menuSid] : null;

    return ZiAnchoredPopover(
      isOpen: !isBotsMode && _menuOpenId != null && menuLink != null,
      controller: _sessionMenuPortal,
      link: menuLink,
      attachTarget: false,
      targetAnchor: _menuOpenBelow ? Alignment.topLeft : Alignment.bottomLeft,
      followerAnchor: _menuOpenBelow ? Alignment.topLeft : Alignment.bottomLeft,
      offset: _menuOffset,
      initialOffset: _menuInitialOffset,
      onTapOutside: _closeSessionMenu,
      onClosed: () {
        if (mounted && _menuOpenId == null) setState(() => _lastMenuAnchorId = null);
      },
      popoverBuilder: (_) => menuSid != null && menuLink != null
          ? _buildFloatingSessionMenu(wb, menuSid, savedFiltered, p, lang)
          : const SizedBox.shrink(),
      child: content,
    );
  }

  Widget _buildGroupFilterTrigger(WorkbenchState wb, ZiDesignPalette p, String lang) {
    final notifier = ref.read(workbenchProvider.notifier);
    return ZiAnchoredPopover(
      isOpen: _groupMenuOpen,
      targetAnchor: Alignment.bottomLeft,
      followerAnchor: Alignment.topLeft,
      offset: const Offset(-28, 5),
      initialOffset: const Offset(0, -4),
      onTapOutside: () => setState(() => _groupMenuOpen = false),
      popoverBuilder: (_) => ziPopupMenuCard(
        palette: p,
        prefs: widget.prefs,
        width: 180,
        children: [
          for (final (mode, icon, labelKey) in const [
            ('time', 'clock', 'sidebar.groupByTime'),
            ('project', 'folder', 'sidebar.groupByProject'),
            ('time_project', 'calendar', 'sidebar.groupByTimeProject'),
            ('project_time', 'folder-locate', 'sidebar.groupByProjectTime'),
          ])
            ZiMenuRow(
              icon: icon,
              label: ZiStrings.tr(lang, labelKey),
              selected: wb.sidebarGroupMode == mode,
              selectedBg: p.selected,
              showCheck: true,
              fontSize: 12.0,
              fontWeight: FontWeight.w400,
              padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 6),
              palette: p,
              onTap: () {
                setState(() => _groupMenuOpen = false);
                notifier.setSidebarGroupMode(mode);
              },
            ),
        ],
      ),
      child: ZiIconButton(
        icon: 'list-filter',
        palette: p,
        active: _groupMenuOpen,
        onTap: () => setState(() {
          _groupMenuOpen = !_groupMenuOpen;
          if (_groupMenuOpen) {
            _menuOpenId = null;
            _menuConfirmDelete = false;
          }
        }),
      ),
    );
  }

  static String _normWs(String raw) => ziNormalizeWorkspace(raw);
  static bool _sameWs(String a, String b) => _normWs(a) == _normWs(b);
  String _projectLabel(String workspace, String lang) {
    final home = Platform.environment['USERPROFILE'] ?? Platform.environment['HOME'] ?? '';
    if (home.isNotEmpty && _sameWs(workspace, home)) return lang == 'en' ? 'Default History' : '默认历史会话';
    return ziProjectLabel(workspace, defaultLabel: ZiStrings.tr(lang, 'sidebar.groupProjectDefault'));
  }

  /// 分组收纳阈值：组内超过该条数时进入固定高度内层视口，余项随鼠标滑轮在视口内自然滑出/滑回，无展开提示行。
  /// 纯按时间模式例外：完全展开不进视口（见 _buildSidebarRowSlivers）。
  static const int _kSidebarGroupVisibleLimit = 8;
  static const double _kSidebarGroupRowExtent = 37.0;

  int _activeEntryIndexInRow(_SidebarRow row, WorkbenchState wb) {
    final activeSid = wb.activeSessionId;
    if (activeSid == null) return -1;
    for (var i = 0; i < row.entries.length; i++) {
      if (row.entries[i].sid == activeSid) return i;
    }
    return -1;
  }

  List<Widget> _buildSidebarRowSlivers(_SidebarRow row, WorkbenchState wb, ZiDesignPalette p, String lang) {
    final notifier = ref.read(workbenchProvider.notifier);
    if (row.kind == 'empty') {
      final isProjectEmpty = row.groupType == 'project' && wb.searchQuery.trim().isEmpty;
      // 正在连接/恢复且尚无数据时不要误报「没有匹配的会话」：明确告知正在恢复上次会话。
      final isBootLoading = wb.connecting && !wb.connected && wb.searchQuery.trim().isEmpty;
      final emptyMsg = isProjectEmpty
          ? (lang == 'en'
              ? 'No project sessions yet\nClick + above to create or open one'
              : '暂无项目会话\n点击上方 + 新建或打开项目')
          : isBootLoading
              ? (lang == 'en' ? 'Restoring your previous sessions…' : '正在恢复上次会话…')
              : ZiStrings.tr(lang, 'sidebar.noResults');
      return [
        SliverPadding(
          padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
          sliver: SliverToBoxAdapter(
            child: Padding(
              padding: const EdgeInsets.symmetric(vertical: 28, horizontal: 8),
              child: Center(
                child: Text(
                  emptyMsg,
                  textAlign: TextAlign.center,
                  style: TextStyle(fontSize: 12, height: 1.5, color: p.muted),
                ),
              ),
            ),
          ),
        ),
      ];
    }
    if (row.kind == 'section') {
      return [
        SliverPadding(
          padding: EdgeInsets.fromLTRB(12, row.topGap, 12, 2),
          sliver: SliverToBoxAdapter(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                if (row.topGap > 0) ...[
                  Container(height: 0.7, color: p.seamSoft),
                  const SizedBox(height: 7),
                ],
                Row(
                  children: [
                    Text(
                      row.label ?? '',
                      style: TextStyle(
                        fontSize: 11.5,
                        fontWeight: FontWeight.w700,
                        letterSpacing: 0.6,
                        color: p.muted.withValues(alpha: 0.88),
                      ),
                    ),
                    if (row.groupType == 'project') ...[
                      const Spacer(),
                      ZiIconButton(
                        icon: 'plus',
                        size: 18,
                        iconSize: 11.5,
                        radius: 5,
                        palette: p,
                        onTap: () {
                          _closeSessionMenu();
                          setState(() => _groupMenuOpen = false);
                          notifier.openProjectModal();
                        },
                      ),
                    ],
                  ],
                ),
                if (row.groupType == 'project' && row.count == 0)
                  Padding(
                    padding: const EdgeInsets.only(top: 4, bottom: 2),
                    child: Text(
                      ZiStrings.tr(lang, 'sidebar.section.noProjects'),
                      style: TextStyle(fontSize: 11.2, color: p.muted.withValues(alpha: 0.72)),
                    ),
                  ),
              ],
            ),
          ),
        ),
      ];
    }
    if (row.kind != 'group') return const [];
    final isProj = row.groupType == 'project';
    final isChan = row.groupType == 'channel';
    // 纯按时间模式完全展开：时间桶与置顶组不折叠、无自动收纳（组合模式维持原折叠）；置顶条目在纯时间下不混入时间桶，
    // 若置顶组仍可收起则该批会话会被藏起。
    final isPureTimeGroup = wb.sidebarGroupMode == 'time' && (row.groupType == 'time' || row.groupType == 'pinned');
    final isActiveProj = isProj && row.workspace != null && _sameWs(row.workspace!, wb.workspace);
    final groupKey = row.keyStr ?? row.label ?? 'grp';

    Widget header = ZiSidebarSectionHeader(
      icon: (isProj || isChan) ? 'folder' : (row.groupType == 'pinned' ? 'pin' : 'clock'),
      label: row.label ?? '',
      count: row.count,
      collapsible: !isPureTimeGroup,
      collapsed: isPureTimeGroup ? false : row.collapsed,
      showCount: !isProj,
      iconSize: isProj ? 15.0 : 13.5,
      fontSize: isProj ? 13.2 : 12.2,
      fontWeight: isProj ? FontWeight.w700 : FontWeight.w600,
      iconColor: isProj ? (isActiveProj ? p.brand : p.ink.withValues(alpha: 0.80)) : p.ink.withValues(alpha: 0.72),
      textColor: isProj ? p.ink : p.ink.withValues(alpha: 0.85),
      padding: isProj ? const EdgeInsets.fromLTRB(7, 5, 4, 4) : const EdgeInsets.fromLTRB(7, 3, 7, 2),
      palette: p,
      onToggle: () {
        _closeSessionMenu();
        notifier.setSidebarGroupExpanded(groupKey, row.collapsed);
      },
      trailing: isProj && row.workspace != null
          ? Semantics(
              label: ZiStrings.tr(lang, 'sidebar.newSessionInProject'),
              child: ZiIconButton(
                icon: 'new-chat',
                size: 22,
                iconSize: 13.0,
                radius: 6,
                palette: p,
                onTap: () {
                  _closeSessionMenu();
                  setState(() => _groupMenuOpen = false);
                  notifier.setSidebarGroupExpanded('proj:${_normWs(row.workspace!)}', true);
                  notifier.newSession(workspaceOverride: row.workspace);
                },
              ),
            )
          : row.groupType == 'time'
              ? Semantics(
                  label: lang == 'en' ? 'New conversation' : '新建对话',
                  child: ZiIconButton(
                    icon: 'new-chat',
                    size: 22,
                    iconSize: 13.0,
                    radius: 6,
                    palette: p,
                    onTap: () {
                      _closeSessionMenu();
                      setState(() => _groupMenuOpen = false);
                      notifier.newSession();
                    },
                  ),
                )
              : null,
    );
    if (isProj && row.workspace != null) {
      final projMenuKey = 'project:${_normWs(row.workspace!)}';
      final projLink = _menuLinks.putIfAbsent(projMenuKey, LayerLink.new);
      _menuAnchorKeys.putIfAbsent(projMenuKey, GlobalKey.new);
      header = CompositedTransformTarget(
        link: projLink,
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onSecondaryTapUp: (d) => _openSessionMenu(projMenuKey, pointerGlobalPos: d.globalPosition),
          child: ZiDraggable<ZiPaneDragPayload>(
            data: ZiPaneDragPayload.workspace(row.workspace!, title: row.label ?? ''),
            feedback: ziDragGhost(row.label ?? '', p),
            child: header,
          ),
        ),
      );
    }

    Widget buildEntry(_GroupEntry e) => e.isOpen
        ? _buildSessionTile(wb, e.sid!, p, lang, sectionTag: row.sectionTag)
        : _buildSavedSessionTile(wb, e.saved!, p, lang, sectionTag: row.sectionTag);

    final padding = EdgeInsets.fromLTRB(8, row.topGap + (row.topGap == 0 ? 2 : 0), 8, 0);
    // Time groups share the main viewport. Never mount every historical row to edit one title.
    if (isPureTimeGroup) {
      return [
        SliverPadding(padding: padding, sliver: SliverToBoxAdapter(child: header)),
        SliverPadding(
          padding: const EdgeInsets.symmetric(horizontal: 8),
          sliver: SliverList.builder(
            key: ValueKey(groupKey), itemCount: row.entries.length,
            itemBuilder: (_, i) => buildEntry(row.entries[i]),
          ),
        ),
      ];
    }
    return [SliverPadding(
      padding: padding,
      sliver: SliverToBoxAdapter(child: Column(
        key: ValueKey(groupKey), mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          header,
          ZiCollapsible(
            key: ValueKey('coll:$groupKey'), expanded: !row.collapsed,
            duration: const Duration(milliseconds: 190), reverseDuration: const Duration(milliseconds: 160),
            child: row.entries.length > _kSidebarGroupVisibleLimit
                ? _SidebarGroupViewport(key: ValueKey('vp:$groupKey'), entries: row.entries,
                    buildEntry: buildEntry, activeIndex: _activeEntryIndexInRow(row, wb))
                : Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [for (final e in row.entries) buildEntry(e)]),
          ),
        ],
      )),
    )];
  }

  List<_SidebarRow> _buildGroupedSessionRows(
    WorkbenchState wb,
    List<String> openIds,
    List<SavedSessionEntry> savedFiltered,
    bool hasQuery,
    String lang,
  ) {
    if (openIds.isEmpty && savedFiltered.isEmpty) {
      return const [
        (kind: 'empty', groupType: null, sectionTag: 'time', label: null, keyStr: null, workspace: null, count: 0, collapsed: false, topGap: 0, entries: []),
      ];
    }

    // 远程渠道会话与本地会话共用同一套分组管线：纯时间模式按时间分桶、
    // 项目/组合模式按渠道来源成伪项目组、置顶区同样可收纳；仅分组键不同，
    // 行渲染（_buildSessionTile/_buildSavedSessionTile）与右键菜单共用同一基座。
    String channelLabel(String source) => switch (source) {
          'qq' => 'QQ',
          'wechat' => lang == 'en' ? 'WeChat' : '微信',
          'feishu' => lang == 'en' ? 'Feishu' : '飞书',
          'telegram' => 'Telegram',
          'discord' => 'Discord',
          'personal' => lang == 'en' ? 'Personal Agent' : '个人智能',
          _ => source,
        };

    String? openChannelSource(String sid) {
      final name = wb.sessionNames[sid]?.trim() ?? '';
      if (name == 'personal_companion') return 'personal';
      for (final id in const ['qq', 'wechat', 'feishu', 'telegram', 'discord']) {
        if (name.startsWith('im-$id-')) return id;
      }
      return null;
    }

    // 置顶与分组来源无关：远程渠道会话与本地会话同等进入置顶区，其余条目再按模式分流。
    String savedChannelSource(SavedSessionEntry e) => e.source.isNotEmpty ? e.source : (e.name == 'personal_companion' ? 'personal' : '');
    bool pinHitOpen(String sid) => wb.pinnedSessionKeys.contains(sid);
    bool pinHitSaved(SavedSessionEntry e) => wb.pinnedSessionKeys.contains('saved:${e.uniqueKey}');

    List<_SidebarRow> buildChannelRows({double firstTopGap = 0.0}) {
      final groups = <String, ({List<_TimeItem> items, int latestMs})>{};
      void addItem(String source, _TimeItem item) {
        final g = groups.putIfAbsent(source, () => (items: <_TimeItem>[], latestMs: 0));
        g.items.add(item);
        if (item.updatedMs > g.latestMs) groups[source] = (items: g.items, latestMs: item.updatedMs);
      }

      for (var i = 0; i < openIds.length; i++) {
        final sid = openIds[i];
        if (pinHitOpen(sid)) continue;
        final src = openChannelSource(sid);
        if (src == null) continue;
        final viewMs = wb.sessions[sid]?.lastRequestMs ?? 0;
        addItem(src, (
          isOpen: true,
          sid: sid,
          saved: null,
          isFresh: wb.isFreshNewSession(sid),
          updatedMs: viewMs > 0 ? viewMs : (wb.sessionUpdatedMs[sid] ?? 0),
          order: i,
        ));
      }
      for (var i = 0; i < savedFiltered.length; i++) {
        final entry = savedFiltered[i];
        if (pinHitSaved(entry)) continue;
        final src = savedChannelSource(entry);
        if (src.isEmpty) continue;
        addItem(src, (
          isOpen: false,
          sid: null,
          saved: entry,
          isFresh: false,
          updatedMs: entry.updatedMs,
          order: i,
        ));
      }
      if (groups.isEmpty) return const [];
      final sorted = groups.entries.toList()..sort((a, b) => b.value.latestMs.compareTo(a.value.latestMs));
      final total = groups.values.fold<int>(0, (s, g) => s + g.items.length);
      final rows = <_SidebarRow>[
        (
          kind: 'section',
          groupType: 'channel',
          sectionTag: 'chan',
          label: lang == 'en' ? 'Remote channels' : '远程渠道',
          keyStr: 'sec:chan',
          workspace: null,
          count: total,
          collapsed: false,
          topGap: firstTopGap,
          entries: const [],
        ),
      ];
      for (final e in sorted) {
        e.value.items.sort(_compareSidebarSessionItems);
        // 收纳键并入项目命名空间（proj:channel:<来源>），旧 chan: 键仅作一次兼容读。
        final chanKey = 'proj:channel:${e.key}';
        rows.add((
          kind: 'group',
          groupType: 'channel',
          sectionTag: 'chan',
          label: channelLabel(e.key),
          keyStr: chanKey,
          workspace: null,
          count: e.value.items.length,
          collapsed: !hasQuery && !(wb.sidebarGroupExpanded[chanKey] ?? wb.sidebarGroupExpanded['chan:${e.key}'] ?? true),
          topGap: rows.length == 1 ? 2.0 : 6.0,
          entries: [for (final it in e.value.items) (isOpen: it.isOpen, sid: it.sid, saved: it.saved)],
        ));
      }
      return rows;
    }

    final restOpenIds = [for (final sid in openIds) if (!pinHitOpen(sid)) sid];
    final restSaved = [for (final e in savedFiltered) if (!pinHitSaved(e)) e];
    final pinnedRow = (() {
      final items = <_TimeItem>[];
      for (var i = 0; i < openIds.length; i++) {
        final sid = openIds[i];
        if (!pinHitOpen(sid)) continue;
        final viewMs = wb.sessions[sid]?.lastRequestMs ?? 0;
        items.add((
          isOpen: true,
          sid: sid,
          saved: null,
          isFresh: wb.isFreshNewSession(sid),
          updatedMs: viewMs > 0 ? viewMs : (wb.sessionUpdatedMs[sid] ?? 0),
          order: i,
        ));
      }
      for (var i = 0; i < savedFiltered.length; i++) {
        final e = savedFiltered[i];
        if (!pinHitSaved(e)) continue;
        items.add((isOpen: false, sid: null, saved: e, isFresh: false, updatedMs: e.updatedMs, order: i));
      }
      if (items.isEmpty) return null;
      items.sort(_compareSidebarSessionItems);
      return (
        kind: 'group',
        groupType: 'pinned',
        sectionTag: 'pinned',
        label: ZiStrings.tr(lang, 'sidebar.group.pinned'),
        keyStr: 'pinned',
        workspace: null,
        count: items.length,
        collapsed: !hasQuery && !(wb.sidebarGroupExpanded['pinned'] ?? true),
        topGap: 0.0,
        entries: [for (final it in items) (isOpen: it.isOpen, sid: it.sid, saved: it.saved)],
      );
    })();

    List<_SidebarRow> buildProjectRows({double firstTopGap = 0.0}) {
      final rows = <_SidebarRow>[];
      final groups = <String, ({String ws, List<_TimeItem> items, int latestMs, bool hasFresh})>{};
      void ensureGroup(String rawWs) {
        final ws = rawWs.trim();
        final key = _normWs(ws);
        groups.putIfAbsent(key, () => (ws: ws, items: <_TimeItem>[], latestMs: 0, hasFresh: false));
      }

      for (var i = 0; i < restOpenIds.length; i++) {
        final sid = restOpenIds[i];
        if (openChannelSource(sid) != null) continue;
        final ws = wb.sessionWorkspaces[sid]?.trim() ?? '';
        if (ws.isEmpty || ziIsDefaultDailyWorkspace(ws)) continue;
        final key = _normWs(ws);
        ensureGroup(ws);
        final g = groups[key]!;
        final viewMs = wb.sessions[sid]?.lastRequestMs ?? 0;
        final ms = viewMs > 0 ? viewMs : (wb.sessionUpdatedMs[sid] ?? 0);
        final fresh = wb.isFreshNewSession(sid);
        g.items.add((
          isOpen: true,
          sid: sid,
          saved: null,
          isFresh: fresh,
          updatedMs: ms,
          order: i,
        ));
        final nextLatest = ms > g.latestMs ? ms : g.latestMs;
        groups[key] = (ws: g.ws, items: g.items, latestMs: nextLatest, hasFresh: g.hasFresh || fresh);
      }
      for (var i = 0; i < restSaved.length; i++) {
        final entry = restSaved[i];
        if (savedChannelSource(entry).isNotEmpty) continue;
        final ws = entry.workspace.trim();
        if (ws.isEmpty || ziIsDefaultDailyWorkspace(ws)) continue;
        final key = _normWs(ws);
        ensureGroup(ws);
        final g = groups[key]!;
        g.items.add((
          isOpen: false,
          sid: null,
          saved: entry,
          isFresh: false,
          updatedMs: entry.updatedMs,
          order: i,
        ));
        final nextLatest = entry.updatedMs > g.latestMs ? entry.updatedMs : g.latestMs;
        groups[key] = (ws: g.ws, items: g.items, latestMs: nextLatest, hasFresh: g.hasFresh);
      }

      if (groups.isEmpty) return const [];

      final activeKey = _normWs(wb.workspace);
      final sortedEntries = groups.entries.toList()
        ..sort((a, b) {
          final aActive = a.key == activeKey;
          final bActive = b.key == activeKey;
          if (aActive != bActive) return aActive ? -1 : 1;
          if (a.value.hasFresh != b.value.hasFresh) return a.value.hasFresh ? -1 : 1;
          return b.value.latestMs.compareTo(a.value.latestMs);
        });

      for (var gi = 0; gi < sortedEntries.length; gi++) {
        final g = sortedEntries[gi].value;
        if (wb.hiddenProjectWorkspaces.contains(sortedEntries[gi].key)) continue;
        if (g.items.isEmpty) continue;
        g.items.sort(_compareSidebarSessionItems);
        final projKey = 'proj:${sortedEntries[gi].key}';
        rows.add((
          kind: 'group',
          groupType: 'project',
          sectionTag: 'proj',
          label: _projectLabel(g.ws, lang),
          keyStr: projKey,
          workspace: g.ws,
          count: g.items.length,
          collapsed: !hasQuery && !(wb.sidebarGroupExpanded[projKey] ?? true),
          topGap: rows.isEmpty ? firstTopGap : 8.0,
          entries: [for (final it in g.items) (isOpen: it.isOpen, sid: it.sid, saved: it.saved)],
        ));
      }
      return rows;
    }

    List<_SidebarRow> buildTimeRows({double firstTopGap = 0.0, bool includeChannel = false, bool forceExpand = false}) {
      final rows = <_SidebarRow>[];
      final now = DateTime.now();
      final startToday = DateTime(now.year, now.month, now.day).millisecondsSinceEpoch;
      const dayMs = 86400000;
      final todayItems = <_TimeItem>[];
      final yesterdayItems = <_TimeItem>[];
      final weekItems = <_TimeItem>[];
      final olderItems = <_TimeItem>[];

      void addTimeBucket(_TimeItem item) {
        if (item.isFresh || item.updatedMs >= startToday) {
          todayItems.add(item);
        } else if (item.updatedMs >= startToday - dayMs) {
          yesterdayItems.add(item);
        } else if (item.updatedMs >= startToday - 6 * dayMs) {
          weekItems.add(item);
        } else {
          olderItems.add(item);
        }
      }

      for (var i = 0; i < restOpenIds.length; i++) {
        final sid = restOpenIds[i];
        if (!includeChannel && openChannelSource(sid) != null) continue;
        final viewMs = wb.sessions[sid]?.lastRequestMs ?? 0;
        addTimeBucket((
          isOpen: true,
          sid: sid,
          saved: null,
          isFresh: wb.isFreshNewSession(sid),
          updatedMs: viewMs > 0 ? viewMs : (wb.sessionUpdatedMs[sid] ?? 0),
          order: i,
        ));
      }
      for (var i = 0; i < restSaved.length; i++) {
        final entry = restSaved[i];
        if (!includeChannel && savedChannelSource(entry).isNotEmpty) continue;
        addTimeBucket((
          isOpen: false,
          sid: null,
          saved: entry,
          isFresh: false,
          updatedMs: entry.updatedMs,
          order: i,
        ));
      }

      for (final (bucketKey, labelKey, items, defaultOpen) in [
        ('time:today', 'sidebar.timeToday', todayItems, true),
        ('time:yesterday', 'sidebar.timeYesterday', yesterdayItems, true),
        ('time:week', 'sidebar.timeWeek', weekItems, false),
        ('time:older', 'sidebar.timeOlder', olderItems, false),
      ]) {
        if (items.isEmpty) continue;
        items.sort(_compareSidebarSessionItems);
        // 纯时间模式 forceExpand：读时强制展开，忽略存量折叠键（不删除持久化数据，切回组合模式恢复原手动状态）。
        final expanded = forceExpand || hasQuery || (wb.sidebarGroupExpanded[bucketKey] ?? defaultOpen);
        rows.add((
          kind: 'group',
          groupType: 'time',
          sectionTag: 'time',
          label: ZiStrings.tr(lang, labelKey),
          keyStr: bucketKey,
          workspace: null,
          count: items.length,
          collapsed: !expanded,
          topGap: rows.isEmpty ? firstTopGap : 6.0,
          entries: [for (final it in items) (isOpen: it.isOpen, sid: it.sid, saved: it.saved)],
        ));
      }
      return rows;
    }

    final mode = wb.sidebarGroupMode;
    if (mode == 'project') {
      final projRows = buildProjectRows();
      final chanRows = buildChannelRows(firstTopGap: (projRows.isEmpty && pinnedRow == null) ? 0.0 : 10.0);
      if (projRows.isEmpty && chanRows.isEmpty && pinnedRow == null) {
        return const [
          (kind: 'empty', groupType: 'project', sectionTag: 'proj', label: null, keyStr: null, workspace: null, count: 0, collapsed: false, topGap: 0, entries: []),
        ];
      }
      return [?pinnedRow, ...projRows, ...chanRows];
    }

    if (mode == 'time_project') {
      final tRows = buildTimeRows();
      final pRows = buildProjectRows(firstTopGap: 2.0);
      return [
        ?pinnedRow,
        if (tRows.isNotEmpty) ...[
          (kind: 'section', groupType: 'time', sectionTag: 'time', label: ZiStrings.tr(lang, 'sidebar.section.time'), keyStr: 'sec:time', workspace: null, count: tRows.length, collapsed: false, topGap: 2.0, entries: const []),
          ...tRows,
        ],
        (kind: 'section', groupType: 'project', sectionTag: 'proj', label: ZiStrings.tr(lang, 'sidebar.section.project'), keyStr: 'sec:proj', workspace: null, count: pRows.length, collapsed: false, topGap: tRows.isNotEmpty ? 10.0 : 2.0, entries: const []),
        ...pRows,
        ...buildChannelRows(firstTopGap: 10.0),
      ];
    }

    if (mode == 'project_time') {
      final pRows = buildProjectRows();
      final tRows = buildTimeRows(firstTopGap: 2.0);
      return [
        ?pinnedRow,
        (kind: 'section', groupType: 'project', sectionTag: 'proj', label: ZiStrings.tr(lang, 'sidebar.section.project'), keyStr: 'sec:proj', workspace: null, count: pRows.length, collapsed: false, topGap: 2.0, entries: const []),
        ...pRows,
        if (tRows.isNotEmpty) ...[
          (kind: 'section', groupType: 'time', sectionTag: 'time', label: ZiStrings.tr(lang, 'sidebar.section.time'), keyStr: 'sec:time', workspace: null, count: tRows.length, collapsed: false, topGap: 10.0, entries: const []),
          ...tRows,
        ],
        ...buildChannelRows(firstTopGap: 10.0),
      ];
    }

    // 纯时间模式：远程渠道会话与本地会话同桶（按更新时间分段），不再另立渠道区；时间桶完全展开不自动收纳。
    final tRows = buildTimeRows(includeChannel: true, forceExpand: true);
    return [?pinnedRow, ...tRows];
  }

  static String _stripSectionTag(String uiKey) {
    if (uiKey.startsWith('time::')) return uiKey.substring(6);
    if (uiKey.startsWith('proj::')) return uiKey.substring(6);
    if (uiKey.startsWith('pinned::')) return uiKey.substring(8);
    if (uiKey.startsWith('chan::')) return uiKey.substring(6);
    return uiKey;
  }

  void _openSessionMenu(String uiKey, {Offset? pointerGlobalPos}) {
    if (pointerGlobalPos == null && _menuOpenId == uiKey) {
      _closeSessionMenu();
      return;
    }
    final pos = ziComputePopupOffset(
      context: context,
      anchorKey: _menuAnchorKeys[uiKey],
      menuWidth: 212.0,
      menuHeight: 290.0,
      pointerGlobalPos: pointerGlobalPos,
      defaultOffset: const Offset(8, -2),
    );
    setState(() {
      _groupMenuOpen = false;
      _menuOpenId = uiKey;
      _lastMenuAnchorId = uiKey;
      _menuConfirmDelete = false;
      _menuOpenBelow = pos.fitsBelow;
      _menuOffset = pos.offset;
      _menuInitialOffset = pos.initial;
    });
    if (Overlay.maybeOf(context) != null && !_sessionMenuPortal.isShowing) {
      _sessionMenuPortal.show();
    }
  }

  Widget _buildProjectMenu(
    WorkbenchState wb,
    String menuKey,
    List<SavedSessionEntry> savedList,
    ZiDesignPalette p,
    String lang,
  ) {
    final notifier = ref.read(workbenchProvider.notifier);
    final norm = menuKey.substring('project:'.length);
    String? rawWs;
    for (final e in savedList) {
      if (_normWs(e.workspace) == norm) {
        rawWs = e.workspace;
        break;
      }
    }
    if (rawWs == null) {
      for (final w in wb.recentWorkspaces) {
        if (_normWs(w) == norm) {
          rawWs = w;
          break;
        }
      }
    }
    final ws = (rawWs != null && rawWs.trim().isNotEmpty) ? rawWs : norm;
    Widget ctxRow(String icon, String label, VoidCallback onTap, {bool danger = false}) =>
        ziCompactMenuRow(p, icon, label, onTap, danger: danger);
    return ziPopupMenuCard(
      palette: p,
      prefs: widget.prefs,
      width: 212,
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(10, 6, 10, 4),
          child: Text(_projectLabel(ws, lang), maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.6, fontWeight: FontWeight.w700, color: p.ink)),
        ),
        ctxRow('new-chat', lang == 'en' ? 'New Conversation' : '在此项目新建对话', () {
          _closeSessionMenu();
          notifier.setSidebarGroupExpanded('proj:$norm', true);
          notifier.newSession(workspaceOverride: ws);
        }),
        ctxRow('folder', lang == 'en' ? 'Open Project Folder' : '打开项目文件夹', () {
          _closeSessionMenu();
          unawaited(ZiWindowBridge.revealInFolder(ws));
        }),
        ctxRow('copy', lang == 'en' ? 'Copy Project Path' : '复制项目路径', () {
          Clipboard.setData(ClipboardData(text: ws));
          notifier.showToast(lang == 'en' ? 'Project path copied' : '已复制项目路径');
          _closeSessionMenu();
        }),
        ziMenuDivider(p),
        if (_menuConfirmDelete)
          ziConfirmDeleteMenuRow(
            p,
            confirmLabel: lang == 'en' ? 'Confirm Delete Project' : '确认删除项目',
            cancelLabel: ZiStrings.tr(lang, 'sidebar.menu.cancel'),
            confirmVariant: ZiButtonVariant.soft,
            fontSize: 11.6,
            buttonPadding: const EdgeInsets.symmetric(vertical: 6),
            onConfirm: () {
              _closeSessionMenu();
              notifier.removeProjectWorkspace(ws);
              notifier.showToast(lang == 'en' ? 'Project removed from sidebar (history remains under time grouping)' : '项目已从列表删除（历史会话仍可在时间模式中找到）');
            },
            onCancel: () => setState(() => _menuConfirmDelete = false),
          )
        else
          ctxRow('trash', lang == 'en' ? 'Delete Project' : '删除项目', () => setState(() => _menuConfirmDelete = true), danger: true),
      ],
    );
  }

  Widget _buildFloatingSessionMenu(
    WorkbenchState wb,
    String menuUiKey,
    List<SavedSessionEntry> savedList,
    ZiDesignPalette p,
    String lang,
  ) {
    final notifier = ref.read(workbenchProvider.notifier);
    final menuKey = _stripSectionTag(menuUiKey);
    if (menuKey.startsWith('project:')) {
      return _buildProjectMenu(wb, menuKey, savedList, p, lang);
    }
    final isSaved = menuKey.startsWith('saved:');
    final savedEntry = isSaved
        ? savedList.cast<SavedSessionEntry?>().firstWhere(
              (e) => e != null && 'saved:${e.uniqueKey}' == menuKey,
              orElse: () => null,
            )
        : null;
    if (isSaved && savedEntry == null) return const SizedBox.shrink();

    final title = isSaved ? savedEntry!.displayTitle : wb.displayTitleFor(menuKey, lang);
    Widget ctxRow(String icon, String label, VoidCallback onTap, {bool danger = false}) =>
        ziCompactMenuRow(p, icon, label, onTap, danger: danger);

    return ziPopupMenuCard(
      palette: p,
      prefs: widget.prefs,
      width: 212,
      children: [
            ctxRow('up-right', lang == 'en' ? 'Open in New Window' : '在新窗口中打开', () {
              _closeSessionMenu();
              if (isSaved) {
                unawaited(notifier.openSavedInNewWindow(savedEntry!));
              } else {
                unawaited(notifier.openTabInNewWindow(SplitPaneContent.session(menuKey), detachFromCurrent: false));
              }
            }),
            ziMenuDivider(p),
            Builder(builder: (_) {
              final pinKey = isSaved ? 'saved:${savedEntry!.uniqueKey}' : menuKey;
              final pinnedNow = wb.pinnedSessionKeys.contains(pinKey);
              return ctxRow('pin', ZiStrings.tr(lang, pinnedNow ? 'sidebar.menu.unpin' : 'sidebar.menu.pin'), () {
                _closeSessionMenu();
                notifier.toggleSessionPin(pinKey);
              });
            }),
            ctxRow('pencil', ZiStrings.tr(lang, 'sidebar.menu.rename'), () {
              _renameCtrl.text = title;
              setState(() {
                _menuOpenId = null;
                _menuConfirmDelete = false;
                _renamingId = menuUiKey;
              });
              WidgetsBinding.instance.addPostFrameCallback((_) {
                if (mounted && _renamingId == menuUiKey) _renameFocus.requestFocus();
              });
            }),
            ctxRow('git-branch', ZiStrings.tr(lang, 'sidebar.menu.branch'), () {
              _closeSessionMenu();
              if (isSaved) {
                unawaited(notifier.forkSavedSession(savedEntry!));
              } else {
                unawaited(notifier.forkSession(menuKey));
              }
            }),
            ctxRow('copy', ZiStrings.tr(lang, 'sidebar.menu.copyIds'), () {
              final sid = isSaved
                  ? ((savedEntry!.sessionId ?? '').isNotEmpty ? savedEntry.sessionId! : savedEntry.name)
                  : menuKey;
              Clipboard.setData(ClipboardData(text: sid));
              notifier.showToast(ZiStrings.tr(lang, 'sidebar.copiedIdsToast', {'ids': sid}));
              _closeSessionMenu();
            }),
            ctxRow('export', ZiStrings.tr(lang, 'sidebar.menu.exportMd'), () async {
              _closeSessionMenu();
              if (isSaved) {
                final md = await notifier.exportSavedSessionMarkdown(savedEntry!, fallbackTitle: title);
                if (md != null) {
                  await Clipboard.setData(ClipboardData(text: md));
                  notifier.showToast(ZiStrings.tr(lang, 'sidebar.exportedMdToast', {'title': title}));
                }
              } else {
                await Clipboard.setData(ClipboardData(text: notifier.exportSessionMarkdown(menuKey)));
                notifier.showToast(ZiStrings.tr(lang, 'sidebar.exportedMdToast', {'title': title}));
              }
            }),
            ziMenuDivider(p),
            ctxRow('archive', ZiStrings.tr(lang, 'sidebar.menu.archive'), () {
              _closeSessionMenu();
              if (isSaved) {
                notifier.archiveSavedSession(savedEntry!);
              } else {
                notifier.archiveSession(menuKey);
              }
            }),
            if (_menuConfirmDelete)
              ziConfirmDeleteMenuRow(
                p,
                confirmLabel: ZiStrings.tr(lang, 'sidebar.menu.confirmDelete'),
                cancelLabel: ZiStrings.tr(lang, 'sidebar.menu.cancel'),
                confirmVariant: ZiButtonVariant.soft,
                fontSize: 11.6,
                buttonPadding: const EdgeInsets.symmetric(vertical: 6),
                onConfirm: () {
                  _closeSessionMenu();
                  if (isSaved) {
                    notifier.deleteSavedSession(savedEntry!);
                  } else {
                    notifier.deleteSession(menuKey);
                  }
                },
                onCancel: () => setState(() => _menuConfirmDelete = false),
              )
            else
              ctxRow('trash', ZiStrings.tr(lang, 'sidebar.menu.delete'), () => setState(() => _menuConfirmDelete = true), danger: true),
      ],
    );
  }

  Widget _buildSavedSessionTile(WorkbenchState wb, SavedSessionEntry entry, ZiDesignPalette p, String lang, {String sectionTag = 'time'}) {
    final notifier = ref.read(workbenchProvider.notifier);
    final menuKey = 'saved:${entry.uniqueKey}';
    final uiKey = '$sectionTag::$menuKey';
    return ZiDraggable<ZiPaneDragPayload>(
      data: ZiPaneDragPayload.saved(
        entry.name,
        title: entry.displayTitle,
        workspace: entry.workspace.isNotEmpty ? entry.workspace : null,
        sessionDir: entry.sessionDir.isNotEmpty ? entry.sessionDir : null,
      ),
      feedback: ziDragGhost(entry.displayTitle, p),
      child: _buildSessionRowTile(
        uiKey: uiKey,
        title: entry.displayTitle,
        palette: p,
        lang: lang,
        leading: entry.name == 'personal_companion'
            ? ZiIcon('spark', size: 13.5, color: p.brand)
            : entry.source.isNotEmpty
                ? ZiIcon('globe', size: 13.5, color: p.brand)
                : ZiIcon('chat', size: 13.5, color: p.muted),
        pinned: wb.pinnedSessionKeys.contains(menuKey),
        isRenaming: _renamingId == uiKey,
        onTap: () {
          _closeSessionMenu();
          notifier.openExistingSession(
            sessionId: entry.isOpen ? entry.sessionId : null,
            workspace: entry.workspace.isNotEmpty ? entry.workspace : null,
            resumeName: entry.name,
            sessionDir: entry.sessionDir.isNotEmpty ? entry.sessionDir : null,
          );
        },
        onSubmitRename: (val) {
          notifier.renameSavedSession(entry, val);
          setState(() => _renamingId = null);
        },
      ),
    );
  }

  Widget _buildSessionTile(WorkbenchState wb, String sid, ZiDesignPalette p, String lang, {String sectionTag = 'time'}) {
    final notifier = ref.read(workbenchProvider.notifier);
    final s = wb.sessions[sid];
    final active = sid == wb.activeSessionId;
    final title = wb.displayTitleFor(sid, lang);
    // 左侧图标按会话身份区分：Bot 用其专属头像、个人智能用 spark、远程渠道用 globe，普通会话保持 chat；
    // 忙碌/出错时身份图标保留、状态以小角标叠加（见 ziSessionStatusGlyph.identity）。
    final bot = wb.botForSession(sid);
    final sessionName = wb.sessionNames[sid]?.trim() ?? '';
    final isChannelSession = const ['qq', 'wechat', 'feishu', 'telegram', 'discord'].any((id) => sessionName.startsWith('im-$id-'));
    final leading = ziSessionStatusGlyph(
      busy: s?.busy == true,
      hasError: s?.error != null,
      active: active,
      palette: p,
      size: 13.5,
      turns: _spin,
      identity: bot != null
          ? ZiBotAvatar(spec: bot.resolvedAvatar, size: 16)
          : sessionName == 'personal_companion'
              ? ZiIcon('spark', size: 13.5, color: p.brand)
              : isChannelSession
                  ? ZiIcon('globe', size: 13.5, color: p.brand)
                  : null,
    );

    final uiKey = '$sectionTag::$sid';
    return ZiDraggable<ZiPaneDragPayload>(
      data: ZiPaneDragPayload.session(sid, title: title),
      feedback: ziDragGhost(title, p),
      child: _buildSessionRowTile(
        uiKey: uiKey,
        title: title,
        palette: p,
        lang: lang,
        leading: leading,
        active: active,
        pinned: wb.pinnedSessionKeys.contains(sid),
        isRenaming: _renamingId == uiKey,
        onTap: () {
          _closeSessionMenu();
          notifier.selectSession(sid);
        },
        onSubmitRename: (val) {
          notifier.renameSession(sid, val);
          setState(() => _renamingId = null);
        },
      ),
    );
  }

  Widget _buildSessionRowTile({
    required String uiKey,
    required String title,
    required ZiDesignPalette palette,
    required String lang,
    required Widget leading,
    required VoidCallback onTap,
    bool active = false,
    bool isRenaming = false,
    bool pinned = false,
    ValueChanged<String>? onSubmitRename,
  }) {
    final p = palette;
    final menuOpen = _menuOpenId == uiKey;
    return ZiSlidingHoverItem(
      hoverKey: uiKey,
      selected: active,
      pressScale: isRenaming ? null : 0.985,
      visualInset: const EdgeInsets.only(bottom: 3),
      onTap: isRenaming ? null : onTap,
      onSecondaryTapUp: (details) => _openSessionMenu(uiKey, pointerGlobalPos: details.globalPosition),
      builder: (_, hovered, _) => Container(
        padding: EdgeInsets.symmetric(horizontal: active ? 9 : 10, vertical: active ? 7 : 8),
        decoration: active ? ziSidebarRowDecoration(p, true, false) : null,
        child: Row(
            children: [
              leading,
              const SizedBox(width: 8),
              Expanded(
                child: isRenaming
                    ? ZiInteractiveEditableText(
                        controller: _renameCtrl,
                        focusNode: _renameFocus,
                        style: ZiTypography.ui(fontSize: 12.4, color: p.ink, fontWeight: FontWeight.w600, lang: lang),
                        locale: ZiTypography.appLocale(lang),
                        cursorColor: p.brand,
                        backgroundCursorColor: p.brandSoft,
                        onSubmitted: onSubmitRename,
                      )
                    : Text(
                        title,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(
                          fontSize: 12.4,
                          fontWeight: active ? FontWeight.w600 : FontWeight.w500,
                          color: active ? p.ink : p.ink.withValues(alpha: p.isDark ? 0.90 : 0.92),
                        ),
                      ),
              ),
              if (pinned) ...[
                const SizedBox(width: 5),
                ZiIcon('pin', size: 11, color: p.brand),
              ],
              CompositedTransformTarget(
                key: _menuKeyFor(uiKey),
                link: _menuLinkFor(uiKey),
                child: _SessionMoreButton(
                  key: ValueKey('session-more-$uiKey'),
                  visible: hovered || menuOpen || active,
                  dimmed: !hovered && !menuOpen && active,
                  menuOpen: menuOpen,
                  palette: p,
                  onTap: () => _openSessionMenu(uiKey),
                ),
              ),
            ],
          ),
        ),
    );
  }

  Widget _buildSettingsNav(ZiDesignPalette p) {
    final notifier = ref.read(workbenchProvider.notifier);
    final lang = widget.prefs.language;
    final settingsSection = ref.watch(workbenchProvider.select((s) => s.settingsSection));
    final archivedCount = ref.watch(workbenchProvider.select((s) => s.archivedSessions.length));
    final botCount = ref.watch(workbenchProvider.select((s) => s.bots.length));
    const navItems = [
      ('general', 'sliders', 'settings.nav.general'),
      ('theme', 'palette', 'settings.nav.theme'),
      ('models', 'spark', 'settings.nav.models'),
      ('usage', 'bar-chart', 'settings.nav.usage'),
      ('schedules', 'calendar', 'settings.nav.schedules'),
      ('bots', 'skill', 'settings.nav.bots'),
      ('connections', 'globe', 'settings.nav.connections'),
      ('updates', 'refresh', 'settings.nav.updates'),
      ('archive', 'archive', 'settings.nav.archive'),
    ];

    return Column(
      key: const ValueKey('sidebar-settings'),
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(8, 10, 8, 6),
          child: ZiHoverTap(
            onTap: () => notifier.toggleSettings(false),
            builder: (_, hovered, _) => AnimatedContainer(
              duration: const Duration(milliseconds: 55),
              curve: ZiMotion.out,
              padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 7),
              decoration: BoxDecoration(
                color: hovered ? p.hover : p.hover.withValues(alpha: 0.0),
                borderRadius: BorderRadius.circular(8),
              ),
              child: Row(
                children: [
                  AnimatedSlide(
                    duration: const Duration(milliseconds: 110),
                    curve: ZiMotion.enter,
                    offset: hovered ? const Offset(-0.14, 0) : Offset.zero,
                    child: ZiIcon('arrow-left', size: 15, color: hovered ? p.ink : p.muted),
                  ),
                  const SizedBox(width: 7),
                  Text(
                    ZiStrings.tr(lang, 'settings.back'),
                    style: TextStyle(fontSize: 12.5, fontWeight: FontWeight.w600, color: p.ink),
                  ),
                ],
              ),
            ),
          ),
        ),
        Padding(
          padding: const EdgeInsets.fromLTRB(12, 8, 12, 7),
          child: Text(
            ZiStrings.tr(lang, 'settings.title'),
            style: TextStyle(fontSize: 11, fontWeight: FontWeight.w600, letterSpacing: 0.45, color: p.muted),
          ),
        ),
        Expanded(
          child: ZiSlidingHoverScope(
            palette: p,
            child: ListView(padding: const EdgeInsets.symmetric(horizontal: 6), children: [
              for (final (id, icon, key) in navItems)
                _SettingsNavTile(
                  navKey: id, selected: settingsSection == id, icon: icon,
                  label: switch (id) { 'bots' => lang == 'en' ? 'Bots' : 'Bot 管理', 'connections' => lang == 'en' ? 'Connections' : '连接', _ => ZiStrings.tr(lang, key) },
                  badgeCount: id == 'archive' ? archivedCount : (id == 'bots' ? botCount : 0),
                  palette: p, onTap: () => notifier.setSettingsSection(id),
                ),
            ]),
          ),
        ),
      ],
    );
  }
}

class _SettingsNavTile extends StatelessWidget {
  const _SettingsNavTile({required this.navKey, required this.selected, required this.icon, required this.label, this.badgeCount = 0, required this.palette, required this.onTap});
  final String navKey, icon, label;
  final bool selected;
  final int badgeCount;
  final ZiDesignPalette palette;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final p = palette, borderCol = p.isDark ? const Color(0x2EFFFFFF) : p.glassBorder;
    return ZiSlidingHoverItem(
      hoverKey: 'nav:$navKey', selected: selected, pressScale: 0.985, visualInset: const EdgeInsets.only(bottom: 3), onTap: onTap,
      builder: (_, hovered, _) => Container(
        padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 8),
        decoration: selected
            ? BoxDecoration(
                borderRadius: BorderRadius.circular(8),
                gradient: LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, colors: p.isDark ? const [Color(0x24FFFFFF), Color(0x0DFFFFFF)] : const [Color(0xD9FFFFFF), Color(0x94FFFFFF)]),
                border: Border.all(color: borderCol),
                boxShadow: [BoxShadow(color: p.isDark ? const Color(0x2E000000) : const Color(0x0D30160A), blurRadius: 4, offset: const Offset(0, 1))],
              )
            : null,
        child: Row(children: [
          ZiIcon(icon, size: 15.5, color: selected ? p.brand : (hovered ? p.ink : p.muted)),
          const SizedBox(width: 9),
          Expanded(child: Text(label, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 13, fontWeight: selected ? FontWeight.w600 : FontWeight.w500, color: selected || hovered ? p.ink : p.muted))),
          if (badgeCount > 0)
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1.5),
              decoration: BoxDecoration(color: p.ink.withValues(alpha: p.isDark ? 0.14 : 0.08), borderRadius: BorderRadius.circular(999)),
              child: ZiHopNumber(text: '$badgeCount', style: TextStyle(fontSize: 10.5, fontWeight: FontWeight.w600, color: p.muted)),
            ),
        ]),
      ),
    );
  }
}

class _SidebarHeadingTab extends StatelessWidget {
  const _SidebarHeadingTab({required this.label, required this.selected, required this.palette, required this.onTap});
  final String label;
  final bool selected;
  final ZiDesignPalette palette;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final p = palette, selBg = p.ink.withValues(alpha: p.isDark ? 0.11 : 0.065);
    return ZiHoverTap(
      onTap: onTap,
      builder: (_, hovered, _) => AnimatedContainer(
        duration: const Duration(milliseconds: 55), curve: ZiMotion.out, padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 3),
        decoration: BoxDecoration(color: selected ? selBg : (hovered ? p.hover : p.hover.withValues(alpha: 0.0)), borderRadius: BorderRadius.circular(6)),
        child: Text(label, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.5, fontWeight: selected ? FontWeight.w700 : FontWeight.w500, color: selected || hovered ? p.ink : p.muted)),
      ),
    );
  }
}

/// 零常驻 Ticker 的轻量「三个点」菜单按钮：全程可命中响应、悬停波纹底色与展开 90° 旋转。
class _SessionMoreButton extends StatefulWidget {
  const _SessionMoreButton({super.key, required this.visible, required this.dimmed, required this.menuOpen, required this.palette, required this.onTap});
  final bool visible, dimmed, menuOpen;
  final ZiDesignPalette palette;
  final VoidCallback onTap;

  @override
  State<_SessionMoreButton> createState() => _SessionMoreButtonState();
}

class _SessionMoreButtonState extends State<_SessionMoreButton> {
  bool _hovered = false, _down = false;

  @override
  Widget build(BuildContext context) {
    final p = widget.palette, open = widget.menuOpen, show = widget.visible || _hovered || open;
    final alpha = !show ? 0.0 : (widget.dimmed && !_hovered ? 0.52 : 1.0);
    final dotColor = (open ? p.brand : (_hovered ? p.ink : p.muted)).withValues(alpha: alpha);
    final hoverFill = p.ink.withValues(alpha: p.isDark ? 0.11 : 0.075);

    return MouseRegion(
      cursor: SystemMouseCursors.click,
      onEnter: (_) => setState(() => _hovered = true),
      onExit: (_) => setState(() { _hovered = false; _down = false; }),
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: widget.onTap,
        onTapDown: (_) => setState(() => _down = true),
        onTapUp: (_) => setState(() => _down = false),
        onTapCancel: () => setState(() => _down = false),
        child: AnimatedScale(
          scale: _down ? 0.86 : (open ? 1.08 : (_hovered ? 1.06 : 1.0)),
          duration: Duration(milliseconds: _down ? 0 : 90),
          curve: ZiMotion.springUi,
          child: Container(
            width: 22, height: 22,
            decoration: BoxDecoration(
              color: open ? p.brandSoft : (_hovered ? hoverFill : hoverFill.withValues(alpha: 0.0)),
              borderRadius: BorderRadius.circular(7),
              border: Border.all(color: open ? p.brandRing.withValues(alpha: 0.55) : p.brandRing.withValues(alpha: 0.0)),
            ),
            child: AnimatedRotation(
              turns: open ? 0.25 : 0.0, duration: const Duration(milliseconds: 120), curve: ZiMotion.springUi,
              child: Column(mainAxisAlignment: MainAxisAlignment.center, children: [
                for (var i = 0; i < 3; i++) ...[if (i > 0) SizedBox(height: _hovered ? 2.0 : 1.6), ziDot(dotColor, size: _hovered ? 2.9 : 2.6)],
              ]),
            ),
          ),
        ),
      ),
    );
  }
}

/// 分组收纳视口：固定高度仅容纳约 6 行组内条目，余项在内层列表中随鼠标滑轮自然滑出/滑回；
/// 内层滚至顶/底的越界量交接给外层主列表（PrimaryScrollController），滚动手感连续、无提示行。
class _SidebarGroupViewport extends StatefulWidget {
  const _SidebarGroupViewport({super.key, required this.entries, required this.buildEntry, required this.activeIndex});

  final List<_GroupEntry> entries;
  final Widget Function(_GroupEntry) buildEntry;

  /// 组内当前会话下标（不在本组为 -1）；靠后时初始偏移把其纳入可见页。
  final int activeIndex;

  @override
  State<_SidebarGroupViewport> createState() => _SidebarGroupViewportState();
}

class _SidebarGroupViewportState extends State<_SidebarGroupViewport> {
  late final ScrollController _ctrl;

  double _initialOffset(int idx) {
    final limit = _ZiSidebarState._kSidebarGroupVisibleLimit;
    return idx >= limit ? (idx - (limit - 1)) * _ZiSidebarState._kSidebarGroupRowExtent : 0.0;
  }

  @override
  void initState() {
    super.initState();
    _ctrl = ScrollController(initialScrollOffset: _initialOffset(widget.activeIndex));
  }

  @override
  void didUpdateWidget(covariant _SidebarGroupViewport oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.activeIndex != widget.activeIndex && widget.activeIndex >= _ZiSidebarState._kSidebarGroupVisibleLimit) {
      final target = _initialOffset(widget.activeIndex);
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && _ctrl.hasClients && _ctrl.position.maxScrollExtent > 0) {
          _ctrl.jumpTo(target.clamp(0.0, _ctrl.position.maxScrollExtent).toDouble());
        }
      });
    }
  }

  @override
  void dispose() {
    _ctrl.dispose();
    super.dispose();
  }

  bool _onScroll(ScrollNotification notification) {
    if (notification is OverscrollNotification) {
      final outer = PrimaryScrollController.maybeOf(context)?.position;
      if (outer != null && _ctrl.hasClients) {
        final inner = _ctrl.position;
        final delta = notification.overscroll;
        final atTop = delta < 0 && inner.pixels <= 0;
        final atBottom = delta > 0 && inner.pixels >= inner.maxScrollExtent;
        if (atTop || atBottom) {
          outer.jumpTo((outer.pixels + delta).clamp(0.0, outer.maxScrollExtent).toDouble());
          return true;
        }
      }
    }
    return false;
  }

  @override
  Widget build(BuildContext context) {
    return SizedBox(
      height: _ZiSidebarState._kSidebarGroupVisibleLimit * _ZiSidebarState._kSidebarGroupRowExtent,
      child: NotificationListener<ScrollNotification>(
        onNotification: _onScroll,
        child: ListView.builder(
          controller: _ctrl,
          padding: EdgeInsets.zero,
          itemCount: widget.entries.length,
          itemBuilder: (_, i) => widget.buildEntry(widget.entries[i]),
        ),
      ),
    );
  }
}
