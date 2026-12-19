import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../main.dart';
import '../platform/window_bridge.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'bots_settings_view.dart';
import 'caption_bar.dart';
import 'group_create_modal.dart';
import 'project_create_modal.dart';
import 'settings_overlay.dart';
import 'sidebar.dart';
import 'split_workspace.dart';
import 'zi_controls.dart';

/// 1:1 Open Design Rev 28 无边框桌面主壳：
/// - 纯 Skia 低内存极光桌面背景（忙碌时 20 FPS 呼吸，空闲时 0 FPS）
/// - 全局快捷键（Ctrl+N/W/B/Shift+P/Comma/+-/0）与 Ctrl+滚轮字体缩放
/// - 拖拽文件/图片到窗口自动附加至当前会话
/// - 侧边栏与预览区均可平滑拖拽调整宽度
class ZiWorkbenchShell extends ConsumerStatefulWidget {
  const ZiWorkbenchShell({super.key});

  @override
  ConsumerState<ZiWorkbenchShell> createState() => _ZiWorkbenchShellState();
}

class _ZiWorkbenchShellState extends ConsumerState<ZiWorkbenchShell> {
  final GlobalKey _shellKey = GlobalKey();
  final GlobalKey _convPaneKey = GlobalKey();
  final GlobalKey<ZiCaptionBarState> _captionBarKey = GlobalKey<ZiCaptionBarState>();
  final GlobalKey<ZiSplitWorkspaceState> _splitWorkspaceKey = GlobalKey<ZiSplitWorkspaceState>();
  final Map<SplitSlot, GlobalKey> _shellSlotTabBarKeys = {
    for (final s in SplitSlot.values) s: GlobalKey(),
  };
  
  final Map<SplitSlot, GlobalKey> _shellSlotActiveTabKeys = {
    for (final s in SplitSlot.values) s: GlobalKey(),
  };
  final Map<String, GlobalKey> _tabKeys = {};
  double? _bridgeLeft;
  double? _bridgeRight;
  bool _measureScheduled = false;
  String _lastBridgeSig = '';
  StreamSubscription<CrossTabHoverEvent>? _crossHoverSub;
  StreamSubscription<void>? _crossLeaveSub;
  StreamSubscription<CrossTabDropEvent>? _crossDropSub;

  @override
  void initState() {
    super.initState();
    _crossHoverSub = ZiWindowBridge.onCrossTabHover.listen(_handleCrossHover);
    _crossLeaveSub = ZiWindowBridge.onCrossTabLeave.listen((_) => _clearCrossHover());
    _crossDropSub = ZiWindowBridge.onCrossTabDrop.listen(_handleCrossDrop);
    HardwareKeyboard.instance.addHandler(_handleGlobalKey);
  }

  @override
  void dispose() {
    unawaited(_crossHoverSub?.cancel());
    unawaited(_crossLeaveSub?.cancel());
    unawaited(_crossDropSub?.cancel());
    HardwareKeyboard.instance.removeHandler(_handleGlobalKey);
    super.dispose();
  }

  void _clearCrossHover() {
    _captionBarKey.currentState?.clearCrossHover();
    _splitWorkspaceKey.currentState?.clearCrossHover();
  }

  void _handleCrossHover(CrossTabHoverEvent ev) {
    if (!mounted) return;
    final pos = Offset(ev.x, ev.y);
    final handledByCaption = _captionBarKey.currentState?.updateCrossHover(pos, ev.payload) ?? false;
    if (handledByCaption) {
      _splitWorkspaceKey.currentState?.clearCrossHover();
    } else {
      _captionBarKey.currentState?.clearCrossHover();
      _splitWorkspaceKey.currentState?.updateCrossHover(pos, ev.payload);
    }
  }

