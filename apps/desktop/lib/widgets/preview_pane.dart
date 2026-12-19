import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../l10n/strings.g.dart';
import '../protocol/models.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/zi_theme.dart';
import 'agent_chat_view.dart';
import 'bot_panel.dart';
import 'preview_image_view.dart';
import 'preview_tab_bar.dart';
import 'preview_views.dart';
import 'zi_controls.dart';

/// 1:1 Open Design Rev 28 右侧按会话独立多标签预览区：
/// - 顶部真实液态玻璃标签页栏 + `+` 新建标签页菜单（终端 / 轻量化浏览器 / 文件与代码 / 文档 / 图片 / 群任务 / 子代理）
/// - `IndexedStack` 按 `tabId` 保活运行中的 ConPTY 终端与编辑器缓冲区，切换标签页零丢失
class ZiPreviewPane extends ConsumerStatefulWidget {
  const ZiPreviewPane({super.key, required this.palette, required this.prefs, this.sessionId, this.previewKey, this.splitSlot, this.showInternalTabBar = true, this.borderRadius = const BorderRadius.all(Radius.circular(ZiDesignMetrics.paneRadius))});

  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final String? sessionId;
  final String? previewKey;
  final SplitSlot? splitSlot;

  /// false 时顶栏标签由外层分屏窗格标签栏（_SplitPaneTabBar）统一呈现每个预览文件，
  /// 本窗格只渲染内容体，避免双栏并存。停靠预览（无分屏标签栏）时保持 true。
  final bool showInternalTabBar;

  /// 外层窗格圆角：停靠预览传全零（直角贯穿右/下边缘），分屏透传槽位外框半径，随外框裁剪避免内层残留圆角。
  final BorderRadius borderRadius;

  @override
  ConsumerState<ZiPreviewPane> createState() => _ZiPreviewPaneState();
}

class _ZiPreviewPaneState extends ConsumerState<ZiPreviewPane> {
  bool _menuOpen = false;
  final _bodyKey = GlobalKey();

