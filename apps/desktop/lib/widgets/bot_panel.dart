import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_svg/flutter_svg.dart';

import '../protocol/models.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'bot_avatar.dart';

import 'selectable_area.dart';
import 'zi_controls.dart';
import 'zi_hover_track.dart';

/// 统一线条风格的矢量 Bot 图标（用于按钮与微标）。
class ZiBotIcon extends StatelessWidget {
  const ZiBotIcon({
    super.key,
    this.size = 14.5,
    this.color,
  });

  final double size;
  final Color? color;

  static final SvgStringLoader _loader = SvgStringLoader(
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" '
    'fill="none" stroke="#FFFFFF" stroke-width="1.7" '
    'stroke-linecap="round" stroke-linejoin="round">'
    '<path d="M12 3v3"/>'
    '<circle cx="12" cy="2.5" r="1" fill="#FFFFFF" stroke="none"/>'
    '<rect x="4" y="6.5" width="16" height="12.5" rx="4"/>'
    '<circle cx="9.2" cy="12.5" r="1.25" fill="#FFFFFF" stroke="none"/>'
    '<circle cx="14.8" cy="12.5" r="1.25" fill="#FFFFFF" stroke="none"/>'
    '<path d="M9.5 15.8h5"/>'
    '</svg>',
  );

  @override
  Widget build(BuildContext context) {
    final c = color ?? DefaultTextStyle.of(context).style.color ?? const Color(0xFF1A1412);
    return SvgPicture(
      _loader,
      width: size,
      height: size,
      colorFilter: ColorFilter.mode(c, BlendMode.srcIn),
    );
  }
}

typedef _SidebarBotOrGroupItem = ({
  bool isGroup,
  int sortMs,
  GroupSummaryView? group,
  BotSummaryView? bot,
});

/// 左侧边栏 Bot & 群聊统一导航视图：
/// - 完全遵循 ZiAgent Open Design 液态玻璃风格，不设工作路径入口（路径统一在「设置 › Bot 管理」配置）；
/// - 群聊显示叠放组合头像，单聊 Bot 显示独立矢量小图标与姓名/简介/时间；
/// - 全列表及空白区域均支持右键菜单（拉起新群聊、管理成员、单聊/新话题、去设置注册 Bot 等）。
class ZiBotSidebarView extends ConsumerStatefulWidget {
  const ZiBotSidebarView({
    super.key,
    required this.palette,
    required this.prefs,
    required this.lang,
  });

  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final String lang;

  @override
  ConsumerState<ZiBotSidebarView> createState() => _ZiBotSidebarViewState();
}

class _ZiBotSidebarViewState extends ConsumerState<ZiBotSidebarView> {
  final TextEditingController _filterCtrl = TextEditingController();
  final FocusNode _filterFocus = FocusNode();
  final OverlayPortalController _ctxPortal = OverlayPortalController();
  final LayerLink _rootLink = LayerLink();
  final GlobalKey _rootKey = GlobalKey();

  String? _ctxKind; // blank | bot | group | bot_topic
  String? _ctxId;
  String? _ctxTopicBotKey;
  String? _ctxTopicId;
  String? _ctxTopicTitle;
  bool _ctxTopicArchived = false;
  bool _ctxConfirmDelete = false;
  Offset _ctxOffset = const Offset(16, 48);
  bool _prevSearchVisible = false;
  String? _renamingTopicKey;
  final TextEditingController _topicRenameCtrl = TextEditingController();
  final FocusNode _topicRenameFocus = FocusNode();

  // 点击 Bot/话题后在右侧内容区打开会话（左侧仅作导航目录，与会话区列表一致）。
  void _openBotInMainArea() {
    if (!mounted) return;
    final sid = ref.read(workbenchProvider).activeSessionId;
    if (sid != null && sid.isNotEmpty) {
      ref.read(workbenchProvider.notifier).selectSession(sid);
    }
  }

  @override
  void dispose() {
    _filterCtrl.dispose();
    _filterFocus.dispose();
    _topicRenameCtrl.dispose();
    _topicRenameFocus.dispose();
    super.dispose();
  }

  void _closeMenu() {
    if (_ctxKind == null && !_ctxPortal.isShowing) return;
    setState(() {
      _ctxKind = null;
      _ctxId = null;
      _ctxTopicBotKey = null;
      _ctxTopicId = null;
      _ctxTopicTitle = null;
      _ctxTopicArchived = false;
      _ctxConfirmDelete = false;
    });
  }

  void _openContextMenu({
    required String kind,
    String? id,
    String? topicBotKey,
    String? topicId,
    String? topicTitle,
    bool topicArchived = false,
    required Offset globalPos,
  }) {
    final pos = ziComputePopupOffset(
      context: context,
      anchorKey: _rootKey,
      menuWidth: 204.0,
      menuHeight: 224.0,
      pointerGlobalPos: globalPos,
    );
    setState(() {
      _ctxKind = kind;
      _ctxId = id;
      _ctxTopicBotKey = topicBotKey;
      _ctxTopicId = topicId;
      _ctxTopicTitle = topicTitle;
      _ctxTopicArchived = topicArchived;
      _ctxConfirmDelete = false;
      _ctxOffset = pos.offset;
    });
    if (Overlay.maybeOf(context) != null && !_ctxPortal.isShowing) {
      _ctxPortal.show();
    }
  }