  Future<void> _handleCrossDrop(CrossTabDropEvent ev) async {
    if (!mounted) {
      await ZiWindowBridge.ackCrossWindowDrop(targetHwnd: ev.sourceHwnd, dragId: ev.dragId, ok: false);
      return;
    }
    _clearCrossHover();
    final notifier = ref.read(workbenchProvider.notifier);
    final pos = Offset(ev.x, ev.y);
    final captionIdx = _captionBarKey.currentState?.resolveCrossDrop(pos, ev.payload);
    var ok = false;
    if (captionIdx != null) {
      ok = await notifier.acceptCrossWindowTabDrop(ev.payload, captionInsertIndex: captionIdx);
    } else {
      final splitTarget = _splitWorkspaceKey.currentState?.resolveCrossDrop(pos, ev.payload);
      if (splitTarget != null) {
        ok = await notifier.acceptCrossWindowTabDrop(
          ev.payload,
          targetSlot: splitTarget.slot,
          insertRightCol: splitTarget.insertRightCol,
          insertTopRow: splitTarget.insertTopRow,
          insertColumnIndex: splitTarget.insertColumnIndex,
          slotInsertAt: splitTarget.insertAtIndex,
          targetPreviewStoreKey: splitTarget.previewStoreKey,
        );
      } else {
        ok = await notifier.acceptCrossWindowTabDrop(ev.payload);
      }
    }
    await ZiWindowBridge.ackCrossWindowDrop(
      targetHwnd: ev.sourceHwnd,
      dragId: ev.dragId,
      ok: ok,
    );
  }

  GlobalKey _tabKeyFor(String sid) => _tabKeys.putIfAbsent(sid, GlobalKey.new);

