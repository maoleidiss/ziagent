import 'dart:async';
import 'dart:convert';
import 'dart:io' show Directory, File;
import 'dart:math' as math;

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:file_selector/file_selector.dart';
import 'package:super_drag_and_drop/super_drag_and_drop.dart';
import 'package:super_sliver_list/super_sliver_list.dart';
import 'package:url_launcher/url_launcher.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart' as ui;

import '../l10n/strings.g.dart';
import '../protocol/models.dart';
import '../protocol/ipc_client.dart';
import '../platform/window_bridge.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'bot_avatar.dart';
import 'brand_avatar.dart';
import 'composer_bar.dart';
import 'composer_dock.dart';
import 'drag_out_attachment.dart';
import 'pending_input_bubble.dart';
import 'prompt_rail_navigator.dart';
import 'interaction_mode_rail.dart';
import 'episode_projection.dart';
import 'agent_chat_view.dart';
import 'rich_markdown.dart';
import 'selectable_area.dart';
import 'trace_timeline.dart';
import 'zi_controls.dart';

part 'conversation_cards.dart';
part 'episode_timeline.dart';
part 'episode_detail.dart';

/// 1:1 Open Design Rev 28 主对话区：
/// - 居中空会话态（`min(5/6, 47rem)` 字标 + 输入区），首条消息平滑转入 `calc(100% * 5 / 6)`（上限 `1200px`，窄屏 `100% + 16px` 内边距）对称画布；
/// - 底部输入区与三区 Dock 悬浮于对话流之上，搭配渐变柔和遮罩与 `--composer-reserve` 滚动留白，实现真实毛玻璃折射；
/// - 内部工具与 JSON 产物收归轻量 `ZiTraceTimeline`（支持 `R1/R2` 多轮分组与 `STOPPED` 状态清理），主对话仅展示结构化 Diff 汇总与非 JSON 交付产物。
class ZiConversationPane extends ConsumerStatefulWidget {
  const ZiConversationPane({
    super.key,
    required this.palette,
    required this.prefs,
    this.sessionId,
    this.focusedAgentId,
    this.itemsOverride,
    this.agentMentionName,
  });

  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final String? sessionId;
  final String? focusedAgentId;
  final List<DisplayItem>? itemsOverride;
  final String? agentMentionName;

  @override
  ConsumerState<ZiConversationPane> createState() => _ZiConversationPaneState();
}

class _ZiConversationPaneState extends ConsumerState<ZiConversationPane> {
  final ScrollController _scroll = ScrollController();
  final ListController _listCtrl = ListController();
  String? _scrollSessionId;
  int _lastItemCount = 0;
  int _lastPendingCount = 0;
  int _lastStreamSig = 0;
  bool _wasStreaming = false;
  bool _followBottom = true;
  final Map<String, double> _modeScrollOffsets = {};
  String? _scrollModeOf;
  String? _scrollSessionOf;
  bool _programmaticScroll = false;
  bool _scrolledAway = false;
  static const double _kRailWidth = 48.0;
  bool _railAwake = false;
  bool _railHovering = false;
  bool _loadingEarlier = false;
  double? _autoLoadExtent;
  int _autoLoadStableTicks = 0;
  Timer? _railHideTimer;
  List<DisplayItem>? _cachedItems;
  int _cachedItemsLen = -1;
  int _cachedItemsRev = -1;
  List<ZiGroupedTurn> _cachedTurns = const [];
  final _expandedEpisodes = <String, bool>{};
  final _selections = <String, ZiEpisodeSelection>{};
  String? _overlayAgentId;
  String? _overlayAgentLabel;
  List<ZiGroupedTurn>? _epCacheTurns;
  int _epCacheCount = -1;
  bool _epCacheLive = false;
  int _epCacheRev = -1;
  int _projectionRev = -1;
  int _projectionTickMs = 0;
  List<ZiEpisode>? _epCache;

  @override
  void initState() {
    super.initState();
    _scroll.addListener(_onScrollActivity);
  }

  void _onScrollActivity() {
    if (!_programmaticScroll) _wakeRail();
    _maybeAutoLoadEarlier();
  }

  /// 上翻接近顶部时自动加载更早历史（不再需要点击按钮）：一直往上翻即自然逐页加载。
  /// 程序内滚动（初始定位/跟随底部/回补 jumpTo）一律不触发：刚打开长会话时像素为 0
  /// 曾抢跑整段分页加载并与订阅唤醒并发重复建连，是历史会话打开缓慢的来源之一。
  void _maybeAutoLoadEarlier() {
    if (_loadingEarlier || _programmaticScroll || !_scroll.hasClients || widget.focusedAgentId != null) return;
    final pos = _scroll.position;
    // 已在底部跟随时无需回补历史；用户上翻后守卫会把 follow 置 false，不会挡住真实需求。
    if (_followBottom && pos.extentAfter <= 1.0) return;
    // 估算型列表在首帧/回补后还会修正 maxScrollExtent；等连续两次稳定再认作真实上翻，
    // 否则一次打开长会话就会串行拉取整段历史。
    final extent = pos.maxScrollExtent;
    final atTop = pos.pixels <= pos.minScrollExtent && pos.extentAfter > 1;
    if (!atTop && _autoLoadExtent != extent) {
      _autoLoadExtent = extent;
      _autoLoadStableTicks = 0;
      return;
    }
    if (!atTop && _autoLoadStableTicks < 2) {
      _autoLoadStableTicks++;
      return;
    }
    // 不再以跟随底部/总高拦截（曾把用户上翻误挡在门外）；完整加载为默认路径，这里仅兜底仍有窗口化偏移的会话，
    // 程序内初始定位由 _programmaticScroll 瞬态拦截避免打开瞬间抢跑。
    if (pos.pixels > 1200) return;
    final sid = widget.sessionId ?? ref.read(workbenchProvider).activeSessionId;
    if (sid == null) return;
    final view = ref.read(workbenchProvider).sessions[sid];
    if (view == null || !view.hasEarlierHistory) return;
    unawaited(_loadEarlierHistory(sid));
  }

  void _wakeRail() {
    _railHideTimer?.cancel();
    if (!_railAwake && mounted) setState(() => _railAwake = true);
    _railHideTimer = Timer(const Duration(milliseconds: 1700), () {
      if (mounted && !_railHovering && _railAwake) setState(() => _railAwake = false);
    });
  }

  void _setRailHovering(bool hovering) {
    if (_railHovering == hovering) return;
    _railHovering = hovering;
    if (hovering) { _wakeRail(); return; }
    _railHideTimer?.cancel();
    _railHideTimer = Timer(const Duration(milliseconds: 1100), () {
      if (mounted && !_railHovering && _railAwake) setState(() => _railAwake = false);
    });
  }

  void _jumpToTurn(int turnIndex) {
    if (!_scroll.hasClients || !_listCtrl.isAttached) return;
    _followBottom = false;
    _programmaticScroll = true;
    _listCtrl.animateToItem(index: turnIndex, scrollController: _scroll, alignment: 0.05, duration: (_) => const Duration(milliseconds: 240), curve: (_) => Curves.easeOutCubic);
    Future<void>.delayed(const Duration(milliseconds: 260), () {
      _programmaticScroll = false;
      if (!mounted || !_scroll.hasClients) return;
      _followBottom = _scroll.position.extentAfter <= 0;
      _setScrolledAway(!_followBottom);
    });
    _wakeRail();
  }

  List<ZiEpisode> _episodesFor(List<ZiGroupedTurn> turns, int visibleCount, bool live, int revision) {
    if (identical(_epCacheTurns, turns) && _epCacheCount == visibleCount && _epCacheLive == live && _epCacheRev == revision && _epCache != null) {
      return _epCache!;
    }
    final r = buildZiEpisodes(turns, turnLimit: visibleCount, liveTail: live, previous: _epCache);
    _epCacheTurns = turns;
    _epCacheCount = visibleCount;
    _epCacheLive = live;
    _epCacheRev = revision;
    _epCache = r;
    return r;
  }

  List<ZiGroupedTurn> _turnsFor(List<DisplayItem> items, int revision, {bool allowStale = false}) {
    if (allowStale && _cachedItemsRev == revision && _cachedItemsLen == items.length) return _cachedTurns;
    if (identical(_cachedItems, items) && _cachedItemsLen == items.length && _cachedItemsRev == revision) return _cachedTurns;
    _cachedItems = items;
    _cachedItemsLen = items.length;
    _cachedItemsRev = revision;
    return _cachedTurns = ziGroupDisplayTurns(items, isStoppedText: _isStoppedMarkerText);
  }

  @override
  void dispose() {
    _railHideTimer?.cancel();
    _scroll.removeListener(_onScrollActivity);
    _listCtrl.dispose();
    _scroll.dispose();
    super.dispose();
  }

  void _setScrolledAway(bool away) {
    if (_scrolledAway == away || !mounted) return;
    setState(() => _scrolledAway = away);
  }

  void _jumpToBottomNow() {
    if (!_scroll.hasClients) return;
    _followBottom = true;
    _setScrolledAway(false);
    ziJumpScrollToBottom(_scroll, (v) => _programmaticScroll = v);
  }