  String _formatShortTime(int ms, bool en) => ziFormatShortTime(ms, en: en);

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final en = widget.lang == 'en';
    final notifier = ref.read(workbenchProvider.notifier);
    ref.watch(workbenchProvider.select((s) => (
          s.bots,
          s.groups,
          s.botSessions,
          s.expandedBotKeys,
          s.expandedBotArchiveKeys,
          s.botSearchVisible,
          s.activeGroupId,
          s.activeSessionId,
          s.settingsOpen,
          s.sessions.length,
        )));
    final wb = ref.read(workbenchProvider);
    final bots = wb.bots;
    final groups = wb.groups;
    if (wb.botSearchVisible != _prevSearchVisible) {
      _prevSearchVisible = wb.botSearchVisible;
      if (wb.botSearchVisible) {
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (mounted) _filterFocus.requestFocus();
        });
      } else if (_filterCtrl.text.isNotEmpty) {
        _filterCtrl.clear();
      }
    }
    final q = wb.botSearchVisible ? _filterCtrl.text.trim().toLowerCase() : '';

    final items = <_SidebarBotOrGroupItem>[];
    for (final g in groups) {
      if (q.isNotEmpty && !g.group.name.toLowerCase().contains(q)) continue;
      items.add((
        isGroup: true,
        sortMs: g.group.updatedAtMs,
        group: g,
        bot: null,
      ));
    }
    for (final b in bots) {
      if (q.isNotEmpty &&
          !b.label.toLowerCase().contains(q) &&
          !b.name.toLowerCase().contains(q)) {
        continue;
      }
      final botMs = b.lastActiveAt > 0 ? b.lastActiveAt * 1000 : 0;
      items.add((
        isGroup: false,
        sortMs: botMs,
        group: null,
        bot: b,
      ));
    }
    items.sort((a, b) {
      final byTime = b.sortMs.compareTo(a.sortMs);
      if (byTime != 0) return byTime;
      if (a.isGroup != b.isGroup) return a.isGroup ? -1 : 1;
      final aName = a.isGroup ? a.group!.group.name : a.bot!.label;
      final bName = b.isGroup ? b.group!.group.name : b.bot!.label;
      return aName.compareTo(bName);
    });



    final body = GestureDetector(
      behavior: HitTestBehavior.translucent,
      onSecondaryTapUp: (d) => _openContextMenu(kind: 'blank', globalPos: d.globalPosition),
      child: Column(
        key: const ValueKey('sidebar-bots'),
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          ZiAnimatedSearchField(
            visible: wb.botSearchVisible,
            controller: _filterCtrl,
            focusNode: _filterFocus,
            palette: p,
            height: 30,
            placeholder: en ? 'Search Bots & Groups' : '搜索 Bot 或群聊',
            onChanged: (_) => setState(() {}),
            onClear: () => setState(() => _filterCtrl.clear()),
          ),
          Expanded(
            child: items.isEmpty
                ? _buildEmptyState(p, en, notifier, hasQuery: q.isNotEmpty)
                : ZiSlidingHoverScope(
                    palette: p,
                    child: ListView.builder(
                      padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
                      itemCount: items.length,
                      itemBuilder: (context, idx) {
                        final entry = items[idx];
                        if (entry.isGroup) {
                          return _buildGroupTile(entry.group!, wb, p, en, notifier);
                        }
                        return _buildBotTile(entry.bot!, wb, p, en, notifier);
                      },
                    ),
                  ),
          ),
        ],
      ),
    );

    return CompositedTransformTarget(
      key: _rootKey,
      link: _rootLink,
      child: ZiAnchoredPopover(
        isOpen: _ctxKind != null,
        controller: _ctxPortal,
        link: _rootLink,
        attachTarget: false,
        targetAnchor: Alignment.topLeft,
        followerAnchor: Alignment.topLeft,
        offset: _ctxOffset,
        initialOffset: const Offset(-4, -4),
        onTapOutside: _closeMenu,
        popoverBuilder: (_) => _buildContextPopover(wb, p, en, notifier),
        child: body,
      ),
    );
  }



  Widget _buildEmptyState(ZiDesignPalette p, bool en, WorkbenchNotifier notifier, {bool hasQuery = false}) =>
      hasQuery
          ? ziEmptyPanel(palette: p, padding: const EdgeInsets.symmetric(vertical: 28, horizontal: 14), title: en ? 'No matching Bots or groups' : '没有匹配的 Bot 或群聊')
          : ziEmptyPanel(
              palette: p,
              padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 24),
              leading: const ZiBotAvatar(spec: BotAvatarSpec(shape: 'cat', color: 'orange', eyes: 'marks'), size: 42),
              title: en ? 'No Bots Registered' : '尚未注册 Bot',
              subtitle: en ? 'Tap "+" above to register a Bot, or right-click to create a group chat.' : '点击右上角「+」即可注册 Bot，之后可在此发起单聊或右键拉起群聊协同。',
              buttonLabel: en ? 'Register Bot' : '注册新 Bot',
              buttonIcon: 'plus',
              onAction: () => notifier.openBotModal(),
            );

  Widget _buildGroupTile(
    GroupSummaryView item,
    WorkbenchState wb,
    ZiDesignPalette p,
    bool en,
    WorkbenchNotifier notifier,
  ) {
    final g = item.group;
    final active = !wb.settingsOpen && wb.activeGroupId == g.id;
    final memberAvatars = [
      for (final m in g.members.take(4))
        wb.findBotByKey(m.key)?.resolvedAvatar ?? BotAvatarSpec.forName(m.name),
    ];
    final timeLabel = _formatShortTime(g.updatedAtMs, en);
    final busy = item.activeCount > 0;
    final waitUser = g.waitingForUser || item.limited || g.paused;
    final subText = waitUser
        ? (g.paused ? (en ? 'Paused' : '已暂停') : (en ? 'Needs your input' : '等你处理'))
        : (busy
            ? (en ? '${item.activeCount} active…' : '${item.activeCount} 位成员协作中…')
            : ((g.lastMessagePreview ?? '').isNotEmpty
                ? g.lastMessagePreview!
                : (en ? '${g.members.length} members' : '${g.members.length} 位成员')));
    final subColor = waitUser ? p.warn : (busy ? p.brand : p.muted);

    return ZiDraggable<ZiPaneDragPayload>(
      data: ZiPaneDragPayload.group(g.id, title: g.name),
      feedback: ziDragGhost(g.name, p),
      child: _BotListCardRow(
        hoverKey: 'grp:${g.id}',
        selected: active,
        palette: p,
        avatar: ZiGroupAvatar(avatars: memberAvatars, palette: p, size: 34, busy: busy),
        title: g.name,
        subtitle: subText,
        subtitleColor: subColor,
        timeText: timeLabel,

        onTap: () {
          _closeMenu();
          notifier.openGroup(g.id);
        },
        onContextMenu: (pos) => _openContextMenu(kind: 'group', id: g.id, globalPos: pos),
      ),
    );
  }

  Widget _buildBotTile(
    BotSummaryView bot,
    WorkbenchState wb,
    ZiDesignPalette p,
    bool en,
    WorkbenchNotifier notifier,
  ) {
    final activeSid = wb.activeSessionId;
    final activeBot = wb.botForSession(activeSid);
    final active = !wb.settingsOpen && wb.activeGroupId == null && activeBot?.key == bot.key;
    final isCoord = wb.groups.any((g) => g.group.coordinator.key == bot.key);
    final botMs = bot.lastActiveAt > 0 ? bot.lastActiveAt * 1000 : 0;
    final timeLabel = _formatShortTime(botMs, en);
    final expanded = wb.expandedBotKeys.contains(bot.key);
    final topics = wb.botSessions[bot.key];
    final activeTopics = topics?.where((t) => !t.archived).toList() ?? const <BotSessionEntryView>[];
    final archivedTopics = topics?.where((t) => t.archived).toList() ?? const <BotSessionEntryView>[];
    final archiveExpanded = wb.expandedBotArchiveKeys.contains(bot.key);

    final String subText;
    final Color subColor;
    if (bot.hasError) {
      subText = en ? 'Error' : '运行异常';
      subColor = p.danger;
    } else if (bot.busy) {
      subText = (bot.activity ?? '').trim().isNotEmpty ? bot.activity!.trim() : (en ? 'Running…' : '正在运行…');
      subColor = p.brand;
    } else if ((bot.lastTopic ?? '').trim().isNotEmpty) {
      subText = bot.lastTopic!.trim();
      subColor = p.muted;
    } else {
      subText = (bot.tagline ?? '').trim().isNotEmpty
          ? bot.tagline!.trim()
          : ((bot.rolePrompt ?? '').trim().isNotEmpty ? bot.rolePrompt!.trim() : bot.profile);
      subColor = p.muted;
    }

    Widget topicRow(BotSessionEntryView t, {required bool archived}) {
      final renameKey = '${bot.key}::${t.topic}';
      final isRenaming = _renamingTopicKey == renameKey;
      final isSelected = !wb.settingsOpen && wb.activeGroupId == null && activeSid != null && t.sessionId == activeSid;
      final label = t.title.trim().isNotEmpty ? t.title.trim() : t.topic;
      final tTime = t.updatedMs > 0 ? _formatShortTime(t.updatedMs, en) : '';
      return ZiSlidingHoverItem(
        hoverKey: 'btopic:${bot.key}:${t.topic}',
        selected: isSelected,
        pressScale: isRenaming ? null : 0.985,
        visualInset: const EdgeInsets.only(bottom: 3),
        onTap: () {
          _closeMenu();
          notifier.openBotSession(bot, topic: t.topic).then((_) => _openBotInMainArea());
        },
        onSecondaryTapUp: (d) => _openContextMenu(
          kind: 'bot_topic',
          id: t.sessionId,
          topicBotKey: bot.key,
          topicId: t.topic,
          topicTitle: label,
          topicArchived: archived,
          globalPos: d.globalPosition,
        ),
        builder: (_, hovered, _) => Container(
          padding: EdgeInsets.symmetric(horizontal: isSelected ? 9 : 10, vertical: isSelected ? 7 : 8),
          decoration: isSelected ? ziSidebarRowDecoration(p, true, false) : null,
          child: Row(
            children: [
              ziSessionStatusGlyph(
                busy: t.busy,
                hasError: false,
                active: isSelected,
                palette: p,
                size: 13.5,
                identity: ZiBotAvatar(spec: bot.resolvedAvatar, size: 16),
              ),
              const SizedBox(width: 8),
              Expanded(
                child: isRenaming
                    ? ZiInteractiveEditableText(
                        controller: _topicRenameCtrl,
                        focusNode: _topicRenameFocus,
                        style: ZiTypography.ui(fontSize: 12.4, color: p.ink, fontWeight: FontWeight.w600, lang: widget.lang),
                        locale: ZiTypography.appLocale(widget.lang),
                        cursorColor: p.brand,
                        backgroundCursorColor: p.brandSoft,
                        onSubmitted: (val) {
                          final trimmed = val.trim();
                          if (trimmed.isNotEmpty) {
                            notifier.renameBotSession(bot, t.topic, trimmed);
                          }
                          setState(() => _renamingTopicKey = null);
                        },
                      )
                    : Text(
                        label,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(
                          fontSize: 12.4,
                          fontWeight: isSelected ? FontWeight.w600 : FontWeight.w500,
                          color: archived ? p.muted : (isSelected ? p.ink : p.ink.withValues(alpha: p.isDark ? 0.90 : 0.92)),
                        ),
                      ),
              ),
              if (tTime.isNotEmpty && !isRenaming) ...[
                const SizedBox(width: 4),
                Text(tTime, style: TextStyle(fontSize: 9.8, color: p.muted.withValues(alpha: 0.72))),
              ],
              if (!isRenaming) ...[
                const SizedBox(width: 2),
                SizedBox(
                  width: 16,
                  child: Opacity(
                    opacity: hovered ? 1 : 0,
                    child: IgnorePointer(
                      ignoring: !hovered,
                      child: GestureDetector(
                        behavior: HitTestBehavior.opaque,
                        onTapUp: (d) => _openContextMenu(
                          kind: 'bot_topic',
                          id: t.sessionId,
                          topicBotKey: bot.key,
                          topicId: t.topic,
                          topicTitle: label,
                          topicArchived: archived,
                          globalPos: d.globalPosition,
                        ),
                        child: Padding(
                          padding: const EdgeInsets.symmetric(horizontal: 2),
                          child: ZiIcon('more-vertical', size: 12, color: p.muted),
                        ),
                      ),
                    ),
                  ),
                ),
              ],
            ],
          ),
        ),
      );
    }

    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        ZiDraggable<ZiPaneDragPayload>(
          data: ZiPaneDragPayload.bot(bot.key, title: bot.label),
          feedback: ziDragGhost(bot.label, p),
          child: _BotListCardRow(
            hoverKey: 'bot:${bot.key}',
            selected: active,
            palette: p,
            avatar: ZiBotAvatar(
              spec: bot.resolvedAvatar,
              size: 34,
              isCoordinator: isCoord,
              busy: bot.busy,
              haloColor: p.paper,
            ),
            title: bot.label,
            subtitle: subText,
            subtitleColor: subColor,
            timeText: timeLabel,

            expanded: expanded,
            onToggleExpand: () => notifier.toggleBotExpanded(bot.key),
            onNewTopic: () {
              _closeMenu();
              notifier.openBotSession(bot, newTopic: true).then((_) => _openBotInMainArea());
            },
            onTap: () {
              _closeMenu();
              notifier.openBotSession(bot).then((_) => _openBotInMainArea());
            },
            onContextMenu: (pos) => _openContextMenu(kind: 'bot', id: bot.key, globalPos: pos),
          ),
        ),
        ZiCollapsible(
          expanded: expanded,
          duration: const Duration(milliseconds: 185),
          reverseDuration: const Duration(milliseconds: 150),
          child: Container(
            margin: const EdgeInsets.only(left: 18, right: 2, bottom: 6),
            padding: const EdgeInsets.only(left: 8, top: 2),
            decoration: BoxDecoration(
              border: Border(left: BorderSide(color: p.line, width: 1.0)),
            ),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                ZiHoverTap(
                  onTap: () {
                    _closeMenu();
                    notifier.openBotSession(bot, newTopic: true).then((_) => _openBotInMainArea());
                  },
                  builder: (_, hovered, _) => Container(
                    margin: const EdgeInsets.only(bottom: 3),
                    padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 7),
                    decoration: BoxDecoration(
                      color: hovered ? p.hover : null,
                      borderRadius: BorderRadius.circular(7),
                    ),
                    child: Row(
                      children: [
                        ZiIcon('new-chat', size: 13.5, color: p.muted),
                        const SizedBox(width: 6),
                        Text(
                          en ? 'New Topic Chat' : '新建话题会话',
                          style: TextStyle(fontSize: 12.4, fontWeight: FontWeight.w500, color: p.ink.withValues(alpha: p.isDark ? 0.90 : 0.92)),
                        ),
                      ],
                    ),
                  ),
                ),
                if (topics == null)
                  Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 6),
                    child: Text(en ? 'Loading history…' : '正在加载历史会话…', style: TextStyle(fontSize: 11.0, color: p.muted)),
                  )
                else if (activeTopics.isEmpty && archivedTopics.isEmpty)
                  Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 5),
                    child: Text(en ? 'No saved topics yet' : '暂无历史会话记录', style: TextStyle(fontSize: 11.0, color: p.muted)),
                  )
                else ...[
                  for (final t in activeTopics) topicRow(t, archived: false),
                  if (archivedTopics.isNotEmpty) ...[
                    ZiSidebarSectionHeader(
                      icon: 'archive',
                      label: en ? 'Archived' : '已收纳',
                      count: archivedTopics.length,
                      palette: p,
                      collapsible: true,
                      collapsed: !archiveExpanded,
                      fontSize: 10.6,
                      iconSize: 11.0,
                      padding: const EdgeInsets.fromLTRB(6, 3, 6, 2),
                      onToggle: () => notifier.toggleBotArchiveExpanded(bot.key),
                    ),
                    ZiCollapsible(
                      expanded: archiveExpanded,
                      duration: const Duration(milliseconds: 170),
                      reverseDuration: const Duration(milliseconds: 140),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: [for (final t in archivedTopics) topicRow(t, archived: true)],
                      ),
                    ),
                  ],
                ],
              ],
            ),
          ),
        ),
      ],
    );
  }

  Widget _buildContextPopover(
    WorkbenchState wb,
    ZiDesignPalette p,
    bool en,
    WorkbenchNotifier notifier,
  ) {
    Widget row(String icon, String label, VoidCallback onTap, {bool danger = false}) =>
        ziCompactMenuRow(p, icon, label, onTap, danger: danger);
    Widget confirmDeleteRow(VoidCallback onConfirm) => ziConfirmDeleteMenuRow(
          p,
          confirmLabel: en ? 'Delete' : '确认删除',
          cancelLabel: en ? 'Cancel' : '取消',
          onConfirm: () {
            _closeMenu();
            onConfirm();
          },
          onCancel: () => setState(() => _ctxConfirmDelete = false),
        );

    final children = <Widget>[];
    if (_ctxKind == 'group' && _ctxId != null) {
      final grp = wb.groups.cast<GroupSummaryView?>().firstWhere(
            (g) => g != null && g.group.id == _ctxId,
            orElse: () => null,
          );
      if (grp != null) {
        children.addAll([
          row('chat', en ? 'Open Group Chat' : '打开群聊', () {
            _closeMenu();
            notifier.openGroup(grp.group.id);
          }),
          row('up-right', en ? 'Open in New Window' : '在新窗口中打开', () {
            _closeMenu();
            notifier.openGroupInNewWindow(grp.group.id);
          }),
          row('skill', en ? 'Manage Members & Lead' : '管理成员与统筹', () {
            _closeMenu();
            notifier.openGroupModal(editGroupId: grp.group.id);
          }),
          row(grp.group.paused ? 'play' : 'pause', grp.group.paused ? (en ? 'Resume Auto-Chat' : '继续自动对话') : (en ? 'Pause Auto-Chat' : '暂停自动对话'), () {
            _closeMenu();
            notifier.setGroupPaused(grp.group.id, !grp.group.paused);
          }),
          row('new-chat', en ? 'New Topic (Clear)' : '开启新话题（清空历史）', () {
            _closeMenu();
            notifier.clearGroupHistory(grp.group.id);
          }),
          ziMenuDivider(p),
          if (_ctxConfirmDelete)
            confirmDeleteRow(() => notifier.deleteGroup(grp.group.id))
          else
            row('trash', en ? 'Delete Group' : '删除群聊', () => setState(() => _ctxConfirmDelete = true), danger: true),
        ]);
      }
    } else if (_ctxKind == 'bot_topic' && _ctxTopicBotKey != null && _ctxTopicId != null) {
      final bot = wb.findBotByKey(_ctxTopicBotKey!);
      final topicId = _ctxTopicId!;
      final topicTitle = _ctxTopicTitle ?? topicId;
      final isArchived = _ctxTopicArchived;
      if (bot != null) {
        children.addAll([
          row('chat', en ? 'Open Topic' : '打开此会话', () {
            _closeMenu();
            notifier.openBotSession(bot, topic: topicId);
          }),
          row('up-right', en ? 'Open in New Window' : '在新窗口中打开', () {
            _closeMenu();
            notifier.openBotTopicInNewWindow(bot, topicId);
          }),
          row('pencil', en ? 'Rename Topic' : '重命名', () {
            _closeMenu();
            _topicRenameCtrl.text = topicTitle;
            setState(() => _renamingTopicKey = '${bot.key}::$topicId');
            Future.microtask(() => _topicRenameFocus.requestFocus());
          }),
          row('archive', isArchived ? (en ? 'Unarchive Topic' : '从收纳恢复') : (en ? 'Archive Topic' : '收纳此会话'), () {
            _closeMenu();
            notifier.archiveBotSession(bot, topicId, !isArchived);
          }),
          ziMenuDivider(p),
          if (_ctxConfirmDelete)
            confirmDeleteRow(() => notifier.deleteBotSession(bot, topicId))
          else
            row('trash', en ? 'Delete Topic' : '删除记录', () => setState(() => _ctxConfirmDelete = true), danger: true),
        ]);
      }
    } else if (_ctxKind == 'bot' && _ctxId != null) {
      final bot = wb.findBotByKey(_ctxId!);
      if (bot != null) {
        final isExp = wb.expandedBotKeys.contains(bot.key);
        children.addAll([
          row('chat', en ? 'Open Direct Chat' : '打开单聊', () {
            _closeMenu();
            notifier.openBotSession(bot).then((_) => _openBotInMainArea());
          }),
          row('up-right', en ? 'Open in New Window' : '在新窗口中打开', () {
            _closeMenu();
            notifier.openBotInNewWindow(bot);
          }),
          row('new-chat', en ? 'New Topic Chat' : '开启新话题', () {
            _closeMenu();
            notifier.openBotSession(bot, newTopic: true).then((_) => _openBotInMainArea());
          }),
          row('list', isExp ? (en ? 'Collapse Topics' : '收起历史会话') : (en ? 'Show Topics (${bot.sessionCount})' : '展开历史会话 (${bot.sessionCount})'), () {
            _closeMenu();
            notifier.toggleBotExpanded(bot.key);
          }),
          row('plus', en ? 'Create Group with Bot…' : '拉起新群聊（包含该 Bot）', () {
            _closeMenu();
            notifier.openGroupModal(preselectBot: BotRefView(scope: bot.scope, name: bot.name));
          }),
          row('pencil', en ? 'Edit Bot…' : '编辑 Bot 配置…', () {
            _closeMenu();
            notifier.openBotModal(editBot: bot);
          }),
          row('sliders', en ? 'Bot Settings' : '前往 Bot 设置', () {
            _closeMenu();
            notifier.setSettingsSection('bots');
          }),
          ziMenuDivider(p),
          if (_ctxConfirmDelete)
            confirmDeleteRow(() => notifier.deleteBot(bot.scope, bot.name))
          else
            row('trash', en ? 'Delete Bot' : '删除 Bot', () => setState(() => _ctxConfirmDelete = true), danger: true),
        ]);
      }
    } else {
      children.addAll([
        row('plus', en ? 'New Group Chat…' : '拉起新群聊…', () {
          _closeMenu();
          notifier.openGroupModal();
        }),
        row('skill', en ? 'Register New Bot…' : '添加新 Bot…', () {
          _closeMenu();
          notifier.openBotModal();
        }),
        row('sliders', en ? 'Bot Settings & Workspace' : 'Bot 管理与默认路径', () {
          _closeMenu();
          notifier.setSettingsSection('bots');
        }),
        row('refresh', en ? 'Refresh List' : '刷新列表', () {
          _closeMenu();
          notifier.refreshBots();
          notifier.refreshGroups();
        }),
      ]);
    }

    return ziPopupMenuCard(palette: p, prefs: widget.prefs, width: 204, children: children);
  }
}

