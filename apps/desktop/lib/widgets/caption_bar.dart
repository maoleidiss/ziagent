import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/gestures.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../l10n/strings.g.dart';
import '../platform/window_bridge.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'adaptive_tab_width.dart';
import 'brand_avatar.dart';
import 'split_workspace.dart';
import 'zi_controls.dart';

const double _kCompactCaptionHeight = 32.0;

/// 1:1 Open Design Rev 28 顶部窗口栏：
/// - 侧边栏收起时渐入展开按钮、品牌图标、新建对话
/// - 标签页支持拖拽重排、流式旋转状态灯、悬停渐显关闭按钮、活动标签实时毛玻璃与下方主面板无缝衔接
/// - 右侧显示预览开关 + Open Design Windows 13px 光泽圆点窗口控制（悬停放大 + 彩色光晕 + 图标浮现）
class ZiCaptionBar extends ConsumerStatefulWidget {
  const ZiCaptionBar({
    super.key,
    required this.palette,
    required this.prefs,
    this.tabKeyFor,
    this.sidebarShown,
    this.slotTabBarKeys,
    this.slotActiveTabKeys,
    this.onToggleSidebar,
  });

  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final GlobalKey Function(String sessionId)? tabKeyFor;
  final bool? sidebarShown;
  final Map<SplitSlot, GlobalKey>? slotTabBarKeys;
  final Map<SplitSlot, GlobalKey>? slotActiveTabKeys;
  final VoidCallback? onToggleSidebar;

  @override
  ConsumerState<ZiCaptionBar> createState() => ZiCaptionBarState();
}

class ZiCaptionBarState extends ConsumerState<ZiCaptionBar> {
  StreamSubscription<bool>? _maxSub;
  bool _maximized = ZiWindowBridge.isMaximized;
  bool _captionHovered = false;
  int? _crossInsertIndex;
  final GlobalKey _captionLeadingKey = GlobalKey();
  double _leadingW = 0.0;

  void _measureLeading() {
    final ro = _captionLeadingKey.currentContext?.findRenderObject();
    final w = (ro is RenderBox && ro.hasSize) ? ro.size.width : 0.0;
    if ((w - _leadingW).abs() > 0.5 && mounted) setState(() => _leadingW = w);
  }

  bool _isPointInsideBar(Offset globalPos) {
    final ro = context.findRenderObject();
    if (ro is! RenderBox || !ro.hasSize) return false;
    final local = ro.globalToLocal(globalPos);
    return local.dx >= 0 && local.dx <= ro.size.width && local.dy >= 0 && local.dy <= ro.size.height + 10.0;
  }

  int _computeInsertIndex(Offset globalPos, WorkbenchState wb) {
    final tabs = wb.openTabs;
    for (var i = 0; i < tabs.length; i++) {
      final ro = widget.tabKeyFor?.call(tabs[i]).currentContext?.findRenderObject();
      if (ro is RenderBox && ro.hasSize) {
        final topLeft = ro.localToGlobal(Offset.zero);
        final midX = topLeft.dx + ro.size.width * 0.5;
        if (globalPos.dx < midX) return i;
      }
    }
    return tabs.length;
  }

  bool updateCrossHover(Offset globalPos, Map<String, dynamic> wire) {
    final wb = ref.read(workbenchProvider);
    if (wb.settingsOpen || wb.split.hasAnyExtra || !_isPointInsideBar(globalPos)) {
      clearCrossHover();
      return false;
    }
    final next = _computeInsertIndex(globalPos, wb);
    if (_crossInsertIndex != next && mounted) {
      setState(() => _crossInsertIndex = next);
    }
    return true;
  }

  void clearCrossHover() {
    if (_crossInsertIndex != null && mounted) {
      setState(() => _crossInsertIndex = null);
    }
  }

  int? resolveCrossDrop(Offset globalPos, Map<String, dynamic> wire) {
    final wb = ref.read(workbenchProvider);
    if (wb.settingsOpen || wb.split.hasAnyExtra || !_isPointInsideBar(globalPos)) {
      return null;
    }
    return _computeInsertIndex(globalPos, wb);
  }

