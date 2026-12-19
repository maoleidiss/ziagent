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
import 'mobile_turn_activity.dart';
import 'portrait_3d.dart';

/// 第 3 页：个人智能（3D 动态形象 + 实时任务状态条 + 悬浮迷雾输入栏 + 单一连续常驻对话 + 后台委派跟踪）。
String resolveCompanionStatusLabel({
  required SessionStateView? session,
  required CompanionStatusView companionStatus,
  required List<DelegationRecordView> delegations,
  String companionName = 'ZiAgent',
}) {
  if (session != null && session.busy) {
    if (session.activeTools.isNotEmpty) {
      final tool = session.activeTools.last;
      final pres = tool.presentation;
      if (pres != null && pres.action.trim().isNotEmpty) {
        final target = pres.target.trim();
        return target.isNotEmpty
            ? '${pres.action.trim()} · $target'
            : pres.action.trim();
      }
      if (tool.name.trim().isNotEmpty) {
        return '执行 ${tool.name.trim()}';
      }
    }
    final actLabel = session.activity?.label.trim() ?? '';
    if (actLabel.isNotEmpty) {
      return actLabel;
    }
    if (session.planningTools.isNotEmpty) {
      final tool = session.planningTools.last;
      final action = tool.presentation?.action.trim() ?? '';
      return action.isNotEmpty ? action : '准备 ${tool.name}';
    }
    final todo = session.todo;
    if (todo != null) {
      for (final entry in todo.flatSteps) {
        if (entry.step.status == TodoStatus.inProgress &&
            entry.step.title.trim().isNotEmpty) {
          return entry.step.title.trim();
        }
      }
    }
    if (session.partialText.isNotEmpty) return '正在生成回复…';
    if (session.partialReasoningSummary.isNotEmpty) return '正在深度思考…';
    return '正在处理任务…';
  }

  final runningDelegations =
      delegations.where((d) => d.isRunning).toList(growable: false);
  if (runningDelegations.isNotEmpty) {
    final first = runningDelegations.first;
    final title = first.title.trim().isNotEmpty
        ? first.title.trim()
        : '委托 ${first.botDisplayName} 执行中';
    return runningDelegations.length > 1
        ? '$title (+${runningDelegations.length - 1})'
        : title;
  }

  if (companionStatus.state != 'idle') {
    final lbl = companionStatus.label.trim();
    if (lbl.isNotEmpty && lbl != '自由状态') {
      return lbl;
    }
    return switch (companionStatus.state) {
      'delegating' => '后台委派执行中',
      'reading_moment' => '正在看你刚发的动态',
      'replying' => '正在回复动态',
      'thinking' => '正在思考…',
      _ => '正在处理任务…',
    };
  }

  final cleanName = companionName.trim();
  return (cleanName.isNotEmpty && cleanName != 'ZiAgent') ? cleanName : 'ziagent';
}

/// 按个人智能「方案 A 活人感人设」切分口语连发短气泡（仅在代码块外遇到 ` || ` 时分段）。
List<String> splitCompanionBubbles(String raw) {
  final trimmed = raw.trim();
  if (trimmed.isEmpty) return const [];
  final parts = <String>[];
  final cur = StringBuffer();
  var inFence = false;
  var i = 0;
  while (i < trimmed.length) {
    if (trimmed.startsWith('```', i)) {
      inFence = !inFence;
      cur.write('```');
      i += 3;
      continue;
    }
    if (!inFence &&
        i + 4 <= trimmed.length &&
        trimmed.substring(i, i + 4) == ' || ') {
      final seg = cur.toString().trim();
      if (seg.isNotEmpty) parts.add(seg);
      cur.clear();
      i += 4;
      continue;
    }
    cur.write(trimmed[i]);
    i++;
  }
  final tail = cur.toString().trim();
  if (tail.isNotEmpty) parts.add(tail);
  return parts;
}

class ZiViewHome extends ConsumerStatefulWidget {
  const ZiViewHome({super.key, required this.responsive});

  final ZiMobileResponsive responsive;

  @override
  ConsumerState<ZiViewHome> createState() => _ZiViewHomeState();
}