  Future<void> _loadEarlierHistory(String sid) async {
    if (_loadingEarlier) return;
    setState(() => _loadingEarlier = true);
    final hasPos = _scroll.hasClients;
    final prevExtent = hasPos ? _scroll.position.maxScrollExtent : 0.0;
    final prevPixels = hasPos ? _scroll.position.pixels : 0.0;
    _followBottom = false;
    try {
      final loaded = await ref.read(workbenchProvider.notifier).loadMoreHistory(sid, limit: 400);
      if (loaded && mounted) {
        // 本页应用后后台预取下一页：继续上翻时直接命中缓存。
        Future.delayed(const Duration(milliseconds: 250), () {
          if (mounted) unawaited(ref.read(workbenchProvider.notifier).prefetchEarlierHistory(sid));
        });
      }
      if (loaded && mounted && _scroll.hasClients) {
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (!mounted || !_scroll.hasClients || _scrollSessionId != sid || _followBottom) return;
          final nextExtent = _scroll.position.maxScrollExtent;
          final delta = nextExtent - prevExtent;
          if (delta > 0) {
            _programmaticScroll = true;
            _scroll.jumpTo((prevPixels + delta).clamp(0.0, _scroll.position.maxScrollExtent));
            _setScrolledAway(_scroll.position.extentAfter > 0);
            _programmaticScroll = false;
          }
        });
      }
    } finally {
      if (mounted) setState(() => _loadingEarlier = false);
    }
  }

  void _maybeScrollBottom(List<DisplayItem> items, bool streaming, int streamSig, int pendingCount) {
    final count = items.length;
    final grewItems = count > _lastItemCount;
    final grewPending = pendingCount > _lastPendingCount;
    final streamChanged = streaming && streamSig != _lastStreamSig;
    final settledJustNow = _wasStreaming && !streaming;
    _lastItemCount = count;
    _lastPendingCount = pendingCount;
    _lastStreamSig = streamSig;
    _wasStreaming = streaming;
    // 以实际位置为准兜底：用户已上翻远离底部时（extentAfter 较大）绝不强制拉回，
    // 即使跟随标志因个别滚动路径漏更新仍为 true；贴近底部时才自动跟底。
    final nearBottom = !_scroll.hasClients || _scroll.position.extentAfter <= 120.0;
    if (_followBottom && nearBottom && (grewItems || grewPending || streamChanged || settledJustNow)) {
      ziScheduleJumpToBottom(
        isActive: () => mounted && _followBottom,
        ctrl: _scroll,
        setProgrammatic: (v) => _programmaticScroll = v,
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final activeId = widget.sessionId ?? ref.watch(workbenchProvider.select((s) => s.activeSessionId));
    final hostItems = ref.watch(workbenchProvider.select((s) => activeId != null ? (s.sessions[activeId]?.items ?? const <DisplayItem>[]) : const <DisplayItem>[]));
    final subagents = activeId != null ? ref.watch(workbenchProvider.select((s) => s.sessions[activeId]?.subagents ?? const <SubagentView>[])) : const <SubagentView>[];
    SubagentView? focusedSub;
    if (widget.focusedAgentId != null) {
      for (final a in subagents) {
        if (a.agentId == widget.focusedAgentId) {
          focusedSub = a;
          break;
        }
      }
    }
    final items = widget.itemsOverride ?? (widget.focusedAgentId != null ? (focusedSub?.items ?? const <DisplayItem>[]) : hostItems);
    final pendingInputs = ref.watch(workbenchProvider.select((s) => activeId != null ? (s.sessions[activeId]?.pendingInputs ?? const <PendingInputView>[]) : const <PendingInputView>[]));
    final optInputs = ref.watch(workbenchProvider.select((s) => activeId != null ? (s.optimisticInputs[activeId] ?? const <OptimisticInput>[]) : const <OptimisticInput>[]));
    final hostStreaming = ref.watch(workbenchProvider.select((s) {
      final cur = activeId != null ? s.sessions[activeId] : null;
      return cur != null &&
          (cur.busy || cur.partialText.isNotEmpty || cur.partialReasoningSummary.isNotEmpty || cur.activeTools.isNotEmpty || cur.planningTools.isNotEmpty);
    }));
    final hasStreaming = widget.focusedAgentId != null && focusedSub != null
        ? (focusedSub.busy || focusedSub.partialText.isNotEmpty || focusedSub.partialReasoningSummary.isNotEmpty || focusedSub.activeTools.isNotEmpty)
        : hostStreaming;
    if (activeId != _scrollSessionId) {
      _scrollSessionId = activeId;
      _followBottom = true;
      _scrolledAway = false;
      _lastItemCount = items.length;
      _lastPendingCount = 0;
      _lastStreamSig = 0;
      _wasStreaming = hasStreaming;
      _expandedEpisodes.clear();
      _selections.clear();
      _projectionRev = -1;
      _projectionTickMs = 0;
      _autoLoadExtent = null;
      _autoLoadStableTicks = 0;
      _epCache = null;
      _epCacheTurns = null;
      _epCacheCount = -1;
      _epCacheRev = -1;
      _overlayAgentId = null;
      _overlayAgentLabel = null;
      if (items.isNotEmpty || hasStreaming) {
        ziScheduleJumpToBottom(
          isActive: () => mounted && _followBottom && _scrollSessionId == activeId,
          ctrl: _scroll,
          setProgrammatic: (v) => _programmaticScroll = v,
        );
      }
    }
    ref.listen<({String sid, int count, int pending, bool active, int sig})>(
      workbenchProvider.select((s) {
        final cur = activeId != null ? s.sessions[activeId] : null;
        final optLen = activeId != null ? (s.optimisticInputs[activeId]?.length ?? 0) : 0;
        if (cur == null) return (sid: activeId ?? '', count: 0, pending: optLen, active: false, sig: 0);
        final active = cur.busy || cur.partialText.isNotEmpty || cur.partialReasoningSummary.isNotEmpty || cur.activeTools.isNotEmpty || cur.planningTools.isNotEmpty;
        final sig = cur.partialText.length ^
            (cur.partialReasoningSummary.length << 8) ^
            (cur.activeTools.length << 16) ^
            (cur.planningTools.length << 20) ^
            (cur.busy ? 1 : 0);
        return (sid: cur.sessionId, count: cur.items.length, pending: cur.pendingInputs.length + optLen, active: active, sig: sig);
      }),
      (_, next) {
        final curItems = activeId != null ? (ref.read(workbenchProvider).sessions[activeId]?.items ?? const <DisplayItem>[]) : const <DisplayItem>[];
        if (curItems.isNotEmpty || next.pending > 0 || next.active) {
          _maybeScrollBottom(curItems, next.active, next.sig, next.pending);
        }
      },
    );
    final pendingQuestion = ref.watch(workbenchProvider.select((s) => activeId != null ? s.sessions[activeId]?.pendingQuestion : null));
    final hostErrorMsg = ref.watch(workbenchProvider.select((s) => activeId != null ? s.sessions[activeId]?.error : null));
    final errorMsg = widget.focusedAgentId != null ? (focusedSub?.error ?? hostErrorMsg) : hostErrorMsg;
    final outcomeMsg = ref.watch(workbenchProvider.select((s) => activeId != null ? s.sessions[activeId]?.outcome : null));
    final localRetryError = ref.watch(workbenchProvider.select((s) => activeId != null ? s.sessionRetryErrors[activeId] : null));
    final failedOutcome = (!hasStreaming && (errorMsg == null || errorMsg.trim().isEmpty) && outcomeMsg != null && outcomeMsg.startsWith('执行失败：'))
        ? outcomeMsg
        : null;
    final connError = ref.watch(workbenchProvider.select((s) => s.connectionError));
    final rawSessionErr = (errorMsg != null && errorMsg.trim().isNotEmpty)
        ? errorMsg
        : ((localRetryError != null && localRetryError.trim().isNotEmpty) ? localRetryError : failedOutcome);
    final bannerError = connError ?? rawSessionErr;
    final hasTodo = ref.watch(workbenchProvider.select((s) {
      final cur = activeId != null ? s.sessions[activeId] : null;
      return cur != null && cur.todo != null && cur.todo!.flatSteps.isNotEmpty;
    }));
    final hasDock = ref.watch(workbenchProvider.select((s) {
      final cur = activeId != null ? s.sessions[activeId] : null;
      if (cur == null) return false;
      return (cur.todo != null && cur.todo!.flatSteps.isNotEmpty) ||
          cur.activeJobs.isNotEmpty ||
          cur.agents.any((a) => a['busy'] == true);
    }));
    final hasAttachments = ref.watch(workbenchProvider.select((s) => activeId != null && (s.attachments[activeId]?.isNotEmpty ?? false)));

    final committedClientIds = optInputs.isEmpty
        ? const <String>{}
        : <String>{
            for (final it in items)
              if (it.kind == 'user' && it.clientId != null) it.clientId!,
          };
    final serverPendingReqIds = optInputs.isEmpty
        ? const <String>{}
        : <String>{
            for (final item in pendingInputs)
              if (item.requestId != null) item.requestId!,
          };
    final inlinePending = <ZiPendingItem>[
      for (final item in pendingInputs)
        ZiPendingItem(
          id: item.id,
          requestId: item.requestId,
          text: item.text,
          mode: item.mode,
          serverConfirmed: true,
          attachments: item.attachments,
          modes: item.modes,
        ),
      for (final opt in optInputs)
        if (!committedClientIds.contains(opt.clientId) && !serverPendingReqIds.contains(opt.clientId))
          ZiPendingItem(
            id: opt.clientId,
            requestId: opt.clientId,
            text: opt.text,
            mode: opt.mode,
            serverConfirmed: false,
            attachments: _pendingLocalToDisplayAttachments(opt.attachments),
            modes: opt.modes,
          ),
    ];

    final p = widget.palette;
    final activeBot = ref.watch(workbenchProvider.select((s) => s.botForSession(activeId)));
    final isWaitingSnapshot = activeId != null &&
        ref.watch(workbenchProvider.select((s) => s.sessions[activeId] == null && !s.isFreshNewSession(activeId)));
    if (isWaitingSnapshot) {
      // 等待后端快照期间不再整片空白：加载中显示指示，唤醒失败（被其他进程占用等）
      // 显示会话级错误与重试入口——此前 SizedBox.expand() 静默吞掉失败，历史会话永远打不开。
      final wakeError = localRetryError;
      final en = widget.prefs.language == 'en';
      return Center(
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 520),
          child: Padding(
            padding: const EdgeInsets.all(24),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                if (wakeError != null) ...[
                  ZiErrorBanner(message: wakeError, palette: p),
                  const SizedBox(height: 16),
                  ZiButton(
                    label: en ? 'Retry loading session' : '重试加载会话',
                    palette: p,
                    onTap: () => unawaited(ref.read(workbenchProvider.notifier).openExistingSession(sessionId: activeId)),
                  ),
                ] else ...[
                  ZiIcon('spark', size: 22, color: p.brand),
                  const SizedBox(height: 14),
                  Text(
                    en ? 'Loading session…' : '正在加载会话…',
                    style: TextStyle(fontSize: 13, color: p.muted),
                  ),
                ],
              ],
            ),
          ),
        ),
      );
    }
    final isHome = widget.focusedAgentId == null && items.isEmpty && !hasStreaming && inlinePending.isEmpty && pendingQuestion == null;

    if (isHome) {
      return KeyedSubtree(
        key: const ValueKey('conv-home'),
        child: LayoutBuilder(
          builder: (context, box) {
            final isNarrow = box.maxWidth <= 780;
            final hPad = box.maxWidth < 520 ? 12.0 : (isNarrow ? 16.0 : 0.0);
            final availW = math.max(180.0, box.maxWidth - hPad * 2);
            final homeWidth = isNarrow ? availW : math.min(box.maxWidth * 5.0 / 6.0, 752.0);
            final minHero = math.min(180.0, availW);
            final heroW = (box.maxWidth * 0.58)
                .clamp(minHero, math.max(minHero, math.min(680.0, availW)))
                .toDouble();
            final topPad = (box.maxHeight * 0.04).clamp(12.0, 48.0);
            final botPad = (box.maxHeight * 0.12).clamp(28.0, 110.0);
            return Center(
              child: SingleChildScrollView(
                padding: EdgeInsets.fromLTRB(hPad, topPad, hPad, botPad),
                child: SizedBox(
                  width: homeWidth,
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      if (activeBot != null)
                        ZiCrossfadeEntrance(
                          offsetY: 14,
                          duration: const Duration(milliseconds: 240),
                          child: _BotWelcomeHero(
                            bot: activeBot,
                            palette: p,
                            lang: widget.prefs.language,
                            onPromptTap: (text) => ref.read(workbenchProvider.notifier).submitMessage(text, sessionId: activeId),
                          ),
                        )
                      else
                        ZiCrossfadeEntrance(
                          offsetY: 14,
                          duration: const Duration(milliseconds: 260),
                          child: ZiHomeWordmark(color: p.homeTitleColor, width: heroW),
                        ),
                      SizedBox(height: (box.maxHeight * 0.036).clamp(22.0, 34.0)),
                      if (connError != null) ...[
                        ZiErrorBanner(
                          message: connError,
                          palette: p,
                          actionLabel: '重新连接',
                          onAction: () => ref.read(workbenchProvider.notifier).reconnect(),
                        ),
                        if (ref.read(workbenchProvider).isWslBackend)
                          Padding(
                            padding: const EdgeInsets.only(bottom: 10),
                            child: Align(
                              alignment: Alignment.center,
                              child: ZiButton(
                                label: widget.prefs.language == 'en' ? 'Switch back to Windows Local' : '切换回 Windows 本机后端',
                                palette: p,
                                onTap: () => unawaited(ref.read(workbenchProvider.notifier).switchBackend('local')),
                              ),
                            ),
                          ),
                      ]
                      else if (rawSessionErr != null)
                        ZiErrorBanner(message: rawSessionErr, palette: p),
                      ZiCrossfadeEntrance(
                        offsetY: 16,
                        duration: const Duration(milliseconds: 280),
                        child: _ComposerSlot(palette: p, prefs: widget.prefs, isHome: true, sessionId: activeId, agentMentionName: widget.agentMentionName, focusedAgentId: widget.focusedAgentId),
                      ),
                      ZiComposerStatusRow(palette: p, prefs: widget.prefs, sessionId: activeId, isHome: true),
                    ],
                  ),
                ),
              ),
            );
          },
        ),
      );
    }

    final viewRevision = ref.watch(
      workbenchProvider.select((s) => activeId != null ? (s.sessions[activeId]?.eventRevision ?? 0) : 0),
    );
    // 流式期间事件版本每个分片都变；投影是 O(会话规模)，限到约 8 fps，
    // 尾项仍由独立流式卡片呈现，不必为每个 token 重算整段历史。
    final nowMs = DateTime.now().millisecondsSinceEpoch;
    final throttled = hasStreaming && viewRevision != _projectionRev && nowMs - _projectionTickMs < 120;
    if (!throttled) {
      _projectionRev = viewRevision;
      _projectionTickMs = nowMs;
    }
    final projectionRev = _projectionRev;
    final turns = _turnsFor(items, projectionRev, allowStale: throttled);
    final itemsOffset = ref.watch(workbenchProvider.select((s) => activeId != null ? (s.sessions[activeId]?.itemsOffset ?? 0) : 0));
    final hasEarlierHistory = activeId != null && widget.focusedAgentId == null && itemsOffset > 0;
    final isCompacting = ref.watch(
      workbenchProvider.select((s) {
        if (activeId == null) return false;
        final cur = s.sessions[activeId];
        final fid2 = widget.focusedAgentId;
        if (fid2 != null) {
          for (final x in cur?.subagents ?? const <SubagentView>[]) {
            if (x.agentId == fid2) return x.compaction?.status == 'running';
          }
          return false;
        }
        return cur?.compaction?.status == 'running';
      }),
    );
    final leadingCount = hasEarlierHistory ? 1 : 0;
    final timelineMode = widget.prefs.chatViewMode == 'timeline';
    final separateTail = hasStreaming && !timelineMode;
    final mergeTailTurn = separateTail && turns.isNotEmpty && turns.last.canMergeIntoLive;
    final visibleTurnCount = mergeTailTurn ? turns.length - 1 : turns.length;
    final episodes = timelineMode ? _episodesFor(turns, visibleTurnCount, hasStreaming, projectionRev) : const <ZiEpisode>[];
    final entryCount = timelineMode ? episodes.length : visibleTurnCount;
    final totalEntries = leadingCount +
        entryCount +
        (isCompacting ? 1 : 0) +
        (separateTail ? 1 : 0) +
        inlinePending.length +
        (pendingQuestion != null ? 1 : 0) +
        (bannerError != null ? 1 : 0);

    return KeyedSubtree(
      key: ValueKey('conv-thread-${activeId ?? ''}'),
      child: LayoutBuilder(
        builder: (context, box) {
          final availW = math.max(200.0, box.maxWidth - _kRailWidth);
          final isNarrow = availW <= 780;
          final sidePad = isNarrow ? (availW < 460 ? 10.0 : 16.0)
              : timelineMode ? math.max(22.0, (availW - 1320) / 2)
              : math.max(18.0, (availW - math.min(availW * 5.0 / 6.0, 1200.0)) * 0.5);
          // 右侧常驻竖条的预留宽折半分入两侧留白：左右内缩对称、视觉间隙一致，
          // 竖条悬浮在右侧空隙内，不再让内容区右间隙比左间隙多出一竖宽。
          final inset = math.max(sidePad + _kRailWidth / 2, 36.0);
          final threadWidth = math.max(160.0, box.maxWidth - inset * 2);
          final topPad = (box.maxHeight * 0.022).clamp(12.0, 22.0);
          final reserveBottom = (hasTodo ? 164.0 : (hasDock ? 136.0 : 108.0)) + (hasAttachments ? 68.0 : 0.0);
          // 双模式切换衔接：按会话分别记住传统与时间线各自的滚动位置，
          // 来回切换时各回各的位置；首次进时间线且无记录时落在最新处。
          final scrollMode = timelineMode ? 'timeline' : 'classic';
          if (_scrollSessionOf == activeId && _scrollModeOf != null && _scrollModeOf != scrollMode) {
            if (_scroll.hasClients) {
              _modeScrollOffsets['$activeId|$_scrollModeOf'] = _scroll.position.pixels;
            }
            final savedOffset = _modeScrollOffsets['$activeId|$scrollMode'];
            WidgetsBinding.instance.addPostFrameCallback((_) {
              if (!mounted || !_scroll.hasClients || _scrollModeOf != scrollMode || _scrollSessionOf != activeId) return;
              final pos = _scroll.position;
              _programmaticScroll = true;
              try {
                pos.jumpTo((savedOffset ?? pos.maxScrollExtent).clamp(0.0, pos.maxScrollExtent));
                _followBottom = pos.extentAfter <= 0;
                _setScrolledAway(!_followBottom);
              } finally {
                _programmaticScroll = false;
              }
            });
          }
          _scrollSessionOf = activeId;
          _scrollModeOf = scrollMode;

          return Stack(
            children: [
              Positioned.fill(
                child: ZiScrollFollowGuard(
                  isProgrammatic: () => _programmaticScroll,
                  onState: (follow, dist) {
                    if (follow != null) _followBottom = follow;
                    if (dist != null) _setScrolledAway(dist > 0);
                  },
                  child: ZiCrossfadeEntrance(
                    key: ValueKey('conv-list-anim-${activeId ?? ''}'),
                    offsetY: 3,
                    duration: const Duration(milliseconds: 145),
                    child: SuperListView.builder(
                          key: ValueKey('conv-list-${activeId ?? ''}'),
                        listController: _listCtrl,
                        controller: _scroll,
                        cacheExtent: 480.0,
                        // 离屏层收敛：关掉列表逐项默认 RepaintBoundary，改为按需保留——
                        // 流式尾项 / 重内容回合在 itemBuilder 内显式包边界，静态文本/思考项不包。
                        addRepaintBoundaries: false,
                        // 箭头显示时给列表底部多留 36px 空白条：箭头固定悬在这条空白区，最后一行文字永远在其上方，不会被遮挡。
                        padding: EdgeInsets.fromLTRB(inset, topPad, inset, reserveBottom + (_scrolledAway ? 36.0 : 0.0)),
                        itemCount: totalEntries,
                        itemBuilder: (context, idx) {
                          if (hasEarlierHistory && idx == 0) {
                            // 尾窗可能只有一个折叠的工具回合，不产生滚动事件；保留显式翻页和失败重试入口。
                            final en = widget.prefs.language == 'en';
                            return Center(child: ZiButton(
                              key: const ValueKey('load-earlier-history'),
                              palette: p, enabled: !_loadingEarlier,
                              onTap: () => _loadEarlierHistory(activeId),
                              label: _loadingEarlier ? (en ? 'Loading…' : '正在加载…')
                                  : (en ? 'Load earlier messages' : '加载更早的消息'),
                            ));
                          }
                          final turnIdx = idx - leadingCount;
                          if (timelineMode && turnIdx < episodes.length) {
                            final ep = episodes[turnIdx];
                            final latest = turnIdx == episodes.length - 1;
                            final open = _expandedEpisodes[ep.id] ?? (ep.running || latest);
                            return ZiEpisodeTimelineNode(
                                key: ValueKey(ep.id),
                                episode: ep,
                                isFirst: turnIdx == 0,
                                isLast: latest,
                                agentSub: ep.running ? focusedSub : null,
                                sessionId: activeId,
                                palette: p,
                                prefs: widget.prefs,
                                heightLimit: ((box.maxHeight - reserveBottom) * 0.68).clamp(220.0, 488.0),
                                expanded: open,
                                selection: _selections[ep.id] ?? const ZiEpisodeSelection(),
                                onToggle: () => setState(() => _expandedEpisodes[ep.id] = !open),
                                onSelect: (next) => setState(() => _selections[ep.id] = next),
                                onOpenAgentOverlay: (id, label) => setState(() {
                                  _overlayAgentId = id;
                                  _overlayAgentLabel = label;
                                }),
                            );
                          }
                          if (!timelineMode && turnIdx < visibleTurnCount) {
                            final t = turns[turnIdx];
                            final prevWasAgent = turnIdx > 0 && !turns[turnIdx - 1].isUser && !turns[turnIdx - 1].isDivider;
                            final isInProgress = hasStreaming && turnIdx == visibleTurnCount - 1 && !t.isUser && !t.isDivider;
                            final isLatestCompleted = !hasStreaming && turnIdx == visibleTurnCount - 1 && !t.isUser && !t.isDivider;
                            final turnKey = t.isUser
                                ? 'u-${t.userItem?.messageId ?? t.userItem?.clientId ?? turnIdx}'
                                : 'a-$turnIdx';
                            final turnWidget = _TurnWidget(
                              turn: t,
                              sessionId: activeId,
                              prevWasAgent: prevWasAgent,
                              isInProgress: isInProgress,
                              isLatestCompleted: isLatestCompleted,
                              threadWidth: threadWidth,
                              palette: p,
                              prefs: widget.prefs,
                            );
                            // 离屏层收敛：仅流式进行中尾轮与重内容（图片/代码块/工具卡）回合保留边界，
                            // 纯文本/纯思考（reasoning_summary）回合不包，避免逐项 RGBA 离屏缓冲。
                            final needsBoundary = isInProgress || _turnNeedsRepaintBoundary(t);
                            return KeyedSubtree(
                              key: ValueKey(turnKey),
                              child: needsBoundary ? RepaintBoundary(child: turnWidget) : turnWidget,
                            );
                          }
                          var rem = turnIdx - entryCount;
                          if (isCompacting) {
                            if (rem == 0) {
                              return KeyedSubtree(
                                key: ValueKey('compacting-${activeId ?? ''}'),
                                child: _CompactionHairlineDivider(
                                  palette: p,
                                  running: true,
                                  lang: widget.prefs.language,
                                ),
                              );
                            }
                            rem--;
                          }
                          if (separateTail) {
                            if (rem == 0) {
                              // 流式尾项是消息流里少数保留离屏层的位置（列表已关逐项默认边界，此处为其唯一边界）。
                              return RepaintBoundary(
                                key: ValueKey('streaming-${activeId ?? ''}'),
                                child: ZiCrossfadeEntrance(
                                  offsetY: 6,
                                  duration: const Duration(milliseconds: 180),
                                  child: _StreamingTailCard(
                                    palette: p,
                                    prefs: widget.prefs,
                                    sessionId: activeId,
                                    agentSub: widget.focusedAgentId != null ? focusedSub : null,
                                    inProgressTurn: mergeTailTurn ? turns.last : null,
                                  ),
                                ),
                              );
                            }
                            rem--;
                          }
                          if (rem < inlinePending.length) {
                            final pend = inlinePending[rem];
                            final notifier = ref.read(workbenchProvider.notifier);
                            final pendBubble = ZiPendingInputBubble(
                              item: pend,
                              threadWidth: threadWidth,
                              palette: p,
                              lang: widget.prefs.language,
                              aboveBubble: pend.attachments.isNotEmpty
                                  ? _buildUserAttachmentStrip(
                                      attachments: pend.attachments,
                                      clientId: pend.requestId,
                                      sessionId: activeId,
                                      palette: p,
                                      lang: widget.prefs.language,
                                      notifier: notifier,
                                      compact: true,
                                    )
                                  : null,
                            );
                            return KeyedSubtree(
                              key: ValueKey('pend-${pend.requestId ?? pend.id}'),
                              // 待发气泡仅图片附件（重内容）保留离屏层，纯文本气泡不包。
                              child: pend.attachments.any((a) => a.kind == 'image')
                                  ? RepaintBoundary(child: pendBubble)
                                  : pendBubble,
                            );
                          }
                          rem -= inlinePending.length;
                          if (pendingQuestion != null) {
                            if (rem == 0) {
                              return ZiCrossfadeEntrance(
                                offsetY: 8,
                                duration: const Duration(milliseconds: 190),
                                child: _QuestionCard(question: pendingQuestion, sessionId: activeId, palette: p, prefs: widget.prefs),
                              );
                            }
                            rem--;
                          }
                          if (connError != null) {
                            return ZiErrorBanner(
                              message: connError,
                              palette: p,
                              actionLabel: '重新连接',
                              onAction: () => ref.read(workbenchProvider.notifier).reconnect(),
                            );
                          }
                          String? retryPrompt;
                          var retryModes = const <String>[];
                          if (failedOutcome != null || (localRetryError != null && localRetryError.trim().isNotEmpty)) {
                            for (var ti = turns.length - 1; ti >= 0; ti--) {
                              final u = turns[ti].userItem;
                              if (turns[ti].isUser && u != null && (u.text.trim().isNotEmpty || u.modes.isNotEmpty) && !_isStoppedMarkerText(u.text)) {
                                retryPrompt = u.text.trim();
                                retryModes = u.modes;
                                break;
                              }
                            }
                          }
                          return ZiErrorBanner(
                            message: bannerError ?? '',
                            palette: p,
                            actionLabel: retryPrompt != null ? '重试' : null,
                            onAction: retryPrompt != null
                                ? () => ref.read(workbenchProvider.notifier).submitMessage(retryPrompt!, cmds: retryModes, sessionId: activeId)
                                : null,
                          );
                        },
                      ),
                    ),
                  ),
                ),
              if (timelineMode && _overlayAgentId != null)
                Positioned.fill(
                  child: GestureDetector(
                    onTap: () => setState(() => _overlayAgentId = null),
                    child: Container(
                      color: const Color(0x2E000000),
                      alignment: Alignment.center,
                      padding: const EdgeInsets.all(18),
                      child: GestureDetector(
                        onTap: () {},
                        child: ConstrainedBox(
                          constraints: const BoxConstraints(maxWidth: 780, maxHeight: 760),
                          child: _EpisodeSidePanel(
                            title: '${widget.prefs.language == 'en' ? 'Subagent' : '子代理'} · ${_overlayAgentLabel ?? _overlayAgentId}',
                            palette: p,
                            prefs: widget.prefs,
                            onClose: () => setState(() => _overlayAgentId = null),
                            child: Consumer(
                              builder: (_, ref2, ignored) => ZiAgentChatView(
                                session: ref2.watch(workbenchProvider.select((s) => s.sessions[activeId])),
                                focusedAgentId: _overlayAgentId,
                                palette: p,
                                prefs: widget.prefs,
                              ),
                            ),
                          ),
                        ),
                      ),
                    ),
                  ),
                ),
              Positioned(
                right: 0,
                top: 0,
                bottom: 0,
                width: _kRailWidth,
                child: ZiInteractionModeRail(palette: p, prefs: widget.prefs),
              ),
              if (!timelineMode && turns.any((t) => t.isUser && t.userItem != null))
                Positioned(
                  right: 6,
                  top: topPad + 64,
                  bottom: math.max(82.0, reserveBottom - 44.0),
                  width: math.min(280.0, math.max(36.0, box.maxWidth - 16.0)),
                  child: ZiPromptRailNavigator(
                    entries: [
                      for (var i = 0, ord = 0; i < visibleTurnCount; i++)
                        if (turns[i].isUser && turns[i].userItem != null)
                          (
                            itemIndex: leadingCount + i,
                            ord: ++ord,
                            preview: ZiPromptRailNavigator.formatPreview(
                              turns[i].userItem!.text,
                              fallbackTitle: turns[i].userItem!.attachments.isNotEmpty
                                  ? turns[i].userItem!.attachments.first.title
                                  : null,
                            ),
                          ),
                    ],
                    listController: _listCtrl,
                    palette: p,
                    prefs: widget.prefs,
                    awake: _railAwake || _railHovering,
                    onHoverChanged: _setRailHovering,
                    onSelectItem: _jumpToTurn,
                  ),
                ),
              if (_scrolledAway)
                // 纯图标回到底部按钮：细线箭头无底无边，固定悬在底部空白条（reserveBottom+4 起、28 高）内，与正文区隔开。
                Positioned(
                  right: inset + 6,
                  bottom: reserveBottom + 4,
                  child: ZiCrossfadeEntrance(
                    offsetY: 8,
                    duration: const Duration(milliseconds: 170),
                    child: ZiHoverTap(
                      pressScale: 0.94,
                      hoverScale: 1.03,
                      onTap: _jumpToBottomNow,
                      builder: (_, hovered, _) => SizedBox(
                        width: 28,
                        height: 28,
                        child: Center(
                          child: ZiIcon('down', size: 16, color: hovered ? p.brand : p.muted),
                        ),
                      ),
                    ),
                  ),
                ),
              Positioned(
                left: 0,
                right: 0,
                bottom: 0,
                child: Stack(
                  alignment: Alignment.bottomCenter,
                  children: [
                    Positioned.fill(
                      child: IgnorePointer(
                        child: DecoratedBox(
                          decoration: BoxDecoration(
                            gradient: LinearGradient(
                              begin: Alignment.topCenter,
                              end: Alignment.bottomCenter,
                              stops: const [0.0, 0.56, 1.0],
                              colors: p.isDark
                                  ? (p.presetId == 'pureBlack'
                                      ? const [Color(0x00090909), Color(0x52090909), Color(0x9E090909)]
                                      : const [Color(0x0012151C), Color(0x5212151C), Color(0x9E12151C)])
                                  : [
                                      p.paper.withValues(alpha: 0.0),
                                      p.paper.withValues(alpha: 0.24),
                                      p.paper.withValues(alpha: 0.52),
                                    ],
                            ),
                          ),
                        ),
                      ),
                    ),
                    Padding(
                      padding: const EdgeInsets.only(top: 6, bottom: 7),
                      child: Column(
                        mainAxisSize: MainAxisSize.min,
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: [
                          // 输入栏与传统模式一致：内容区全宽居中，不再叠头像与窄宽上限。
                          Padding(
                            padding: EdgeInsets.symmetric(horizontal: inset),
                            child: Center(
                              child: SizedBox(
                                width: threadWidth,
                                child: _ComposerSlot(palette: p, prefs: widget.prefs, isHome: false, sessionId: activeId, agentMentionName: widget.agentMentionName, focusedAgentId: widget.focusedAgentId),
                              ),
                            ),
                          ),

                          // 状态行横贯窗宽：左项贴窗左、右项贴窗右，不再随输入栏与内容区一起内缩。
                          ZiComposerStatusRow(palette: p, prefs: widget.prefs, sessionId: activeId, focusedAgentId: widget.focusedAgentId),
                        ],
                      ),
                    ),
                  ],
                ),
              ),
            ],
          );
        },
      ),
    );
  }
}

