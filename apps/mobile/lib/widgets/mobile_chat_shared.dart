import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart';

import '../state/mobile_state.dart';
import '../theme/mobile_theme.dart';
import 'mobile_composer.dart';
import 'mobile_composer_dock.dart';
import 'mobile_glass_motion.dart';
import 'mobile_icon.dart';
import 'mobile_turn_activity.dart';
import 'model_effort_sheet.dart';

part 'mobile_chat_overlays.dart';

/// 移动端统一纯文本/Markdown 复制辅助（带触感与提示）。
void ziCopyMobileText(
  String text, {
  required bool copyPlainText,
  required MobileNotifier notifier,
  String toast = '已复制内容',
}) {
  final clean = copyPlainText ? text.replaceAll(RegExp(r'[`*_#>\[\]]'), '') : text;
  Clipboard.setData(ClipboardData(text: clean));
  notifier.showToast(toast);
}

/// 移动端统一会话错误横幅（支持内联重试动作）。
Widget ziBuildMobileErrorBanner(
  String error, {
  ZiMobilePalette? palette,
  VoidCallback? onRetry,
  String retryLabel = '重试',
}) =>
    Container(
      margin: const EdgeInsets.only(top: 4, bottom: 12),
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
      decoration: BoxDecoration(
        color: const Color(0x16EF4444),
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: const Color(0x44EF4444)),
      ),
      child: Row(
        children: [
          const ZiMobileIcon('alert', size: 15, color: Color(0xFFEF4444)),
          const SizedBox(width: 8),
          Expanded(child: Text(error, style: const TextStyle(fontSize: 12.6, color: Color(0xFFEF4444)))),
          if (onRetry != null) ...[
            const SizedBox(width: 8),
            ZiSpringTap(
              onTap: onRetry,
              pressDelta: 0.06,
              child: Container(
                padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
                decoration: BoxDecoration(color: const Color(0xFFEF4444), borderRadius: BorderRadius.circular(8)),
                child: Text(retryLabel, style: const TextStyle(fontSize: 11.6, fontWeight: FontWeight.w600, color: Color(0xFFFFFFFF))),
              ),
            ),
          ],
        ],
      ),
    );

/// 移动端统一滚动跟底 + 悬浮「回到底部」胶囊包装（服务会话/Bot 单聊/伴侣与群聊）。
class ZiMobileFollowScrollHost extends StatelessWidget {
  const ZiMobileFollowScrollHost({
    super.key,
    required this.palette,
    required this.scrolledAway,
    required this.rightPadding,
    required this.bottomOffset,
    required this.isProgrammatic,
    required this.onScrollState,
    required this.onJumpToBottom,
    required this.child,
  });

  final ZiMobilePalette palette;
  final bool scrolledAway;
  final double rightPadding;
  final double bottomOffset;
  final bool Function() isProgrammatic;
  final void Function(bool? follow, double? distFromBottom) onScrollState;
  final VoidCallback onJumpToBottom;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return Stack(
      children: [
        Positioned.fill(
          child: ZiScrollFollowGuard(isProgrammatic: isProgrammatic, onState: onScrollState, child: child),
        ),
        Positioned(
          right: rightPadding,
          bottom: bottomOffset,
          child: IgnorePointer(
            ignoring: !scrolledAway,
            child: AnimatedOpacity(
              opacity: scrolledAway ? 1.0 : 0.0,
              duration: const Duration(milliseconds: 170),
              curve: ZiMobileMotion.out,
              child: AnimatedScale(
                scale: scrolledAway ? 1.0 : 0.88,
                duration: const Duration(milliseconds: 190),
                curve: ZiMobileMotion.pop,
                child: ZiSpringTap(
                  onTap: scrolledAway ? onJumpToBottom : null,
                  pressDelta: 0.06,
                  child: ZiLiquidGlass(
                    palette: p,
                    scope: GlassScope.panel,
                    borderRadius: BorderRadius.circular(999),
                    padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 6.5),
                    child: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        ZiMobileIcon('chev-d', size: 12.5, color: p.fg),
                        const SizedBox(width: 4),
                        Text('回到底部', style: TextStyle(fontSize: 11.8, fontWeight: FontWeight.w600, color: p.fg)),
                      ],
                    ),
                  ),
                ),
              ),
            ),
          ),
        ),
      ],
    );
  }
}

/// 统一外层滚动距离变化回调：屏蔽 layout/build 期间同步 setState 异常。
void ziUpdateFollowScrollState({
  required double? dist,
  required bool followBottom,
  required bool currentAway,
  required bool Function() isMounted,
  required ValueChanged<bool> applyAway,
}) {
  if (dist == null) return;
  final nextAway = !followBottom && dist > 0;
  if (nextAway == currentAway || !isMounted()) return;
  final phase = SchedulerBinding.instance.schedulerPhase;
  if (phase == SchedulerPhase.persistentCallbacks || phase == SchedulerPhase.midFrameMicrotasks) {
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (isMounted() && nextAway != currentAway) applyAway(nextAway);
    });
  } else {
    applyAway(nextAway);
  }
}