  /// 顶栏标签空白区右键菜单（紧贴鼠标弹出）：新建对话 / 终端 / 浏览器、当前标签新窗口、关闭类操作。
  void _showBlankTabMenu(Offset globalPosition) {
    final overlay = Overlay.maybeOf(context, rootOverlay: true) ?? Overlay.maybeOf(context);
    if (overlay == null) return;
    final p = widget.palette;
    final prefs = widget.prefs;
    final en = prefs.language == 'en';
    final wb = ref.read(workbenchProvider);
    final notifier = ref.read(workbenchProvider.notifier);
    final activeSid = wb.activeGroupId == null ? wb.activeSessionId : null;
    final hasActiveTab = activeSid != null && wb.openTabs.contains(activeSid);

    late OverlayEntry entry;
    void close() {
      if (entry.mounted) entry.remove();
    }

    Widget item(String icon, String label, VoidCallback fn, {bool danger = false}) =>
        ziCompactMenuRow(p, icon, label, () {
          close();
          fn();
        }, danger: danger);

    final rows = <Widget>[
      item('new-chat', en ? 'New Chat' : '新建对话', () => unawaited(notifier.newSession())),
      ziMenuDivider(p),
      item(
        'terminal',
        en ? 'Terminal Tab' : '终端标签',
        () => notifier.openNewPreviewTab(PreviewTabKind.terminal, sessionId: activeSid, ensureSplit: activeSid != null),
      ),
      item(
        'globe',
        en ? 'Browser Tab' : '浏览器标签',
        () => notifier.openNewPreviewTab(PreviewTabKind.browser, sessionId: activeSid, ensureSplit: activeSid != null),
      ),
      ziMenuDivider(p),
      if (hasActiveTab)
        item(
          'up-right',
          en ? 'Open Current Tab in New Window' : '在新窗口中打开当前标签',
          () => unawaited(notifier.openTabInNewWindow(SplitPaneContent.session(activeSid))),
        ),
      item('plus', en ? 'Open New Window' : '打开新窗口', () => unawaited(notifier.openNewBlankWindow())),
      if (hasActiveTab) ...[
        ziMenuDivider(p),
        item('close', en ? 'Close Current Tab' : '关闭当前标签', () => unawaited(notifier.closeTab(activeSid))),
        if (wb.openTabs.length > 1)
          item(
            'trash',
            en ? 'Close Other Tabs' : '关闭其他标签',
            () => unawaited(notifier.closeOtherTopTabs(activeSid)),
            danger: true,
          ),
      ],
      if (wb.openTabs.isNotEmpty)
        item(
          'trash',
          en ? 'Close All Tabs' : '关闭全部标签',
          () {
            for (final sid in List<String>.of(wb.openTabs)) {
              unawaited(notifier.closeTab(sid));
            }
          },
          danger: true,
        ),
    ];
    final pos = ziComputeOverlayMenuPosition(
      overlay: overlay,
      globalPosition: globalPosition,
      menuWidth: 212.0,
      menuHeight: rows.length * 32.0 + 20.0,
    );
    entry = OverlayEntry(
      builder: (_) => Stack(
        children: [
          Positioned.fill(
            child: GestureDetector(
              behavior: HitTestBehavior.translucent,
              onTap: close,
              onSecondaryTap: close,
            ),
          ),
          Positioned(
            left: pos.offset.dx,
            top: pos.offset.dy,
            child: ZiPopoverSpringEntrance(
              isOpen: true,
              alignment: Alignment.topLeft,
              initialOffset: Offset(0, pos.fitsBelow ? -4 : 4),
              child: ziPopupMenuCard(palette: p, prefs: prefs, width: 212.0, children: rows),
            ),
          ),
        ],
      ),
    );
    overlay.insert(entry);
  }

  @override
  void initState() {
    super.initState();
    _maxSub = ZiWindowBridge.onMaximizedChanged.listen((v) {
      if (mounted) setState(() => _maximized = v);
    });
  }

