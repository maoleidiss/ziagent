import 'dart:async';
import 'dart:io';
import 'dart:math' as math;

import 'package:flutter/gestures.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../l10n/strings.g.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'adaptive_tab_width.dart';
import 'bot_panel.dart';
import 'split_workspace.dart' show showZiTabContextMenu;
import 'zi_controls.dart';

String ziPreviewTabIcon(PreviewTabKind tab, {String? officeFormat}) {
  if (tab == PreviewTabKind.office &&
      const {'xlsx', 'xlsm', 'csv', 'tsv'}.contains((officeFormat ?? '').toLowerCase())) {
    return 'table';
  }
  return switch (tab) {
    PreviewTabKind.browser => 'globe',
    PreviewTabKind.office => 'doc',
    PreviewTabKind.image => 'image',
    PreviewTabKind.terminal => 'terminal',
    PreviewTabKind.text => 'code',
    PreviewTabKind.group => 'skill',
    PreviewTabKind.agent => 'chat',
  };
}

String ziPreviewTabLabel(PreviewTabKind tab, String lang) => switch (tab) {
      PreviewTabKind.browser => ZiStrings.tr(lang, 'preview.type.browser'),
      PreviewTabKind.office => ZiStrings.tr(lang, 'preview.type.office'),
      PreviewTabKind.image => ZiStrings.tr(lang, 'preview.type.image'),
      PreviewTabKind.terminal => ZiStrings.tr(lang, 'preview.type.terminal'),
      PreviewTabKind.text => ZiStrings.tr(lang, 'preview.type.text'),
      PreviewTabKind.group => lang == 'en' ? 'Group Tasks' : '群任务与协同',
      PreviewTabKind.agent => lang == 'en' ? 'Agent Chat' : '子代理会话',
    };

/// 右侧预览区多标签顶栏（支持横向滚屏标签页、中键/按钮关闭、及 `+` 菜单新建终端/轻量化浏览器/文件等）。
class ZiPreviewTabBar extends StatefulWidget {
  const ZiPreviewTabBar({
    super.key,
    required this.tabs,
    required this.activeIndex,
    required this.palette,
    required this.prefs,
    this.sessionId,
    this.previewStoreKey,
    this.splitSlot,
    required this.onSelectTab,
    required this.onCloseTab,
    required this.onCreateTab,
    this.onReorderTab,
    this.onMoveExternalTab,
    this.onOpenTabInNewWindow,
    this.onSplitTabRight,
    this.onSplitTabDown,
    this.onCloseOtherTabs,
    this.onCloseTabsToRight,
    this.onRevealTabPath,
    this.onCopyTabPath,
    this.onMenuOpenChanged,
    this.onDropPayload,
    this.trailingActions = const [],
  });

  final List<PreviewTabState> tabs;
  final int activeIndex;
  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final String? sessionId;
  final String? previewStoreKey;
  final SplitSlot? splitSlot;
  final ValueChanged<String> onSelectTab;
  final ValueChanged<String> onCloseTab;
  final ValueChanged<PreviewTabKind> onCreateTab;
  final void Function(String draggedId, String targetId)? onReorderTab;
  final void Function(ZiPaneDragPayload payload, {String? insertBeforeTabId})? onMoveExternalTab;
  final ValueChanged<PreviewTabState>? onOpenTabInNewWindow;
  final ValueChanged<PreviewTabState>? onSplitTabRight;
  final ValueChanged<PreviewTabState>? onSplitTabDown;
  final ValueChanged<String>? onCloseOtherTabs;
  final ValueChanged<String>? onCloseTabsToRight;
  final ValueChanged<String>? onRevealTabPath;
  final ValueChanged<String>? onCopyTabPath;
  final ValueChanged<bool>? onMenuOpenChanged;
  final ValueChanged<ZiPaneDragPayload>? onDropPayload;
  final List<Widget> trailingActions;

  @override
  State<ZiPreviewTabBar> createState() => _ZiPreviewTabBarState();
}

class _ZiPreviewTabBarState extends State<ZiPreviewTabBar> {
  final GlobalKey _addBtnKey = GlobalKey();
  bool _addOpen = false;
  bool _alignMenuRight = false;
  OverlayEntry? _ctxEntry;

  @override
  void dispose() {
    _dismissContextMenu();
    super.dispose();
  }

  void _dismissContextMenu() {
    _ctxEntry?.remove();
    _ctxEntry = null;
  }