List<MobileOptimisticInput> _filterUncommittedOpt(SessionStateView? sess, List<MobileOptimisticInput> opts) {
  if (sess == null || opts.isEmpty) return const [];
  final seen = <String>{
    for (final it in sess.items)
      if (it.kind == 'user' && it.clientId != null) it.clientId!,
    for (final p in sess.pendingInputs)
      if (p.requestId != null) p.requestId!,
  };
  return seen.isEmpty ? opts : [for (final o in opts) if (!seen.contains(o.clientId)) o];
}

Widget _buildUserChatBubble({
  required double maxWidth,
  required ZiMobilePalette palette,
  required ZiUiPalette uiPal,
  required MobileNotifier notifier,
  required double fontScale,
  required String? sessionId,
  required String text,
  required List<DisplayAttachment> attachments,
  required void Function(ArtifactRef ref, String label) onOpenArtifact,
  void Function(ZiMobileInspectImage image)? onOpenImage,
  String? clientId,
  VoidCallback? onLongPress,
  Widget? belowBubble,
}) {
  final split = ziSplitLeadingSlashCommands(text);
  final cmds = split.commands;
  final bodyText = split.rest.trim();
  final hasBody = bodyText.isNotEmpty || cmds.isNotEmpty;
  final bubble = Container(
    padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
    decoration: BoxDecoration(
      color: palette.surfaceElevated,
      borderRadius: const BorderRadius.only(
        topLeft: Radius.circular(18),
        topRight: Radius.circular(18),
        bottomLeft: Radius.circular(18),
        bottomRight: Radius.circular(6),
      ),
      border: Border.all(color: palette.borderSubtle),
      
    ),
    child: Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (cmds.isNotEmpty)
          Padding(
            padding: EdgeInsets.only(bottom: bodyText.isNotEmpty ? 6 : 0),
            child: Wrap(
              spacing: 5,
              runSpacing: 4,
              children: [
                for (final cmd in cmds)
                  Container(
                    padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
                    decoration: BoxDecoration(
                      color: palette.brandSoft,
                      borderRadius: BorderRadius.circular(999),
                      border: Border.all(color: palette.brandRing, width: 0.6),
                    ),
                    child: Text(
                      '/$cmd',
                      style: TextStyle(fontFamily: 'monospace', fontSize: 10.6, fontWeight: FontWeight.w700, color: palette.brand),
                    ),
                  ),
              ],
            ),
          ),
        if (bodyText.isNotEmpty)
          Text(bodyText, style: TextStyle(fontSize: 14.4 * fontScale, height: 1.5, color: palette.fg)),
      ],
    ),
  );
  return Padding(
    padding: const EdgeInsets.only(bottom: 13),
    child: Align(
      alignment: Alignment.centerRight,
      child: ConstrainedBox(
        constraints: BoxConstraints(maxWidth: maxWidth),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.end,
          children: [
            if (attachments.isNotEmpty) ...[
              _buildChatAttachmentStrip(attachments, uiPal, notifier, sessionId, onOpenArtifact, onOpenImage: onOpenImage, clientId: clientId),
              if (hasBody) const SizedBox(height: 6),
            ],
            if (hasBody) (onLongPress != null ? GestureDetector(onLongPress: onLongPress, child: bubble) : bubble),
            ?belowBubble,
          ],
        ),
      ),
    ),
  );
}

/// 移动端唯一共享会话消息流组件（服务第 1 页会话、第 2 页 Bot 单聊、第 3 页个人智能伴侣）：
/// - 内置细粒度 Riverpod `.select` 隔离：流式增量仅刷新底部实时尾卡片，历史已结算回合与页面骨架零重建；
/// - 统一回合分组、用户气泡、长按/按钮复制、待发输入胶囊、产物/Diff 回调与平滑贴底。
class ZiMobileSessionThread extends ConsumerStatefulWidget {
  const ZiMobileSessionThread({
    super.key,
    required this.sessionSelector,
    required this.scrollController,
    required this.responsive,
    required this.padding,
    required this.msgKeyPrefix,
    required this.onOpenDiff,
    required this.onOpenArtifact,
    this.onOpenImage,
    this.onOpenAgent,
    this.headerWidgets = const [],
    this.emptyBuilder,
    this.showErrorBanner = true,
    this.showDivider = true,
    this.customTextBuilder,
    this.extraFooterBuilder,
  });

  final SessionStateView? Function(MobileAppState s) sessionSelector;
  final ScrollController scrollController;
  final ZiMobileResponsive responsive;
  final EdgeInsets padding;
  final String msgKeyPrefix;
  final ValueChanged<FileDiffView> onOpenDiff;
  final void Function(ArtifactRef ref, String label) onOpenArtifact;
  final void Function(ZiMobileInspectImage image)? onOpenImage;
  final ValueChanged<SubagentView>? onOpenAgent;
  final List<Widget> headerWidgets;
  final Widget Function(ZiMobilePalette p)? emptyBuilder;
  final bool showErrorBanner;
  final bool showDivider;
  final Widget Function(String text, ZiMobilePalette p, ZiUiPalette uiPal, double fontScale, {bool streaming})?
      customTextBuilder;
  final List<Widget> Function(String msgKey, String fullText, ZiMobilePalette p)? extraFooterBuilder;

  @override
  ConsumerState<ZiMobileSessionThread> createState() => _ZiMobileSessionThreadState();
}

