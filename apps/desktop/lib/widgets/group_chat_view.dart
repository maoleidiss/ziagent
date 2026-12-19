import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:super_sliver_list/super_sliver_list.dart';
import 'package:url_launcher/url_launcher.dart';

import '../protocol/models.dart';
import '../platform/window_bridge.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'bot_avatar.dart';
import 'prompt_rail_navigator.dart';
import 'rich_markdown.dart';
import 'selectable_area.dart';
import 'trace_timeline.dart';
import 'zi_controls.dart';

/// 群聊消息级离屏层判定：仅重内容消息需要独立 RepaintBoundary，普通静态消息不包。
/// 口径镜像 conversation_pane.dart 的 _turnNeedsRepaintBoundary，按群聊数据模型适配：
/// 群聊结算消息无工具项/附件明细——工具以 traceSummary 徽标判定（服务端 trace_summary
/// 含「共 N 次工具」片段，纯思考仅「思考 N 次」）；图片以正文 Markdown 图片语法
/// `![alt](src)`（或 `<img` 标签）判定，与 ZiRichMarkdown 的图片加载口径一致；
/// 代码围栏与该渲染器同口径：行首 trimLeft 后以 ``` / ~~~ 起头。
/// 用户消息为纯文本直绘、notice 为徽标，均不走重内容渲染，故不包；
/// 流式进行中成员行的边界在列表构建处单独保留，不走本判定。
bool _groupMessageNeedsRepaintBoundary(GroupMessageView m) {
  if (m.kind == 'notice' || m.senderKind == 'user') return false;
  final trace = (m.traceSummary ?? '').toLowerCase();
  if (trace.contains('工具') || trace.contains('tool')) return true;
  final content = m.content;
  if (content.toLowerCase().contains('<img') || RegExp(r'!\[[^\]]*\]\(').hasMatch(content)) return true;
  return content.split('\n').any((l) {
    final s = l.trimLeft();
    return s.startsWith('```') || s.startsWith('~~~');
  });
}

/// 群聊主工作区（100% ZiAgent Open Design 液态玻璃风格）：
/// - 顶栏：群组合头像、群名、成员叠串、自动来回 N/M 计数与「继续」、暂停/恢复、新话题、任务面板开关；
/// - 消息流：支持多 Bot 并发实时流式气泡、单独停止单个成员、任务/跨群卡片、悬停回复与跨群转发；
/// - 输入区：无目录路径选择杂项，支持 `@` 成员自动补全浮窗与回车发送。
class ZiGroupChatView extends ConsumerStatefulWidget {
  const ZiGroupChatView({
    super.key,
    required this.palette,
    required this.prefs,
    this.groupId,
  });

  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final String? groupId;

  @override
  ConsumerState<ZiGroupChatView> createState() => _ZiGroupChatViewState();
}

class _ZiGroupChatViewState extends ConsumerState<ZiGroupChatView> {
  final ScrollController _scroll = ScrollController();
  final ListController _listCtrl = ListController();
  final TextEditingController _inputCtrl = TextEditingController();
  final FocusNode _inputFocus = FocusNode();
  final List<BotRefView> _pickedMentions = [];
  late final ZiSteppedSpinAnimation _orbSpin;

  String? _boundGroupId;
  int _lastMsgCount = 0;
  bool _followBottom = true;
  bool _programmaticScroll = false;
  bool _railAwake = false;
  bool _railHovering = false;
  Timer? _railHideTimer;
  bool _mentionOpen = false;
  String _mentionFilter = '';
  GroupMessageView? _replyTarget;
  GroupMessageView? _relayPickerMsg;

  @override
  void initState() {
    super.initState();
    _orbSpin = ZiSteppedSpinAnimation(periodMs: 1400);
    _scroll.addListener(_onScrollActivity);
  }

  void _onScrollActivity() {
    if (!_programmaticScroll) _wakeRail();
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
    if (hovering) {
      _wakeRail();
      return;
    }
    _railHideTimer?.cancel();
    _railHideTimer = Timer(const Duration(milliseconds: 1100), () {
      if (mounted && !_railHovering && _railAwake) setState(() => _railAwake = false);
    });
  }