/// 会话引用载荷判定：会话行、已存会话行与会话标签可拖入输入框引用（群组/预览标签不引用）。
bool _isSessionQuotePayload(ZiPaneDragPayload d) =>
    d.kind == 'session' || d.kind == 'saved' || (d.kind == 'tab' && d.content?.kind == SplitPaneKind.session);

String _capSessionQuote(String md, {int maxChars = 12000}) {
  if (md.length <= maxChars) return md;
  final head = md.substring(0, 4000);
  final tail = md.substring(md.length - (maxChars - 4000));
  return '$head\n\n…（中间省略，全文 ${md.length} 字符）…\n\n$tail';
}

/// 拖拽引用会话到输入框：把该会话导出为 Markdown 写成附件挂到当前草稿，
/// 发送时正文自动带上引用内容（附件通道既有渲染/持久化/提交链路）。
Future<void> _quoteDroppedSession(WidgetRef ref, String? targetSid, ZiPaneDragPayload payload) async {
  final notifier = ref.read(workbenchProvider.notifier);
  final wb = ref.read(workbenchProvider);
  final sid = targetSid ?? wb.activeSessionId;
  if (sid == null) {
    notifier.showToast('尚未连接 ZiAgent 守护进程');
    return;
  }
  final title = payload.title.trim().isNotEmpty ? payload.title.trim() : '会话';
  String? md;
  String? refId;
  if (payload.kind == 'saved') {
    refId = payload.savedName;
    final entry = wb.savedSessions.cast<SavedSessionEntry?>().firstWhere(
      (e) => e != null && e.name == payload.savedName,
      orElse: () => null,
    );
    if (entry != null) md = await notifier.exportSavedSessionMarkdown(entry, fallbackTitle: title);
  } else {
    refId = payload.sessionId;
    if (payload.sessionId != null && payload.sessionId == sid) {
      notifier.showToast('不能引用当前会话本身');
      return;
    }
    if (payload.sessionId != null) {
      md = notifier.exportSessionMarkdown(payload.sessionId!);
      if (md.trim().isEmpty) {
        final entry = wb.savedSessions.cast<SavedSessionEntry?>().firstWhere(
          (e) => e != null && (e.sessionId == payload.sessionId || e.name == payload.sessionId),
          orElse: () => null,
        );
        if (entry != null) md = await notifier.exportSavedSessionMarkdown(entry, fallbackTitle: title);
      }
    }
  }
  if (md == null || md.trim().isEmpty) {
    notifier.showToast('该会话内容为空，无法引用');
    return;
  }
  final excerpt = _capSessionQuote(md);
  final body = '# 引用会话「$title」\n\n会话 ID：${refId ?? ''}\n\n$excerpt\n';
  try {
    final wsRoot = wb.workspace.trim();
    final dirPath = wsRoot.isEmpty ? '${Directory.systemTemp.path}/ziagent-session-quotes' : '$wsRoot/.ziagent/session-quotes';
    final dir = Directory(dirPath);
    if (!dir.existsSync()) dir.createSync(recursive: true);
    final safeTitle = title.replaceAll(RegExp(r'[\\/:*?"<>|]'), '_');
    final shortTitle = safeTitle.length > 36 ? safeTitle.substring(0, 36) : safeTitle;
    final file = File('$dirPath/引用会话-$shortTitle-${DateTime.now().millisecondsSinceEpoch}.md');
    await file.writeAsString(body);
    final wirePath = wb.isWslBackend
        ? ZiBackendPath.toBackendPath(file.path, targetIsWsl: true, wslDistro: wb.activeWslDistro)
        : file.path;
    notifier.addAttachments(sid, [
      PendingLocalAttachment(
        id: 'quote-${DateTime.now().microsecondsSinceEpoch}',
        title: '引用会话·$shortTitle.md',
        kind: 'file',
        wireKind: 'text',
        path: wirePath,
        mediaType: 'text/markdown',
        sizeBytes: utf8.encode(body).length,
      ),
    ]);
    notifier.showToast('已引用会话「$title」');
  } catch (e) {
    notifier.showToast('引用会话失败：$e');
  }
}