  @override
  void dispose() {
    _maxSub?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final lang = widget.prefs.language;
    final notifier = ref.read(workbenchProvider.notifier);
    final watchedSidebar = ref.watch(workbenchProvider.select((s) => s.sidebarVisible));
    final sidebarVisible = widget.sidebarShown ?? watchedSidebar;
    final settingsOpen = ref.watch(workbenchProvider.select((s) => s.settingsOpen));
    final settingsSection = ref.watch(workbenchProvider.select((s) => s.settingsSection));
    final activeSessionId = ref.watch(workbenchProvider.select((s) => s.activeSessionId));
    final activeGroupId = ref.watch(workbenchProvider.select((s) => s.activeGroupId));
    final activeGroupName = ref.watch(workbenchProvider.select((s) => s.activeGroupView?.group.name ?? ''));
    final activeGroupBusy = ref.watch(workbenchProvider.select((s) => s.activeGroupView?.activeMembers.any((m) => m.running) == true));
    final previewVisible = ref.watch(workbenchProvider.select((s) => s.preview.visible));
    final splitSummary = ref.watch(workbenchProvider.select((s) => (
      hasAnyExtra: s.split.hasAnyExtra,
      isMultiPane: s.split.isMultiPane,
      paneCount: s.split.paneCount,
    )));
    WidgetsBinding.instance.addPostFrameCallback((_) => _measureLeading());
    ref.watch(workbenchProvider.select(
      (s) => [
        s.activeGroupId ?? '',
        for (final id in s.openTabs)
          '$id|${s.displayTitleFor(id, lang)}|${s.sessions[id]?.busy == true}|${s.sessions[id]?.error != null}',
      ].join('\n'),
    ));
    final wb = ref.read(workbenchProvider);
    final _ = (activeGroupId, activeGroupName, activeGroupBusy);

    return LayoutBuilder(
      builder: (context, capBox) {
        final compactCap = capBox.maxWidth < 430;
        return SizedBox(
          height: _kCompactCaptionHeight,
          child: Row(
            children: [
              if (!sidebarVisible)
                ZiCrossfadeEntrance(
                  key: _captionLeadingKey,
                  offsetY: 0,
                  duration: const Duration(milliseconds: 180),
                  child: GestureDetector(
                    behavior: HitTestBehavior.translucent,
                    onPanStart: (_) => ZiWindowBridge.startDrag(),
                    onDoubleTap: () => ZiWindowBridge.toggleMaximize(),
                    child: Padding(
                      padding: const EdgeInsets.only(top: 2),
                    child: SizedBox(
                      height: 30,
                      child: Row(
                        mainAxisSize: MainAxisSize.min,
                        crossAxisAlignment: CrossAxisAlignment.center,
                        children: [
                          const SizedBox(width: 8),
                          _CollapsedBrandToggleButton(
                            palette: p,
                            lang: lang,
                            onTap: widget.onToggleSidebar ?? notifier.toggleSidebar,
                          ),
                          const SizedBox(width: 4),
                          ZiIconButton(
                            icon: 'new-chat',
                            palette: p,
                            size: 28,
                            iconSize: 16.5,
                            radius: 7.5,
                            pressScale: 0.92,
                            onTap: () => notifier.newSession(),
                          ),
                          const SizedBox(width: 6),
                        ],
                      ),
                    ),
                    ),
                  ),
                ),
              if (settingsOpen)
                Expanded(
                  child: GestureDetector(
                    behavior: HitTestBehavior.opaque,
                    onPanStart: (_) => ZiWindowBridge.startDrag(),
                    onDoubleTap: () => ZiWindowBridge.toggleMaximize(),
                    child: Align(
                      alignment: Alignment.centerLeft,
                      child: Padding(
                        padding: const EdgeInsets.only(left: 14, right: 8),
                        child: Text(
                          '${ZiStrings.tr(lang, 'settings.title')} / ${switch (settingsSection) {
                            'bots' => lang == 'en' ? 'Bots' : 'Bot 管理',
                            'connections' => lang == 'en' ? 'Connections' : '连接',
                            _ => ZiStrings.tr(lang, 'settings.nav.$settingsSection'),
                          }}',
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: TextStyle(fontSize: 12.0, fontWeight: FontWeight.w600, color: p.muted),
                        ),
                      ),
                    ),
                  ),
                )
              else if (splitSummary.hasAnyExtra)
        Expanded(
          child: ZiCaptionSplitTabBars(
            palette: p,
            prefs: widget.prefs,
            totalWidth: capBox.maxWidth,
            leadingWidth: _leadingW,
            sidebarShown: sidebarVisible,
            slotTabBarKeys: widget.slotTabBarKeys,
            activeTabKeys: widget.slotActiveTabKeys,
          ),
        )
              else
                Expanded(
                  child: Stack(
                    alignment: Alignment.centerLeft,
                    children: [
                      Positioned.fill(
                        child: GestureDetector(
                          behavior: HitTestBehavior.opaque,
                          onPanStart: (_) => ZiWindowBridge.startDrag(),
                          onDoubleTap: () => ZiWindowBridge.toggleMaximize(),
                          onSecondaryTapUp: (d) => _showBlankTabMenu(d.globalPosition),
                          child: const SizedBox.expand(),
                        ),
                      ),
                      Row(
                        children: [
                          Flexible(
                            child: LayoutBuilder(
                              builder: (context, box) {
                                final tabMinW = compactCap ? 82.0 : 96.0;
                                final tabMaxW = compactCap ? 148.0 : 210.0;
                                final measureStyle = (context.getInheritedWidgetOfExactType<DefaultTextStyle>()?.style ?? const TextStyle()).merge(const TextStyle(fontSize: 11.6, fontWeight: FontWeight.w600));
                                final textScaler = MediaQuery.textScalerOf(context);
                                // 预留横内边距18+图标12.5+间距6+关闭20(悬停显形,预留免抖动),置顶另加14.5。
                                double naturalFor(String title, {required bool pinned}) => 18 + 12.5 + 6 + (pinned ? 14.5 : 0) + 20 + ziMeasureTabTextWidth(title, measureStyle, textScaler);
                                final naturals = <double>[
                                  for (final id in wb.openTabs)
                                    naturalFor(wb.displayTitleFor(id, lang), pinned: wb.pinnedSessionKeys.contains(id)),
                                  if (wb.activeGroupView != null) naturalFor(wb.activeGroupView!.group.name, pinned: false),
                                ];
                                final availW = box.maxWidth.isFinite ? math.max(0.0, box.maxWidth - 3.0 * naturals.length - (_crossInsertIndex != null ? 6.0 : 0.0)) : double.infinity;
                                // 放不下 n×最小宽时有效最小宽降到可用宽/n（地板 48px）：标签均分全部可见，不再横向滚动藏标签。
                                final effMinW = ziEffectiveTabMinWidth(minWidth: tabMinW, availableWidth: availW, tabCount: naturals.length);
                                final tabWidths = ziAdaptiveTabWidths(
                                  naturalWidths: naturals,
                                  availableWidth: availW,
                                  minWidth: effMinW,
                                  maxWidth: tabMaxW,
                                  allowMinOverflow: true,
                                );
                                return ScrollConfiguration(
                              behavior: ScrollConfiguration.of(context).copyWith(dragDevices: const {PointerDeviceKind.touch}),
                              child: SingleChildScrollView(
                                scrollDirection: Axis.horizontal,
                                child: Row(
                                crossAxisAlignment: CrossAxisAlignment.end,
                                children: [
                                  for (var i = 0; i < wb.openTabs.length; i++) ...[
                                    if (_crossInsertIndex == i)
                                      Container(
                                        width: 2.5,
                                        height: 22,
                                        margin: const EdgeInsets.only(right: 3, bottom: 4),
                                        decoration: BoxDecoration(
                                          color: p.brand,
                                          borderRadius: BorderRadius.circular(999),
                                        ),
                                      ),
                                    _SessionTabChip(
                                      key: widget.tabKeyFor?.call(wb.openTabs[i]),
                                      sessionId: wb.openTabs[i],
                                      title: wb.displayTitleFor(wb.openTabs[i], lang),
                                      active: wb.activeGroupId == null && wb.openTabs[i] == activeSessionId,
                                      busy: wb.sessions[wb.openTabs[i]]?.busy == true,
                                      unreadDone: wb.unreadDoneSids.contains(wb.openTabs[i]),
                                      hasError: wb.sessions[wb.openTabs[i]]?.error != null,
                                      pinned: wb.pinnedSessionKeys.contains(wb.openTabs[i]),
                                      compact: compactCap,
                                      tabWidth: i < tabWidths.length ? tabWidths[i] : null,
                                      palette: p,
                                      prefs: widget.prefs,
                                      onSelect: () => notifier.selectSession(wb.openTabs[i]),
                                      onClose: () => notifier.closeTab(wb.openTabs[i]),
                                      onContextMenu: (pos) {
                                        final sid = wb.openTabs[i];
                                        showZiTabContextMenu(
                                          context: context,
                                          globalPosition: pos,
                                          palette: p,
                                          prefs: widget.prefs,
                                          onOpenNewWindow: () => unawaited(
                                            notifier.openTabInNewWindow(SplitPaneContent.session(sid)),
                                          ),
                                          onSplitRight: () => notifier.splitContentToSlot(
                                            SplitPaneContent.session(sid),
                                            SplitSlot.tr,
                                          ),
                                          onSplitDown: () => notifier.splitContentToSlot(
                                            SplitPaneContent.session(sid),
                                            SplitSlot.bl,
                                          ),
                                          onClose: () => unawaited(notifier.closeTab(sid)),
                                          onCloseOthers: wb.openTabs.length > 1
                                              ? () => unawaited(notifier.closeOtherTopTabs(sid))
                                              : null,
                                          pinned: wb.pinnedSessionKeys.contains(sid),
                                          onTogglePin: () => notifier.toggleSessionPin(sid),
                                          onCopySessionId: () {
                                            Clipboard.setData(ClipboardData(text: sid));
                                            notifier.showToast(ZiStrings.tr(lang, 'sidebar.copiedIdsToast', {'ids': sid}));
                                          },
                                          onRenameSession: () => showZiRenameSessionDialog(
                                            context: context,
                                            palette: p,
                                            prefs: widget.prefs,
                                            initialTitle: wb.displayTitleFor(sid, lang),
                                            onSubmit: (t) => unawaited(notifier.renameSession(sid, t)),
                                          ),
                                          onCopyWorkspacePath: () {
                                            final ws = wb.sessionWorkspaces[sid] ?? wb.workspace;
                                            Clipboard.setData(ClipboardData(text: ws));
                                            notifier.showToast(lang == 'en' ? 'Workspace path copied' : '已复制工作区路径');
                                          },
                                        );
                                      },
                                      onDropIndex: (fromId) {
                                        final fromIdx = wb.openTabs.indexOf(fromId);
                                        if (fromIdx >= 0 && fromIdx != i) {
                                          notifier.reorderTab(fromIdx, i);
                                        } else if (fromIdx < 0) {
                                          notifier.insertTabAt(fromId, i);
                                        }
                                      },
                                    ),
                                  ],
                                  if (_crossInsertIndex != null && _crossInsertIndex! >= wb.openTabs.length)
                                    Container(
                                      width: 2.5,
                                      height: 22,
                                      margin: const EdgeInsets.only(right: 3, bottom: 4),
                                      decoration: BoxDecoration(
                                        color: p.brand,
                                        borderRadius: BorderRadius.circular(999),
                                      ),
                                    ),
                                  if (wb.activeGroupView != null)
                                    _SessionTabChip(
                                      sessionId: 'grp:${wb.activeGroupView!.group.id}',
                                      title: wb.activeGroupView!.group.name,
                                      active: true,
                                      busy: wb.activeGroupView!.activeMembers.any((m) => m.running),
                                      hasError: false,
                                      compact: compactCap,
                                      tabWidth: wb.openTabs.length < tabWidths.length ? tabWidths[wb.openTabs.length] : null,
                                      palette: p,
                                      prefs: widget.prefs,
                                      onSelect: () {},
                                      onClose: notifier.closeGroupView,
                                      onContextMenu: (pos) {
                                        final gid = wb.activeGroupView!.group.id;
                                        showZiTabContextMenu(
                                          context: context,
                                          globalPosition: pos,
                                          palette: p,
                                          prefs: widget.prefs,
                                          onOpenNewWindow: () => unawaited(
                                            notifier.openTabInNewWindow(SplitPaneContent.group(gid)),
                                          ),
                                          onSplitRight: () => notifier.splitContentToSlot(
                                            SplitPaneContent.group(gid),
                                            SplitSlot.tr,
                                          ),
                                          onSplitDown: () => notifier.splitContentToSlot(
                                            SplitPaneContent.group(gid),
                                            SplitSlot.bl,
                                          ),
                                          onClose: notifier.closeGroupView,
                                        );
                                      },
                                      onDropIndex: (_) {},
                                    ),
                                ],
                              ),
                            ),
                            );
                          },
                          ),
                          ),
                          const SizedBox(width: 1),
                          Padding(
                            padding: const EdgeInsets.only(top: 2),
                            child: ZiIconButton(
                              icon: 'plus',
                              palette: p,
                              size: 24,
                              iconSize: 13.0,
                              radius: 7,
                              pressScale: 0.92,
                              onTap: () => notifier.newSession(),
                            ),
                          ),
                          const SizedBox(width: 8),
                        ],
                      ),
                    ],
                  ),
                ),
              if (!settingsOpen) ...[
                Container(
                  key: const ValueKey('caption-panel-capsule'),
                  padding: const EdgeInsets.all(2.0),
                  decoration: ziPillCapsuleDecoration(p),
                  child: ZiIconButton(
                    icon: 'panel',
                    palette: p,
                    size: 24,
                    iconSize: 14.8,
                    circle: true,
                    pressScale: 0.92,
                    active: previewVisible || wb.split.hasExplicitRight,
                    activeBackground: p.hover.withValues(alpha: 0.0),
                    activeIconColor: p.brand,
                    onTap: () {
                      final nowWb = ref.read(workbenchProvider);
                      final lastCol = nowWb.split.activeColumns.isEmpty ? 0 : nowWb.split.activeColumns.last;
                      final rightRows = nowWb.split.activeRows(lastCol);
                      if (nowWb.split.activeColumns.length <= 2 && rightRows.length == 1) {
                      notifier.toggleRightSlotMode(SplitSlot.at(lastCol, rightRows.first));
                      } else if (nowWb.split.hasAnyExtra) {
                        final previewSlot = SplitSlot.values.cast<SplitSlot?>().firstWhere(
                          (s) => nowWb.paneContentFor(s!)?.kind == SplitPaneKind.preview,
                          orElse: () => null,
                        );
                        if (previewSlot != null) {
                          notifier.closeSplitSlot(previewSlot);
                        } else {
                          notifier.openPreviewTabInSlot(SplitSlot.tr);
                        }
                      } else {
                        notifier.updatePreview((pr) => pr.copyWith(visible: !pr.visible));
                      }
                    },
                  ),
                ),
                const SizedBox(width: 6),
              ],
              MouseRegion(
                onEnter: (_) => setState(() => _captionHovered = true),
                onExit: (_) => setState(() => _captionHovered = false),
                child: Padding(
                  padding: const EdgeInsets.only(left: 2, right: 12),
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      _TrafficDot(
                        colors: const [Color(0xFFFFD45A), Color(0xFFFEBC2E), Color(0xFFE09B12)],
                        glowColor: const Color(0x8FFEBC2E),
                        glyphColor: const Color(0xFF5B3D04),
                        icon: 'minus',
                        showGlyph: _captionHovered,
                        onTap: ZiWindowBridge.minimize,
                      ),
                      const SizedBox(width: 7),
                      _TrafficDot(
                        colors: const [Color(0xFF47DF60), Color(0xFF28C840), Color(0xFF18A52E)],
                        glowColor: const Color(0x8528C840),
                        glyphColor: const Color(0xFF094513),
                        icon: _maximized ? 'collapse' : 'maximize',
                        showGlyph: _captionHovered || _maximized,
                        activeRing: _maximized,
                        onTap: ZiWindowBridge.toggleMaximize,
                      ),
                      const SizedBox(width: 7),
                      _TrafficDot(
                        colors: const [Color(0xFFFF7C73), Color(0xFFFF5F57), Color(0xFFDE4139)],
                        glowColor: const Color(0x94FF5F57),
                        glyphColor: const Color(0xFF59110E),
                        icon: 'close',
                        showGlyph: _captionHovered,
                        onTap: ZiWindowBridge.close,
                      ),
                    ],
                  ),
                ),
              ),
            ],
          ),
        );
      },
    );
  }
}