  void _showTabContextMenu(BuildContext context, Offset globalPos, PreviewTabState tab, int index) {
    _dismissContextMenu();
    final path = (tab.filePath ?? tab.imagePath ?? '').trim();
    final hasOthers = widget.tabs.length > 1;
    final hasRight = index + 1 < widget.tabs.length;
    final canReveal = path.isNotEmpty && (path.startsWith('/') || File(path).existsSync());
    showZiTabContextMenu(
      context: context,
      globalPosition: globalPos,
      palette: widget.palette,
      prefs: widget.prefs,
      onOpenNewWindow: widget.onOpenTabInNewWindow == null ? null : () => widget.onOpenTabInNewWindow!(tab),
      onSplitRight: widget.onSplitTabRight == null ? null : () => widget.onSplitTabRight!(tab),
      onSplitDown: widget.onSplitTabDown == null ? null : () => widget.onSplitTabDown!(tab),
      onClose: () => widget.onCloseTab(tab.id),
      onCloseOthers: hasOthers && widget.onCloseOtherTabs != null ? () => widget.onCloseOtherTabs!(tab.id) : null,
      onCloseTabsToRight: hasRight && widget.onCloseTabsToRight != null ? () => widget.onCloseTabsToRight!(tab.id) : null,
      onCopyPath: path.isEmpty ? null : () => widget.onCopyTabPath?.call(path),
      onRevealPath: canReveal ? () => widget.onRevealTabPath?.call(path) : null,
    );
  }