class _BotListCardRow extends StatelessWidget {
  const _BotListCardRow({
    required this.hoverKey,
    required this.selected,
    required this.palette,
    required this.avatar,
    required this.title,
    required this.subtitle,
    required this.subtitleColor,
    required this.timeText,

    this.expanded,
    this.onToggleExpand,
    this.onNewTopic,
    required this.onTap,
    required this.onContextMenu,
  });

  final String hoverKey;
  final bool selected;
  final ZiDesignPalette palette;
  final Widget avatar;
  final String title;
  final String subtitle;
  final Color subtitleColor;
  final String timeText;

  final bool? expanded;
  final VoidCallback? onToggleExpand;
  final VoidCallback? onNewTopic;
  final VoidCallback onTap;
  final ValueChanged<Offset> onContextMenu;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return ZiSlidingHoverItem(
      hoverKey: hoverKey,
      selected: selected,
      pressScale: 0.985,
      visualInset: const EdgeInsets.only(bottom: 3),
      onTap: onTap,
      onSecondaryTapUp: (d) => onContextMenu(d.globalPosition),
      builder: (ctx, hovered, _) => Container(
          padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 8),
          decoration: selected ? ziSidebarRowDecoration(p, true, false) : null,
          child: Row(
            children: [
              AnimatedContainer(
                duration: const Duration(milliseconds: 110),
                curve: ZiMotion.out,
                width: 2.5,
                height: selected ? 24 : 0,
                margin: EdgeInsets.only(right: selected ? 6 : 0),
                decoration: BoxDecoration(
                  color: p.brand,
                  borderRadius: BorderRadius.circular(2),
                ),
              ),
              avatar,
              const SizedBox(width: 9),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    Row(
                      children: [
                        Expanded(
                          child: Text(
                            title,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: TextStyle(
                              fontSize: 12.6,
                              fontWeight: selected ? FontWeight.w700 : FontWeight.w600,
                              color: p.ink,
                            ),
                          ),
                        ),
                        if (onToggleExpand != null) ...[
                          const SizedBox(width: 4),
                          GestureDetector(
                            behavior: HitTestBehavior.opaque,
                            onTap: onToggleExpand,
                            child: Padding(
                              padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 2),
                              child: ziAnimatedChevron(expanded == true, icon: 'down', size: 11, openTurns: 0.0, closedTurns: -0.25, color: (expanded == true) ? p.brand : p.muted),
                            ),
                          ),
                        ] else if (timeText.isNotEmpty) ...[
                          const SizedBox(width: 4),
                          Text(
                            timeText,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: TextStyle(fontSize: 10.2, color: p.muted.withValues(alpha: 0.78)),
                          ),
                        ],
                      ],
                    ),
                    const SizedBox(height: 2),
                    Text(
                      subtitle,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(fontSize: 11.1, color: subtitleColor),
                    ),
                  ],
                ),
              ),
              if (onNewTopic != null) ...[
                const SizedBox(width: 2),
                SizedBox(
                  width: 16.5,
                  child: Opacity(
                    opacity: hovered ? 1 : 0,
                    child: IgnorePointer(
                      ignoring: !hovered,
                      child: GestureDetector(
                        behavior: HitTestBehavior.opaque,
                        onTap: onNewTopic,
                        child: Padding(
                          padding: const EdgeInsets.all(2),
                          child: ZiIcon('new-chat', size: 12.5, color: p.brand),
                        ),
                      ),
                    ),
                  ),
                ),
              ],
              const SizedBox(width: 2),
              SizedBox(
                width: 17,
                child: Opacity(
                  opacity: hovered ? 1 : 0,
                  child: IgnorePointer(
                    ignoring: !hovered,
                    child: GestureDetector(
                      behavior: HitTestBehavior.opaque,
                      onTapUp: (d) => onContextMenu(d.globalPosition),
                      child: Padding(
                        padding: const EdgeInsets.all(2),
                        child: ZiIcon('more-vertical', size: 13, color: p.muted),
                      ),
                    ),
                  ),
                ),
              ),
            ],
          ),
        ),
    );
  }
}