class _ComposerSlot extends ConsumerWidget {
  const _ComposerSlot({required this.palette, required this.prefs, this.isHome = false, this.sessionId, this.agentMentionName, this.focusedAgentId});

  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final bool isHome;
  final String? sessionId;
  final String? agentMentionName;
  final String? focusedAgentId;

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final targetSid = sessionId ?? ref.watch(workbenchProvider.select((s) => s.activeSessionId));
    return DragTarget<ZiPaneDragPayload>(
      onWillAcceptWithDetails: (d) => _isSessionQuotePayload(d.data),
      onAcceptWithDetails: (d) => _quoteDroppedSession(ref, targetSid, d.data),
      builder: (context, candidates, _) {
        return Container(
        decoration: candidates.isNotEmpty
            ? BoxDecoration(
                color: palette.brandSoft.withValues(alpha: 0.30),
                borderRadius: BorderRadius.circular(14),
                border: Border.all(color: palette.brand.withValues(alpha: 0.5), width: 1.2),
              )
            : null,
        child: Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (!isHome && focusedAgentId == null) RepaintBoundary(child: _DockSlot(palette: palette, prefs: prefs, targetSid: targetSid)),
        RepaintBoundary(child: _BarSlot(palette: palette, prefs: prefs, isHome: isHome, targetSid: targetSid, agentMentionName: agentMentionName, focusedAgentId: focusedAgentId)),
      ],
        ),
      );
    },
    );
  }
}