  void _setAddOpen(bool next) {
    if (_addOpen == next) return;
    if (next) {
      final box = _addBtnKey.currentContext?.findRenderObject() as RenderBox?;
      if (box != null && box.hasSize) {
        final globalRight = box.localToGlobal(Offset(box.size.width, 0)).dx;
        final winW = MediaQuery.sizeOf(context).width;
        _alignMenuRight = (winW - globalRight) < 200.0;
      }
    }
    setState(() => _addOpen = next);
    widget.onMenuOpenChanged?.call(next);
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final lang = widget.prefs.language;
    final en = lang == 'en';

    final addButton = ZiAnchoredPopover(
      isOpen: _addOpen,
      targetAnchor: _alignMenuRight ? Alignment.bottomRight : Alignment.bottomLeft,
      followerAnchor: _alignMenuRight ? Alignment.topRight : Alignment.topLeft,
      offset: const Offset(0, 6),
      initialOffset: const Offset(0, -6),
      onTapOutside: () => _setAddOpen(false),
      popoverBuilder: (_) => ZiGlassPanel.fromPrefs(
        palette: p,
        prefs: widget.prefs,
        layer: ZiGlassLayer.popover,
        radius: 14,
        elevated: true,
        padding: const EdgeInsets.all(6),
        child: SizedBox(
          width: 204,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              _newTabRow(PreviewTabKind.terminal, en ? 'Terminal' : '终端', p),
              _newTabRow(PreviewTabKind.browser, en ? 'Lightweight Browser' : '轻量化浏览器', p),
            ],
          ),
        ),
      ),
      child: ZiIconButton(
        key: _addBtnKey,
        icon: 'plus',
        palette: p,
        size: 25,
        iconSize: 13.5,
        radius: 7,
        active: _addOpen,
        tooltip: en ? 'New preview tab' : '新建标签页',
        tooltipBelow: true,
        onTap: () => _setAddOpen(!_addOpen),
      ),
    );

    final activeTab = widget.tabs.isNotEmpty
        ? widget.tabs[widget.activeIndex.clamp(0, widget.tabs.length - 1)]
        : null;
    final activeTitle = activeTab == null
        ? (en ? 'Preview' : '预览')
        : (activeTab.title.isNotEmpty ? activeTab.title : ziPreviewTabLabel(activeTab.tab, lang));

    Widget bar = ZiGlassPanel.fromPrefs(
      palette: p,
      prefs: widget.prefs,
      layer: ZiGlassLayer.composer,
      borderRadius: const BorderRadius.vertical(
        top: Radius.circular(ZiDesignMetrics.paneRadius),
      ),
      padding: const EdgeInsets.symmetric(horizontal: 8),
      child: SizedBox(
        height: 38,
        child: Row(
          children: [
            Expanded(
              child: LayoutBuilder(
                builder: (context, barBox) {
                  final hasSlotDrag = widget.splitSlot != null;
                  final minDragW = hasSlotDrag ? math.min(28.0, barBox.maxWidth * 0.25) : 0.0;
                  final maxTabsW = math.max(0.0, barBox.maxWidth - minDragW - 29.0);
                  final measureStyle = (context.getInheritedWidgetOfExactType<DefaultTextStyle>()?.style ?? const TextStyle()).merge(const TextStyle(fontSize: 11.8, fontWeight: FontWeight.w600));
                  final textScaler = MediaQuery.textScalerOf(context);
                  // 预留横内边距12+图标12.5+间距5.5+常驻关闭23; 标签按标题实测宽在64..168内自适应。
                  double naturalFor(PreviewTabState t) {
                    final tTitle = t.title.isNotEmpty ? t.title : ziPreviewTabLabel(t.tab, lang);
                    return 12 + 12.5 + 5.5 + 23 + ziMeasureTabTextWidth(tTitle, measureStyle, textScaler);
                  }
                  final naturals = [for (final t in widget.tabs) naturalFor(t)];
                  final tabsAvail = math.max(0.0, maxTabsW - 4.0 * math.max(0, widget.tabs.length - 1));
                  final tabWidths = ziAdaptiveTabWidths(naturalWidths: naturals, availableWidth: tabsAvail, minWidth: 64, maxWidth: 168);
                  final pillsScroll = Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      for (var i = 0; i < widget.tabs.length; i++) ...[
                        if (i > 0) const SizedBox(width: 4),
                        _PreviewTabPill(
                          key: ValueKey('ptab-pill-${widget.tabs[i].id}'),
                          tab: widget.tabs[i],
                          active: i == widget.activeIndex,
                          tabWidth: i < tabWidths.length ? tabWidths[i] : null,
                          palette: p,
                          lang: lang,
                          sessionId: widget.sessionId,
                          previewStoreKey: widget.previewStoreKey,
                          splitSlot: widget.splitSlot,
                          onSelect: () => widget.onSelectTab(widget.tabs[i].id),
                          onClose: () => widget.onCloseTab(widget.tabs[i].id),
                          onReorderAccept: widget.onReorderTab != null ? (dragId) => widget.onReorderTab!(dragId, widget.tabs[i].id) : null,
                          onMoveExternalAccept: widget.onMoveExternalTab != null ? (payload) => widget.onMoveExternalTab!(payload, insertBeforeTabId: widget.tabs[i].id) : null,
                          onSecondaryTap: (pos) => _showTabContextMenu(context, pos, widget.tabs[i], i),
                        ),
                      ],
                    ],
                  );
                  return Row(
                    children: [
                      if (hasSlotDrag)
                        ConstrainedBox(
                          constraints: BoxConstraints(maxWidth: maxTabsW),
                          child: pillsScroll,
                        )
                      else
                        Flexible(fit: FlexFit.loose, child: pillsScroll),
                      const SizedBox(width: 4),
                      addButton,
                      if (hasSlotDrag)
                        Expanded(
                          child: Builder(
                            builder: (dragCtx) {
                              final dragScope = ZiSplitPaneDragScope.maybeOf(dragCtx);
                              final slot = widget.splitSlot!;
                              return Listener(
                                behavior: HitTestBehavior.translucent,
                                onPointerDown: (e) {
                                  if ((e.buttons & kPrimaryMouseButton) != 0) {
                                    dragScope?.onPointerDown(slot, e.position);
                                  }
                                },
                                child: ZiDraggable<ZiPaneDragPayload>(
                                  key: ValueKey('pane-drag-${slot.name}'),
                                  dragDistance: 20.0,
                                  data: ZiPaneDragPayload.slot(slot, title: activeTitle),
                                  onDragStarted: () => dragScope?.onDragStarted(slot),
                                  onDragEnd: (_) => dragScope?.onDragEnded(slot),
                                  onDraggableCanceled: (_, _) => dragScope?.onDragEnded(slot),
                                  feedback: Builder(
                                    builder: (_) =>
                                        dragScope?.buildFeedback(slot, activeTitle, p) ?? ziDragGhost(activeTitle, p),
                                  ),
                                  child: MouseRegion(
                                    cursor: SystemMouseCursors.grab,
                                    child: Container(
                                      height: 34,
                                      color: const Color(0x00000000),
                                    ),
                                  ),
                                ),
                              );
                            },
                          ),
                        ),
                    ],
                  );
                },
              ),
            ),
            for (final action in widget.trailingActions) action,
          ],
        ),
      ),
    );
    final selfKey = widget.previewStoreKey ?? widget.sessionId ?? '_default';
    if (widget.onDropPayload != null || widget.onMoveExternalTab != null) {
      // 防自身捕获：builder 闭包必须引用包装前的 bar；直接写 `() => bar` 时闭包
      // 捕获的是变量本身，赋值后 bar 已指向 DragTarget 自身，无限套娃构建 →
      // Stack Overflow + 元素树损坏（预览窗格整片灰/红）。
      final innerBar = bar;
      bar = DragTarget<ZiPaneDragPayload>(
        onWillAcceptWithDetails: (d) {
          if (d.data.kind == 'slot') return false;
          if (d.data.kind == 'preview_tab') {
            final srcKey = d.data.previewStoreKey ?? d.data.sessionId ?? '_default';
            return widget.onMoveExternalTab != null && srcKey != selfKey;
          }
          return widget.onDropPayload != null;
        },
        onAcceptWithDetails: (d) {
          if (d.data.kind == 'preview_tab') {
            widget.onMoveExternalTab?.call(d.data);
          } else {
            widget.onDropPayload?.call(d.data);
          }
        },
        builder: (_, _, _) => innerBar,
      );
    }
    return bar;
  }

  Widget _newTabRow(PreviewTabKind kind, String label, ZiDesignPalette p) => ZiMenuRow(
        icon: ziPreviewTabIcon(kind),
        label: label,
        fontSize: 12.2,
        palette: p,
        onTap: () {
          _setAddOpen(false);
          widget.onCreateTab(kind);
        },
      );
}