/// 右侧群聊协同与任务面板（替代旧 Bot 编辑面板，专注群任务板、成员运行状态控制与跨群联动）。
class ZiGroupTasksDrawer extends ConsumerStatefulWidget {
  const ZiGroupTasksDrawer({
    super.key,
    required this.palette,
    required this.prefs,
    this.groupId,
  });

  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final String? groupId;

  @override
  ConsumerState<ZiGroupTasksDrawer> createState() => _ZiGroupTasksDrawerState();
}

class _ZiGroupTasksDrawerState extends ConsumerState<ZiGroupTasksDrawer> {
  final TextEditingController _relayCtrl = TextEditingController();
  final FocusNode _relayFocus = FocusNode();
  String? _targetGroupId;

  @override
  void dispose() {
    _relayCtrl.dispose();
    _relayFocus.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    ref.watch(workbenchProvider.select((s) => (
          widget.groupId != null ? s.groupViews[widget.groupId] : s.activeGroupView,
          s.groups,
          s.bots,
        )));
    final wb = ref.read(workbenchProvider);
    final notifier = ref.read(workbenchProvider.notifier);
    final p = widget.palette;
    final en = widget.prefs.language == 'en';
    final view = widget.groupId != null ? wb.groupViews[widget.groupId] : wb.activeGroupView;

    if (view == null) {
      return ziEmptyPanel(
        palette: p,
        leading: ZiGroupAvatar(avatars: const [], palette: p, size: 42),
        title: en ? 'Open a Group Chat to view tasks' : '打开任意群聊后可在此查看群任务板与跨群联动',
      );
    }

    final g = view.group;
    final otherGroups = wb.groups.where((it) => it.group.id != g.id).toList();
    if (_targetGroupId == null || !otherGroups.any((o) => o.group.id == _targetGroupId)) {
      _targetGroupId = otherGroups.firstOrNull?.group.id;
    }
    final liveByKey = {for (final m in view.activeMembers) m.botKey: m};

    return ListView(
      padding: const EdgeInsets.all(14),
      children: [
        // 1. 群成员状态与单成员停止
        Row(
          children: [
            Expanded(
              child: ZiHopNumber(
                prefix: en ? 'Members (' : '群成员状态（',
                text: '${g.members.length}',
                suffix: en ? ')' : '）',
                style: TextStyle(fontSize: 12.4, fontWeight: FontWeight.w700, color: p.ink),
              ),
            ),
            ZiButton(
              label: en ? 'Edit' : '管理成员',
              icon: 'pencil',
              palette: p,
              fontSize: 11.0,
              padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
              onTap: () => notifier.openGroupModal(editGroupId: g.id),
            ),
          ],
        ),
        const SizedBox(height: 8),
        ZiGlassCard(
          palette: p,
          padding: const EdgeInsets.all(10),
          child: Column(
            children: [
              for (final m in g.members)
                Builder(
                  builder: (_) {
                    final bot = wb.findBotByKey(m.key);
                    final live = liveByKey[m.key];
                    final isCoord = m.key == g.coordinator.key;
                    final running = live?.running == true;
                    return Padding(
                      padding: const EdgeInsets.symmetric(vertical: 5),
                      child: Row(
                        children: [
                          ZiBotAvatar(
                            spec: bot?.resolvedAvatar ?? BotAvatarSpec.forName(m.name),
                            size: 26,
                            isCoordinator: isCoord,
                            busy: running,
                            haloColor: p.paper,
                          ),
                          const SizedBox(width: 8),
                          Expanded(
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Row(
                                  children: [
                                    Text(
                                      bot?.label ?? m.name,
                                      style: TextStyle(fontSize: 12.2, fontWeight: FontWeight.w600, color: p.ink),
                                    ),
                                    if (isCoord) ...[
                                      const SizedBox(width: 5),
                                      ZiBadge(label: '★ 统筹', color: p.brand, backgroundColor: p.brandSoft, fontSize: 9.8),
                                    ],
                                  ],
                                ),
                                if (running)
                                  Text(
                                    live?.currentTaskTitle ?? (en ? 'Thinking / executing…' : '正在协同处理…'),
                                    maxLines: 1,
                                    overflow: TextOverflow.ellipsis,
                                    style: TextStyle(fontSize: 10.8, color: p.brand),
                                  ),
                              ],
                            ),
                          ),
                          if (running)
                            ZiButton(
                              label: en ? 'Stop' : '停止',
                              icon: 'pause',
                              palette: p,
                              fontSize: 10.6,
                              padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 3),
                              onTap: () => notifier.stopGroupMember(g.id, m.key),
                            ),
                        ],
                      ),
                    );
                  },
                ),
            ],
          ),
        ),