class _DockSlot extends ConsumerWidget {
  const _DockSlot({required this.palette, required this.prefs, required this.targetSid});
  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final String? targetSid;

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    ref.watch(workbenchProvider.select((s) {
      final a = targetSid != null ? s.sessions[targetSid] : s.activeSession;
      if (a == null) return null;
      return (
        a.sessionId,
        a.busy,
        a.todo,
        a.goal,
        a.jobs,
        a.agents,
        s.settledAgentSignatures[a.sessionId],
      );
    }));
    final wb = ref.read(workbenchProvider);
    final session = targetSid != null ? wb.sessions[targetSid] : wb.activeSession;
    if (session == null) return const SizedBox.shrink();
    return ZiComposerDock(session: session, palette: palette, prefs: prefs);
  }
}

class _BarSlot extends ConsumerWidget {
  const _BarSlot({required this.palette, required this.prefs, required this.isHome, required this.targetSid, this.agentMentionName, this.focusedAgentId});
  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final bool isHome;
  final String? targetSid;
  final String? agentMentionName;
  final String? focusedAgentId;

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    ref.watch(workbenchProvider.select((s) {
      final a = targetSid != null ? s.sessions[targetSid] : s.activeSession;
      if (a == null) {
        return (
          null, s.defaultModel, s.modelCatalogRevision, s.adminGlobalEffort,
          s.defaultModelCatalog.length, s.defaultProviders.length,
        );
      }
      SubagentView? fs;
      final fid3 = focusedAgentId;
      if (fid3 != null) {
        for (final x in a.subagents) {
          if (x.agentId == fid3) { fs = x; break; }
        }
      }
      return (
        a.sessionId, a.busy, a.model, a.modelReference, s.defaultModel, s.modelCatalogRevision,
        a.effort, s.adminGlobalEffort, a.contextTokens, a.contextLimit, a.compactionSummaryPercent,
        a.autoCompact, a.contextBreakdown?.total, a.compaction?.status, a.compaction?.summaries,
        a.sessionTokens, a.cacheHitPercent, a.tokensPerSecond, a.runStartedMs, a.taskElapsedSecs, a.modes, a.explorePhase,
        fs?.busy, fs?.cacheHitPercent, fs?.tokensPerSecond, fs?.contextTokens, fs?.compaction?.status, fs?.tokens, fs?.elapsedSecs,
        a.goal?.status, a.goal?.continuations, a.goal?.maxContinuations,
        a.shellEnv?.defaultShell.kind, a.modelCatalog.length, a.configuredProviders.length,
        a.capabilities.length,
      );
    }));
    final wb = ref.read(workbenchProvider);
    final session = targetSid != null ? wb.sessions[targetSid] : wb.activeSession;
    // 按 (会话,子代理) 隔离输入框 State:每个子代理有独立草稿与发送目标,不与主会话共用。
    final composer = ZiComposerBar(key: ValueKey('composer:$targetSid:${focusedAgentId ?? ''}'), session: session, palette: palette, prefs: prefs, isHome: isHome, sessionId: targetSid, agentMentionName: agentMentionName, focusedAgentId: focusedAgentId);
    // 内容区图片/文件拖回输入栏再次附加：只认本应用拖出源的 localData 路径，
    // 系统文件拖入仍由窗格级 DropTarget 处理，避免双份附加。
    return DropRegion(
      formats: const [Formats.fileUri, Formats.png],
      hitTestBehavior: HitTestBehavior.opaque,
      onDropOver: (event) => DropOperation.copy,
      onPerformDrop: (event) async {
        // 本应用拖回（localData）与外部文件（fileUri/png）共用同一提取器。
        final paths = await ziExtractDroppedFilePaths(event.session.items);
        if (paths.isEmpty || targetSid == null) return;
        final notifier = ref.read(workbenchProvider.notifier);
        final items = await PendingLocalAttachment.fromPaths(
          paths,
          prefix: 'drop',
          targetIsWsl: wb.isWslBackend,
          wslDistro: wb.activeWslDistro,
        );
        if (items.isNotEmpty) notifier.addAttachments(targetSid!, items);
      },
      child: composer,
    );
  }
}

List<DisplayAttachment> _pendingLocalToDisplayAttachments(List<PendingLocalAttachment> list) => [
      for (final a in list)
        DisplayAttachment(
          kind: a.wireKind ?? a.kind,
          mediaType: a.mediaType,
          uri: a.path,
          title: a.title,
          sizeBytes: a.sizeBytes,
        ),
    ];