class _ZiViewHomeState extends ConsumerState<ZiViewHome>
    with ZiMobileChatPageMixin {
  bool _inputFocused = false;
  bool _typingConfused = false;
  Timer? _confusedResetTimer;
  String? _savedMomentMsgId;

  static final RegExp _confusedPattern = RegExp(r'[?？]$|(为什么|怎么|啥|难道)');

  @override
  MobileTab get chatPageTab => MobileTab.home;

  @override
  void initState() {
    super.initState();
    chatInputCtrl.addListener(_onInputTextChanged);
  }

  @override
  void onChatInputFocusChanged(bool hasFocus) {
    setState(() {
      _inputFocused = hasFocus;
      if (hasFocus) {
        attachMenuOpen = false;
        modelSheetOpen = false;
      }
    });
  }

  void _onInputTextChanged() {
    final txt = chatInputCtrl.text.trim();
    if (txt.isEmpty) {
      _confusedResetTimer?.cancel();
      if (_typingConfused && mounted) {
        setState(() => _typingConfused = false);
      }
      return;
    }
    if (_confusedPattern.hasMatch(txt)) {
      _confusedResetTimer?.cancel();
      if (!_typingConfused && mounted) {
        setState(() => _typingConfused = true);
      }
      _confusedResetTimer = Timer(const Duration(milliseconds: 1600), () {
        if (mounted) setState(() => _typingConfused = false);
      });
    }
  }

  @override
  void dispose() {
    _confusedResetTimer?.cancel();
    chatInputCtrl.removeListener(_onInputTextChanged);
    super.dispose();
  }

  Future<void> _send() async {
    final notifier = ref.read(mobileProvider.notifier);
    await sendChatPromptLossless(
      send: (txt, atts) async {
        var sid = ref.read(mobileProvider).companionSessionId;
        if (sid == null) {
          await notifier.ensurePersonalCompanion();
          if (!mounted) return false;
          sid = ref.read(mobileProvider).companionSessionId;
        }
        if (sid == null) return false;
        return notifier.sendSessionPrompt(
          sid,
          txt,
          isCompanion: true,
          attachments: atts,
        );
      },
    );
  }

  @override
  Widget build(BuildContext context) {
    // 仅订阅 3D 肖像与外框轻量字段；流式增量由 ZiMobileSessionThread 独立刷新，零整页重建
    ref.watch(
      mobileProvider.select(
        (s) => (
          s.auraIntensity,
          s.ziAvatarSize,
          s.ziNameScale,
          s.sendOnEnter,
          s.selectedEffort,
          s.thoughtDefaultExpanded,
          s.modelAdmin,
          s.uploadProgress,
          s.draftRestoreEvent,
          s.commandDataEvent,
          s.deepChatDraft,
          s.isPaired,
          s.companionSessionId,
          s.companionSession?.busy ?? false,
          s.companionSession?.model,
          s.companionSession?.modelReference,
          s.companionSession?.effort,
          s.companionSession?.contextTokens,
          s.companionSession?.contextLimit,
          s.companionSession?.partialText.isNotEmpty ?? false,
          s.companionSession?.activeTools.isNotEmpty ?? false,
          s.companionSession?.activity?.label,
          s.companionStatus,
          s.delegations,
          s.profile.companionName,
        ),
      ),
    );
    final st = ref.read(mobileProvider);
    final notifier = ref.read(mobileProvider.notifier);
    final p = st.palette;
    final uiPal = p.toUiPalette();
    final r = widget.responsive;
    final padTop = MediaQuery.paddingOf(context).top;
    final padBot = MediaQuery.paddingOf(context).bottom;
    final kb = MediaQuery.viewInsetsOf(context).bottom;
    final sheetBottomBase = padBot > 0 ? padBot + 6.0 : 12.0;
    final bottomSafe = kb > 0 ? kb + 8.0 : sheetBottomBase;

    if (st.deepChatDraft != null && st.deepChatDraft!.isNotEmpty) {
      final draft = st.deepChatDraft!;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted) return;
        chatInputCtrl.text = draft;
        chatInputCtrl.selection =
            TextSelection.collapsed(offset: chatInputCtrl.text.length);
        notifier.consumeDeepChatDraft();
        chatInputFocus.requestFocus();
      });
    }

    final sess = st.companionSession;
    final busy = sess?.busy ?? false;
    final hasRunningDelegation = st.delegations.any((d) => d.isRunning);
    final hasServerTask = st.companionStatus.state != 'idle';
    final portraitState = busy
        ? ((sess?.partialText.isNotEmpty ?? false) ? 'speaking' : 'thinking')
        : (hasRunningDelegation
            ? 'delegating'
            : (hasServerTask
                ? st.companionStatus.state
                : (_inputFocused ? 'listening' : 'idle')));
    final portraitMood = (!busy && _typingConfused)
        ? 'confused'
        : st.companionStatus.mood;
    final statusLabel = resolveCompanionStatusLabel(
      session: sess,
      companionStatus: st.companionStatus,
      delegations: st.delegations,
      companionName: st.profile.companionName,
    );
    final portraitSize =
        (st.ziAvatarSize * r.avatarScale).clamp(44.0, 120.0);
    final delegations = st.delegations.take(3).toList(growable: false);

    return Stack(
      children: [
        // 1. 全屏滚动流（流式增量局部刷新，零整页重建）
        Positioned.fill(
          child: ziWrapDismissKeyboardArea(
            kb,
            ZiMobileSessionThread(
              sessionSelector: (s) => s.companionSession,
              scrollController: chatScrollCtrl,
              responsive: r,
                padding: EdgeInsets.fromLTRB(
                  r.pagePaddingH,
                  padTop + portraitSize + 44,
                  r.pagePaddingH,
                  bottomSafe + 78,
                ),
                msgKeyPrefix: 'home',
                showErrorBanner: false,
                showDivider: false,
                headerWidgets: [
                  for (final rec in delegations)
                    ZiDelegationCard(
                      delegation: rec,
                      palette: uiPal,
                      onOpenBot: () => unawaited(notifier.jumpToDelegatedBot(rec)),
                    ),
                ],
                emptyBuilder: (pal) => Center(
                  child: Padding(
                    padding: EdgeInsets.fromLTRB(
                      28,
                      (padTop + portraitSize + 44) * 0.72,
                      28,
                      bottomSafe + 78,
                    ),
                    child: Text(
                      st.isPaired
                          ? '${st.profile.companionName.trim().isNotEmpty && st.profile.companionName.trim() != 'ZiAgent' ? '${st.profile.companionName.trim()} 在这，' : ''}有什么想聊的，随时告诉我'
                          : '配对连接 PC 后，我在后台替你跑任务、盯动态、记备忘',
                      textAlign: TextAlign.center,
                      style: TextStyle(fontSize: 15, color: pal.fgMuted),
                    ),
                  ),
                ),
                customTextBuilder: (txt, pal, up, fs, {streaming = false}) =>
                    _buildCompanionBubbles(txt, fs, pal, up, notifier, streaming: streaming),
                onOpenAgent: (sub) => setState(() => inspectingSubagent = sub),
                extraFooterBuilder: (msgKey, fullText, pal) {
                  final isSaved = _savedMomentMsgId == msgKey;
                  return [
                    const SizedBox(width: 4),
                    ZiSpringTap(
                      onTap: () {
                        setState(() => _savedMomentMsgId = msgKey);
                        unawaited(notifier.saveAssistantTextToMoments(fullText));
                      },
                      child: Container(
                        padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 4),
                        decoration: BoxDecoration(
                          color: isSaved ? pal.brandSoft : pal.surfaceSubtle,
                          borderRadius: BorderRadius.circular(999),
                        ),
                        child: Row(
                          mainAxisSize: MainAxisSize.min,
                          children: [
                            ZiMobileIcon(
                              isSaved ? 'check' : 'moments',
                              size: 12.5,
                              color: isSaved ? pal.brand : pal.fgSecondary,
                            ),
                            const SizedBox(width: 4),
                            Text(
                              isSaved ? '已存动态' : '存入动态',
                              style: TextStyle(
                                fontSize: 11.2,
                                fontWeight: FontWeight.w600,
                                color: isSaved ? pal.brand : pal.fgSecondary,
                              ),
                            ),
                          ],
                        ),
                      ),
                    ),
                  ];
                },
                onOpenDiff: (d) => setState(() => inspectingDiff = d),
                onOpenArtifact: (art, label) => setState(
                  () => inspectingArtifact = (ref: art, label: label),
                ),
                onOpenImage: (img) => setState(() => inspectingImage = img),
            ),
          ),
        ),
        // 2. 顶部渐隐遮罩 + 3D 个人智能形象（RepaintBoundary 隔离 GLSL Shader 重绘边界）
        Positioned(
          top: 0,
          left: 0,
          right: 0,
          child: Container(
            padding: EdgeInsets.fromLTRB(16, padTop + 10, 16, 12),
            decoration: BoxDecoration(
              gradient: LinearGradient(
                begin: Alignment.topCenter,
                end: Alignment.bottomCenter,
                stops: const [0.0, 0.65, 1.0],
                colors: [p.bg, p.bgFade92, p.bg.withValues(alpha: 0.0)],
              ),
            ),
            child: Center(
              child: RepaintBoundary(
                child: ZiPortrait3D(
                  palette: p,
                  state: portraitState,
                  mood: portraitMood,
                  statusLabel: statusLabel,
                  size: portraitSize,
                  nameScale: st.ziNameScale,
                  auraIntensity: st.auraIntensity,
                ),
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
          sessionSelector: (s) => s.companionSession,
          showComposer: true,
          showModelAndAttach: true,
          showSlashCommands: false,
          showAsyncToggle: false,
          placeholder: '消息',
          onSend: () => unawaited(_send()),
        ),
      ],
    );
  }

  Widget _buildCompanionBubbles(
    String rawText,
    double fontScale,
    ZiMobilePalette p,
    ZiUiPalette uiPal,
    MobileNotifier notifier, {
    bool streaming = false,
  }) {
    final segments = splitCompanionBubbles(rawText);
    if (segments.length <= 1) {
      return ZiRichMarkdown(
        data: streaming ? '$rawText ▍' : rawText,
        palette: uiPal,
        fontScale: fontScale,
        streaming: streaming,
        onCopyToast: notifier.showToast,
        onOpenUrl: (u) => ziHandleMobileOpenUrl(u, notifier.showToast),
        onTapImage: (src, alt, bytes) =>
            setState(() => inspectingImage = (title: alt.trim().isNotEmpty ? alt.trim() : '图片预览', ref: null, bytes: bytes, src: src)),
        horizontalScrollWrapper: ziMobileHorizontalScrollIsolator,
      );
    }
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        for (var i = 0; i < segments.length; i++)
          Container(
            margin: EdgeInsets.only(bottom: i == segments.length - 1 ? 0 : 8),
            padding: const EdgeInsets.symmetric(horizontal: 13, vertical: 9),
            decoration: BoxDecoration(
              color: p.surfaceElevated,
              borderRadius: const BorderRadius.only(
                topLeft: Radius.circular(6),
                topRight: Radius.circular(18),
                bottomLeft: Radius.circular(18),
                bottomRight: Radius.circular(18),
              ),
              border: Border.all(color: p.borderSubtle),
              
            ),
            child: ZiRichMarkdown(
              data: (streaming && i == segments.length - 1) ? '${segments[i]} ▍' : segments[i],
              palette: uiPal,
              fontScale: fontScale,
              streaming: streaming && i == segments.length - 1,
              onCopyToast: notifier.showToast,
              onOpenUrl: (u) => ziHandleMobileOpenUrl(u, notifier.showToast),
              onTapImage: (src, alt, bytes) => setState(() => inspectingImage = (title: alt.trim().isNotEmpty ? alt.trim() : '图片预览', ref: null, bytes: bytes, src: src)),
              horizontalScrollWrapper: ziMobileHorizontalScrollIsolator,
            ),
          ),
      ],
    );
  }
}