        const SizedBox(height: 16),

        // 2. 群任务板
        ZiHopNumber(
          prefix: en ? 'Group Task Board (' : '群任务看板（',
          text: '${view.tasks.length}',
          suffix: en ? ')' : '）',
          style: TextStyle(fontSize: 12.4, fontWeight: FontWeight.w700, color: p.ink),
        ),
        const SizedBox(height: 8),
        if (view.tasks.isEmpty)
          ZiGlassCard(
            palette: p,
            padding: const EdgeInsets.all(14),
            child: Text(
              en ? 'No tasks assigned yet.' : '统筹派发任务后，会在此实时追踪每一步的负责人、要求与核对结果。',
              style: TextStyle(fontSize: 11.6, color: p.muted),
            ),
          )
        else
          for (final t in view.tasks.reversed)
            Padding(
              padding: const EdgeInsets.only(bottom: 8),
              child: Builder(
                builder: (_) {
                  final bot = wb.findBotByKey(t.assignee.key);
                  final statusColor = switch (t.status) {
                    'done' => p.success,
                    'failed' => p.danger,
                    'cancelled' => p.muted,
                    _ => p.brand,
                  };
                  final statusLabel = switch (t.status) {
                    'done' => en ? 'Done' : '已完成',
                    'failed' => en ? 'Failed' : '失败',
                    'cancelled' => en ? 'Cancelled' : '已取消',
                    _ => en ? 'In Progress' : '进行中',
                  };
                  return ZiGlassCard(
                    palette: p,
                    padding: const EdgeInsets.all(10),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Row(
                          children: [
                            ZiBotAvatar(
                              spec: bot?.resolvedAvatar ?? BotAvatarSpec.forName(t.assignee.name),
                              size: 20,
                            ),
                            const SizedBox(width: 6),
                            Expanded(
                              child: Text(
                                t.title,
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                                style: TextStyle(fontSize: 12.2, fontWeight: FontWeight.w600, color: p.ink),
                              ),
                            ),
                            ZiBadge(
                              label: statusLabel,
                              color: statusColor,
                              backgroundColor: statusColor.withValues(alpha: 0.14),
                              fontSize: 10.0,
                            ),
                          ],
                        ),
                        const SizedBox(height: 4),
                        Text(
                          '${bot?.label ?? t.assignee.name} · ${t.instructions}',
                          maxLines: 2,
                          overflow: TextOverflow.ellipsis,
                          style: TextStyle(fontSize: 11.2, height: 1.4, color: p.muted),
                        ),
                        if ((t.resultSummary ?? '').isNotEmpty) ...[
                          const SizedBox(height: 5),
                          Container(
                            padding: const EdgeInsets.all(6),
                            decoration: BoxDecoration(
                              color: p.shell,
                              borderRadius: BorderRadius.circular(6),
                            ),
                            child: Text(
                              t.resultSummary!,
                              maxLines: 3,
                              overflow: TextOverflow.ellipsis,
                              style: TextStyle(fontSize: 11.0, height: 1.4, color: p.ink),
                            ),
                          ),
                        ],
                      ],
                    ),
                  );
                },
              ),
            ),

        const SizedBox(height: 16),

        // 3. 跨群联动转发
        Text(
          en ? 'Cross-Group Collaboration' : '跨群协同与转发',
          style: TextStyle(fontSize: 12.4, fontWeight: FontWeight.w700, color: p.ink),
        ),
        const SizedBox(height: 8),
        ZiGlassCard(
          palette: p,
          padding: const EdgeInsets.all(12),
          child: otherGroups.isEmpty
              ? Text(
                  en ? 'Create another group to enable cross-group handoffs.' : '再创建一个群聊后，即可将当前成果或协作指令直接同步至另一个群由对方统筹接手。',
                  style: TextStyle(fontSize: 11.4, color: p.muted),
                )
              : Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Wrap(
                      spacing: 6,
                      runSpacing: 6,
                      children: [
                        for (final og in otherGroups)
                          ZiButton(
                            label: og.group.name,
                            variant: ZiButtonVariant.chip,
                            selected: _targetGroupId == og.group.id,
                            palette: p,
                            fontSize: 11.0,
                            onTap: () => setState(() => _targetGroupId = og.group.id),
                          ),
                      ],
                    ),
                    const SizedBox(height: 8),
                    ZiTextFieldBox(
                      controller: _relayCtrl,
                      focusNode: _relayFocus,
                      palette: p,
                      maxLines: 3,
                      backgroundColor: p.shell,
                      padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 6),
                      placeholder: en ? 'Send handoff or sync message to selected group…' : '输入要同步给目标群的任务或交接内容…',
                    ),
                    const SizedBox(height: 8),
                    Align(
                      alignment: Alignment.centerRight,
                      child: ZiButton(
                        label: en ? 'Relay to Group' : '发送到目标群',
                        icon: 'up-right',
                        variant: ZiButtonVariant.primary,
                        palette: p,
                        fontSize: 11.2,
                        onTap: () async {
                          final tid = _targetGroupId;
                          final text = _relayCtrl.text.trim();
                          if (tid == null || text.isEmpty) return;
                          _relayCtrl.clear();
                          await notifier.relayGroupMessage(
                            fromGroupId: g.id,
                            toGroupId: tid,
                            text: text,
                          );
                        },
                      ),
                    ),
                  ],
                ),
        ),
      ],
    );
  }
}