void _handleUserAttachmentTap(
  WorkbenchNotifier notifier,
  DisplayAttachment att, {
  Uint8List? bytes,
  String? sessionId,
}) {
  final uri = att.uri?.trim();
  if (uri != null && uri.isNotEmpty) {
    final resolved = notifier.resolveLocalFilePath(uri, sessionId: sessionId);
    if (att.kind == 'folder') {
      if (Directory(resolved).existsSync()) {
        unawaited(launchUrl(Uri.file(resolved)));
      } else {
        notifier.showToast('文件夹不存在：$resolved');
      }
      return;
    }
    if ((att.kind == 'audio' || att.kind == 'video') && File(resolved).existsSync()) {
      unawaited(launchUrl(Uri.file(resolved)));
      return;
    }
  }
  unawaited(notifier.openUserAttachmentPreview(att, preloadedBytes: bytes, sessionId: sessionId));
}

Widget _buildUserAttachmentStrip({
  required List<DisplayAttachment> attachments,
  String? clientId,
  String? sessionId,
  required ZiDesignPalette palette,
  required String lang,
  required WorkbenchNotifier notifier,
  bool compact = false,
}) {
  final imgAtts = [for (final a in attachments) if (a.kind == 'image') a];
  int imgIdx(DisplayAttachment att) {
    final idx = imgAtts.indexWhere((x) => identical(x, att));
    return idx >= 0 ? idx : 0;
  }

  return ui.ZiUserAttachmentStrip(
    attachments: attachments,
    palette: palette.toUiPalette(),
    lang: lang,
    alignEnd: true,
    compact: compact,
    resolveBytesSync: (att) => notifier.cachedThumbnailBytesSync(att, clientId: clientId, imageIndex: imgIdx(att)),
    loadBytes: (att) => notifier.loadThumbnailBytes(att, sessionId: sessionId, clientId: clientId, imageIndex: imgIdx(att)),
    iconBuilder: (icon, size, color) => ZiIcon(icon, size: size, color: color),
    // 拖出到桌面/其他应用/拖回输入栏：整图字节经附件通道读取，本地路径直通。
    dragWrapper: (context, att, child) => ZiDragOutSource(
      fileName: att.title ?? (att.kind == 'image' ? 'image.png' : 'file'),
      isImage: att.kind == 'image',
      filePath: ziAttachmentLocalPath(att),
      resolveBytesSync: () => notifier.cachedAttachmentBytesSync(att),
      loadBytes: () => notifier.loadAttachmentBytes(att, sessionId: sessionId),
      child: child,
    ),
    // 点击不透传缩略图字节：预览侧按全图回读，避免缩略图被当原图打开。
    onTapAttachment: (att, bytes) => _handleUserAttachmentTap(notifier, att, sessionId: sessionId),
  );
}

Widget _buildAssistantImageGallery({
  required List<DisplayAttachment> attachments,
  required String? sessionId,
  required ZiDesignPalette palette,
  required WorkbenchNotifier notifier,
}) =>
    ui.ZiChatImageGallery(
      attachments: attachments,
      palette: palette.toUiPalette(),
      resolveBytesSync: (att) => notifier.cachedAttachmentBytesSync(att),
      loadBytes: (att) => notifier.loadAttachmentBytes(att, sessionId: sessionId),
      iconBuilder: (icon, size, color) => ZiIcon(icon, size: size, color: color),
      dragWrapper: (context, att, child) => ZiDragOutSource(
        fileName: att.title ?? 'image.png',
        isImage: true,
        filePath: ziAttachmentLocalPath(att),
        resolveBytesSync: () => notifier.cachedAttachmentBytesSync(att),
        loadBytes: () => notifier.loadAttachmentBytes(att, sessionId: sessionId),
        child: child,
      ),
      onTapImage: (att, bytes) => notifier.openUserAttachmentPreview(att, preloadedBytes: bytes, sessionId: sessionId),
    );

Widget _buildMilestoneBeat(String text, ZiDesignPalette palette, WorkbenchNotifier notifier, {String? workspace, String? sessionId}) => Padding(
      padding: const EdgeInsets.only(bottom: 6),
      child: ZiSelectableArea(
        child: ZiRichMarkdown(
          data: text,
          palette: palette,
          workspace: workspace,
          onTapImage: (src, alt, bytes) => notifier.openMarkdownImagePreview(src, alt, bytes, sessionId: sessionId),
          onOpenLocalPath: (p) => notifier.openPathSmart(p, sessionId: sessionId),
          onOpenPathWithDefaultApp: (rel) => unawaited(launchUrl(Uri.file(notifier.resolveLocalFilePath(rel, sessionId: sessionId)))),
          onRevealLocalPath: (rel) => unawaited(ZiWindowBridge.revealInFolder(notifier.resolveLocalFilePath(rel, sessionId: sessionId))),
          onCopyToast: notifier.showToast,
        ),
      ),
    );

Widget _buildSessionTrace({
  Key? key,
  required ZiDesignPalette palette,
  required WorkbenchNotifier notifier,
  required String? sessionId,
  required String reasoning,
  required List<DisplayItem> tools,
  required List<ZiTraceRound> rounds,
  List<DisplayItem> planningTools = const [],
  required bool running,
  bool stopped = false,
  required bool defaultExpanded,
  required bool thoughtDefaultExpanded,
  int? elapsedMs,
  int? runStartedMs,
  RunActivityView? activity,
  bool verified = false,
  List<SubagentView> subagents = const [],
}) =>
    ZiTraceTimeline(
      key: key,
      palette: palette,
      reasoning: reasoning,
      tools: tools,
      rounds: rounds,
      planningTools: planningTools,
      running: running,
      stopped: stopped,
      defaultExpanded: defaultExpanded,
      thoughtDefaultExpanded: thoughtDefaultExpanded,
      elapsedMs: elapsedMs,
      runStartedMs: runStartedMs,
      activity: activity,
      verified: verified,
      onYieldActiveTool: running ? () => notifier.yieldActiveTool(sessionId: sessionId) : null,
      onCopyText: (txt) {
        Clipboard.setData(ClipboardData(text: txt));
        notifier.showToast('已复制命令');
      },
      onOpenArtifact: (art, label) => notifier.openArtifactPreview(art, label: label, sessionId: sessionId),
      onOpenDiff: (ch) => notifier.openChangedFilePreview(ch, sessionId: sessionId),
      onOpenTerminal: () => notifier.openTerminalPreview(sessionId: sessionId),
      subagents: subagents,
      onOpenAgent: (id, label) => notifier.openAgentPreview(id, title: label, sessionId: sessionId),
    );

class _StreamingTailCard extends ConsumerWidget {
  const _StreamingTailCard({
    required this.palette,
    required this.prefs,
    this.sessionId,
    this.inProgressTurn,
    this.agentSub,
  });

  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final String? sessionId;
  final ZiGroupedTurn? inProgressTurn;
  final SubagentView? agentSub;

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final s = ref.watch(workbenchProvider.select((w) => sessionId != null ? w.sessions[sessionId] : w.activeSession));
    if (s == null) return const SizedBox.shrink();
    final notifier = ref.read(workbenchProvider.notifier);
    final ag = agentSub;
    final merged = ziMergeLiveTrace(
      settled: inProgressTurn,
      busy: ag?.busy ?? s.busy,
      partialText: ag?.partialText ?? s.partialText,
      partialReasoning: ag?.partialReasoningSummary ?? s.partialReasoningSummary,
      activeTools: ag != null ? (ag.activeToolItems.isNotEmpty ? ag.activeToolItems : [for (final n in ag.activeTools) DisplayItem(kind: 'tool', name: n)]) : s.activeTools,
      planningTools: ag != null ? const [] : s.planningTools,
      elapsedSecs: ag?.elapsedSecs ?? s.taskElapsedSecs,
    );
    final showTrace = merged.reasoning.isNotEmpty ||
        merged.tools.isNotEmpty ||
        merged.planningTools.isNotEmpty ||
        merged.running;
    final compactSteps = !prefs.stepExpandedByDefault;
    final hasLiveConclusion = (ag?.partialText ?? s.partialText).trim().isNotEmpty;
    final ws = ref.read(workbenchProvider).sessionWorkspaces[s.sessionId] ?? ref.read(workbenchProvider).workspace;
    final liveToolImages = ui.ziCollectImageAttachments(merged.tools);

    Widget md(String text, {bool streaming = false}) => ZiSelectableArea(
          child: ZiRichMarkdown(
            data: text,
            palette: palette,
            streaming: streaming,
            workspace: ws,
            onTapImage: (src, alt, bytes) => notifier.openMarkdownImagePreview(src, alt, bytes, sessionId: s.sessionId),
            onOpenLocalPath: (p) => notifier.openPathSmart(p, sessionId: s.sessionId),
            onOpenPathWithDefaultApp: (rel) => unawaited(launchUrl(Uri.file(notifier.resolveLocalFilePath(rel, sessionId: s.sessionId)))),
            onRevealLocalPath: (rel) => unawaited(ZiWindowBridge.revealInFolder(notifier.resolveLocalFilePath(rel, sessionId: s.sessionId))),
            onCopyToast: notifier.showToast,
          ),
        );