  @override
  Widget build(BuildContext context) {
    final targetSid = widget.sessionId ?? ref.watch(workbenchProvider.select((s) => s.activeSessionId));
    final storeKey = widget.previewKey ?? targetSid;
    final pr = ref.watch(workbenchProvider.select((s) => storeKey != null ? (s.previews[storeKey] ?? const PreviewState()) : s.preview));
    ref.watch(workbenchProvider.select((s) {
      final a = targetSid != null ? s.sessions[targetSid] : s.activeSession;
      final curPr = storeKey != null ? (s.previews[storeKey] ?? const PreviewState()) : s.preview;
      final jobsSig = a == null ? '' : a.jobs.map((j) => '${j.jobId}:${j.status}:${j.tail.length}:${j.waitingPrompt ?? ''}').join('|');
      final hasAgentTab = curPr.effectiveTabs.any((t) => t.tab == PreviewTabKind.agent);
      final agentsSig = (hasAgentTab && a != null)
          ? '${a.items.length}:${a.activeTools.length}:${a.agents.map((ag) => '${ag['agent_id']}:${ag['status']}:${ag['busy']}:${ag['retired']}:${ag['turns']}:${(ag['active_tools'] as List?)?.length ?? 0}:${(ag['partial_text'] ?? '').toString().length}').join(';')}'
          : '';
      return '${targetSid ?? ''}|${storeKey ?? ''}|${a?.model ?? ''}|${a?.shellEnv?.defaultShell.label ?? ''}|${a?.capabilities.length ?? 0}|$jobsSig|$agentsSig';
    }));
    final wb = ref.read(workbenchProvider);
    final notifier = ref.read(workbenchProvider.notifier);
    final p = widget.palette;
    final lang = widget.prefs.language;
    final cols = wb.split.activeColumns;
    final canSwitchChat = widget.splitSlot != null &&
        widget.splitSlot!.col > 0 &&
        (cols.isEmpty ? widget.splitSlot!.col == 2 : widget.splitSlot!.col == cols.last);
    final tabs = pr.effectiveTabs;
    final activeIdx = pr.activeIndex;
    if (tabs.isNotEmpty) {
      final activeId = tabs[activeIdx.clamp(0, tabs.length - 1)].id;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted) return;
        final box = _bodyKey.currentContext?.findRenderObject() as RenderBox?;
        if (box == null || !box.hasSize) return;
        final off = box.localToGlobal(Offset.zero);
        notifier.reportPreviewBounds(activeId, off.dx, off.dy, box.size.width, box.size.height);
      });
    }

    return ClipRRect(
      borderRadius: widget.borderRadius,
      child: Stack(
        children: [
          Positioned.fill(child: _buildBody(wb, targetSid, storeKey, pr, tabs, activeIdx, p, lang)),
          if (widget.showInternalTabBar)
          Positioned(
            top: 0,
            left: 0,
            right: 0,
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                ZiPreviewTabBar(
                  tabs: tabs,
                  activeIndex: activeIdx,
                  palette: p,
                  prefs: widget.prefs,
                  sessionId: targetSid,
                  previewStoreKey: storeKey,
                  splitSlot: widget.splitSlot,
                  onSelectTab: (tabId) => notifier.selectPreviewTab(tabId, sessionId: storeKey),
                  onCloseTab: (tabId) => notifier.closePreviewTab(
                    tabId,
                    sessionId: storeKey,
                    splitSlot: widget.splitSlot,
                  ),
                  onCreateTab: (kind) => notifier.openNewPreviewTab(
                    kind,
                    sessionId: storeKey,
                    ensureSplit: widget.previewKey == null && targetSid != null,
                  ),
                  onReorderTab: (dragId, targetId) => notifier.reorderPreviewTab(dragId, targetId, sessionId: storeKey),
                  onMoveExternalTab: (payload, {insertBeforeTabId}) => notifier.movePreviewTabToStore(
                    payload.previewTab!,
                    fromKey: payload.previewStoreKey ?? payload.sessionId ?? '_default',
                    toKey: storeKey ?? '_default',
                    sourceSlot: payload.sourceSlot,
                    insertBeforeTabId: insertBeforeTabId,
                  ),
                  onOpenTabInNewWindow: (tab) => unawaited(notifier.openPreviewTabInNewWindow(
                    tab,
                    sessionId: targetSid,
                    previewStoreKey: storeKey,
                    sourceSlot: widget.splitSlot,
                  )),
                  onSplitTabRight: (widget.splitSlot == null || wb.split.activeColumns.length < 3 || tabs.length > 1)
                      ? (tab) => unawaited(notifier.splitPreviewTab(
                            tab,
                            right: true,
                            sessionId: targetSid,
                            previewStoreKey: storeKey,
                            sourceSlot: widget.splitSlot,
                          ))
                      : null,
                  onSplitTabDown: (widget.splitSlot == null || wb.split.activeRows(widget.splitSlot!.col).length < 2)
                      ? (tab) => unawaited(notifier.splitPreviewTab(
                            tab,
                            right: false,
                            sessionId: targetSid,
                            previewStoreKey: storeKey,
                            sourceSlot: widget.splitSlot,
                          ))
                      : null,
                  onCloseOtherTabs: (keepId) => notifier.closeOtherPreviewTabs(keepId, sessionId: storeKey),
                  onCloseTabsToRight: (tabId) => notifier.closePreviewTabsToRight(tabId, sessionId: storeKey),
                  onCopyTabPath: (path) {
                    Clipboard.setData(ClipboardData(text: path));
                    notifier.showToast(lang == 'en' ? 'Copied path' : '已复制文件路径');
                  },
                  onRevealTabPath: (path) => unawaited(ziRevealPreviewInFolder(ref, path)),
                  onMenuOpenChanged: (open) {
                    if (_menuOpen != open) setState(() => _menuOpen = open);
                  },
                  onDropPayload: (payload) => unawaited(
                    notifier.dropToSplitSlot(widget.splitSlot ?? SplitSlot.tr, payload),
                  ),
                  trailingActions: [
                    if (canSwitchChat) ...[
                      const SizedBox(width: 4),
                      ZiIconLabelChip(
                        icon: 'chat',
                        label: lang == 'en' ? 'Chat' : '对话',
                        palette: p,
                        onTap: () => notifier.toggleRightSlotMode(widget.splitSlot!),
                      ),
                    ],
                    const SizedBox(width: 4),
                    ZiIconButton(
                      icon: pr.expanded ? 'collapse' : 'expand',
                      palette: p,
                      iconSize: 13.5,
                      radius: 7,
                      animateSwitch: true,
                      tooltip: pr.expanded ? (lang == 'en' ? 'Restore width' : '还原宽度') : ZiStrings.tr(lang, 'preview.expand'),
                      tooltipBelow: true,
                      tooltipAlignEnd: true,
                      onTap: () => notifier.updatePreview((x) => x.copyWith(expanded: !x.expanded), sessionId: storeKey),
                    ),
                    const SizedBox(width: 2),
                    ZiIconButton(
                      icon: 'close',
                      palette: p,
                      iconSize: 13.5,
                      radius: 7,
                      animateSwitch: true,
                      tooltip: lang == 'en' ? 'Close current preview tab' : '关闭当前预览标签',
                      tooltipBelow: true,
                      tooltipAlignEnd: true,
                      onTap: () {
                        if (tabs.isEmpty) return;
                        final active = tabs[activeIdx.clamp(0, tabs.length - 1)];
                        notifier.closePreviewTab(active.id, sessionId: storeKey, splitSlot: widget.splitSlot);
                      },
                    ),
                  ],
                ),
                Container(height: 0.7, margin: const EdgeInsets.symmetric(horizontal: 14), color: p.seamSoft),
              ],
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildBody(
    WorkbenchState wb,
    String? targetSid,
    String? storeKey,
    PreviewState deck,
    List<PreviewTabState> tabs,
    int activeIdx,
    ZiDesignPalette p,
    String lang,
  ) {
    final s = targetSid != null ? wb.sessions[targetSid] : wb.activeSession;
    return Padding(
      key: _bodyKey,
      padding: EdgeInsets.only(top: widget.showInternalTabBar ? 39 : 0),
      child: IndexedStack(
        index: activeIdx.clamp(0, tabs.length - 1),
        children: [
          for (var i = 0; i < tabs.length; i++)
            KeyedSubtree(
              key: ValueKey('${storeKey ?? ''}-${tabs[i].id}-${tabs[i].tab.name}'),
              child: _buildTabContent(
                s,
                targetSid,
                deck.forTab(tabs[i]),
                p,
                lang,
                active: i == activeIdx.clamp(0, tabs.length - 1),
              ),
            ),
        ],
      ),
    );
  }

  Widget _buildTabContent(
    SessionStateView? s,
    String? targetSid,
    PreviewState pr,
    ZiDesignPalette p,
    String lang, {
    required bool active,
  }) =>
      switch (pr.tab) {
        PreviewTabKind.terminal => ZiInteractiveTerminalView(session: s, preview: pr, palette: p, sessionId: targetSid),
        PreviewTabKind.image => ZiImagePreviewView(
            preview: pr,
            palette: p,
            sessionId: targetSid,
          ),
        PreviewTabKind.office => ZiDocumentPreviewView(preview: pr, palette: p, sessionId: targetSid),
        PreviewTabKind.browser => ZiWebPreviewView(preview: pr, palette: p, occluded: _menuOpen || !active, sessionId: targetSid),
        PreviewTabKind.group => ZiGroupTasksDrawer(palette: p, prefs: widget.prefs),
        PreviewTabKind.agent => ZiAgentChatView(
            session: s,
            focusedAgentId: pr.focusedAgentId,
            palette: p,
            prefs: widget.prefs,
            // 每个子代理独立标签页:切换芯片打开/聚焦该子代理自己的标签,而非在同一标签内换人。
            onSelectAgent: (sub) => ref.read(workbenchProvider.notifier).openAgentPreview(sub.agentId, title: sub.name, sessionId: targetSid),
          ),
        PreviewTabKind.text => ZiCodeEditorPreview(preview: pr, palette: p, sessionId: targetSid),
      };
}