class _SessionTabChip extends StatefulWidget {
  const _SessionTabChip({
    super.key,
    required this.sessionId,
    required this.title,
    required this.active,
    required this.busy,
    required this.hasError,
    this.compact = false,
    this.tabWidth,
    required this.palette,
    required this.prefs,
    required this.onSelect,
    required this.onClose,
    required this.onContextMenu,
    required this.onDropIndex,
    this.pinned = false,
    this.unreadDone = false,
  });

  final String sessionId;
  final String title;
  final bool active;
  final bool busy;
  final bool hasError;
  final bool compact;
  final double? tabWidth;
  final bool pinned;
  /// 刚完成一轮回复且未查看：左侧以绿色小圆点替代普通图标，点击即已查看并切换。
  final bool unreadDone;
  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final VoidCallback onSelect;
  final VoidCallback onClose;
  final ValueChanged<Offset> onContextMenu;
  final ValueChanged<String> onDropIndex;

  @override
  State<_SessionTabChip> createState() => _SessionTabChipState();
}

class _SessionTabChipState extends State<_SessionTabChip> {
  final ZiCrossWindowDragHelper _crossDrag = ZiCrossWindowDragHelper();
  bool _hovered = false;
  bool _closeHovered = false;
  bool _dragOver = false;

  @override
  void dispose() {
    _crossDrag.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final rowContent = Row(
      mainAxisSize: MainAxisSize.min,
      children: [
        if (widget.busy)
          ZiSpinIcon(size: 12.5, color: p.brand, morph: true)
        else if (widget.unreadDone && !widget.active && !widget.hasError)
          GestureDetector(
            onTap: widget.onSelect,
            child: Container(
              width: 9,
              height: 9,
              decoration: BoxDecoration(shape: BoxShape.circle, color: p.success),
            ),
          )
        else
          ZiIcon(
            widget.hasError ? 'alert' : 'chat',
            size: 12.5,
            color: widget.hasError ? p.danger : (widget.active ? p.ink : p.muted),
          ),
        const SizedBox(width: 6),
        if (widget.pinned) ...[
          ZiIcon('pin', size: 10.5, color: p.brand),
          const SizedBox(width: 4),
        ],
        Flexible(
          child: Text(
            widget.title,
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: TextStyle(
              fontSize: 11.6,
              fontWeight: widget.active ? FontWeight.w600 : FontWeight.w500,
              color: widget.active || _hovered ? p.ink : p.muted,
            ),
          ),
        ),
        AnimatedContainer(
          duration: const Duration(milliseconds: 55),
          curve: ZiMotion.out,
          width: (_hovered && (widget.tabWidth == null || widget.tabWidth! >= 68)) ? 20 : 0,
          child: _hovered
              ? MouseRegion(
                  onEnter: (_) => setState(() => _closeHovered = true),
                  onExit: (_) => setState(() => _closeHovered = false),
                  child: GestureDetector(
                    onTap: widget.onClose,
                    child: Padding(
                      padding: const EdgeInsets.only(left: 4, top: 2, bottom: 2, right: 1),
                      child: ZiIcon('close', size: 10.5, color: _closeHovered ? p.ink : p.muted.withValues(alpha: 0.85)),
                    ),
                  ),
                )
              : const SizedBox.shrink(),
        ),
      ],
    );

    // 父级已按标题实测宽在 [tabMinW, tabMaxW] 内分配精确宽度; tabWidth 为空时回退该区间自然宽度,
    // 超出最大宽度的标题由内部单行 Text 的 ellipsis 截断。
    final tabMinW = widget.compact ? 82.0 : 96.0;
    final tabMaxW = widget.compact ? 148.0 : 210.0;
    final effMinW = widget.tabWidth ?? tabMinW;
    final effMaxW = widget.tabWidth ?? tabMaxW;
    final tabContainer = widget.active
        ? Padding(
            padding: const EdgeInsets.only(right: 3, top: 2),
            child: ConstrainedBox(
              constraints: BoxConstraints(minWidth: effMinW, maxWidth: effMaxW),
              child: SizedBox(
                height: 30,
                child: ZiGlassPanel.fromPrefs(
                  palette: p,
                  prefs: widget.prefs,
                  layer: ZiGlassLayer.activeTab,
                  borderRadius: const BorderRadius.vertical(top: Radius.circular(8.5)),
                  hideBottomBorder: true,
                  padding: const EdgeInsets.symmetric(horizontal: 9),
                  child: rowContent,
                ),
              ),
            ),
          )
        : Padding(
            padding: const EdgeInsets.only(right: 3, top: 3, bottom: 4),
            child: AnimatedContainer(
              duration: const Duration(milliseconds: 55),
              curve: ZiMotion.out,
              constraints: BoxConstraints(minWidth: effMinW, maxWidth: effMaxW),
              height: 25,
              padding: const EdgeInsets.symmetric(horizontal: 9),
              decoration: BoxDecoration(
                color: _hovered
                    ? p.ink.withValues(alpha: p.isDark ? 0.08 : 0.055)
                    : p.ink.withValues(alpha: 0.0),
                borderRadius: BorderRadius.circular(7.5),
                border: Border(
                  left: BorderSide(
                    color: _dragOver ? p.brand : p.brand.withValues(alpha: 0.0),
                    width: _dragOver ? 2 : 1,
                  ),
                ),
              ),
              child: rowContent,
            ),
          );

    final isGroup = widget.sessionId.startsWith('grp:');
    final payload = isGroup
        ? ZiPaneDragPayload.group(widget.sessionId.substring(4), title: widget.title, fromTabBar: true)
        : ZiPaneDragPayload.session(widget.sessionId, title: widget.title, fromTabBar: true);

    return ZiDraggable<ZiPaneDragPayload>(
      data: payload,
      onDragStarted: () {
        final notifier = ProviderScope.containerOf(context, listen: false).read(workbenchProvider.notifier);
        _crossDrag.start(
          payloadJson: notifier.buildCrossDragWireJson(payload),
          title: widget.title,
          dark: p.isDark,
          en: widget.prefs.language == 'en',
        );
      },
      onDragUpdate: (_) => _crossDrag.update(),
      onDragEnd: (details) {
        final notifier = ProviderScope.containerOf(context, listen: false).read(workbenchProvider.notifier);
        unawaited(_crossDrag.finish(
          wasAcceptedLocally: details.wasAccepted,
          onDetachTransferred: () => notifier.detachTransferredTab(payload),
          onTearOffNewWindow: () async {
            final content = isGroup
                ? SplitPaneContent.group(widget.sessionId.substring(4))
                : SplitPaneContent.session(widget.sessionId);
            await notifier.openTabInNewWindow(content);
          },
        ));
      },
      feedback: ValueListenableBuilder<bool>(
        valueListenable: _crossDrag.outsideSource,
        builder: (_, outside, child) => outside ? const SizedBox.shrink() : child!,
        child: ziDragGhost(widget.title, p),
      ),
      child: ZiCrossfadeEntrance(
        offsetY: -3,
        duration: const Duration(milliseconds: 160),
        child: DragTarget<ZiPaneDragPayload>(
          onWillAcceptWithDetails: (d) =>
              d.data.kind == 'session' && d.data.sessionId != null && d.data.sessionId != widget.sessionId,
          onMove: (_) {
            if (!_dragOver) setState(() => _dragOver = true);
          },
          onLeave: (_) {
            if (_dragOver) setState(() => _dragOver = false);
          },
          onAcceptWithDetails: (d) {
            setState(() => _dragOver = false);
            if (d.data.sessionId != null) widget.onDropIndex(d.data.sessionId!);
          },
          builder: (context, _, _) => MouseRegion(
            cursor: SystemMouseCursors.click,
            onEnter: (_) => setState(() => _hovered = true),
            onExit: (_) => setState(() => _hovered = false),
            child: GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTap: widget.onSelect,
              onSecondaryTapUp: (d) => widget.onContextMenu(d.globalPosition),
              child: tabContainer,
            ),
          ),
        ),
      ),
    );
  }
}