    return Padding(
      padding: const EdgeInsets.only(bottom: 18),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          for (final beat in merged.settledPrefixBeats)
            if (beat.kind == 'trace') ...[
              _buildSessionTrace(
                palette: palette,
                notifier: notifier,
                sessionId: s.sessionId,
                reasoning: beat.reasoning,
                tools: beat.tools,
                rounds: beat.rounds,
                running: false,
                defaultExpanded: !compactSteps,
                thoughtDefaultExpanded: prefs.thoughtExpandedByDefault,
                elapsedMs: beat.elapsedMs,
                subagents: s.subagents,
              ),
              if (ui.ziCollectImageAttachments(beat.tools).isNotEmpty)
                _buildAssistantImageGallery(
                  attachments: ui.ziCollectImageAttachments(beat.tools),
                  sessionId: s.sessionId,
                  palette: palette,
                  notifier: notifier,
                ),
            ]
            else if (beat.kind == 'milestone' && beat.item != null && beat.item!.text.trim().isNotEmpty)
              _buildMilestoneBeat(beat.item!.text, palette, notifier, workspace: ws, sessionId: s.sessionId)
            else if (beat.item != null && (beat.item!.text.trim().isNotEmpty || beat.item!.attachments.any((a) => a.kind == 'image'))) ...[
              if (beat.item!.text.trim().isNotEmpty)
                Padding(padding: const EdgeInsets.only(bottom: 6), child: md(beat.item!.text)),
              if (beat.item!.attachments.any((a) => a.kind == 'image'))
                _buildAssistantImageGallery(attachments: beat.item!.attachments, sessionId: s.sessionId, palette: palette, notifier: notifier),
            ],
          if (showTrace)
            _buildSessionTrace(
              key: ValueKey('trace-live-${s.sessionId}'),
              palette: palette,
              notifier: notifier,
              sessionId: s.sessionId,
              reasoning: merged.reasoning,
              tools: merged.tools,
              rounds: merged.rounds,
              planningTools: merged.planningTools,
              running: merged.running,
              defaultExpanded: !compactSteps || (merged.running && !hasLiveConclusion),
              thoughtDefaultExpanded: prefs.thoughtExpandedByDefault,
              elapsedMs: merged.elapsedMs,
              runStartedMs: ag != null && ag.activeSince > 0 ? ag.activeSince * 1000 : s.runStartedMs,
              activity: s.activity,
              subagents: s.subagents,
            ),
          if (liveToolImages.isNotEmpty)
            _buildAssistantImageGallery(attachments: liveToolImages, sessionId: s.sessionId, palette: palette, notifier: notifier),
          if ((ag?.partialText ?? s.partialText).isNotEmpty)
            md('${ag?.partialText ?? s.partialText} ▍', streaming: true),
        ],
      ),
    );
  }
}

bool _isStoppedMarkerText(String text) => ziIsStoppedMarkerText(text);

/// 回合级离屏层判定：仅重内容回合需要独立 RepaintBoundary，纯文本/纯思考回合不包。
/// 重内容以现有 kind/type 为准——工具卡（kind=='tool' 的工具项，含其 Diff/交付物汇总）、
/// 图片附件（attachment kind=='image'，与各处图片画廊判定同一口径）、代码块
///（assistant 正文行首 ``` / ~~~ 围栏，与 ZiRichMarkdown 围栏判定同一口径）。
/// 流式进行中尾轮与流式尾卡的边界在列表构建处单独保留，不走本判定。
bool _turnNeedsRepaintBoundary(ZiGroupedTurn turn) {
  if (turn.isDivider) return false;
  bool hasImage(DisplayItem item) => item.attachments.any((a) => a.kind == 'image');
  bool hasCodeFence(String text) => text.split('\n').any((l) {
        final s = l.trimLeft();
        return s.startsWith('```') || s.startsWith('~~~');
      });
  bool heavyAssistantItem(DisplayItem? item) => item != null && (hasImage(item) || hasCodeFence(item.text));
  if (turn.tools.any((t) => t.kind == 'tool')) return true;
  if (turn.userItem != null && hasImage(turn.userItem!)) return true;
  if (turn.responses.any(heavyAssistantItem) || turn.milestones.any(heavyAssistantItem)) return true;
  return turn.beats.any(
    (b) =>
        heavyAssistantItem(b.item) ||
        (b.kind == 'trace' && b.tools.any((t) => t.kind == 'tool')),
  );
}

/// 模型输出左下角动作行：复制为 Markdown（独立键）+ 更多菜单（分享 / 导出 MD / 导出 JSON / 复制 JSON）。
class _TurnActionRow extends ConsumerStatefulWidget {
  const _TurnActionRow({required this.turn, this.sessionId, required this.palette, required this.prefs});

  final ZiGroupedTurn turn;
  final String? sessionId;
  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;

  @override
  ConsumerState<_TurnActionRow> createState() => _TurnActionRowState();
}

class _TurnActionRowState extends ConsumerState<_TurnActionRow> {
  final GlobalKey _moreBtnKey = GlobalKey();
  OverlayEntry? _menuEntry;
  bool _moreHover = false;

  bool get _en => widget.prefs.language == 'en';

  @override
  void dispose() {
    _closeMenu();
    super.dispose();
  }

  String _turnMarkdown() => [
        for (final r in widget.turn.responses)
          if (r.text.trim().isNotEmpty) r.text.trim(),
      ].join('\n\n');

  Object? _jsonSafe(Object? o) {
    if (o is Map) return {for (final e in o.entries) e.key.toString(): _jsonSafe(e.value)};
    if (o is List) return [for (final v in o) _jsonSafe(v)];
    if (o is String || o is num || o is bool || o == null) return o;
    return o.toString();
  }

  String _turnJson() => const JsonEncoder.withIndent('  ').convert(_jsonSafe({
        'session_id': widget.sessionId,
        'role': 'assistant',
        'texts': [for (final r in widget.turn.responses) if (r.text.trim().isNotEmpty) r.text.trim()],
        'reasoning': widget.turn.reasoning,
        'tools': [for (final t in widget.turn.tools) t.toJson()],
        'elapsed_ms': widget.turn.elapsedMs,
      }));

  Future<void> _saveExport(String suggestedName, String content, String groupLabel, List<String> extensions) async {
    final notifier = ref.read(workbenchProvider.notifier);
    try {
      final loc = await getSaveLocation(
        suggestedName: suggestedName,
        acceptedTypeGroups: [XTypeGroup(label: groupLabel, extensions: extensions)],
      );
      if (loc == null) {
        notifier.showToast(_en ? 'Export cancelled' : '已取消导出');
        return;
      }
      await File(loc.path).writeAsString(content);
      notifier.showToast('${_en ? 'Exported to' : '已导出到'} ${ziPathLeaf(loc.path)}');
    } catch (_) {
      Clipboard.setData(ClipboardData(text: content));
      notifier.showToast(_en ? 'Export failed — copied to clipboard instead' : '导出失败，已改为复制到剪贴板');
    }
  }

  void _closeMenu() {
    _menuEntry?.remove();
    _menuEntry = null;
  }

  void _copyText(String text, String toast) {
    Clipboard.setData(ClipboardData(text: text));
    ref.read(workbenchProvider.notifier).showToast(toast);
  }

  void _showMoreMenu() {
    if (_menuEntry != null) {
      _closeMenu();
      return;
    }
    final overlay = Overlay.maybeOf(context);
    final box = _moreBtnKey.currentContext?.findRenderObject() as RenderBox?;
    if (overlay == null || box == null || !box.hasSize) return;
    final p = widget.palette;
    final prefs = widget.prefs;
    final origin = box.localToGlobal(Offset.zero);
    const menuW = 196.0;
    const menuH = 196.0;
    final menuPos = ziComputeOverlayMenuPosition(
      overlay: overlay,
      globalPosition: Offset(origin.dx, origin.dy - menuH - 6),
      menuWidth: menuW,
      menuHeight: menuH,
    );
    late OverlayEntry entry;
    Widget row(String icon, String label, VoidCallback fn) => ziCompactMenuRow(p, icon, label, () {
          _closeMenu();
          fn();
        });
    entry = OverlayEntry(
      builder: (_) => Stack(
        children: [
          Positioned.fill(
            child: GestureDetector(behavior: HitTestBehavior.translucent, onTap: _closeMenu, onSecondaryTap: _closeMenu),
          ),
          Positioned(
            left: menuPos.offset.dx,
            top: menuPos.offset.dy,
            child: ZiPopoverSpringEntrance(
              isOpen: true,
              alignment: Alignment.bottomLeft,
              child: ziPopupMenuCard(
                palette: p,
                prefs: prefs,
                width: menuW,
                children: [
                  row('export', _en ? 'Share (copy Markdown)' : '分享（复制 Markdown）', () => _copyText(_turnMarkdown(), _en ? 'Copied — ready to share' : '已复制，可分享')),
                  row('download', _en ? 'Export as Markdown' : '导出为 MD', () => unawaited(_saveExport('assistant-output.md', _turnMarkdown(), 'Markdown', const ['md']))),
                  row('code', _en ? 'Export as JSON' : '导出为 JSON', () => unawaited(_saveExport('assistant-output.json', _turnJson(), 'JSON', const ['json']))),
                  row('copy', _en ? 'Copy as JSON' : '复制为 JSON', () => _copyText(_turnJson(), _en ? 'Copied as JSON' : '已复制为 JSON')),
                ],
              ),
            ),
          ),
        ],
      ),
    );
    _menuEntry = entry;
    overlay.insert(entry);
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    return Padding(
      padding: const EdgeInsets.only(top: 4),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          ZiIconButton(
            icon: 'copy',
            palette: p,
            size: 26,
            iconSize: 13.5,
            radius: 7,
            pressScale: 0.92,
            tooltip: _en ? 'Copy as Markdown' : '复制为 Markdown',
            tooltipBelow: true,
            onTap: () => _copyText(_turnMarkdown(), _en ? 'Copied as Markdown' : '已复制为 Markdown'),
          ),
          const SizedBox(width: 4),
          MouseRegion(
            cursor: SystemMouseCursors.click,
            onEnter: (_) => setState(() => _moreHover = true),
            onExit: (_) => setState(() => _moreHover = false),
            child: GestureDetector(
              onTap: _showMoreMenu,
              child: Container(
                key: _moreBtnKey,
                width: 26,
                height: 26,
                decoration: BoxDecoration(
                  color: _moreHover ? p.hover.withValues(alpha: 0.55) : const Color(0x00000000),
                  borderRadius: BorderRadius.circular(7),
                ),
                child: Center(
                  child: Transform.rotate(
                    angle: math.pi / 2,
                    child: ZiIcon('more-vertical', size: 15, color: _moreHover ? p.ink : p.muted),
                  ),
                ),
              ),
            ),
          ),
        ],
      ),
    );
  }
}

class _TurnWidget extends ConsumerWidget {
  const _TurnWidget({
    required this.turn,
    this.sessionId,
    required this.prevWasAgent,
    this.isInProgress = false,
    this.isLatestCompleted = false,
    required this.threadWidth,
    required this.palette,
    required this.prefs,
  });

  final ZiGroupedTurn turn;
  final String? sessionId;
  final bool prevWasAgent;
  final bool isInProgress;
  final bool isLatestCompleted;
  final double threadWidth;
  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final notifier = ref.read(workbenchProvider.notifier);
    final p = palette;