class _ZiMobileSessionThreadState extends ConsumerState<ZiMobileSessionThread> {
  String? _copiedMsgId;
  Timer? _copiedResetTimer;
  String? _userActionMsgKey;
  String? _editingUserMsgId;
  bool _editRestoreFiles = false;
  TextEditingController? _editCtrl;
  FocusNode? _editFocus;
  String? _lastSid;
  String _lastFollowSig = '';
  bool _followBottom = true;
  bool _loadingEarlier = false;
  bool _scrolledAway = false;
  bool _programmaticScroll = false;

  @override
  void dispose() {
    _copiedResetTimer?.cancel();
    _editCtrl?.dispose();
    _editFocus?.dispose();
    super.dispose();
  }

  void _startEditUserMsg(String msgId, String text) {
    _editCtrl?.dispose();
    _editFocus?.dispose();
    _editCtrl = TextEditingController(text: text);
    _editFocus = FocusNode();
    setState(() {
      _userActionMsgKey = null;
      _editingUserMsgId = msgId;
      _editRestoreFiles = false;
    });
    _editFocus!.requestFocus();
  }

  void _cancelEditUserMsg() {
    setState(() => _editingUserMsgId = null);
  }

  Future<void> _loadEarlierHistory(String sid) async {
    if (_loadingEarlier) return;
    _loadingEarlier = true;
    if (mounted) setState(() {});
    final ctrl = widget.scrollController;
    final beforeOffset = ctrl.hasClients ? ctrl.offset : 0.0;
    final beforeMax = ctrl.hasClients ? ctrl.position.maxScrollExtent : 0.0;
    await ref.read(mobileProvider.notifier).loadEarlierHistory(sid);
    if (!mounted) return;
    _loadingEarlier = false;
    setState(() {});
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || !ctrl.hasClients) return;
      final delta = ctrl.position.maxScrollExtent - beforeMax;
      if (delta > 0) ctrl.jumpTo((beforeOffset + delta).clamp(0.0, ctrl.position.maxScrollExtent));
    });
  }

  void _handleScrollState(bool? follow, double? dist) {
    if (follow != null) _followBottom = follow;
    ziUpdateFollowScrollState(
      dist: dist,
      followBottom: _followBottom,
      currentAway: _scrolledAway,
      isMounted: () => mounted,
      applyAway: (v) => setState(() => _scrolledAway = v),
    );
  }

  void _jumpToBottomNow() {
    setState(() {
      _followBottom = true;
      _scrolledAway = false;
    });
    ziJumpScrollToBottom(
      widget.scrollController,
      (v) => _programmaticScroll = v,
      force: true,
    );
  }

  void _copy(String msgKey, String text, bool copyPlain, MobileNotifier notifier) {
    ziCopyMobileText(text, copyPlainText: copyPlain, notifier: notifier);
    _copiedResetTimer?.cancel();
    setState(() => _copiedMsgId = msgKey);
    _copiedResetTimer = Timer(const Duration(milliseconds: 1400), () {
      if (mounted) setState(() => _copiedMsgId = null);
    });
  }

  @override
  Widget build(BuildContext context) {
    // 仅订阅历史已结算回合相关字段；流式 partialText / partialReasoning / activeTools 变更不触发本层重建！
    final settledSnap = ref.watch(
      mobileProvider.select((s) {
        final sess = widget.sessionSelector(s);
        final hasStream = sess != null &&
            (sess.busy ||
                sess.partialText.isNotEmpty ||
                sess.partialReasoningSummary.isNotEmpty ||
                sess.activeTools.isNotEmpty ||
                sess.planningTools.isNotEmpty);
        final optList = sess == null
            ? const <MobileOptimisticInput>[]
            : (s.optimisticInputs[sess.sessionId] ??
                const <MobileOptimisticInput>[]);
        return (
          s.fontScale,
          s.auraIntensity,
          s.autoScrollOnReply,
          s.copyPlainText,
          s.thoughtDefaultExpanded,
          s.isPaired,
          sess?.sessionId,
          sess?.items,
          sess?.error,
          sess?.outcome,
          sess?.busy ?? false,
          sess?.quality.verified ?? false,
          hasStream,
          optList.length,
          s.telemetry.isConnected,
        );
      }),
    );

    final st = ref.read(mobileProvider);
    final notifier = ref.read(mobileProvider.notifier);
    final p = st.palette;
    final uiPal = p.toUiPalette();
    final r = widget.responsive;
    final sess = widget.sessionSelector(st);
    final hasPendingStream = settledSnap.$13;

    if (sess?.sessionId != _lastSid) {
      _lastSid = sess?.sessionId;
      _followBottom = true;
      _scrolledAway = false;
      _lastFollowSig = '';
      _userActionMsgKey = null;
      _editingUserMsgId = null;
    }

    final optInputs = sess == null ? const <MobileOptimisticInput>[] : (st.optimisticInputs[sess.sessionId] ?? const <MobileOptimisticInput>[]);
    final uncommittedOpt = _filterUncommittedOpt(sess, optInputs);

    if (st.autoScrollOnReply && sess != null) {
      final sig =
          '${sess.sessionId}:${sess.items.length}:${uncommittedOpt.length}:${sess.pendingInputs.length}';
      if (sig != _lastFollowSig) {
        _lastFollowSig = sig;
        if (_followBottom) {
          ziScheduleJumpToBottom(
            isActive: () => mounted && _followBottom,
            ctrl: widget.scrollController,
            setProgrammatic: (v) => _programmaticScroll = v,
          );
        }
      }
    }

    final grouped = sess == null
        ? const <ZiGroupedTurn>[]
        : ziGroupDisplayTurns(sess.items, isStoppedText: ziIsStoppedMarkerText);
    final canMergeTail = grouped.isNotEmpty && grouped.last.canMergeIntoLive && hasPendingStream;
    final settledCount = canMergeTail ? grouped.length - 1 : grouped.length;
    final errRaw = sess?.error;
    final outcomeRaw = sess?.outcome;
    final failedOutcome = (!hasPendingStream &&
            (errRaw == null || errRaw.trim().isEmpty) &&
            outcomeRaw != null &&
            outcomeRaw.startsWith('执行失败：'))
        ? outcomeRaw
        : null;
    final connLost = settledSnap.$6 && !settledSnap.$15;
    final bannerError = widget.showErrorBanner
        ? (((errRaw != null && errRaw.trim().isNotEmpty) ? errRaw : failedOutcome) ?? (connLost ? '与电脑的连接已断开，正在自动重连…' : null))
        : null;
    final hasErr = bannerError != null && bannerError.trim().isNotEmpty;
    String? retryPrompt;
    if (hasErr && sess != null) {
      for (var ti = grouped.length - 1; ti >= 0; ti--) {
        final u = grouped[ti].userItem;
        if (grouped[ti].isUser && u != null && u.text.trim().isNotEmpty) {
          retryPrompt = u.text.trim();
          break;
        }
      }
    }
    final hasAnyContent = widget.headerWidgets.isNotEmpty ||
        hasErr ||
        settledCount > 0 ||
        hasPendingStream ||
        (sess?.pendingInputs.isNotEmpty ?? false) ||
        uncommittedOpt.isNotEmpty;

    if (!hasAnyContent && widget.emptyBuilder != null) {
      return widget.emptyBuilder!(p);
    }

    final earlierSid = sess?.hasEarlierHistory == true ? sess!.sessionId : null;
    final headCount = widget.headerWidgets.length;

    Widget wrapCenter(Widget child) => Center(
          child: ConstrainedBox(
            constraints: BoxConstraints(maxWidth: r.contentMaxWidth),
            child: SizedBox(width: double.infinity, child: child),
          ),
        );

    return ZiMobileFollowScrollHost(
      palette: p,
      scrolledAway: _scrolledAway,
      rightPadding: widget.padding.right + 4,
      bottomOffset: math.max(14.0, widget.padding.bottom + 4.0),
      isProgrammatic: () => _programmaticScroll,
      onScrollState: _handleScrollState,
      onJumpToBottom: _jumpToBottomNow,
      child: CustomScrollView(
        controller: widget.scrollController,
        slivers: [
          if (earlierSid != null)
            SliverToBoxAdapter(
              child: wrapCenter(
                Padding(
                  padding: EdgeInsets.only(top: widget.padding.top + 10, bottom: 4),
                  child: ZiSpringTap(
                    onTap: _loadingEarlier ? null : () => _loadEarlierHistory(earlierSid),
                    child: Container(
                      padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 7),
                      decoration: BoxDecoration(color: p.surfaceSubtle.withValues(alpha: 0.75), borderRadius: BorderRadius.circular(999), border: Border.all(color: p.borderSubtle, width: 0.6)),
                      child: Text(_loadingEarlier ? '加载中…' : '加载更早的消息', style: TextStyle(fontSize: 12, color: p.fgSecondary)),
                    ),
                  ),
                ),
              ),
            ),
          SliverPadding(
            padding: EdgeInsets.fromLTRB(widget.padding.left, widget.padding.top, widget.padding.right, 0),
            sliver: SliverList.builder(
              itemCount: headCount + settledCount,
              itemBuilder: (_, idx) {
                if (idx < widget.headerWidgets.length) {
                  return wrapCenter(widget.headerWidgets[idx]);
                }
                final turnIdx = idx - headCount;
                return wrapCenter(
                  _buildTurn(
                    grouped[turnIdx],
                    turnIdx,
                    settledCount,
                    sess,
                    st,
                    notifier,
                    p,
                    uiPal,
                    r,
                  ),
                );
              },
            ),
          ),
          // 独立流式尾与待发队列刷新岛：仅在 partialText / activeTools / pendingInputs / optimisticInputs 变动时局部重绘
          SliverPadding(
            padding: EdgeInsets.fromLTRB(widget.padding.left, 0, widget.padding.right, widget.padding.bottom),
            sliver: SliverToBoxAdapter(
              child: wrapCenter(
                Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    _ZiMobileLiveTailIsland(
                      sessionSelector: widget.sessionSelector,
                      mergedSettledTail: canMergeTail ? grouped.last : null,
                      maxWidth: r.contentMaxWidth,
                      scrollController: widget.scrollController,
                      canFollowBottom: () => _followBottom,
                      setProgrammaticScroll: (v) => _programmaticScroll = v,
                      onOpenDiff: widget.onOpenDiff,
                      onOpenArtifact: widget.onOpenArtifact,
                      onOpenImage: widget.onOpenImage,
                      onOpenAgent: widget.onOpenAgent,
                      customTextBuilder: widget.customTextBuilder,
                    ),
                    if (hasErr)
                      ziBuildMobileErrorBanner(
                        bannerError,
                        palette: p,
                        onRetry: (retryPrompt != null &&
                                sess != null &&
                                !MobileAppState.isLocalDraftId(sess.sessionId))
                            ? () => unawaited(
                                  notifier.sendSessionPrompt(
                                    sess.sessionId,
                                    retryPrompt!,
                                    isCompanion: widget.msgKeyPrefix == 'home',
                                  ),
                                )
                            : null,
                      ),
                  ],
                ),
              ),
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildTurn(
    ZiGroupedTurn turn,
    int idx,
    int total,
    SessionStateView? sess,
    MobileAppState st,
    MobileNotifier notifier,
    ZiMobilePalette p,
    ZiUiPalette uiPal,
    ZiMobileResponsive r,
  ) {
    if (turn.isDivider) {
      if (!widget.showDivider) return const SizedBox.shrink();
      final isCompacted = turn.dividerLabel.contains('压缩');
      final linePeak = p.fg.withValues(alpha: p.isDark ? 0.16 : 0.14);
      Widget fadeLine(bool left) => Container(
            height: 0.7,
            decoration: BoxDecoration(
              gradient: LinearGradient(
                colors: left ? [linePeak.withValues(alpha: 0.0), linePeak] : [linePeak, linePeak.withValues(alpha: 0.0)],
              ),
            ),
          );
      return Padding(
        padding: const EdgeInsets.symmetric(vertical: 10),
        child: Row(
          children: [
            Expanded(child: fadeLine(true)),
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 10),
              child: Text(
                isCompacted ? '已压缩' : turn.dividerLabel,
                style: TextStyle(fontFamily: 'monospace', fontSize: 10.4, color: p.fgMuted),
              ),
            ),
            Expanded(child: fadeLine(false)),
          ],
        ),
      );
    }

    if (turn.isUser) {
      final userItem = turn.userItem;
      final text = userItem?.text ?? '';
      final msgKey = '${widget.msgKeyPrefix}_u_$idx';
      final msgId = userItem?.messageId;
      final canRewind = msgId != null && msgId.isNotEmpty && sess != null && widget.msgKeyPrefix != 'home';
      final isEditing = canRewind && _editingUserMsgId == msgId && _editCtrl != null && _editFocus != null;
      final showActions = _userActionMsgKey == msgKey && !isEditing;
      Widget? below;
      if (isEditing) {
        below = Container(
          margin: const EdgeInsets.only(top: 6),
          padding: const EdgeInsets.all(10),
          decoration: BoxDecoration(color: p.surfaceElevated, borderRadius: BorderRadius.circular(14), border: Border.all(color: p.brandRing)),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              ZiMobileEditableField(
                palette: p,
                controller: _editCtrl!,
                focusNode: _editFocus!,
                style: TextStyle(fontSize: 13.4, height: 1.45, color: p.fg),
                minLines: 1,
                maxLines: 5,
              ),
              const SizedBox(height: 8),
              Row(
                children: [
                  GestureDetector(
                    onTap: () => setState(() => _editRestoreFiles = !_editRestoreFiles),
                    child: Row(mainAxisSize: MainAxisSize.min, children: [
                      ZiMobileIcon(_editRestoreFiles ? 'circle-check' : 'circle', size: 13, color: _editRestoreFiles ? p.brand : p.fgMuted),
                      const SizedBox(width: 4),
                      Text('回滚文件', style: TextStyle(fontSize: 11.0, color: p.fgMuted)),
                    ]),
                  ),
                  const Spacer(),
                  ZiSpringTap(
                    onTap: _cancelEditUserMsg,
                    child: Padding(padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4), child: Text('取消', style: TextStyle(fontSize: 11.4, color: p.fgMuted))),
                  ),
                  const SizedBox(width: 4),
                  ZiSpringTap(
                    onTap: () {
                      final nextTxt = _editCtrl!.text.trim();
                      final restore = _editRestoreFiles;
                      _cancelEditUserMsg();
                      if (nextTxt.isNotEmpty) {
                        unawaited(notifier.editAndRewindUserMessage(sess.sessionId, messageId: msgId, newText: nextTxt, restoreFiles: restore));
                      }
                    },
                    child: Container(
                      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4.5),
                      decoration: BoxDecoration(color: p.brand, borderRadius: BorderRadius.circular(999)),
                      child: Text('撤销重发', style: TextStyle(fontSize: 11.2, fontWeight: FontWeight.w600, color: p.onBrand)),
                    ),
                  ),
                ],
              ),
            ],
          ),
        );
      } else if (showActions) {
        below = Padding(
          padding: const EdgeInsets.only(top: 5),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              ZiSpringTap(
                onTap: () {
                  setState(() => _userActionMsgKey = null);
                  _copy(msgKey, text, st.copyPlainText, notifier);
                },
                child: Container(
                  padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 4),
                  decoration: BoxDecoration(color: p.surfaceElevated, borderRadius: BorderRadius.circular(999), border: Border.all(color: p.borderSubtle)),
                  child: Row(mainAxisSize: MainAxisSize.min, children: [
                    ZiMobileIcon('copy', size: 11.5, color: p.fgSecondary),
                    const SizedBox(width: 4),
                    Text('复制', style: TextStyle(fontSize: 11.0, fontWeight: FontWeight.w600, color: p.fgSecondary)),
                  ]),
                ),
              ),
              if (canRewind) ...[
                const SizedBox(width: 6),
                ZiSpringTap(
                  onTap: () => _startEditUserMsg(msgId, text),
                  child: Container(
                    padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 4),
                    decoration: BoxDecoration(color: p.brandSoft, borderRadius: BorderRadius.circular(999), border: Border.all(color: p.brandRing)),
                    child: Row(mainAxisSize: MainAxisSize.min, children: [
                      ZiMobileIcon('edit', size: 11.5, color: p.brand),
                      const SizedBox(width: 4),
                      Text('编辑重发', style: TextStyle(fontSize: 11.0, fontWeight: FontWeight.w600, color: p.brand)),
                    ]),
                  ),
                ),
              ],
            ],
          ),
        );
      }
      return ZiMsgEnterTransition(
        animate: idx >= total - 1,
        auraIntensity: st.auraIntensity,
        child: _buildUserChatBubble(
          maxWidth: r.contentMaxWidth * 0.85,
          palette: p,
          uiPal: uiPal,
          notifier: notifier,
          fontScale: st.fontScale,
          sessionId: sess?.sessionId,
          text: text,
          attachments: userItem?.attachments ?? const <DisplayAttachment>[],
          onOpenArtifact: widget.onOpenArtifact,
          onOpenImage: widget.onOpenImage,
          clientId: userItem?.clientId,
          onLongPress: canRewind
              ? () {
                  ZiHaptics.tick();
                  setState(() => _userActionMsgKey = _userActionMsgKey == msgKey ? null : msgKey);
                }
              : () => _copy(msgKey, text, st.copyPlainText, notifier),
          belowBubble: below,
        ),
      );
    }

    final fullText = turn.responses.map((m) => m.text.trim()).where((s) => s.isNotEmpty).join('\n\n');
    final msgKey = '${widget.msgKeyPrefix}_a_$idx';
    final isLatestCompleted = idx == total - 1 && !(sess?.busy ?? false);
    final extra = fullText.isNotEmpty ? (widget.extraFooterBuilder?.call(msgKey, fullText, p) ?? const <Widget>[]) : const <Widget>[];

    return ZiMobileSettledAssistantTurn(
      turn: turn,
      palette: p,
      uiPalette: uiPal,
      fontScale: st.fontScale,
      thoughtDefaultExpanded: st.thoughtDefaultExpanded,
      verified: isLatestCompleted && (sess?.quality.verified ?? false),
      subagents: (sess != null && turn.tools.any((t) => t.name == 'agent')) ? sess.subagents : const [],
      onOpenDiff: widget.onOpenDiff,
      onOpenArtifact: widget.onOpenArtifact,
      onOpenAgent: widget.onOpenAgent,
      resolveAttachmentBytesSync: (att) => notifier.cachedAttachmentBytesSync(att),
      loadAttachmentBytes: sess == null ? null : (att) => notifier.loadAttachmentBytes(sess.sessionId, att),
      onOpenImage: widget.onOpenImage ??
          (img) {
            if (img.ref != null) widget.onOpenArtifact(img.ref!, img.title);
          },
      onCopyToast: notifier.showToast,
      customTextBuilder: widget.customTextBuilder == null
          ? null
          : (txt) => widget.customTextBuilder!(txt, p, uiPal, st.fontScale),
      footer: fullText.isNotEmpty
          ? Padding(
              padding: const EdgeInsets.only(top: 5),
              child: Row(
                children: [
                  ZiSpringTap(
                    onTap: () => _copy(msgKey, fullText, st.copyPlainText, notifier),
                    child: Padding(
                      padding: const EdgeInsets.all(5),
                      child: ZiIconCrossSwap(
                        swapped: _copiedMsgId == msgKey,
                        primaryIcon: 'copy',
                        secondaryIcon: 'check',
                        primaryColor: p.fgMuted,
                        secondaryColor: p.accentGreen,
                        size: 13.5,
                      ),
                    ),
                  ),
                  ...extra,
                ],
              ),
            )
          : null,
    );
  }
}

