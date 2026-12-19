import 'dart:convert';

import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../protocol/models.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/zi_theme.dart';
import 'conversation_pane.dart';
import 'zi_controls.dart';

/// 右侧内容区子代理聊天对话视图（薄封装）：
/// - 展示、时间线、气泡、输入框全部复用普通会话的 [ZiConversationPane]，
///   仅按当前聚焦子代理切换其消息条目，并在条目缺失时从父会话交互合成回退条目；
/// - 输入框发送时自动在文本前冠以该子代理的 @ 提及，定向到该子代理。
class ZiAgentChatView extends ConsumerWidget {
  const ZiAgentChatView({
    super.key,
    required this.session,
    required this.focusedAgentId,
    required this.palette,
    required this.prefs,
    this.splitSlot,
    this.onSelectAgent,
  });

  final SessionStateView? session;
  final String? focusedAgentId;
  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final SplitSlot? splitSlot;
  final ValueChanged<SubagentView>? onSelectAgent;

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final p = palette;
    final en = prefs.language == 'en';
    final sid = session?.sessionId;
    final s = sid != null ? ref.watch(workbenchProvider.select((w) => w.sessions[sid])) : null;
    final effective = s ?? session;
    final subagents = effective?.subagents ?? const <SubagentView>[];

    if (subagents.isEmpty) {
      return Center(
        child: Padding(
          padding: const EdgeInsets.all(24),
          child: ZiGlassCard(
            palette: p,
            padding: const EdgeInsets.all(20),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                Text(
                  en ? 'Subagent Conversation' : '子代理会话',
                  style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w700, color: p.ink),
                ),
                const SizedBox(height: 6),
                Text(
                  en
                      ? 'No subagents have run in this session yet. Click a subagent in the dock or trace to open its conversation here.'
                      : '当前会话暂无子代理记录。在对话中委派子代理后，点击对应子代理即可在此查看它的对话。',
                  textAlign: TextAlign.center,
                  style: TextStyle(fontSize: 12.2, height: 1.6, color: p.muted),
                ),
              ],
            ),
          ),
        ),
      );
    }

    final focused = subagents.firstWhere(
      (a) => a.agentId == focusedAgentId,
      orElse: () => subagents.last,
    );
    final delegation = focused.goal.isNotEmpty
        ? focused.goal
        : focused.request.isNotEmpty
            ? focused.request
            : _extractParentInteractions(effective, focused).initialPrompt;
    final delegationText = <String>[
      if (delegation.isNotEmpty) delegation,
      if (focused.acceptance.isNotEmpty) '${en ? 'Acceptance' : '验收标准'}：${focused.acceptance.join('；')}',
    ].join('\n\n');
    final baseItems = focused.items.isEmpty ? _synthesizeItems(effective, focused) : List<DisplayItem>.of(focused.items);
    final itemsOverride = _withDelegationBubble(baseItems, delegationText);

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        // 派发原文已作为流内第一条普通用户气泡呈现(见 _withDelegationBubble),不再单独置顶。
        Expanded(
          child: ZiConversationPane(
            palette: p,
            prefs: prefs,
            sessionId: effective?.sessionId,
            focusedAgentId: focused.agentId,
            itemsOverride: itemsOverride,
            agentMentionName: focused.handle ?? (focused.name.isNotEmpty ? '@${focused.name}' : null),
          ),
        ),
      ],
    );
  }

  /// 保证派发原文(含验收标准)以普通用户气泡作为流内第一条呈现,与普通会话里用户输入一致;
  /// 首条已是同一原文(合成/真实条目自带初始提示词)时就地补齐验收标准行,避免双份重复。
  List<DisplayItem> _withDelegationBubble(List<DisplayItem> items, String delegationText) {
    final text = delegationText.trim();
    if (text.isEmpty) return items;
    if (items.isNotEmpty && items.first.kind == 'user') {
      final firstText = items.first.text.trim();
      if (firstText == text) return items;
      if (firstText.isNotEmpty && text.startsWith(firstText)) {
        final first = items.first;
        return [DisplayItem(kind: 'user', text: text, messageId: first.messageId, clientId: first.clientId), ...items.skip(1)];
      }
    }
    return [DisplayItem(kind: 'user', text: text), ...items];
  }

  /// 子代理自身条目为空时，从父会话的 spawn/followup/wait 交互与 handoff 摘要
  /// 合成普通会话可渲染的条目列表（仅数据适配，呈现完全复用普通会话）。
  List<DisplayItem> _synthesizeItems(SessionStateView? s, SubagentView sub) {
    final parent = _extractParentInteractions(s, sub);
    final items = <DisplayItem>[];
    final emitted = <String>{};

    void addAssistant(String raw) {
      final clean = raw.trim();
      if (clean.isNotEmpty && emitted.add(clean)) items.add(DisplayItem(kind: 'assistant', text: clean));
    }

    void addUser(String raw) {
      final clean = raw.trim();
      if (clean.isNotEmpty) items.add(DisplayItem(kind: 'user', text: clean));
    }

    final initialPrompt = parent.initialPrompt.isNotEmpty ? parent.initialPrompt : (sub.goal.isNotEmpty ? sub.goal : sub.request);
    addUser(initialPrompt);

    final handoffs = sub.handoffs;
    final followups = parent.followups;
    if (handoffs.isNotEmpty) addAssistant(handoffs.first.summary);
    for (var i = 0; i < followups.length; i++) {
      addUser(followups[i]);
      if (i + 1 < handoffs.length) addAssistant(handoffs[i + 1].summary);
    }
    for (var i = followups.length + 1; i < handoffs.length; i++) {
      addAssistant(handoffs[i].summary);
    }
    if (sub.report.isNotEmpty) {
      addAssistant(sub.report);
    } else if (!sub.busy) {
      for (final rep in parent.waitReports) {
        addAssistant(rep);
      }
    }
    if (items.isEmpty && sub.goal.isNotEmpty) addUser(sub.goal);
    return items;
  }

  ({String initialPrompt, List<String> followups, List<String> waitReports}) _extractParentInteractions(
    SessionStateView? s,
    SubagentView sub,
  ) {
    if (s == null) return (initialPrompt: '', followups: const [], waitReports: const []);
    var initialPrompt = '';
    final followups = <String>[];
    final waitReports = <String>[];

    bool matchesId(String raw) {
      final clean = raw.trim();
      if (clean.isEmpty) return false;
      if (clean == sub.agentId) return true;
      final h = sub.handle;
      return h != null && (clean == h || '@$clean' == h || clean == h.replaceFirst('@', ''));
    }

    for (final it in [...s.items, ...s.activeTools]) {
      if (it.name != 'agent') continue;
      final action = (it.arguments['action'] ?? '').toString();
      Map<Object?, Object?>? decoded;
      final res = it.result?.trim();
      if (res != null && res.startsWith('{')) {
        try {
          final obj = jsonDecode(res);
          if (obj is Map) decoded = obj;
        } catch (_) {}
      }

      if (action == 'spawn') {
        final hit = (decoded != null && matchesId(decoded['agent_id']?.toString() ?? '')) ||
            (it.arguments['title']?.toString().trim() ?? '') == sub.name ||
            matchesId(it.arguments['handle']?.toString() ?? '');
        if (hit && initialPrompt.isEmpty) {
          final g = ((it.arguments['task'] as Map?)?['goal'] ?? '').toString().trim();
          if (g.isNotEmpty) initialPrompt = g;
        }
      } else if (action == 'batch_tasks') {
        for (final entry in (decoded?['spawned'] as List?) ?? const []) {
          if (entry is Map && matchesId(entry['agent_id']?.toString() ?? '') && initialPrompt.isEmpty) {
            final g = (((entry['task'] as Map?)?['contract'] as Map?)?['goal'] ?? '').toString().trim();
            if (g.isNotEmpty) initialPrompt = g;
          }
        }
      } else if (action == 'followup' || action == 'message' || action == 'resume') {
        if (matchesId((it.arguments['agent_id'] ?? '').toString()) ||
            matchesId(decoded?['agent_id']?.toString() ?? '')) {
          final msg = (it.arguments['text'] ?? '').toString().trim();
          if (msg.isNotEmpty) followups.add(msg);
        }
      } else if ((action == 'wait' || action == 'status') && decoded != null) {
        void collect(Map obj) {
          if (!matchesId(obj['agent_id']?.toString() ?? '')) return;
          final rep = ((obj['task'] as Map?)?['report'] ?? '').toString().trim();
          if (rep.isNotEmpty && !waitReports.contains(rep)) waitReports.add(rep);
        }

        collect(decoded);
        for (final a in (decoded['agents'] as List?) ?? const []) {
          if (a is Map) collect(a);
        }
      }
    }
    return (initialPrompt: initialPrompt, followups: followups, waitReports: waitReports);
  }
}