  void _jumpToMsg(int idx) {
    if (!_scroll.hasClients || !_listCtrl.isAttached) return;
    _followBottom = false;
    _programmaticScroll = true;
    _listCtrl.animateToItem(
      index: idx,
      scrollController: _scroll,
      alignment: 0.05,
      duration: (_) => const Duration(milliseconds: 240),
      curve: (_) => Curves.easeOutCubic,
    );
    Future<void>.delayed(const Duration(milliseconds: 260), () => _programmaticScroll = false);
    _wakeRail();
  }

  @override
  void dispose() {
    _railHideTimer?.cancel();
    _scroll.removeListener(_onScrollActivity);
    _orbSpin.dispose();
    _listCtrl.dispose();
    _scroll.dispose();
    _inputCtrl.dispose();
    _inputFocus.dispose();
    super.dispose();
  }

  void _scrollToBottom() => ziScheduleJumpToBottom(
        isActive: () => mounted && _followBottom,
        ctrl: _scroll,
        setProgrammatic: (v) => _programmaticScroll = v,
      );

  void _onInputChanged(String val) {
    final query = ziExtractMentionQuery(val, _inputCtrl.selection.baseOffset);
    if (query != null) {
      setState(() {
        _mentionOpen = true;
        _mentionFilter = query;
      });
      return;
    }
    if (_mentionOpen) {
      setState(() => _mentionOpen = false);
    }
  }

  void _insertMention(BotSummaryView bot) {
    final next = ziInsertMentionText(
      text: _inputCtrl.text,
      cursor: _inputCtrl.selection.baseOffset,
      label: bot.label,
      replaceActive: _mentionOpen,
    );
    _inputCtrl.value = TextEditingValue(
      text: next.text,
      selection: TextSelection.collapsed(offset: next.cursor),
    );
    if (!_pickedMentions.any((m) => m.key == bot.key)) {
      _pickedMentions.add(BotRefView(scope: bot.scope, name: bot.name));
    }
    setState(() => _mentionOpen = false);
    _inputFocus.requestFocus();
  }

  Future<void> _send(WorkbenchNotifier notifier, String groupId) async {
    final raw = _inputCtrl.text;
    final text = raw.trim();
    if (text.isEmpty) return;
    final mentions = List<BotRefView>.of(_pickedMentions);
    final replySnap = _replyTarget;
    _inputCtrl.clear();
    _pickedMentions.clear();
    setState(() {
      _mentionOpen = false;
      _replyTarget = null;
      _followBottom = true;
    });
    final ok = await notifier.sendGroupMessage(groupId, text, mentions: mentions, replyToId: replySnap?.id);
    if (!ok && mounted) {
      if (_inputCtrl.text.isEmpty && raw.isNotEmpty) {
        _inputCtrl.value = TextEditingValue(text: raw, selection: TextSelection.collapsed(offset: raw.length));
      }
      if (mentions.isNotEmpty) _pickedMentions.addAll(mentions);
      if (replySnap != null && _replyTarget == null) setState(() => _replyTarget = replySnap);
      return;
    }
    _scrollToBottom();
  }