class _PreviewTabPill extends StatefulWidget {
  const _PreviewTabPill({
    super.key,
    required this.tab,
    required this.active,
    required this.palette,
    required this.lang,
    required this.sessionId,
    required this.previewStoreKey,
    required this.splitSlot,
    required this.onSelect,
    this.tabWidth,
    required this.onClose,
    this.onReorderAccept,
    this.onMoveExternalAccept,
    this.onSecondaryTap,
  });

  final PreviewTabState tab;
  final double? tabWidth;
  final bool active;
  final ZiDesignPalette palette;
  final String lang;
  final String? sessionId;
  final String? previewStoreKey;
  final SplitSlot? splitSlot;
  final VoidCallback onSelect;
  final VoidCallback onClose;
  final ValueChanged<String>? onReorderAccept;
  final ValueChanged<ZiPaneDragPayload>? onMoveExternalAccept;
  final ValueChanged<Offset>? onSecondaryTap;

  @override
  State<_PreviewTabPill> createState() => _PreviewTabPillState();
}

class _PreviewTabPillState extends State<_PreviewTabPill> {
  final ZiCrossWindowDragHelper _crossDrag = ZiCrossWindowDragHelper();
  bool _hovered = false;
  bool _closeHovered = false;

  @override
  void dispose() {
    _crossDrag.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final t = widget.tab;
    final title = t.title.isNotEmpty ? t.title : ziPreviewTabLabel(t.tab, widget.lang);
    // 每个预览文件都有独立常驻关闭按钮：不依赖 hover/active 状态可达性，与普通窗口标签一致。
    final showClose = widget.tabWidth == null || widget.tabWidth! >= 60;
    final selfStoreKey = widget.previewStoreKey ?? widget.sessionId ?? '_default';

    final Widget basePill = MouseRegion(
      cursor: SystemMouseCursors.click,
      onEnter: (_) => setState(() => _hovered = true),
      onExit: (_) => setState(() => _hovered = false),
      child: Listener(
        onPointerDown: (ev) {
          if ((ev.buttons & kMiddleMouseButton) != 0) widget.onClose();
        },
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: widget.onSelect,
          onSecondaryTapUp: widget.onSecondaryTap != null ? (d) => widget.onSecondaryTap!(d.globalPosition) : null,
          child: AnimatedContainer(
            duration: const Duration(milliseconds: 90),
            curve: ZiMotion.out,
            height: 27,
            constraints: BoxConstraints(minWidth: widget.tabWidth ?? 64, maxWidth: widget.tabWidth ?? 168),
            padding: const EdgeInsets.fromLTRB(8, 0, 4, 0),
            decoration: BoxDecoration(
              color: widget.active
                  ? (p.isDark
                      ? p.selected
                      : p.selected.withValues(alpha: 0.94))
                  : (_hovered ? p.hover : const Color(0x00000000)),
              borderRadius: BorderRadius.circular(8),
              border: Border.all(
                color: widget.active ? p.line : const Color(0x00000000),
              ),
              boxShadow: widget.active
                  ? [
                      BoxShadow(
                        color: p.ink.withValues(alpha: p.isDark ? 0.24 : 0.05),
                        blurRadius: 6,
                        offset: const Offset(0, 1),
                      ),
                    ]
                  : null,
            ),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                if (t.tab == PreviewTabKind.group)
                  ZiBotIcon(size: 12.5, color: widget.active ? p.brand : p.muted)
                else
                  ZiIcon(
                    ziPreviewTabIcon(t.tab, officeFormat: t.officeFormat),
                    size: 12.5,
                    color: widget.active ? p.ink : p.muted,
                  ),
                const SizedBox(width: 5.5),
                Flexible(
                  child: Text(
                    title,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(
                      fontSize: 11.8,
                      fontWeight: widget.active ? FontWeight.w600 : FontWeight.w500,
                      color: widget.active ? p.ink : p.muted,
                    ),
                  ),
                ),
                if (showClose) ...[
                  const SizedBox(width: 3),
                  MouseRegion(
                    cursor: SystemMouseCursors.click,
                    onEnter: (_) => setState(() => _closeHovered = true),
                    onExit: (_) => setState(() => _closeHovered = false),
                    child: GestureDetector(
                      behavior: HitTestBehavior.opaque,
                      onTap: widget.onClose,
                      child: Container(
                        width: 20,
                        height: 20,
                        decoration: BoxDecoration(
                          color: _closeHovered
                              ? p.ink.withValues(alpha: p.isDark ? 0.14 : 0.08)
                              : const Color(0x00000000),
                          borderRadius: BorderRadius.circular(5),
                        ),
                        alignment: Alignment.center,
                        child: ZiIcon(
                          'close',
                          size: 11.5,
                          color: _closeHovered ? p.ink : p.muted,
                          strokeWidth: 1.9,
                        ),
                      ),
                    ),
                  ),
                ],
              ],
            ),
          ),
        ),
      ),
    );

    return DragTarget<ZiPaneDragPayload>(
      onWillAcceptWithDetails: (det) {
        if (det.data.kind != 'preview_tab' || det.data.previewTab == null) return false;
        final srcKey = det.data.previewStoreKey ?? det.data.sessionId ?? '_default';
        if (srcKey == selfStoreKey) {
          return widget.onReorderAccept != null && det.data.previewTab!.id != t.id;
        }
        return widget.onMoveExternalAccept != null;
      },
      onAcceptWithDetails: (det) {
        final srcKey = det.data.previewStoreKey ?? det.data.sessionId ?? '_default';
        if (srcKey == selfStoreKey) {
          widget.onReorderAccept?.call(det.data.previewTab!.id);
        } else {
          widget.onMoveExternalAccept?.call(det.data);
        }
      },
      builder: (context, candidates, _) {
        final isTarget = candidates.isNotEmpty;
        final dragPayload = ZiPaneDragPayload.previewTab(
          widget.sessionId ?? '_default',
          t,
          previewStoreKey: selfStoreKey,
          sourceSlot: widget.splitSlot,
        );
        return ZiDraggable<ZiPaneDragPayload>(
          data: dragPayload,
          onDragStarted: () {
            final notifier = ProviderScope.containerOf(context, listen: false).read(workbenchProvider.notifier);
            _crossDrag.start(
              payloadJson: notifier.buildCrossDragWireJson(dragPayload),
              title: title,
              dark: p.isDark,
              en: widget.lang == 'en',
            );
          },
          onDragUpdate: (_) => _crossDrag.update(),
          onDragEnd: (details) {
            final notifier = ProviderScope.containerOf(context, listen: false).read(workbenchProvider.notifier);
            unawaited(_crossDrag.finish(
              wasAcceptedLocally: details.wasAccepted,
              onDetachTransferred: () => notifier.detachTransferredTab(dragPayload),
              onTearOffNewWindow: () => notifier.openPreviewTabInNewWindow(
                t,
                sessionId: widget.sessionId,
                previewStoreKey: selfStoreKey,
                sourceSlot: widget.splitSlot,
                detachFromCurrent: true,
              ),
            ));
          },
          feedback: ValueListenableBuilder<bool>(
            valueListenable: _crossDrag.outsideSource,
            builder: (_, outside, child) => outside ? const SizedBox.shrink() : child!,
            child: ziDragGhost(title, p),
          ),
          childWhenDragging: Opacity(opacity: 0.45, child: basePill),
          child: isTarget
              ? Container(
                  decoration: BoxDecoration(
                    border: Border(left: BorderSide(color: p.brand, width: 2.0)),
                  ),
                  child: basePill,
                )
              : basePill,
        );
      },
    );
  }
}