class _TrafficDot extends StatelessWidget {
  const _TrafficDot({
    required this.colors,
    required this.glowColor,
    required this.glyphColor,
    required this.icon,
    required this.showGlyph,
    required this.onTap,
    this.activeRing = false,
  });

  final List<Color> colors;
  final Color glowColor;
  final Color glyphColor;
  final String icon;
  final bool showGlyph;
  final bool activeRing;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    return ZiHoverTap(
      onTap: onTap,
      trackDown: true,
      builder: (_, hovered, down) => Padding(
        padding: const EdgeInsets.all(2),
        child: AnimatedScale(
          scale: down ? 0.88 : (hovered ? 1.16 : 1.0),
          duration: Duration(milliseconds: down ? 0 : 105),
          curve: ZiMotion.springUi,
          child: AnimatedContainer(
            duration: const Duration(milliseconds: 60),
            curve: ZiMotion.out,
            width: 13,
            height: 13,
            decoration: BoxDecoration(
              shape: BoxShape.circle,
              gradient: LinearGradient(
                begin: Alignment.topCenter,
                end: Alignment.bottomCenter,
                stops: const [0.0, 0.66, 1.0],
                colors: colors,
              ),
              border: Border.all(color: const Color(0x29000000), width: 0.5),
              boxShadow: [
                if (hovered)
                  BoxShadow(color: glowColor, blurRadius: 9, spreadRadius: 0.5)
                else if (activeRing)
                  BoxShadow(color: glowColor.withValues(alpha: 0.30), spreadRadius: 2.0),
              ],
            ),
            child: Center(
              child: AnimatedOpacity(
                duration: const Duration(milliseconds: 70),
                opacity: showGlyph ? 0.92 : 0.0,
                child: AnimatedScale(
                  duration: const Duration(milliseconds: 95),
                  curve: ZiMotion.springUi,
                  scale: showGlyph ? 1.0 : 0.72,
                  child: ZiIcon(icon, size: 8.5, color: glyphColor, strokeWidth: 2.35),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _CollapsedBrandToggleButton extends StatefulWidget {
  const _CollapsedBrandToggleButton({
    required this.palette,
    required this.lang,
    required this.onTap,
  });

  final ZiDesignPalette palette;
  final String lang;
  final VoidCallback onTap;

  @override
  State<_CollapsedBrandToggleButton> createState() => _CollapsedBrandToggleButtonState();
}

class _CollapsedBrandToggleButtonState extends State<_CollapsedBrandToggleButton> {
  bool _hovered = false;

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final tip = widget.lang == 'en' ? 'Expand sidebar' : '展开侧边栏';
    return ZiHoverTooltip(
      tooltip: tip,
      palette: p,
      child: MouseRegion(
        cursor: SystemMouseCursors.click,
        onEnter: (_) => setState(() => _hovered = true),
        onExit: (_) => setState(() => _hovered = false),
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: widget.onTap,
          child: AnimatedContainer(
            duration: const Duration(milliseconds: 110),
            curve: ZiMotion.out,
            width: 28,
            height: 28,
            decoration: BoxDecoration(
              color: _hovered ? p.hover : p.hover.withValues(alpha: 0.0),
              borderRadius: BorderRadius.circular(7.5),
            ),
            child: Center(
              child: AnimatedSwitcher(
                duration: const Duration(milliseconds: 140),
                switchInCurve: ZiMotion.out,
                switchOutCurve: ZiMotion.out,
                transitionBuilder: (child, anim) => FadeTransition(
                  opacity: anim,
                  child: ScaleTransition(
                    scale: Tween<double>(begin: 0.86, end: 1.0).animate(anim),
                    child: child,
                  ),
                ),
                child: _hovered
                    ? ZiIcon('sidebar', key: const ValueKey('expand-icon'), size: 16.5, color: p.ink)
                    : const ZiBrandAvatar(key: ValueKey('brand-logo'), size: 24),
              ),
            ),
          ),
        ),
      ),
    );
  }
}