    if (turn.isDivider) {
      final isCompacted = turn.dividerLabel.contains('压缩');
      final en = prefs.language == 'en';
      return _CompactionHairlineDivider(
        palette: p,
        running: false,
        lang: prefs.language,
        label: isCompacted ? (en ? 'Compacted' : '已压缩') : turn.dividerLabel,
        tooltip: isCompacted ? turn.dividerLabel : null,
      );
    }

    Widget original(DisplayItem item) => ZiButton(
      label: prefs.language == 'en' ? 'Open full message' : '查看消息全文',
      palette: p, variant: ZiButtonVariant.link,
      onTap: () => notifier.openArtifactPreview(item.textArtifact!, sessionId: sessionId, label: item.kind),
    );
    if (turn.isUser) {
      final bubble = _UserPromptBubble(
        item: turn.userItem!,
        sessionId: sessionId,
        prevWasAgent: prevWasAgent,
        threadWidth: threadWidth,
        palette: p,
        prefs: prefs,
      );
      if (turn.userItem!.textArtifact == null) return bubble;
      return Column(crossAxisAlignment: CrossAxisAlignment.end, children: [bubble, original(turn.userItem!)]);
    }

    final showFinalDeliverables = !isInProgress;
    final artifacts = ziCollectTurnArtifacts(turn, includeDeliverables: showFinalDeliverables);
    final changedFiles = artifacts.changedFiles;
    final deliverables = artifacts.deliverables;
    final subagents = turn.tools.any((t) => t.name == 'agent')
        ? ref.watch(workbenchProvider.select((w) => (sessionId != null ? w.sessions[sessionId] : w.activeSession)?.subagents ?? const <SubagentView>[]))
        : const <SubagentView>[];
    final verified = isLatestCompleted &&
        ref.watch(workbenchProvider.select((w) => (sessionId != null ? w.sessions[sessionId] : w.activeSession)?.quality.verified ?? false));
    final useBeats = turn.milestones.isNotEmpty && turn.beats.isNotEmpty;
    final lastTraceIdx = useBeats ? turn.beats.lastIndexWhere((b) => b.kind == 'trace') : -1;
    final wbSnap = ref.read(workbenchProvider);
    final ws = (sessionId != null ? wbSnap.sessionWorkspaces[sessionId] : null) ?? wbSnap.workspace;
    final toolImages = ui.ziCollectImageAttachments(turn.tools);

    Widget md(String text) => ZiSelectableArea(child: ZiRichMarkdown(data: text, palette: p, workspace: ws, onTapImage: (src, alt, bytes) => notifier.openMarkdownImagePreview(src, alt, bytes, sessionId: sessionId), onOpenLocalPath: (rel) => notifier.openPathSmart(rel, sessionId: sessionId), localPathExists: (rel) => notifier.localPathExists(rel, sessionId: sessionId), onOpenPathWithDefaultApp: (rel) => unawaited(launchUrl(Uri.file(notifier.resolveLocalFilePath(rel, sessionId: sessionId)))), onRevealLocalPath: (rel) => unawaited(ZiWindowBridge.revealInFolder(notifier.resolveLocalFilePath(rel, sessionId: sessionId))), onCopyToast: notifier.showToast));

    final compactSteps = !prefs.stepExpandedByDefault;
    final hasAnyReplyText = turn.responses.any((r) => r.text.trim().isNotEmpty);
    final hasTraceBlock = useBeats
        ? turn.beats.any((b) => b.kind == 'trace')
        : (turn.reasoning.isNotEmpty || turn.tools.isNotEmpty || turn.stopped);

    return Padding(
      padding: const EdgeInsets.only(bottom: 18),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (useBeats) ...[
            for (var bi = 0; bi < turn.beats.length; bi++)
              if (turn.beats[bi].kind == 'trace') ...[
                _buildSessionTrace(
                  palette: p, notifier: notifier, sessionId: sessionId,
                  reasoning: turn.beats[bi].reasoning, tools: turn.beats[bi].tools, rounds: turn.beats[bi].rounds,
                  running: false, stopped: turn.stopped && bi == lastTraceIdx,
                  defaultExpanded: !compactSteps ||
                      (isInProgress && !turn.beats.skip(bi + 1).any((b) => b.item != null && b.item!.text.trim().isNotEmpty)),
                  thoughtDefaultExpanded: prefs.thoughtExpandedByDefault,
                  elapsedMs: turn.beats[bi].elapsedMs,
                  verified: verified && bi == lastTraceIdx, subagents: subagents,
                ),
                if (ui.ziCollectImageAttachments(turn.beats[bi].tools).isNotEmpty)
                  _buildAssistantImageGallery(attachments: ui.ziCollectImageAttachments(turn.beats[bi].tools), sessionId: sessionId, palette: p, notifier: notifier),
              ]
              else if (turn.beats[bi].kind == 'milestone' && turn.beats[bi].item != null && turn.beats[bi].item!.text.trim().isNotEmpty)
                _buildMilestoneBeat(turn.beats[bi].item!.text, p, notifier, workspace: ws, sessionId: sessionId)
              else if (turn.beats[bi].item != null &&
                  (turn.beats[bi].item!.text.trim().isNotEmpty || turn.beats[bi].item!.attachments.any((a) => a.kind == 'image'))) ...[
                if (turn.beats[bi].item!.text.trim().isNotEmpty)
                  Padding(padding: const EdgeInsets.only(bottom: 6), child: md(turn.beats[bi].item!.text)),
                if (turn.beats[bi].item!.attachments.any((a) => a.kind == 'image'))
                  _buildAssistantImageGallery(attachments: turn.beats[bi].item!.attachments, sessionId: sessionId, palette: p, notifier: notifier),
              ],
          ] else ...[
            if (turn.reasoning.isNotEmpty || turn.tools.isNotEmpty || turn.stopped)
              _buildSessionTrace(
                palette: p, notifier: notifier, sessionId: sessionId,
                reasoning: turn.reasoning, tools: turn.tools, rounds: turn.rounds,
                running: false, stopped: turn.stopped,
                defaultExpanded: !compactSteps || (isInProgress && !hasAnyReplyText),
                thoughtDefaultExpanded: prefs.thoughtExpandedByDefault,
                elapsedMs: turn.elapsedMs,
                verified: verified, subagents: subagents,
              ),
            if (toolImages.isNotEmpty)
              _buildAssistantImageGallery(attachments: toolImages, sessionId: sessionId, palette: p, notifier: notifier),
            for (final resp in turn.responses)
              if (resp.text.trim().isNotEmpty || resp.attachments.any((a) => a.kind == 'image')) ...[
                if (resp.text.trim().isNotEmpty) Padding(padding: const EdgeInsets.only(bottom: 6), child: md(resp.text)),
                if (resp.attachments.any((a) => a.kind == 'image'))
                  _buildAssistantImageGallery(attachments: resp.attachments, sessionId: sessionId, palette: p, notifier: notifier),
              ],
          ],
          for (final item in turn.milestones.followedBy(turn.responses))
            if (item.textArtifact != null) original(item),
          if (!isInProgress && !hasTraceBlock && (turn.elapsedMs ?? 0) > 0)
            Padding(
              padding: const EdgeInsets.only(top: 2, bottom: 2),
              child: Text(
                prefs.language == 'en'
                    ? 'Elapsed ${ziFormatDuration(turn.elapsedMs!, tenthsBelowMinute: true)}'
                    : '耗时 ${ziFormatDuration(turn.elapsedMs!, tenthsBelowMinute: true)}',
                style: ZiTypography.mono(fontSize: 10.2, color: p.muted.withValues(alpha: 0.65), lang: prefs.language),
              ),
            ),
          if (showFinalDeliverables && changedFiles.isNotEmpty)
            _DiffSummaryCard(files: changedFiles, palette: p, onOpenDiff: (ch) => notifier.openChangedFilePreview(ch, sessionId: sessionId)),
          if (showFinalDeliverables && deliverables.isNotEmpty) ...[
            Padding(padding: const EdgeInsets.only(top: 10, bottom: 7), child: Text(ZiStrings.tr(prefs.language, 'thread.artifactsHeading'), style: TextStyle(fontSize: 13, fontWeight: FontWeight.w700, color: p.ink))),
            ZiDesktopDeliverableListCard(entries: deliverables, palette: p, onTapEntry: (art, label) => notifier.openArtifactPreview(art, label: label, sessionId: sessionId)),
          ],
                    if (hasAnyReplyText) ...[
                      const SizedBox(height: 2),
                      _TurnActionRow(turn: turn, sessionId: sessionId, palette: p, prefs: prefs),
                    ],
        ],
      ),
    );
  }
}

class _CompactionHairlineDivider extends StatelessWidget {
  const _CompactionHairlineDivider({
    required this.palette,
    required this.running,
    required this.lang,
    this.label,
    this.tooltip,
  });

  final ZiDesignPalette palette;
  final bool running;
  final String lang;
  final String? label;
  final String? tooltip;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final en = lang == 'en';
    final text = label ?? (running ? (en ? 'Compacting context…' : '正在压缩上下文…') : (en ? 'Compacted' : '已压缩'));
    final linePeak = p.ink.withValues(alpha: p.isDark ? 0.16 : 0.14);
    final labelCol = p.muted.withValues(alpha: running ? 0.84 : 0.72);
    Widget line(bool left) => Container(
          height: 0.7,
          decoration: BoxDecoration(
            gradient: LinearGradient(
              colors: left ? [linePeak.withValues(alpha: 0.0), linePeak] : [linePeak, linePeak.withValues(alpha: 0.0)],
            ),
          ),
        );
    final center = Padding(
      padding: const EdgeInsets.symmetric(horizontal: 10),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          if (running) ...[
            ZiSpinIcon(icon: 'loader', size: 10.5, color: labelCol, strokeWidth: 1.6),
            const SizedBox(width: 5),
          ],
          Text(
            text,
            style: ZiTypography.mono(fontSize: 10.5, fontWeight: FontWeight.w500, color: labelCol, lang: lang),
          ),
        ],
      ),
    );
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 12),
      child: Row(
        children: [
          Expanded(child: line(true)),
          tooltip != null && tooltip!.isNotEmpty
              ? ZiHoverTooltip(tooltip: tooltip!, palette: p, wrapChrome: false, child: center)
              : center,
          Expanded(child: line(false)),
        ],
      ),
    );
  }
}