class _ZiMobileLiveTailIsland extends ConsumerStatefulWidget {
  const _ZiMobileLiveTailIsland({
    required this.sessionSelector,
    required this.mergedSettledTail,
    required this.maxWidth,
    required this.scrollController,
    required this.canFollowBottom,
    required this.setProgrammaticScroll,
    required this.onOpenDiff,
    required this.onOpenArtifact,
    this.onOpenImage,
    this.onOpenAgent,
    this.customTextBuilder,
  });

  final SessionStateView? Function(MobileAppState s) sessionSelector;
  final ZiGroupedTurn? mergedSettledTail;
  final double maxWidth;
  final ScrollController scrollController;
  final bool Function() canFollowBottom;
  final void Function(bool active) setProgrammaticScroll;
  final ValueChanged<FileDiffView> onOpenDiff;
  final void Function(ArtifactRef ref, String label) onOpenArtifact;
  final void Function(ZiMobileInspectImage image)? onOpenImage;
  final ValueChanged<SubagentView>? onOpenAgent;
  final Widget Function(String text, ZiMobilePalette p, ZiUiPalette uiPal, double fontScale, {bool streaming})?
      customTextBuilder;

  @override
  ConsumerState<_ZiMobileLiveTailIsland> createState() =>
      _ZiMobileLiveTailIslandState();
}