  @override
  Widget build(BuildContext context) {
    ref.watch(workbenchProvider.select((s) => (
          widget.groupId != null ? s.groupViews[widget.groupId] : s.activeGroupView,
          s.bots,
          s.groups,
        )));
    final wb = ref.read(workbenchProvider);
    final notifier = ref.read(workbenchProvider.notifier);
    final p = widget.palette;
    final en = widget.prefs.language == 'en';
    final view = widget.groupId != null ? wb.groupViews[widget.groupId] : wb.activeGroupView;

    if (view == null) {
      return Center(
        child: Text(
          en ? 'Loading Group Chat…' : '正在加载群聊…',
          style: TextStyle(fontSize: 13, color: p.muted),
        ),
      );
    }

    final g = view.group;
    if (_boundGroupId != g.id) {
      _boundGroupId = g.id;
      _lastMsgCount = 0;
      _followBottom = true;
      _replyTarget = null;
      _relayPickerMsg = null;
    }
    final activeStreamingCount = view.activeMembers.where((m) => m.running).length;
    if (activeStreamingCount > 0 && !_orbSpin.isAnimating) {
      _orbSpin.start();
    } else if (activeStreamingCount == 0 && _orbSpin.isAnimating) {
      _orbSpin.stop();
    }
    if (view.messages.length > _lastMsgCount || activeStreamingCount > 0) {
      _lastMsgCount = view.messages.length;
      if (_followBottom) _scrollToBottom();
    }

    final coordBot = wb.findBotByKey(g.coordinator.key);
    final memberBots = [
      for (final m in g.members)
        wb.findBotByKey(m.key) ?? BotSummaryView(name: m.name, scope: m.scope),
    ];
    final filteredMentionBots = memberBots
        .where((b) =>
            _mentionFilter.isEmpty ||
            b.label.toLowerCase().contains(_mentionFilter) ||
            b.name.toLowerCase().contains(_mentionFilter))
        .toList();

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        // ── 顶部群聊信息栏 ─────────────────────────────────────────────
        _buildHeader(wb, view, coordBot, memberBots, p, en, notifier),
        Container(height: 0.7, margin: const EdgeInsets.symmetric(horizontal: 14), color: p.seamSoft),

        // ── 群聊消息流（内嵌 ZiSelectableArea，绝不外包滚动容器） ──────
        Expanded(
          child: Stack(
            children: [
              Positioned.fill(
                child: LayoutBuilder(
                  builder: (context, box) {
                    final sidePad = math.max(18.0, (box.maxWidth - math.min(box.maxWidth * 5.0 / 6.0, 1080.0)) * 0.5);
                    final totalItems = view.messages.length + view.activeMembers.where((m) => m.running || m.queued > 0).length;
                    final runningList = view.activeMembers.where((m) => m.running || m.queued > 0).toList();

                    return ZiScrollFollowGuard(
                      isProgrammatic: () => _programmaticScroll,
                      onState: (follow, _) {
                        if (follow != null) _followBottom = follow;
                      },
                      child: Stack(
                        children: [
                          Positioned.fill(
                            child: SuperListView.builder(
                              listController: _listCtrl,
                              controller: _scroll,
                              // 离屏层收敛：关掉列表逐项默认 RepaintBoundary，改为按需保留——
                              // 流式进行中成员行与重内容静态消息在 itemBuilder 内显式包边界，普通静态消息不包。
                              addRepaintBoundaries: false,
                              padding: EdgeInsets.fromLTRB(sidePad, 16, sidePad, 18),
                              itemCount: totalItems,
                              itemBuilder: (context, idx) {
                                if (idx < view.messages.length) {
                                  final m = view.messages[idx];
                                  final row = _buildMessageRow(m, wb, view, p, en, notifier);
                                  // 离屏层收敛：仅重内容静态消息保留边界，纯文本消息/notice 不包，
                                  // 避免列表逐项 RGBA 离屏缓冲（判定口径镜像 _turnNeedsRepaintBoundary）。
                                  return _groupMessageNeedsRepaintBoundary(m) ? RepaintBoundary(child: row) : row;
                                }
                                final live = runningList[idx - view.messages.length];
                                final liveRow = _buildLiveMemberRow(live, wb, g, p, en, notifier);
                                // 流式进行中成员行保留离屏层（列表已关逐项默认边界，此处为流式行边界）：
                                // 动画 Orb、ZiTraceTimeline（工具/思考）与 streaming ZiRichMarkdown 持续重绘；
                                // 仅排队未运行且无部分输出的成员行是静态小行，不包。
                                final liveNeedsBoundary = live.running ||
                                    live.activeTools.isNotEmpty ||
                                    live.partialReasoning.isNotEmpty ||
                                    live.partialText.isNotEmpty;
                                return liveNeedsBoundary ? RepaintBoundary(child: liveRow) : liveRow;
                              },
                            ),
                          ),
                          Positioned(
                            right: 8,
                            top: 16,
                            bottom: 16,
                            width: math.min(280.0, math.max(36.0, box.maxWidth - 16.0)),
                            child: ZiPromptRailNavigator(
                              entries: [
                                for (var i = 0, ord = 0; i < view.messages.length; i++)
                                  if (view.messages[i].senderKind == 'user')
                                    (
                                      itemIndex: i,
                                      ord: ++ord,
                                      preview: ZiPromptRailNavigator.formatPreview(view.messages[i].content),
                                    ),
                              ],
                              listController: _listCtrl,
                              palette: p,
                              prefs: widget.prefs,
                              awake: _railAwake || _railHovering,
                              onHoverChanged: _setRailHovering,
                              onSelectItem: _jumpToMsg,
                            ),
                          ),
                        ],
                      ),
                    );
                  },
                ),
              ),
              if (_relayPickerMsg != null) _buildRelayPickerOverlay(wb, g, p, en, notifier),
            ],
          ),
        ),

        // ── 底部群聊输入区（含 @提及 浮窗，无工作目录切换） ─────────────
        Padding(
          padding: const EdgeInsets.fromLTRB(18, 4, 18, 14),
          child: Center(
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 960),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  if (_mentionOpen && filteredMentionBots.isNotEmpty)
                    Padding(
                      padding: const EdgeInsets.only(bottom: 8),
                      child: ZiGlassPanel.fromPrefs(
                        palette: p,
                        prefs: widget.prefs,
                        layer: ZiGlassLayer.popover,
                        radius: 13,
                        elevated: true,
                        padding: const EdgeInsets.all(6),
                        child: Wrap(
                          spacing: 6,
                          runSpacing: 6,
                          children: [
                            for (final b in filteredMentionBots)
                              ZiHoverTap(
                                onTap: () => _insertMention(b),
                                builder: (_, hovered, _) => AnimatedContainer(
                                  duration: const Duration(milliseconds: 120),
                                  padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 5),
                                  decoration: BoxDecoration(
                                    color: hovered ? p.hover : p.shell,
                                    borderRadius: BorderRadius.circular(9),
                                    border: Border.all(color: p.line),
                                  ),
                                  child: Row(
                                    mainAxisSize: MainAxisSize.min,
                                    children: [
                                      ZiBotAvatar(
                                        spec: b.resolvedAvatar,
                                        size: 20,
                                        isCoordinator: b.key == g.coordinator.key,
                                      ),
                                      const SizedBox(width: 6),
                                      Text(
                                        '@${b.label}',
                                        style: TextStyle(fontSize: 12.0, fontWeight: FontWeight.w600, color: p.ink),
                                      ),
                                    ],
                                  ),
                                ),
                              ),
                          ],
                        ),
                      ),
                    ),
                  if (_replyTarget != null)
                    Padding(
                      padding: const EdgeInsets.only(bottom: 6),
                      child: Container(
                        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
                        decoration: BoxDecoration(
                          color: p.brandSoft.withValues(alpha: 0.45),
                          borderRadius: BorderRadius.circular(8),
                          border: Border.all(color: p.brandRing),
                        ),
                        child: Row(
                          children: [
                            Text(
                              '${en ? 'Replying to' : '回复'} @${_replyTarget!.senderLabel}：${_replyTarget!.content}',
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: TextStyle(fontSize: 11.4, color: p.ink),
                            ),
                            const Spacer(),
                            GestureDetector(
                              onTap: () => setState(() => _replyTarget = null),
                              child: ZiIcon('close', size: 12, color: p.muted),
                            ),
                          ],
                        ),
                      ),
                    ),
                  ZiGlassPanel.fromPrefs(
                    palette: p,
                    prefs: widget.prefs,
                    layer: ZiGlassLayer.composer,
                    radius: 16,
                    padding: const EdgeInsets.fromLTRB(12, 8, 10, 8),
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        Row(
                          crossAxisAlignment: CrossAxisAlignment.end,
                          children: [
                            Expanded(
                              child: Focus(
                                onKeyEvent: (_, event) {
                                  if (_mentionOpen &&
                                      filteredMentionBots.isNotEmpty &&
                                      event is KeyDownEvent &&
                                      (event.logicalKey == LogicalKeyboardKey.enter ||
                                          event.logicalKey == LogicalKeyboardKey.numpadEnter) &&
                                      !HardwareKeyboard.instance.isShiftPressed &&
                                      !HardwareKeyboard.instance.isControlPressed) {
                                    _insertMention(filteredMentionBots.first);
                                    return KeyEventResult.handled;
                                  }
                                  switch (ziClassifyEnterKeyEvent(event, _inputCtrl.value, widget.prefs)) {
                                    case ZiEnterKeyAction.submit:
                                      unawaited(_send(notifier, g.id));
                                      return KeyEventResult.handled;
                                    case ZiEnterKeyAction.insertNewline:
                                      ziInsertNewlineInController(_inputCtrl);
                                      _onInputChanged(_inputCtrl.text);
                                      return KeyEventResult.handled;
                                    case ZiEnterKeyAction.ignore:
                                      return KeyEventResult.ignored;
                                  }
                                },
                                child: ZiInteractiveEditableText(
                                  controller: _inputCtrl,
                                  focusNode: _inputFocus,
                                  maxLines: 5,
                                  minLines: 1,
                                  keyboardType: TextInputType.multiline,
                                  style: ZiTypography.ui(
                                    fontSize: 13.5,
                                    height: 1.5,
                                    color: p.ink,
                                    lang: widget.prefs.language,
                                  ),
                                  locale: ZiTypography.appLocale(widget.prefs.language),
                                  cursorColor: p.brand,
                                  backgroundCursorColor: p.brandSoft,
                                  onChanged: _onInputChanged,
                                ),
                              ),
                            ),
                            const SizedBox(width: 8),
                            ZiButton(
                              label: '@',
                              variant: ZiButtonVariant.chip,
                              palette: p,
                              fontSize: 12.2,
                              padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 5),
                              onTap: () => setState(() {
                                _mentionOpen = !_mentionOpen;
                                _mentionFilter = '';
                              }),
                            ),
                            const SizedBox(width: 6),
                            ZiButton(
                              label: en ? 'Send' : '发送',
                              icon: 'arrow-up',
                              variant: ZiButtonVariant.primary,
                              palette: p,
                              padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 6),
                              onTap: () => _send(notifier, g.id),
                            ),
                          ],
                        ),
                      ],
                    ),
                  ),
                ],
              ),
            ),
          ),
        ),
      ],
    );
  }

  Widget _buildHeader(
    WorkbenchState wb,
    GroupViewState view,
    BotSummaryView? coordBot,
    List<BotSummaryView> memberBots,
    ZiDesignPalette p,
    bool en,
    WorkbenchNotifier notifier,
  ) {
    final g = view.group;
    final cycle = view.cycle;
    final limited = cycle.limited;
    final pr = wb.preview;
    final tasksOpen = pr.visible && pr.tab == PreviewTabKind.group;

    return Padding(
      padding: const EdgeInsets.fromLTRB(16, 10, 14, 10),
      child: Row(
        children: [
          ZiGroupAvatar(
            avatars: [for (final b in memberBots.take(4)) b.resolvedAvatar],
            palette: p,
            size: 32,
            busy: view.activeMembers.any((m) => m.running),
          ),
          const SizedBox(width: 10),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Row(
                  children: [
                    Flexible(
                      child: Text(
                        g.name,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(fontSize: 14.5, fontWeight: FontWeight.w700, color: p.ink),
                      ),
                    ),
                    const SizedBox(width: 8),
                    ZiBadge(
                      label: '★ ${coordBot?.label ?? g.coordinator.name}',
                      color: p.brand,
                      backgroundColor: p.brandSoft,
                      fontSize: 10.4,
                    ),
                  ],
                ),
                const SizedBox(height: 2),
                Text(
                  memberBots.map((b) => b.label).join(' · '),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(fontSize: 11.2, color: p.muted),
                ),
              ],
            ),
          ),
          Wrap(
            spacing: 6,
            runSpacing: 4,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              Container(
                padding: const EdgeInsets.symmetric(horizontal: 6.5, vertical: 1.5),
                decoration: BoxDecoration(
                  color: limited ? p.warn.withValues(alpha: 0.16) : p.shell,
                  borderRadius: BorderRadius.circular(999),
                  border: Border.all(color: limited ? p.warn : p.line),
                ),
                child: DefaultTextStyle(
                  style: TextStyle(fontSize: 11.0, fontWeight: FontWeight.w600, color: limited ? p.warn : p.muted),
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Text(en ? 'Auto ' : '自动来回 '),
                      ZiHopNumber(text: '${cycle.autoRoundsUsed}'),
                      const Text('/'),
                      ZiHopNumber(text: '${g.autoRoundLimit}'),
                    ],
                  ),
                ),
              ),
              if (limited)
                ZiButton(
                  label: en ? 'Continue' : '继续回合',
                  icon: 'play',
                  variant: ZiButtonVariant.primary,
                  palette: p,
                  fontSize: 11.2,
                  padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 4),
                  onTap: () => notifier.continueGroupRounds(g.id),
                ),
              ZiButton(
                label: g.paused ? (en ? 'Resume' : '恢复对话') : (en ? 'Pause' : '暂停'),
                icon: g.paused ? 'play' : 'pause',
                variant: ZiButtonVariant.chip,
                selected: g.paused,
                palette: p,
                fontSize: 11.2,
                padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 4),
                onTap: () => notifier.setGroupPaused(g.id, !g.paused),
              ),
              ZiButton(
                label: en ? 'Members' : '成员',
                icon: 'skill',
                variant: ZiButtonVariant.chip,
                palette: p,
                fontSize: 11.2,
                padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
                onTap: () => notifier.openGroupModal(editGroupId: g.id),
              ),
              ZiButton(
                label: en ? 'Tasks' : '任务',
                icon: 'check-circle',
                variant: ZiButtonVariant.chip,
                selected: tasksOpen,
                palette: p,
                fontSize: 11.2,
                padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
                onTap: () => notifier.openGroupTasksPanel(),
              ),
            ],
          ),
        ],
      ),
    );
  }

  Widget _buildMessageRow(
    GroupMessageView m,
    WorkbenchState wb,
    GroupViewState view,
    ZiDesignPalette p,
    bool en,
    WorkbenchNotifier notifier,
  ) {
    if (m.kind == 'notice') {
      return Padding(
        padding: const EdgeInsets.symmetric(vertical: 6),
        child: Center(
          child: ZiBadge(
            label: m.content,
            color: p.muted,
            backgroundColor: p.shell.withValues(alpha: 0.78),
            borderColor: p.line,
            fontSize: 11.0,
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
          ),
        ),
      );
    }

    if (m.senderKind == 'user') {
      return Padding(
        padding: const EdgeInsets.symmetric(vertical: 8),
        child: Align(
          alignment: Alignment.centerRight,
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 620),
            child: ZiHoverTap(
              onTap: null,
              builder: (_, hovered, _) => Column(
                crossAxisAlignment: CrossAxisAlignment.end,
                children: [
                  Container(
                    padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
                    decoration: BoxDecoration(
                      color: p.bubble,
                      borderRadius: BorderRadius.circular(14),
                      border: Border.all(color: p.glassBorder),
                    ),
                    child: ZiSelectableArea(
                      child: Text(
                        m.content,
                        style: ZiTypography.ui(fontSize: 13.4, height: 1.5, color: p.ink, lang: widget.prefs.language),
                      ),
                    ),
                  ),
                  if (hovered && wb.groups.length > 1)
                    Padding(
                      padding: const EdgeInsets.only(top: 4),
                      child: ZiButton(
                        label: en ? 'Relay to Group' : '转发至其他群',
                        icon: 'up-right',
                        variant: ZiButtonVariant.link,
                        palette: p,
                        fontSize: 10.6,
                        onTap: () => setState(() => _relayPickerMsg = m),
                      ),
                    ),
                ],
              ),
            ),
          ),
        ),
      );
    }

    final bot = m.senderBot != null ? wb.findBotByKey(m.senderBot!.key) : null;
    final isCoord = m.senderBot != null && m.senderBot!.key == view.group.coordinator.key;
    final isEventCard = m.kind == 'task_assigned' ||
        m.kind == 'question' ||
        m.kind == 'task_finished' ||
        m.kind == 'cross_group';

    final cardTint = switch (m.kind) {
      'task_assigned' => p.brand,
      'question' => p.warn,
      'task_finished' => p.success,
      'cross_group' => p.brand,
      _ => p.muted,
    };
    final kindTitle = switch (m.kind) {
      'task_assigned' => en ? 'Task Assigned' : '任务派发',
      'question' => en ? 'Peer Question' : '成员提问',
      'task_finished' => en ? 'Task Settled' : '任务结项',
      'cross_group' => '${en ? 'Cross-Group' : '跨群协同'} · ${m.sourceGroupName ?? ''}',
      _ => null,
    };

    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 8),
      child: ZiHoverTap(
        onTap: null,
        builder: (_, hovered, _) => Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            ZiBotAvatar(
              spec: bot?.resolvedAvatar ?? BotAvatarSpec.forName(m.senderBot?.name ?? m.senderLabel),
              size: 30,
              isCoordinator: isCoord,
              haloColor: p.paper,
            ),
            const SizedBox(width: 10),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Row(
                    children: [
                      Text(
                        m.senderLabel,
                        style: TextStyle(fontSize: 12.6, fontWeight: FontWeight.w700, color: p.ink),
                      ),
                      if (isCoord) ...[
                        const SizedBox(width: 5),
                        ZiBadge(label: '统筹', color: p.brand, backgroundColor: p.brandSoft, fontSize: 9.8),
                      ],
                      if (kindTitle != null) ...[
                        const SizedBox(width: 6),
                        ZiBadge(
                          label: kindTitle,
                          color: cardTint,
                          backgroundColor: cardTint.withValues(alpha: 0.14),
                          fontSize: 10.0,
                        ),
                      ],
                      if ((m.traceSummary ?? '').isNotEmpty) ...[
                        const SizedBox(width: 6),
                        ZiBadge(label: m.traceSummary!, color: p.muted, backgroundColor: p.shell, fontSize: 10.0),
                      ],
                      const Spacer(),
                      if (hovered && m.senderBot != null) ...[
                        ZiButton(
                          label: en ? 'Reply' : '回复',
                          variant: ZiButtonVariant.link,
                          palette: p,
                          fontSize: 10.8,
                          onTap: () {
                            setState(() => _replyTarget = m);
                            _inputFocus.requestFocus();
                          },
                        ),
                      ],
                      if (hovered && wb.groups.length > 1)
                        ZiButton(
                          label: en ? 'Relay' : '转发',
                          variant: ZiButtonVariant.link,
                          palette: p,
                          fontSize: 10.8,
                          onTap: () => setState(() => _relayPickerMsg = m),
                        ),
                    ],
                  ),
                  const SizedBox(height: 4),
                  Container(
                    padding: isEventCard
                        ? const EdgeInsets.symmetric(horizontal: 12, vertical: 9)
                        : const EdgeInsets.only(top: 2),
                    decoration: isEventCard
                        ? BoxDecoration(
                            color: p.surface.withValues(alpha: p.isDark ? 0.45 : 0.68),
                            borderRadius: BorderRadius.circular(11),
                            border: Border.all(color: cardTint.withValues(alpha: 0.35)),
                          )
                        : null,
                    child: ZiSelectableArea(
                      child: ZiRichMarkdown(
                        data: m.content,
                        palette: p,
                        onOpenLocalPath: (rel) => notifier.openPathSmart(rel), localPathExists: (rel) => notifier.localPathExists(rel),
                        onOpenPathWithDefaultApp: (rel) => unawaited(launchUrl(Uri.file(notifier.resolveLocalFilePath(rel)))),
                        onRevealLocalPath: (rel) => unawaited(ZiWindowBridge.revealInFolder(notifier.resolveLocalFilePath(rel))),
                        onCopyToast: notifier.showToast,
                      ),
                    ),
                  ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildLiveMemberRow(
    MemberLiveStateView live,
    WorkbenchState wb,
    GroupRecordView g,
    ZiDesignPalette p,
    bool en,
    WorkbenchNotifier notifier,
  ) {
    final bot = wb.findBotByKey(live.botKey);
    final label = bot?.label ?? live.botKey.split(':').last;
    final isCoord = live.botKey == g.coordinator.key;

    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 8),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          ZiBotAvatar(
            spec: bot?.resolvedAvatar ?? BotAvatarSpec.forName(label),
            size: 30,
            isCoordinator: isCoord,
            busy: true,
            haloColor: p.paper,
          ),
          const SizedBox(width: 10),
          Expanded(
            child: ZiGlassCard(
              palette: p,
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Row(
                    children: [
                      ZiThinkingOrb(animation: _orbSpin, color: p.brand, size: 15),
                      const SizedBox(width: 7),
                      Text(
                        label,
                        style: TextStyle(fontSize: 12.6, fontWeight: FontWeight.w700, color: p.ink),
                      ),
                      if (live.queued > 0 && !live.running) ...[
                        const SizedBox(width: 6),
                        ZiBadge(
                          label: en ? 'Queued (${live.queued})' : '排队中 (${live.queued})',
                          color: p.muted,
                          backgroundColor: p.shell,
                          fontSize: 10.0,
                        ),
                      ],
                      const Spacer(),
                      if (live.running)
                        ZiButton(
                          label: en ? 'Stop' : '停止',
                          icon: 'pause',
                          palette: p,
                          fontSize: 10.8,
                          padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
                          onTap: () => notifier.stopGroupMember(g.id, live.botKey),
                        ),
                    ],
                  ),
                  if (live.running || live.partialReasoning.isNotEmpty || live.activeTools.isNotEmpty) ...[
                    const SizedBox(height: 6),
                    ZiTraceTimeline(
                      key: ValueKey('grp-live-${g.id}-${live.botKey}'),
                      palette: p,
                      reasoning: live.partialReasoning,
                      tools: [
                        for (var ti = 0; ti < live.activeTools.length; ti++)
                          DisplayItem(kind: 'tool', name: live.activeTools[ti], callId: 'grp_${live.botKey}_$ti'),
                      ],
                      running: live.running,
                      defaultExpanded: true,
                      thoughtDefaultExpanded: widget.prefs.thoughtExpandedByDefault,
                      activity: (live.currentTaskTitle != null && live.currentTaskTitle!.trim().isNotEmpty)
                          ? RunActivityView(label: live.currentTaskTitle!.trim())
                          : null,
                    ),
                  ],
                  if (live.partialText.isNotEmpty) ...[
                    const SizedBox(height: 6),
                    ZiSelectableArea(
                      child: ZiRichMarkdown(
                        data: '${live.partialText} ▍',
                        palette: p,
                        streaming: true,
                        onOpenLocalPath: (rel) => notifier.openPathSmart(rel), localPathExists: (rel) => notifier.localPathExists(rel),
                        onOpenPathWithDefaultApp: (rel) => unawaited(launchUrl(Uri.file(notifier.resolveLocalFilePath(rel)))),
                        onRevealLocalPath: (rel) => unawaited(ZiWindowBridge.revealInFolder(notifier.resolveLocalFilePath(rel))),
                        onCopyToast: notifier.showToast,
                      ),
                    ),
                  ],
                ],
              ),
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildRelayPickerOverlay(
    WorkbenchState wb,
    GroupRecordView g,
    ZiDesignPalette p,
    bool en,
    WorkbenchNotifier notifier,
  ) {
    final msg = _relayPickerMsg!;
    final others = wb.groups.where((it) => it.group.id != g.id).toList();
    return Positioned(
      right: 18,
      bottom: 14,
      child: ZiGlassPanel.fromPrefs(
        palette: p,
        prefs: widget.prefs,
        layer: ZiGlassLayer.popover,
        radius: 13,
        elevated: true,
        padding: const EdgeInsets.all(10),
        child: SizedBox(
          width: 240,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Row(
                children: [
                  Expanded(
                    child: Text(
                      en ? 'Relay message to group' : '选择转发目标群聊',
                      style: TextStyle(fontSize: 12.0, fontWeight: FontWeight.w700, color: p.ink),
                    ),
                  ),
                  GestureDetector(
                    onTap: () => setState(() => _relayPickerMsg = null),
                    child: ZiIcon('close', size: 12, color: p.muted),
                  ),
                ],
              ),
              const SizedBox(height: 6),
                for (final og in others)
                  ZiMenuRow(
                    icon: 'up-right',
                    label: og.group.name,
                    palette: p,
                    onTap: () async {
                      setState(() => _relayPickerMsg = null);
                      await notifier.relayGroupMessage(
                        fromGroupId: g.id,
                        toGroupId: og.group.id,
                        text: '[转发自 ${msg.senderLabel}] ${msg.content}',
                      );
                    },
                  ),
              ],
            ),
          ),
        ),
      );
  }
}