  void _scheduleBridgeMeasure({bool force = false}) {
    if (_measureScheduled) return;
    _measureScheduled = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _measureScheduled = false;
      if (!mounted) return;
      final wb = ref.read(workbenchProvider);
      if (wb.settingsOpen ||
          (wb.preview.visible && wb.preview.expanded) ||
          wb.activeSessionId == null ||
          wb.activeGroupId != null ||
          wb.split.hasAnyExtra) {
        if (_bridgeLeft != null || _bridgeRight != null) {
          setState(() { _bridgeLeft = null; _bridgeRight = null; });
        }
        return;
      }
      final tabCtx = _tabKeys[wb.activeSessionId]?.currentContext;
      final convCtx = _convPaneKey.currentContext;
      final shellCtx = _shellKey.currentContext;
      final tabRo = tabCtx?.findRenderObject();
      final convRo = convCtx?.findRenderObject();
      final shellRo = shellCtx?.findRenderObject();
      if (tabRo is! RenderBox || convRo is! RenderBox || !tabRo.hasSize || !convRo.hasSize) return;
      final tabTopLeft = tabRo.localToGlobal(Offset.zero, ancestor: shellRo);
      final convTopLeft = convRo.localToGlobal(Offset.zero, ancestor: shellRo);
      final nextLeft = (tabTopLeft.dx - convTopLeft.dx).clamp(0.0, convRo.size.width);
      final nextRight = (nextLeft + tabRo.size.width).clamp(0.0, convRo.size.width);
      if (nextRight <= nextLeft + 6) return;
      if (force ||
          (nextLeft - (_bridgeLeft ?? -999)).abs() > 0.8 ||
          (nextRight - (_bridgeRight ?? -999)).abs() > 0.8) {
        setState(() { _bridgeLeft = nextLeft; _bridgeRight = nextRight; });
      }
    });
  }

  void _adjustZoom(double delta) => ZiZoomDispatcher.applyZoom(ref, delta: delta);

  void _resetZoom() => ZiZoomDispatcher.applyZoom(ref, reset: true);

  /// 全局 Esc 兜底：焦点在预览/终端/编辑区等会吞掉 Esc 的子树里时，焦点链上的
  /// CallbackShortcuts 与输入框 onKeyEvent 都收不到，这里在键盘分发前直接停止。
  /// 与弹窗/设置页打开时不误停的既有语义一致；未命中忙碌会话时放行给子控件自身。
  bool _handleGlobalKey(KeyEvent event) {
    if (event is! KeyDownEvent || event.logicalKey != LogicalKeyboardKey.escape) return false;
    final wb = ref.read(workbenchProvider);
    if (wb.botModalOpen || wb.groupModalOpen || wb.projectModalOpen || wb.settingsOpen) return false;
    final focused = wb.split.hasAnyExtra ? wb.paneContentFor(wb.split.focused) : null;
    if (focused?.kind == SplitPaneKind.group) return false;
    bool isBusy(String? id) => id != null && (wb.sessions[id]?.busy ?? false);
    var sid = focused?.sessionId ?? wb.activeSessionId;
    if (!isBusy(sid)) {
      final alt = wb.activeSessionId;
      if (isBusy(alt) && wb.activeGroupId == null) {
        sid = alt;
      } else {
        return false;
      }
    }
    if (sid == null) return false;
    unawaited(ref.read(workbenchProvider.notifier).cancelActiveTurn(sessionId: sid));
    return true;
  }

  static bool _isPaneBusy(WorkbenchState s, SplitPaneContent? c) {
    if (c == null) return false;
    return switch (c.kind) {
      SplitPaneKind.session => c.sessionId != null && (s.sessions[c.sessionId]?.busy ?? false),
      SplitPaneKind.agent => c.sessionId != null &&
          (s.sessions[c.sessionId]?.subagents.any((a) => a.agentId == c.agentId && a.busy) ?? false),
      SplitPaneKind.group => c.groupId != null &&
          (s.groupViews[c.groupId]?.activeMembers.any((m) => m.running) ?? false),
      SplitPaneKind.preview => false,
    };
  }

  static bool _hasVisibleBusyPane(WorkbenchState s) {
    if (s.settingsOpen) return false;
    if (s.split.hasAnyExtra) {
      for (final slot in SplitSlot.values) {
        if (_isPaneBusy(s, s.paneContentFor(slot))) return true;
      }
      return false;
    }
    if (s.activeGroupId != null) {
      return s.groupViews[s.activeGroupId]?.activeMembers.any((m) => m.running) ?? false;
    }
    return s.activeSession?.busy ?? false;
  }

  @override
  Widget build(BuildContext context) {
    final prefs = ref.watch(themePrefsProvider);
    final palette = prefs.resolvePalette();
    final notifier = ref.read(workbenchProvider.notifier);
    final anyBusy = ref.watch(workbenchProvider.select(_hasVisibleBusyPane));
    final sidebarVisible = ref.watch(workbenchProvider.select((s) => s.sidebarVisible));
    final sidebarWidth = ref.watch(workbenchProvider.select((s) => s.sidebarWidth));
    final settingsOpen = ref.watch(workbenchProvider.select((s) => s.settingsOpen));
    final activeSessionId = ref.watch(workbenchProvider.select((s) => s.activeSessionId));
    final activeGroupId = ref.watch(workbenchProvider.select((s) => s.activeGroupId));
    final botModalOpen = ref.watch(workbenchProvider.select((s) => s.botModalOpen));
    final groupModalOpen = ref.watch(workbenchProvider.select((s) => s.groupModalOpen));
    final projectModalOpen = ref.watch(workbenchProvider.select((s) => s.projectModalOpen));
    final prLayout = ref.watch(workbenchProvider.select(
      (s) => (visible: s.preview.visible, expanded: s.preview.expanded, fraction: s.preview.fraction),
    ));
    final splitHasAnyExtra = ref.watch(workbenchProvider.select((s) => s.split.hasAnyExtra));
    final toastMessage = ref.watch(workbenchProvider.select((s) => s.toastMessage));
    final toastIsError = ref.watch(workbenchProvider.select((s) => s.toastIsError));
    final tabsSig = ref.watch(workbenchProvider.select(
      (s) => [for (final id in s.openTabs) '$id:${s.displayTitleFor(id, prefs.language)}'].join(','),
    ));
    final openTabs = ref.read(workbenchProvider).openTabs;
    _tabKeys.removeWhere((k, _) => !openTabs.contains(k));
    final bridgeSig =
        '$settingsOpen|$activeGroupId|$sidebarVisible|${sidebarWidth.round()}|${prLayout.visible}|${prLayout.expanded}|${(prLayout.fraction * 100).round()}|$activeSessionId|${(prefs.fontScale * 100).round()}|$splitHasAnyExtra|$tabsSig';
    if (bridgeSig != _lastBridgeSig) {
      _lastBridgeSig = bridgeSig;
      _scheduleBridgeMeasure();
    }

    return CallbackShortcuts(
      bindings: {
        const SingleActivator(LogicalKeyboardKey.keyN, control: true): () => notifier.newSession(),
        const SingleActivator(LogicalKeyboardKey.keyN, control: true, shift: true): () => notifier.openNewBlankWindow(),
        const SingleActivator(LogicalKeyboardKey.keyW, control: true): () => notifier.closeActiveTab(),
        const SingleActivator(LogicalKeyboardKey.keyB, control: true): notifier.toggleSidebar,
        const SingleActivator(LogicalKeyboardKey.keyB, control: true, shift: true): () {
          final nowWb = ref.read(workbenchProvider);
          final focused = nowWb.split.hasAnyExtra ? nowWb.paneContentFor(nowWb.split.focused) : null;
          final sid = focused?.kind == SplitPaneKind.session
              ? focused?.sessionId
              : (focused?.kind == SplitPaneKind.group || nowWb.activeGroupId != null ? null : nowWb.activeSessionId);
          if (sid != null) unawaited(notifier.forkSession(sid));
        },
        const SingleActivator(LogicalKeyboardKey.keyP, control: true, shift: true): () {
          final nowWb = ref.read(workbenchProvider);
          if (nowWb.split.tr != null && nowWb.split.br == null) {
            notifier.toggleRightSlotMode(SplitSlot.tr);
          } else {
            notifier.updatePreview((p) => p.copyWith(visible: !p.visible));
          }
        },
        const SingleActivator(LogicalKeyboardKey.comma, control: true): () => notifier.toggleSettings(),
        const SingleActivator(LogicalKeyboardKey.equal, control: true): () => _adjustZoom(0.05),
        const SingleActivator(LogicalKeyboardKey.numpadAdd, control: true): () => _adjustZoom(0.05),
        const SingleActivator(LogicalKeyboardKey.minus, control: true): () => _adjustZoom(-0.05),
        const SingleActivator(LogicalKeyboardKey.numpadSubtract, control: true): () => _adjustZoom(-0.05),
        const SingleActivator(LogicalKeyboardKey.digit0, control: true): _resetZoom,
        const SingleActivator(LogicalKeyboardKey.numpad0, control: true): _resetZoom,
        // Esc 停止当前运行：弹窗/设置页打开时不误停（留给它们自身关闭语义）；
        // 分屏时停焦点窗格所属会话，其会话未忙时回退全局活动会话；群聊窗格不误停。
        const SingleActivator(LogicalKeyboardKey.escape): () {
          if (botModalOpen || groupModalOpen || projectModalOpen || settingsOpen) return;
          final nowWb = ref.read(workbenchProvider);
          final focused = nowWb.split.hasAnyExtra ? nowWb.paneContentFor(nowWb.split.focused) : null;
          if (focused?.kind == SplitPaneKind.group) return;
          var sid = focused?.sessionId ?? nowWb.activeSessionId;
          bool isBusy(String? id) => id != null && (nowWb.sessions[id]?.busy ?? false);
          if (!isBusy(sid)) {
            final alt = nowWb.activeSessionId;
            if (isBusy(alt) && nowWb.activeGroupId == null) {
              sid = alt;
            } else {
              return;
            }
          }
          if (sid != null) unawaited(notifier.cancelActiveTurn(sessionId: sid));
        },
      },
      child: Focus(
        autofocus: true,
        child: Listener(
        onPointerSignal: (event) => ZiZoomDispatcher.handlePointerSignal(event, ref),
          child: Builder(
            builder: (context) {
              // 根层忌用 LayoutBuilder：侧栏 AnimatedSize 动画期间指针命中测试会先于布局触达未布局子树（_RenderLayoutBuilder.hitTestChildren 报错洪泛→日志I/O阻塞主isolate→动画冻在半透明帧呈现灰雾）。改用 MediaQuery 宽度等价判定。
              final shellWidth = MediaQuery.sizeOf(context).width;
              final narrowShell = shellWidth < 740;
              final maxSidebarW = narrowShell
                  ? math.max(176.0, shellWidth * 0.34)
                  : 336.0;
              final showSidebar = sidebarVisible && !(narrowShell && prLayout.visible && !settingsOpen);
              final effectiveSidebarW = showSidebar ? sidebarWidth.clamp(176.0, maxSidebarW) : 0.0;
              return ZiAuroraBackdrop(
                key: _shellKey,
                palette: palette,
                frostBlur: prefs.frostBlur,
                frostSaturation: prefs.frostSaturation,
                frostOpacity: prefs.frostOpacity,
                desktopBackdropOpacity: prefs.desktopBackdropOpacity,
                chromeSidebarWidth: effectiveSidebarW,
                chromeTopHeight: 32.0,
                active: anyBusy,
                child: Stack(
              children: [
                // 1:1 workbench.css .app: full-bleed 100vw x 100vh square edge-to-edge layout over 5-orb aurora + 96x96 grain
                Row(
                  children: [
                    AnimatedSize(
                      duration: const Duration(milliseconds: 220),
                      curve: ZiMotion.drawer,
                      alignment: Alignment.centerLeft,
                      child: showSidebar
                          ? Row(
                              mainAxisSize: MainAxisSize.min,
                              children: [
                                RepaintBoundary(
                                  child: ZiSidebar(palette: palette, prefs: prefs, maxWidth: maxSidebarW),
                                ),
                                ZiSplitResizeDivider(
                                  onDragStart: () => ref.read(workbenchProvider).sidebarWidth,
                                  onDragAbsolute: (startW, totalDx) {
                                    notifier.setSidebarWidth(startW + totalDx);
                                    _scheduleBridgeMeasure(force: true);
                                  },
                                  onDrag: (dx) {
                                    notifier.setSidebarWidth(ref.read(workbenchProvider).sidebarWidth + dx);
                                    _scheduleBridgeMeasure(force: true);
                                  },
                                  palette: palette,
                                ),
                              ],
                            )
                          : const SizedBox.shrink(),
                    ),
                    Expanded(
                      child: ZiSplitPaneDragScope(
                        onPointerDown: (slot, pos) => _splitWorkspaceKey.currentState?.paneDragPointerDown(slot, pos),
                        onDragStarted: (slot) => _splitWorkspaceKey.currentState?.paneDragStarted(slot),
                        onDragEnded: (slot) => _splitWorkspaceKey.currentState?.paneDragEnded(slot),
                        buildFeedback: (slot, title, pal) => _splitWorkspaceKey.currentState?.paneDragFeedback(slot, title, pal) ?? const SizedBox.shrink(),
                        child: Column(
                        children: [
                          RepaintBoundary(
                            child: ZiCaptionBar(
                              key: _captionBarKey,
                              palette: palette,
                              prefs: prefs,
                              tabKeyFor: _tabKeyFor,
                              sidebarShown: showSidebar,
                              slotTabBarKeys: _shellSlotTabBarKeys,
                              slotActiveTabKeys: _shellSlotActiveTabKeys,
                              onToggleSidebar: () {
                                if (narrowShell && prLayout.visible && !settingsOpen && sidebarVisible) {
                                  notifier.updatePreview((x) => x.copyWith(visible: false, expanded: false));
                                } else {
                                  notifier.toggleSidebar();
                                }
                              },
                            ),
                          ),
                          Expanded(
                            child: RepaintBoundary(
                              child: ZiCrossfadeEntrance(
                                key: ValueKey('shell-pane-$settingsOpen'),
                                offsetY: settingsOpen ? 6 : 0,
                                duration: const Duration(milliseconds: 175),
                                child: settingsOpen
                                    ? Padding(
                                        padding: EdgeInsets.fromLTRB(showSidebar ? 0 : 4, 0, 0, 0),
                                        child: ZiGlassPanel.fromPrefs(
                                          palette: palette,
                                          prefs: prefs,
                                          layer: ZiGlassLayer.pane,
                                          borderRadius: BorderRadius.only(topLeft: showSidebar ? Radius.zero : const Radius.circular(ZiDesignMetrics.paneRadius)),
                                          child: ZiSettingsView(palette: palette, prefs: prefs),
                                        ),
                                      )
                                    : ZiSplitWorkspace(
                                        key: _splitWorkspaceKey,
                                        sidebarVisible: showSidebar,
                                        previewLayout: prLayout,
                                        inGroupChat: activeGroupId != null,
                                        palette: palette,
                                        prefs: prefs,
                                        convPaneKey: _convPaneKey,
                                        slotTabBarKeys: _shellSlotTabBarKeys,
                                        slotActiveTabKeys: _shellSlotActiveTabKeys,
                                        bridgeLeft: _bridgeLeft,
                                        bridgeRight: _bridgeRight,
                                        onBridgeNeedsMeasure: _scheduleBridgeMeasure,
                                      ),
                              ),
                            ),
                          ),
                        ],
                      ),
                      ),
                    ),
                  ],
                ),
                Positioned.fill(
                  child: IgnorePointer(
                    ignoring: !botModalOpen && !groupModalOpen && !projectModalOpen,
                    child: AnimatedSwitcher(
                      duration: const Duration(milliseconds: 190),
                      reverseDuration: const Duration(milliseconds: 145),
                      switchInCurve: ZiMotion.out,
                      switchOutCurve: Curves.easeIn,
                      transitionBuilder: (child, anim) => FadeTransition(opacity: anim, child: child),
                      child: botModalOpen
                          ? ZiBotCreateModal(key: const ValueKey('modal-bot'), palette: palette, prefs: prefs)
                          : (groupModalOpen
                              ? ZiGroupCreateModal(key: const ValueKey('modal-group'), palette: palette, prefs: prefs)
                              : (projectModalOpen
                                  ? ZiProjectCreateModal(key: const ValueKey('modal-project'), palette: palette, prefs: prefs)
                                  : const SizedBox.shrink(key: ValueKey('modal-none')))),
                    ),
                  ),
                ),
                if (toastMessage != null)
                  Positioned(
                    bottom: 24,
                    left: 0,
                    right: 0,
                    child: IgnorePointer(
                      child: Center(
                        child: ZiCrossfadeEntrance(
                          key: ValueKey('$toastIsError:$toastMessage'),
                          offsetY: 10,
                          duration: const Duration(milliseconds: 220),
                          child: ZiGlassPanel.fromPrefs(
                            palette: palette,
                            prefs: prefs,
                            layer: ZiGlassLayer.popover,
                            radius: 999,
                            elevated: true,
                            focusRingColor: toastIsError ? palette.danger.withValues(alpha: 0.65) : null,
                            padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 8),
                            child: Container(
                              decoration: toastIsError
                                  ? BoxDecoration(
                                      color: palette.danger.withValues(alpha: palette.isDark ? 0.14 : 0.08),
                                      borderRadius: BorderRadius.circular(999),
                                    )
                                  : null,
                              padding: toastIsError ? const EdgeInsets.symmetric(horizontal: 6, vertical: 2) : EdgeInsets.zero,
                              child: Row(
                                mainAxisSize: MainAxisSize.min,
                                children: [
                                  if (toastIsError) ...[
                                    ZiIcon('alert', size: 14, color: palette.danger),
                                    const SizedBox(width: 7),
                                  ],
                                  Flexible(
                                    child: Text(
                                      toastMessage,
                                      maxLines: 3,
                                      overflow: TextOverflow.ellipsis,
                                      style: TextStyle(
                                        fontSize: 12.6,
                                        fontWeight: FontWeight.w600,
                                        color: toastIsError ? palette.danger : palette.ink,
                                      ),
                                    ),
                                  ),
                                ],
                              ),
                            ),
                          ),
                        ),
                      ),
                    ),
                  ),
              ],
            ),
              );
            },
          ),
      ),
      ),
    );
  }
}