class _ZiMobileLiveTailIslandState
    extends ConsumerState<_ZiMobileLiveTailIsland> {
  String _lastLiveSig = '';

  @override
  Widget build(BuildContext context) {
    ref.watch(
      mobileProvider.select((s) {
        final sess = widget.sessionSelector(s);
        return (
          s.fontScale,
          s.streamRender,
          s.autoScrollOnReply,
          s.thoughtDefaultExpanded,
          sess?.sessionId,
          sess?.busy,
          sess?.partialText,
          sess?.partialReasoningSummary,
          sess?.activeTools,
          sess?.planningTools,
          sess?.taskElapsedSecs,
          sess?.runStartedMs,
          sess?.activity,
          sess?.compaction?.status,
          sess?.subagents,
          sess?.pendingInputs,
          sess == null ? null : s.optimisticInputs[sess.sessionId],
        );
      }),
    );
    final st = ref.read(mobileProvider);
    final notifier = ref.read(mobileProvider.notifier);
    final sess = widget.sessionSelector(st);
    if (sess == null) return const SizedBox.shrink();

    final p = st.palette;
    final uiPal = p.toUiPalette();
    final hasStream = sess.busy ||
        sess.partialText.isNotEmpty ||
        sess.partialReasoningSummary.isNotEmpty ||
        sess.activeTools.isNotEmpty ||
        sess.planningTools.isNotEmpty;
    final isCompacting = sess.compaction?.status == 'running';
    final liveMerge = hasStream
        ? ziMergeLiveTrace(
            settled: widget.mergedSettledTail,
            busy: sess.busy,
            partialText: sess.partialText,
            partialReasoning: sess.partialReasoningSummary,
            activeTools: sess.activeTools,
            planningTools: sess.planningTools,
            elapsedSecs: sess.taskElapsedSecs,
          )
        : null;
    final pendingInputs = sess.pendingInputs;
    final uncommittedOpt = _filterUncommittedOpt(sess, st.optimisticInputs[sess.sessionId] ?? const <MobileOptimisticInput>[]);

    if (st.autoScrollOnReply) {
      final liveSig =
          '${sess.sessionId}:${sess.partialText.length}:${sess.partialReasoningSummary.length}:${sess.activeTools.length}:${sess.planningTools.length}:${pendingInputs.length}:${uncommittedOpt.length}';
      if (liveSig != _lastLiveSig) {
        _lastLiveSig = liveSig;
        if (widget.canFollowBottom() &&
            (hasStream || pendingInputs.isNotEmpty || uncommittedOpt.isNotEmpty)) {
          ziScheduleJumpToBottom(
            isActive: () => mounted && widget.canFollowBottom(),
            ctrl: widget.scrollController,
            setProgrammatic: widget.setProgrammaticScroll,
          );
        }
      }
    }

    if (!isCompacting && liveMerge == null && pendingInputs.isEmpty && uncommittedOpt.isEmpty) {
      return const SizedBox.shrink();
    }

    return RepaintBoundary(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (isCompacting)
            Padding(
              padding: const EdgeInsets.symmetric(vertical: 8),
              child: Row(
                children: [
                  Expanded(
                    child: Container(
                      height: 0.7,
                      decoration: BoxDecoration(
                        gradient: LinearGradient(
                          colors: [p.fg.withValues(alpha: 0.0), p.fg.withValues(alpha: p.isDark ? 0.16 : 0.14)],
                        ),
                      ),
                    ),
                  ),
                  Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 10),
                    child: Text(
                      '正在压缩上下文…',
                      style: TextStyle(fontFamily: 'monospace', fontSize: 10.4, color: p.fgMuted),
                    ),
                  ),
                  Expanded(
                    child: Container(
                      height: 0.7,
                      decoration: BoxDecoration(
                        gradient: LinearGradient(
                          colors: [p.fg.withValues(alpha: p.isDark ? 0.16 : 0.14), p.fg.withValues(alpha: 0.0)],
                        ),
                      ),
                    ),
                  ),
                ],
              ),
            ),
          if (liveMerge != null)
            ZiMobileTurnLiveTail(
              palette: p,
              uiPalette: uiPal,
              session: sess,
              liveMerge: liveMerge,
              fontScale: st.fontScale,
              streaming: st.streamRender,
              thoughtDefaultExpanded: st.thoughtDefaultExpanded,
              onCopyToast: notifier.showToast,
              onOpenDiff: widget.onOpenDiff,
              onOpenArtifact: widget.onOpenArtifact,
              onOpenAgent: widget.onOpenAgent,
              resolveAttachmentBytesSync: (att) => notifier.cachedAttachmentBytesSync(att),
              loadAttachmentBytes: (att) => notifier.loadAttachmentBytes(sess.sessionId, att),
              onOpenImage: widget.onOpenImage ??
                  (img) {
                    if (img.ref != null) widget.onOpenArtifact(img.ref!, img.title);
                  },
              onYieldActiveTool: () =>
                  unawaited(notifier.yieldActiveTool(sess.sessionId)),
              customTextBuilder: widget.customTextBuilder == null
                  ? null
                  : (txt, {streaming = false}) => widget.customTextBuilder!(
                        txt,
                        p,
                        uiPal,
                        st.fontScale,
                        streaming: streaming,
                      ),
            ),
          for (final pending in pendingInputs)
            ZiPendingInputBubble(
              item: ZiPendingItem(
                id: pending.id,
                requestId: pending.requestId,
                text: pending.text,
                mode: pending.mode,
                serverConfirmed: true,
                attachments: pending.attachments,
              ),
              palette: uiPal,
              maxWidth: widget.maxWidth * 0.85,
              aboveBubble: pending.attachments.isNotEmpty
                  ? _buildChatAttachmentStrip(
                      pending.attachments,
                      uiPal,
                      notifier,
                      sess.sessionId,
                      widget.onOpenArtifact,
                      onOpenImage: widget.onOpenImage,
                      clientId: pending.requestId,
                      compact: true,
                    )
                  : null,
              onPromote: () =>
                  unawaited(notifier.promotePending(sess.sessionId, pending.id)),
              onRecall: () => unawaited(
                notifier.recallPending(sess.sessionId, pending.id, requestId: pending.requestId),
              ),
            ),
          for (final opt in uncommittedOpt)
            if (opt.hasFailed)
              _buildUserChatBubble(
                maxWidth: widget.maxWidth * 0.85,
                palette: p,
                uiPal: uiPal,
                notifier: notifier,
                fontScale: st.fontScale,
                sessionId: sess.sessionId,
                text: opt.text,
                attachments: opt.attachments,
                onOpenArtifact: widget.onOpenArtifact,
                onOpenImage: widget.onOpenImage,
                clientId: opt.clientId,
                belowBubble: Padding(
                  padding: const EdgeInsets.only(top: 5),
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      ZiSpringTap(
                        onTap: () => unawaited(notifier.retryFailedInput(sess.sessionId, opt.clientId)),
                        pressDelta: 0.05,
                        child: Container(
                          padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 3.5),
                          decoration: BoxDecoration(
                            color: const Color(0x18EF4444),
                            borderRadius: BorderRadius.circular(999),
                            border: Border.all(color: const Color(0x55EF4444)),
                          ),
                          child: const Row(
                            mainAxisSize: MainAxisSize.min,
                            children: [
                              ZiMobileIcon('alert', size: 11.5, color: Color(0xFFEF4444)),
                              SizedBox(width: 4),
                              Text('发送失败 · 点击重试', style: TextStyle(fontSize: 11.0, fontWeight: FontWeight.w600, color: Color(0xFFEF4444))),
                            ],
                          ),
                        ),
                      ),
                      const SizedBox(width: 6),
                      ZiSpringTap(
                        onTap: () => notifier.dismissFailedInput(sess.sessionId, opt.clientId),
                        child: Padding(
                          padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 3.5),
                          child: Text('删除', style: TextStyle(fontSize: 11.0, color: p.fgMuted)),
                        ),
                      ),
                    ],
                  ),
                ),
              )
            else if (sess.busy)
              ZiPendingInputBubble(
                item: ZiPendingItem(id: opt.clientId, requestId: opt.clientId, text: opt.text, mode: opt.mode, serverConfirmed: false, attachments: opt.attachments),
                palette: uiPal,
                maxWidth: widget.maxWidth * 0.85,
                aboveBubble: opt.attachments.isNotEmpty
                    ? _buildChatAttachmentStrip(opt.attachments, uiPal, notifier, sess.sessionId, widget.onOpenArtifact,
                        onOpenImage: widget.onOpenImage, clientId: opt.clientId, compact: true)
                    : null,
              )
            else
              _buildUserChatBubble(
                maxWidth: widget.maxWidth * 0.85,
                palette: p,
                uiPal: uiPal,
                notifier: notifier,
                fontScale: st.fontScale,
                sessionId: sess.sessionId,
                text: opt.text,
                attachments: opt.attachments,
                onOpenArtifact: widget.onOpenArtifact,
                onOpenImage: widget.onOpenImage,
                clientId: opt.clientId,
              ),
        ],
      ),
    );
  }
}

