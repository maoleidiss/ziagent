import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart';

import '../state/mobile_state.dart';
import '../theme/mobile_theme.dart';
import 'mobile_chat_shared.dart';
import 'mobile_glass_motion.dart';
import 'mobile_icon.dart';
import 'qr_pair_sheet.dart';
import 'view_bot.dart';

/// 第 1 页：会话（1:1 复刻 Open Design 液态琉璃顶栏、悬浮迷雾输入栏、模型与思考强度调节与桌面端实时同步）。
class ZiViewSessions extends ConsumerStatefulWidget {
  const ZiViewSessions({super.key, required this.responsive});

  final ZiMobileResponsive responsive;

  @override
  ConsumerState<ZiViewSessions> createState() => _ZiViewSessionsState();
}

class _ZiViewSessionsState extends ConsumerState<ZiViewSessions>
    with ZiMobileChatPageMixin {
  final TextEditingController _qrCtrl = TextEditingController();
  final FocusNode _qrFocus = FocusNode();

  bool _metaExpanded = false;
  bool _qrPasteOpen = false;
  bool _cameraPermissionBlocked = false;

  @override
  MobileTab get chatPageTab => MobileTab.sessions;

  @override
  bool handleBackAfterChatMenus() {
    if (_qrPasteOpen) {
      FocusManager.instance.primaryFocus?.unfocus();
      setState(() => _qrPasteOpen = false);
      return true;
    }
    return false;
  }

  @override
  void dispose() {
    _qrCtrl.dispose();
    _qrFocus.dispose();
    super.dispose();
  }

  Future<void> _send() async {
    final sid = ref.read(mobileProvider).activeSessionId;
    if (sid == null) return;
    await sendChatPromptLossless(
      send: (txt, atts) =>
          ref.read(mobileProvider.notifier).sendSessionPrompt(sid, txt, attachments: atts),
      stillValidOnFailure: () {
        final cur = ref.read(mobileProvider).activeSessionId;
        return cur == sid || (MobileAppState.isLocalDraftId(sid) && cur != null);
      },
    );
  }

  @override
  Widget build(BuildContext context) {
    // 仅订阅页框轻量元数据（不再整页订阅 activeSession，流式增量由 ZiMobileSessionThread 局部刷新）
    ref.watch(
      mobileProvider.select(
        (s) => (
          s.drawerOpen,
          s.auraIntensity,
          s.sendOnEnter,
          s.asyncMode,
          s.selectedEffort,
          s.thoughtDefaultExpanded,
          s.modelAdmin,
          s.isPaired,
          s.pairingBusy,
          s.uploadProgress,
          s.draftRestoreEvent,
          s.commandDataEvent,
          s.catalog.workspace,
          s.activeSessionId,
          s.activeSession != null,
          s.activeSession?.sessionTitle,
          s.activeSession?.busy ?? false,
          s.activeSession?.model,
          s.activeSession?.modelReference,
          s.activeSession?.effort,
          s.activeSession?.modes,
          s.activeSession?.explorePhase,
          s.activeSession?.contextTokens,
          s.activeSession?.contextLimit,
          s.activeSession?.todo != null || s.activeSession?.pendingQuestion != null || (s.activeSession?.activeJobs.isNotEmpty ?? false) || (s.activeSession?.goal?.isActive ?? false),
          s.creatingSession, s.sessionFailure,
          s.sessionMigratedEvent,
          s.activeSessionId != null &&
              s.loadingSessionIds.contains(s.activeSessionId),
          s.botChatOpen,
        ),
      ),
    );
    final st = ref.read(mobileProvider);
    final notifier = ref.read(mobileProvider.notifier);
    final p = st.palette;
    final uiPal = p.toUiPalette();
    final r = widget.responsive;
    final sess = st.activeSession;
    syncDraftSessionKey(sess?.sessionId, migrated: st.sessionMigratedEvent);
    final hasDockExtra = sess != null &&
        (sess.activeJobs.isNotEmpty ||
            sess.dockSubagents().isNotEmpty ||
            (sess.todo?.flatSteps.isNotEmpty ?? false) ||
            (sess.goal?.isActive ?? false) ||
            sess.pendingQuestion != null);
    final hasModesBar = sess != null &&
        (sess.modes.any((m) => m == 'Plan' || m == 'Explore') ||
            (st.uploadProgress?.isNotEmpty ?? false));
    final isSessionLoading = (st.creatingSession && sess == null) ||
        (st.activeSessionId != null &&
            !MobileAppState.isLocalDraftId(st.activeSessionId) &&
            st.loadingSessionIds.contains(st.activeSessionId));
    final padTop = MediaQuery.paddingOf(context).top;
    final padBot = MediaQuery.paddingOf(context).bottom;
    final kb = st.drawerOpen ? 0.0 : MediaQuery.viewInsetsOf(context).bottom;
    final sheetBottomBase = padBot > 0 ? padBot + 6.0 : 12.0;
    final bottomSafe = kb > 0 ? kb + 8.0 : sheetBottomBase;
    final threadBottomPad = bottomSafe + 82 + (hasDockExtra ? 42 : 0) + (hasModesBar ? 30 : 0) + (pendingAttachments.isNotEmpty ? 64 : 0);

    return Stack(
      children: [
        // 1. 全屏对话滚动流（流式增量局部刷新，零整页重建）
        Positioned.fill(
          child: !st.isPaired
              ? _buildUnpairedEmpty(st, p, notifier, bottomSafe)
              : (sess == null
                  ? Center(
                      child: isSessionLoading
                          ? Column(
                              mainAxisSize: MainAxisSize.min,
                              children: [
                                _ZiSessionBusySpinner(
                                    color: p.brand, size: 22),
                                const SizedBox(height: 10),
                                Text(
                                  st.creatingSession ? '正在创建新会话…' : '正在载入会话…',
                                  style: TextStyle(
                                      fontSize: 13.5, color: p.fgMuted),
                                ),
                              ],
                            )
                          : st.activeSessionId != null && st.sessionFailure.isNotEmpty
                              ? ZiSpringTap(
                                  onTap: () => unawaited(notifier.selectSession(st.activeSessionId!)),
                                  child: Padding(padding: const EdgeInsets.all(24), child: Text(
                                    '${st.sessionFailure}\n\n点此重新加载', textAlign: TextAlign.center,
                                    style: TextStyle(fontSize: 14, color: p.fgSecondary),
                                  )),
                                )
                              : Text('打开左上角菜单选择或新建会话', style: TextStyle(fontSize: 14, color: p.fgMuted)),
                    )
                  : ziWrapDismissKeyboardArea(
                      kb,
                      ZiMobileSessionThread(
                        sessionSelector: (s) => s.activeSession,
                        scrollController: chatScrollCtrl,
                        responsive: r,
                        padding: EdgeInsets.fromLTRB(
                          r.pagePaddingH,
                          padTop + 68,
                          r.pagePaddingH,
                          threadBottomPad,
                        ),
                        msgKeyPrefix: 'ses',
                        headerWidgets: [_buildSessionMetaHeader(st, p)],
                        onOpenDiff: (d) => setState(() => inspectingDiff = d),
                        onOpenArtifact: (art, label) => setState(
                          () => inspectingArtifact = (ref: art, label: label),
                        ),
                        onOpenAgent: (sub) => setState(() => inspectingSubagent = sub),
                        onOpenImage: (img) => setState(() => inspectingImage = img),
                      ),
                    )),
        ),
        // 2. 顶部渐隐遮罩 + Liquid Glass 菜单键 / 居中标题 / 新建按钮（44×44 与右浮窗 navDock 等高齐平）
        Positioned(
          top: 0,
          left: 0,
          right: 0,
          child: Container(
            padding: EdgeInsets.fromLTRB(14, padTop + 8, 14, 12),
            decoration: BoxDecoration(
              gradient: LinearGradient(
                begin: Alignment.topCenter,
                end: Alignment.bottomCenter,
                stops: const [0.0, 0.64, 1.0],
                colors: [p.bg, p.bgFade92, p.bg.withValues(alpha: 0.0)],
              ),
            ),
            child: SizedBox(
              height: 44,
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.center,
                children: [
                  ZiSpringTap(
                    onTap: () {
                      FocusManager.instance.primaryFocus?.unfocus();
                      notifier.setDrawerOpen(true);
                    },
                    auraIntensity: st.auraIntensity,
                    child: ZiLiquidGlass(
                      palette: p,
                      borderRadius: BorderRadius.circular(999),
                      scope: GlassScope.chip,
                      child: SizedBox(
                        width: 44,
                        height: 44,
                        child: Center(
                          child: ZiMobileIcon('menu', size: 18, color: p.fg),
                        ),
                      ),
                    ),
                  ),
                  const SizedBox(width: 8),
                  Expanded(
                    child: Center(
                      child: Consumer(
                        builder: (_, tRef, _) {
                          final tel = tRef.watch(mobileProvider.select((s) => s.telemetry));
                          final isDraft = MobileAppState.isLocalDraftId(sess?.sessionId);
                          final badge = !st.isPaired
                              ? null
                              : (!tel.isConnected
                                  ? (tel.state == 'reconnecting' ? '重连中…' : '离线草稿')
                                  : (isDraft ? '本地草稿' : null));
                          final titleText = sess?.sessionTitle.isNotEmpty == true
                              ? sess!.sessionTitle
                              : (st.isPaired ? 'ZiAgent 会话' : '未连接工作站');
                          return Column(
                            mainAxisSize: MainAxisSize.min,
                            children: [
                              Text(
                                titleText,
                                textAlign: TextAlign.center,
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                                style: TextStyle(fontSize: 15.2, fontWeight: FontWeight.w700, color: p.fg),
                              ),
                              if (badge != null)
                                Text(
                                  badge,
                                  maxLines: 1,
                                  style: TextStyle(
                                    fontSize: 10.2,
                                    fontWeight: FontWeight.w600,
                                    color: !tel.isConnected ? const Color(0xFFF59E0B) : p.fgMuted,
                                  ),
                                ),
                            ],
                          );
                        },
                      ),
                    ),
                  ),
                  const SizedBox(width: 8),
                  // 右侧新建会话钮已删（抽屉里可新建对话）：保留等宽占位让标题真正居中。
                  const SizedBox(width: 44, height: 44),
                ],
              ),
            ),
          ),
        ),
        ...buildSharedChatOverlays(
          st: st,
          notifier: notifier,
          palette: p,
          uiPalette: uiPal,
          responsive: r,
          sheetBottomBase: sheetBottomBase,
          bottomSafe: bottomSafe,
          sessionSelector: (s) => s.activeSession,
          showComposer: st.isPaired && sess != null,
          showModelAndAttach: st.isPaired && sess != null,
          placeholder: (sess?.busy ?? false) ? '补充指令（插队 / 排队）…' : '输入消息，开始对话…',
          onSend: _send,
        ),
        // Bot 对话内嵌层：抽屉 Bot 页签打开后覆盖会话页主区域（详情实现复用原 Bot 页）。
        if (st.botChatOpen && (st.activeBotSessionId != null || st.activeGroup != null))
          Positioned.fill(
            child: ZiViewBot(responsive: r, embeddedDetail: true),
          ),
      ],
    );
  }

  Widget _buildUnpairedEmpty(
    MobileAppState st,
    ZiMobilePalette p,
    MobileNotifier notifier,
    double bottomSafe,
  ) {
    return GestureDetector(
      behavior: HitTestBehavior.translucent,
      onTap: () => FocusManager.instance.primaryFocus?.unfocus(),
      child: Center(
        child: SingleChildScrollView(
          padding: EdgeInsets.fromLTRB(28, 84, 28, bottomSafe + 24),
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 360),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                Container(
                  width: 68,
                  height: 68,
                  decoration: BoxDecoration(
                    color: p.brandSoft,
                    shape: BoxShape.circle,
                  ),
                  child: Center(
                    child: ZiMobileIcon('camera', size: 28, color: p.brand),
                  ),
                ),
                const SizedBox(height: 16),
                Text(
                  '扫码连接你的桌面端 ZiAgent',
                  style: TextStyle(
                    fontSize: 17,
                    fontWeight: FontWeight.w700,
                    color: p.fg,
                  ),
                ),
                const SizedBox(height: 6),
                Text(
                  '单栈端到端加密 QUIC 直连，支持国内外跨网与局域网秒切。',
                  textAlign: TextAlign.center,
                  style: TextStyle(fontSize: 13, height: 1.5, color: p.fgMuted),
                ),
                const SizedBox(height: 18),
                ZiSpringTap(
                  onTap: st.pairingBusy
                      ? null
                      : () => unawaited(
                            runMobileQrScan(
                              isMounted: () => mounted,
                              notifier: notifier,
                              onPermissionBlocked: (blocked) {
                                if (mounted) {
                                  setState(
                                      () => _cameraPermissionBlocked = blocked);
                                }
                              },
                              onPasteFallback: () {
                                if (mounted) {
                                  setState(() => _qrPasteOpen = true);
                                }
                              },
                            ),
                          ),
                  child: Container(
                    padding: const EdgeInsets.symmetric(
                        horizontal: 24, vertical: 12),
                    decoration: BoxDecoration(
                      color: p.fg,
                      borderRadius: BorderRadius.circular(999),
                    ),
                    child: Text(
                      st.pairingBusy ? '正在配对…' : '前往扫码配对',
                      style: TextStyle(
                        fontSize: 14,
                        fontWeight: FontWeight.w600,
                        color: p.bg,
                      ),
                    ),
                  ),
                ),
                const SizedBox(height: 10),
                ZiSpringTap(
                  onTap: () => setState(() => _qrPasteOpen = !_qrPasteOpen),
                  child: Padding(
                    padding:
                        const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
                    child: Text(
                      _qrPasteOpen ? '收起粘贴框' : '改用粘贴载荷',
                      style: TextStyle(
                        fontSize: 12.6,
                        fontWeight: FontWeight.w500,
                        color: p.fgMuted,
                      ),
                    ),
                  ),
                ),
                if (_cameraPermissionBlocked) ...[
                  const SizedBox(height: 12),
                  ZiCameraPermissionBanner(
                    palette: p,
                    onDismiss: () =>
                        setState(() => _cameraPermissionBlocked = false),
                  ),
                ],
                if (_qrPasteOpen) ...[
                  const SizedBox(height: 12),
                  ZiQrPasteCard(
                    palette: p,
                    controller: _qrCtrl,
                    focusNode: _qrFocus,
                    onToast: notifier.showToast,
                    onConfirm: (raw) {
                      setState(() => _qrPasteOpen = false);
                      unawaited(notifier.pairWithQrJson(raw));
                    },
                  ),
                ],
              ],
            ),
          ),
        ),
      ),
    );
  }

  Widget _buildSessionMetaHeader(MobileAppState st, ZiMobilePalette p) => Padding(
        padding: const EdgeInsets.only(bottom: 10),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTap: () => setState(() => _metaExpanded = !_metaExpanded),
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  Text(
                    '会话上下文与节点详情',
                    style: TextStyle(fontSize: 12, fontWeight: FontWeight.w500, color: p.fgMuted),
                  ),
                  const SizedBox(width: 4),
                  AnimatedRotation(
                    turns: _metaExpanded ? 0.25 : 0,
                    duration: const Duration(milliseconds: 200),
                    curve: ZiMobileMotion.out,
                    child: ZiMobileIcon('chev-r', size: 12, color: p.fgMuted),
                  ),
                ],
              ),
            ),
            AnimatedSize(
              duration: const Duration(milliseconds: 220),
              curve: ZiMobileMotion.out,
              alignment: Alignment.topLeft,
              child: _metaExpanded
                  ? Container(
                      margin: const EdgeInsets.only(top: 6),
                      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
                      decoration: BoxDecoration(
                        color: p.surface,
                        borderRadius: BorderRadius.circular(10),
                      ),
                      child: Text(
                        '工作区：${st.catalog.workspace.isNotEmpty ? st.catalog.workspace : '默认'} · 模型：${ziShortModelId(st.modelAdmin.defaultModel.isNotEmpty ? st.modelAdmin.defaultModel : '默认')}',
                        style: TextStyle(fontSize: 12, height: 1.5, color: p.fgSecondary),
                      ),
                    )
                  : const SizedBox.shrink(),
            ),
          ],
        ),
      );
}

class _ZiSessionBusySpinner extends StatefulWidget {
  const _ZiSessionBusySpinner({required this.color, this.size = 18});

  final Color color;
  final double size;

  @override
  State<_ZiSessionBusySpinner> createState() => _ZiSessionBusySpinnerState();
}

class _ZiSessionBusySpinnerState extends State<_ZiSessionBusySpinner>
    with SingleTickerProviderStateMixin {
  late final AnimationController _ctrl = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 900),
  )..repeat();

  @override
  void dispose() {
    _ctrl.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => ZiRadialSpinner(
        animation: _ctrl,
        color: widget.color,
        size: widget.size,
      );
}