Widget _buildChatAttachmentStrip(
  List<DisplayAttachment> attachments,
  ZiUiPalette uiPal,
  MobileNotifier notifier,
  String? sessionId,
  void Function(ArtifactRef ref, String label) onOpenArtifact, {
  void Function(ZiMobileInspectImage image)? onOpenImage,
  String? clientId,
  bool compact = false,
}) {
  final imgAtts = [for (final a in attachments) if (a.kind == 'image') a];
  int imgIdx(DisplayAttachment att) {
    final idx = imgAtts.indexWhere((x) => identical(x, att));
    return idx >= 0 ? idx : 0;
  }

  return ZiUserAttachmentStrip(
    attachments: attachments,
    palette: uiPal,
    alignEnd: true,
    compact: compact,
    resolveBytesSync: (att) => notifier.cachedAttachmentBytesSync(
      att,
      clientId: clientId,
      imageIndex: imgIdx(att),
    ),
    loadBytes: sessionId == null ? null : (att) => notifier.loadAttachmentBytes(sessionId, att),
    iconBuilder: (icon, size, color) => ZiMobileIcon(switch (icon) { 'image' => 'photo', 'skill' => 'spark', _ => icon }, size: size, color: color),
    onTapAttachment: (att, bytes) {
      if (att.kind == 'image' && onOpenImage != null) {
        onOpenImage((title: att.title ?? '图片预览', ref: att.artifact, bytes: bytes, src: att.uri));
        return;
      }
      if (att.artifact != null) {
        onOpenArtifact(att.artifact!, att.title ?? att.kind);
      }
    },
  );
}
