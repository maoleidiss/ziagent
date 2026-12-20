import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart';

import '../state/mobile_state.dart';
import '../theme/mobile_theme.dart';
import 'mobile_chat_shared.dart';
import 'mobile_composer.dart';
import 'mobile_glass_motion.dart';
import 'mobile_icon.dart';
import 'mobile_turn_activity.dart';
import 'model_effort_sheet.dart';

part 'bot_detail_view.dart';
part 'bot_editor_sheets.dart';

/// Bot 与群聊对话面（已融合进会话页：抽屉 Bot 页签选 Bot 后在会话页主区域内嵌打开本组件的详情形态；
/// 独立导航页已删除，roster 仅在宿主未嵌入时兜底展示）。
class ZiViewBot extends ConsumerStatefulWidget {
  const ZiViewBot({super.key, required this.responsive, this.embeddedDetail = false});
  final ZiMobileResponsive responsive;

  /// 内嵌进会话页时只渲染对话详情（返回走 closeBotDetail 并关闭内嵌层）。
  final bool embeddedDetail;

  @override
  ConsumerState<ZiViewBot> createState() => _ZiViewBotState();
}

class _ZiViewBotState extends ConsumerState<ZiViewBot> with ZiMobileChatPageMixin {
  void _mutate(VoidCallback fn) => setState(fn);

  bool _newMenuOpen = false;
  String? _cardMenuKey; // 'bot:scope:name' | 'grp:id'
  String? _lastCardMenuKey;
  String? _confirmDeleteCardKey;
  bool _mentionOpen = false;
  String _mentionFilter = '';
  final List<BotRefView> _pickedMentions = [];
  GroupMessageView? _replyTarget;
  GroupMessageView? _relayTargetMsg;
  bool _groupTasksOpen = false;
  BotSummaryView? _historyBot;
  bool _historyShowArchived = false;
  String? _renamingTopicId;
  final _topicRenameCtrl = TextEditingController();
  final _topicRenameFocus = FocusNode();
  final _rosterSearchCtrl = TextEditingController();
  final _rosterSearchFocus = FocusNode();
  String _rosterSearchQuery = '';
  int _lastDetailCount = 0;
  String? _lastDetailTargetKey;
  bool _groupFollowBottom = true, _groupScrolledAway = false, _groupProgrammaticScroll = false;

  // Bot 创建/编辑弹窗状态
  bool _botSheetOpen = false, _botAdvancedOpen = false, _draftCanDelegate = false, _draftEffortSheetOpen = false;
  String? _editingBotScope, _editingBotName, _draftModelOverride, _draftEffort, _draftOutputStyle;
  String _draftScope = 'global', _draftProfile = 'general';
  BotAvatarSpec _draftAvatar = const BotAvatarSpec();
  bool? _draftVerifyGate;
  final _botNameCtrl = TextEditingController(), _botSlugCtrl = TextEditingController(), _botTaglineCtrl = TextEditingController(),
      _botPromptCtrl = TextEditingController(), _botSkillsCtrl = TextEditingController(), _botWsCtrl = TextEditingController(),
      _botStartersCtrl = TextEditingController(), _botCtxCtrl = TextEditingController(), _botMaxOutCtrl = TextEditingController(),
      _botCompactSummaryCtrl = TextEditingController(), _botCompactKeepCtrl = TextEditingController(), _botConstraintsCtrl = TextEditingController();
  final _botNameFocus = FocusNode(), _botSlugFocus = FocusNode(), _botTaglineFocus = FocusNode(), _botPromptFocus = FocusNode(),
      _botSkillsFocus = FocusNode(), _botWsFocus = FocusNode(), _botStartersFocus = FocusNode(), _botCtxFocus = FocusNode(),
      _botMaxOutFocus = FocusNode(), _botCompactSummaryFocus = FocusNode(), _botCompactKeepFocus = FocusNode(), _botConstraintsFocus = FocusNode();

  // Group 创建/编辑弹窗状态
  bool _groupSheetOpen = false;
  String? _editingGroupId, _coordinatorKey;
  final _roundCtrl = TextEditingController();
  final _roundFocus = FocusNode();
  final _grpNameCtrl = TextEditingController();
  final _grpNameFocus = FocusNode();
  final Set<String> _selectedBotKeys = {};

  @override
  MobileTab get chatPageTab => MobileTab.sessions;

  @override
  bool handleBackBeforeChatMenus() {
    if (_historyBot != null) { setState(() { _historyBot = null; _renamingTopicId = null; }); return true; }
    if (_relayTargetMsg != null) { setState(() => _relayTargetMsg = null); return true; }
    if (_groupTasksOpen) { setState(() => _groupTasksOpen = false); return true; }
    if (_draftEffortSheetOpen) { setState(() => _draftEffortSheetOpen = false); return true; }
    if (_botSheetOpen) { setState(() => _botSheetOpen = false); return true; }
    if (_groupSheetOpen) { setState(() => _groupSheetOpen = false); return true; }
    return false;
  }

  @override
  bool handleBackAfterChatMenus() {
    if (_mentionOpen) { setState(() => _mentionOpen = false); return true; }
    if (_newMenuOpen || _cardMenuKey != null) {
      setState(() { _newMenuOpen = false; _cardMenuKey = null; _confirmDeleteCardKey = null; });
      return true;
    }
    final st = ref.read(mobileProvider);
    if ((st.activeBotName != null || st.activeBotSessionId != null || st.activeGroup != null) && !widget.responsive.isSplit) {
      chatInputFocus.unfocus();
      FocusManager.instance.primaryFocus?.unfocus();
      ref.read(mobileProvider.notifier).closeBotDetail();
      return true;
    }
    return false;
  }

  @override
  void dispose() {
    for (final c in [_topicRenameCtrl, _rosterSearchCtrl, _botNameCtrl, _botSlugCtrl, _botTaglineCtrl, _botPromptCtrl, _botSkillsCtrl, _botWsCtrl, _botStartersCtrl, _botCtxCtrl, _botMaxOutCtrl, _botCompactSummaryCtrl, _botCompactKeepCtrl, _botConstraintsCtrl, _grpNameCtrl, _roundCtrl]) {
      c.dispose();
    }
    for (final f in [_topicRenameFocus, _rosterSearchFocus, _botNameFocus, _botSlugFocus, _botTaglineFocus, _botPromptFocus, _botSkillsFocus, _botWsFocus, _botStartersFocus, _botCtxFocus, _botMaxOutFocus, _botCompactSummaryFocus, _botCompactKeepFocus, _botConstraintsFocus, _grpNameFocus, _roundFocus]) {
      f.dispose();
    }
    super.dispose();
  }

  void _openBotHistorySheet(BotSummaryView bot) {
    setState(() {
      _cardMenuKey = null;
      _newMenuOpen = false;
      _historyBot = bot;
      _historyShowArchived = false;
      _renamingTopicId = null;
    });
    unawaited(ref.read(mobileProvider.notifier).refreshBotSessions(bot.scope, bot.name));
  }

  void _openCreateBot({BotSummaryView? existing}) {
    setState(() {
      _newMenuOpen = false;
      _cardMenuKey = null;
      _confirmDeleteCardKey = null;
      _botSheetOpen = true;
      _botAdvancedOpen = false;
      _draftEffortSheetOpen = false;
      _editingBotScope = existing?.scope;
      _editingBotName = existing?.name;
      _draftScope = existing?.scope ?? 'global';
      _draftProfile = existing?.profile ?? 'general';
      _botNameCtrl.text = existing?.displayName ?? '';
      _botSlugCtrl.text = existing?.name ?? '';
      _botTaglineCtrl.text = existing?.tagline ?? '';
      _botPromptCtrl.text = existing?.rolePrompt ?? '';
      _botSkillsCtrl.text = existing?.skills.join(', ') ?? '';
      _botWsCtrl.text = existing?.defaultWorkspace ?? '';
      _botStartersCtrl.text = existing?.starterPrompts.join('\n') ?? '';
      _botCtxCtrl.text = existing?.contextLimit?.toString() ?? '';
      _botMaxOutCtrl.text = existing?.maxOutputTokens?.toString() ?? '';
      _botCompactSummaryCtrl.text = existing?.compactionSummaryPercent?.toString() ?? '';
      _botCompactKeepCtrl.text = existing?.compactionKeepPercent?.toString() ?? '';
      _botConstraintsCtrl.text = existing?.pinnedConstraints.join('\n') ?? '';
      _draftAvatar = existing?.resolvedAvatar ?? BotAvatarSpec.forName('bot_${DateTime.now().millisecond}');
      _draftModelOverride = existing?.model;
      _draftEffort = existing?.effort;
      _draftOutputStyle = existing?.outputStyle;
      _draftVerifyGate = existing?.verifyGate;
      _draftCanDelegate = existing?.canDelegate ?? false;
    });
  }

  void _openCreateGroup({GroupSummaryView? existing, BotRefView? preselectBot}) {
    setState(() {
      _newMenuOpen = false;
      _cardMenuKey = null;
      _confirmDeleteCardKey = null;
      _groupSheetOpen = true;
      _editingGroupId = existing?.group.id;
      _grpNameCtrl.text = existing?.group.name ?? '';
      _roundCtrl.text = (existing?.group.autoRoundLimit ?? ref.read(mobileProvider).botSettings.defaultGroupRoundLimit).toString();
      _selectedBotKeys.clear();
      if (existing != null) {
        _selectedBotKeys.addAll(existing.group.members.map((m) => m.key));
        _coordinatorKey = existing.group.coordinator.key;
      } else if (preselectBot != null) {
        _selectedBotKeys.add(preselectBot.key);
        _coordinatorKey = preselectBot.key;
      } else {
        _coordinatorKey = null;
      }
    });
  }

  Future<void> _submitBotSheet() async {
    final notifier = ref.read(mobileProvider.notifier);
    final name = _botNameCtrl.text.trim(), rawSlug = _editingBotName ?? _botSlugCtrl.text.trim();
    if (name.isEmpty && rawSlug.isEmpty) { notifier.showToast('请填写 Bot 名称'); return; }
    final parsed = ziParseBotFormFields(
      displayName: name,
      rawSlug: rawSlug,
      rawSkills: _botSkillsCtrl.text,
      rawStarters: _botStartersCtrl.text,
      rawConstraints: _botConstraintsCtrl.text,
      rawContextLimit: _botCtxCtrl.text,
      rawMaxOutput: _botMaxOutCtrl.text,
      rawCompactSummary: _botCompactSummaryCtrl.text,
      rawCompactKeep: _botCompactKeepCtrl.text,
    );
    if (parsed.error != null) { notifier.showToast(parsed.error!); return; }
    final botName = parsed.slug.isEmpty ? 'bot_${DateTime.now().millisecondsSinceEpoch}' : parsed.slug;
    try {
      await notifier.client.upsertBot({
        'scope': _editingBotScope ?? _draftScope,
        'name': botName,
        'profile': _draftProfile,
        'display_name': name,
        'tagline': _botTaglineCtrl.text.trim(),
        'role_prompt': _botPromptCtrl.text.trim(),
        'avatar': {'shape': _draftAvatar.shape, 'color': _draftAvatar.color, 'eyes': _draftAvatar.eyes},
        'model': _draftModelOverride ?? '',
        'effort': _draftEffort ?? '',
        'skills': parsed.skills,
        'default_workspace': _botWsCtrl.text.trim(),
        'starter_prompts': parsed.starters,
        'output_style': _draftOutputStyle ?? '',
        'pinned_constraints': parsed.constraints,
        'can_delegate': _draftCanDelegate,
        'verify_gate': ?_draftVerifyGate,
        'context_limit': ?parsed.contextLimit,
        'max_output_tokens': ?parsed.maxOutputTokens,
        'compaction_summary_percent': ?parsed.compactSummary,
        'compaction_keep_percent': ?parsed.compactKeep,
        'replace_overrides': true,
      });
      await notifier.refreshBotsAndGroups();
      if (mounted) {
        setState(() => _botSheetOpen = false);
        notifier.showToast(_editingBotName != null ? '已更新 Bot' : '已创建 Bot');
      }
    } catch (e) {
      notifier.showToast('保存 Bot 失败：$e');
    }
  }

  Future<void> _submitGroupSheet(List<BotSummaryView> bots) async {
    final name = _grpNameCtrl.text.trim(), notifier = ref.read(mobileProvider.notifier);
    final rounds = int.tryParse(_roundCtrl.text.trim(), radix: 10);
    if (rounds == null || rounds < 2 || rounds > 999) { notifier.showToast('请输入 2–999 之间的整数'); return; }
    if (name.isEmpty || _selectedBotKeys.length < 2) { notifier.showToast('请填写群名并至少选择 2 个 Bot'); return; }
    final members = [for (final b in bots) if (_selectedBotKeys.contains(b.key)) BotRefView(scope: b.scope, name: b.name)];
    if (members.length < 2) return;
    final coord = members.firstWhere((m) => m.key == _coordinatorKey, orElse: () => members.first);
    if (_editingGroupId != null) {
      await notifier.updateGroupChat(_editingGroupId!, name: name, members: members, coordinator: coord, autoRoundLimit: rounds);
    } else {
      await notifier.createGroupChat(name: name, members: members, coordinator: coord, autoRoundLimit: rounds);
    }
    if (mounted) setState(() => _groupSheetOpen = false);
  }

  void _onGroupInputChanged(String val) {
    final query = ziExtractMentionQuery(val, chatInputCtrl.selection.baseOffset);
    if (query != null) {
      setState(() { _mentionOpen = true; _mentionFilter = query; });
    } else if (_mentionOpen) {
      setState(() => _mentionOpen = false);
    }
  }

  void _insertMention(BotSummaryView bot) {
    final next = ziInsertMentionText(text: chatInputCtrl.text, cursor: chatInputCtrl.selection.baseOffset, label: bot.label, replaceActive: _mentionOpen);
    chatInputCtrl.value = TextEditingValue(text: next.text, selection: TextSelection.collapsed(offset: next.cursor));
    if (!_pickedMentions.any((m) => m.key == bot.key)) _pickedMentions.add(BotRefView(scope: bot.scope, name: bot.name));
    setState(() => _mentionOpen = false);
    chatInputFocus.requestFocus();
  }

  Future<void> _sendDetailMessage(MobileAppState st) async {
    if (st.activeGroup != null) {
      final raw = chatInputCtrl.text, txt = raw.trim();
      if (txt.isEmpty) return;
      final mentions = [for (final m in _pickedMentions) {'scope': m.scope, 'name': m.name}];
      final pickedSnapshot = List<BotRefView>.of(_pickedMentions), replySnapshot = _replyTarget;
      chatInputCtrl.clear();
      _pickedMentions.clear();
      setState(() { _mentionOpen = false; _replyTarget = null; _groupFollowBottom = true; _groupScrolledAway = false; });
      final notifier = ref.read(mobileProvider.notifier);
      try {
        await notifier.sendGroupMessage(st.activeGroup!.group.id, txt, mentions: mentions, replyToId: replySnapshot?.id);
      } catch (e) {
        if (mounted && chatInputCtrl.text.isEmpty) {
          chatInputCtrl.text = raw;
          chatInputCtrl.selection = TextSelection.collapsed(offset: raw.length);
          _pickedMentions.addAll(pickedSnapshot);
          setState(() => _replyTarget = replySnapshot);
        }
        notifier.showToast('群消息发送失败：$e');
      }
      return;
    }
    if (st.activeBotSessionId != null) {
      await sendChatPromptLossless(send: (txt, atts) => ref.read(mobileProvider.notifier).sendSessionPrompt(st.activeBotSessionId!, txt, attachments: atts));
    }
  }

  void _copyText(String msgKey, String text, MobileAppState st, MobileNotifier notifier) =>
      ziCopyMobileText(text, copyPlainText: st.copyPlainText, notifier: notifier);

  String _formatShortTime(int ms) => ziFormatShortTime(ms);

  @override
  Widget build(BuildContext context) {
    ref.watch(mobileProvider.select((s) => (
      s.fontScale, s.auraIntensity, s.sendOnEnter, s.asyncMode, s.streamRender, s.autoScrollOnReply,
      s.copyPlainText, s.selectedEffort, s.thoughtDefaultExpanded, s.modelAdmin, s.uploadProgress,
      s.draftRestoreEvent, s.commandDataEvent, s.isPaired, s.hasMultipleHosts, s.pairedHosts, s.credentials,
      s.bots, s.botSessions, s.groups, s.activeBotScope, s.activeBotName, s.activeBotSessionId, s.activeBotSession != null,
      s.activeBotSession?.busy ?? false, s.activeBotSession?.model, s.activeBotSession?.modelReference,
      s.activeBotSession?.effort, s.activeBotSession?.modes, s.activeBotSession?.explorePhase,
      s.activeBotSession?.contextTokens, s.activeBotSession?.contextLimit,
      s.activeGroup?.group, s.activeGroup?.messages, s.activeGroup?.tasks, s.activeGroup?.cycle,
      s.activeGroup?.activeMembers.any((m) => m.running) ?? false,
    )));
    final st = ref.read(mobileProvider), notifier = ref.read(mobileProvider.notifier), p = st.palette, r = widget.responsive;
    final hasDetail = st.activeBotName != null || st.activeBotSessionId != null || st.activeGroup != null;
    final mainView = widget.embeddedDetail
        ? _buildDetail(st, notifier, p, r, showBack: true)
        : r.isSplit
        ? Row(children: [
            SizedBox(
              width: r.sidePaneWidth,
              child: Container(
                decoration: BoxDecoration(border: Border(right: BorderSide(color: p.borderSoft, width: 0.5))),
                child: _buildRoster(st, notifier, p, showRightReserve: false),
              ),
            ),
            Expanded(
              child: hasDetail
                  ? _buildDetail(st, notifier, p, r, showBack: false)
                  : Center(child: Text('从左侧选择一个 Bot 或群聊开始协作', style: TextStyle(fontSize: 13.5, color: p.fgMuted))),
            ),
          ])
        : ZiSubviewPushHost(
            showDetail: hasDetail,
            onPopDetail: () { chatInputFocus.unfocus(); FocusManager.instance.primaryFocus?.unfocus(); notifier.closeBotDetail(); },
            mainChild: _buildRoster(st, notifier, p, showRightReserve: true),
            detailChild: _buildDetail(st, notifier, p, r, showBack: true),
          );

    return Stack(children: [
      mainView,
      if (_historyBot != null) _buildBotHistorySheet(st, notifier, p),
      if (_botSheetOpen) _buildBotEditorSheet(st, p),
      if (_groupSheetOpen) _buildGroupEditorSheet(st, p),
    ]);
  }

  Widget _buildRoster(MobileAppState st, MobileNotifier notifier, ZiMobilePalette p, {required bool showRightReserve}) {
    final padTop = MediaQuery.paddingOf(context).top;
    final botMap = {for (final b in st.bots) b.key: b.resolvedAvatar};
    return GestureDetector(
      behavior: HitTestBehavior.translucent,
      onTap: () { if (_newMenuOpen || _cardMenuKey != null) setState(() { _newMenuOpen = false; _cardMenuKey = null; _confirmDeleteCardKey = null; }); },
      child: Stack(children: [
        Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
          Padding(
            padding: EdgeInsets.fromLTRB(18, padTop + 12, showRightReserve ? 68 : 16, 10),
            child: Row(children: [
              Text('Bot 与群聊', style: TextStyle(fontSize: 22, fontWeight: FontWeight.w700, color: p.fg)),
              const Spacer(),
              ZiSpringTap(
                onTap: () => setState(() { _cardMenuKey = null; _confirmDeleteCardKey = null; _newMenuOpen = !_newMenuOpen; }),
                auraIntensity: st.auraIntensity,
                child: ZiLiquidGlass(
                  palette: p,
                  borderRadius: BorderRadius.circular(999),
                  scope: GlassScope.chip,
                  backgroundOverride: _newMenuOpen ? p.brandSoft : null,
                  edgeColorOverride: _newMenuOpen ? p.brandRing : null,
                  padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 6.5),
                  child: Row(mainAxisSize: MainAxisSize.min, children: [
                    AnimatedRotation(turns: _newMenuOpen ? 0.125 : 0, duration: const Duration(milliseconds: 220), curve: ZiMobileMotion.spring, child: ZiMobileIcon('plus', size: 13.5, color: _newMenuOpen ? p.brand : p.fg)),
                    const SizedBox(width: 4),
                    Text('新建', style: TextStyle(fontSize: 12, fontWeight: FontWeight.w600, color: _newMenuOpen ? p.brand : p.fg)),
                  ]),
                ),
              ),
            ]),
          ),
          if (st.hasMultipleHosts)
            ZiMobileHostSwitcherBar(hosts: st.pairedHosts, activeHostId: st.credentials?.peerEndpointId, palette: p, onSelectHost: (id) => unawaited(notifier.switchHost(id))),
          if (st.bots.length + st.groups.length > 3)
            Padding(
              padding: const EdgeInsets.fromLTRB(14, 0, 14, 8),
              child: Container(
                padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
                decoration: BoxDecoration(color: p.surfaceElevated, borderRadius: BorderRadius.circular(12), border: Border.all(color: p.borderSubtle)),
                child: Row(children: [
                  ZiMobileIcon('search', size: 13.5, color: p.fgMuted),
                  const SizedBox(width: 7),
                  Expanded(
                    child: ZiMobileEditableField(
                      palette: p,
                      controller: _rosterSearchCtrl,
                      focusNode: _rosterSearchFocus,
                      placeholder: '搜索 Bot 或群聊…',
                      style: TextStyle(fontSize: 12.8, color: p.fg),
                      onChanged: (v) => setState(() => _rosterSearchQuery = v.trim().toLowerCase()),
                    ),
                  ),
                  if (_rosterSearchQuery.isNotEmpty)
                    GestureDetector(
                      onTap: () { _rosterSearchCtrl.clear(); setState(() => _rosterSearchQuery = ''); },
                      child: ZiMobileIcon('close', size: 13, color: p.fgMuted),
                    ),
                ]),
              ),
            ),
          Expanded(
            child: Builder(builder: (_) {
              final q = _rosterSearchQuery;
              final filteredGroups = q.isEmpty
                  ? st.groups
                  : st.groups.where((g) => g.group.name.toLowerCase().contains(q) || g.group.members.any((m) => m.name.toLowerCase().contains(q))).toList(growable: false);
              final filteredBots = q.isEmpty
                  ? st.bots
                  : st.bots.where((b) => b.label.toLowerCase().contains(q) || b.name.toLowerCase().contains(q) || (b.tagline?.toLowerCase().contains(q) ?? false)).toList(growable: false);
              return ListView(padding: const EdgeInsets.fromLTRB(14, 4, 14, 24), children: [
                if (filteredGroups.isNotEmpty) ...[
                  Padding(padding: const EdgeInsets.only(left: 4, bottom: 8), child: Text('多 Bot 协作群', style: TextStyle(fontSize: 12, fontWeight: FontWeight.w600, color: p.fgMuted))),
                  for (final g in filteredGroups) _buildGroupCard(g, st, notifier, p, botMap),
                  const SizedBox(height: 12),
                ],
                Padding(padding: const EdgeInsets.only(left: 4, bottom: 8), child: Text('专属 Bot', style: TextStyle(fontSize: 12, fontWeight: FontWeight.w600, color: p.fgMuted))),
                if (filteredBots.isEmpty)
                  Container(
                    padding: const EdgeInsets.all(18),
                    decoration: BoxDecoration(color: p.surface, borderRadius: BorderRadius.circular(16)),
                    child: Text(
                      q.isNotEmpty
                          ? '没有匹配「$_rosterSearchQuery」的 Bot'
                          : (st.isPaired ? '暂无注册 Bot，可点击右上角新建或在主页让个人智能自动孵化。' : '连接 PC 工作站后即可同步管理所有 Bot 与群聊。'),
                      style: TextStyle(fontSize: 13, color: p.fgMuted),
                    ),
                  )
                else
                  for (final b in filteredBots) _buildBotCard(b, st, notifier, p),
              ]);
            }),
          ),
        ]),
        Positioned(
          top: padTop + 50,
          right: showRightReserve ? 66 : 16,
          child: ZiLiquidPopover(
            open: _newMenuOpen,
            palette: p,
            auraIntensity: st.auraIntensity,
            width: 172,
            padding: const EdgeInsets.all(6),
            borderRadius: BorderRadius.circular(18),
            child: Column(mainAxisSize: MainAxisSize.min, children: [
              ziBuildPopoverOption(p, icon: 'bot', label: '新建专属 Bot', onTap: () => _openCreateBot()),
              if (st.bots.length >= 2) ...[
                const SizedBox(height: 3),
                ziBuildPopoverOption(p, icon: 'users', label: '组建多 Bot 群聊', onTap: () => _openCreateGroup()),
              ],
              const SizedBox(height: 3),
              ziBuildPopoverOption(p, icon: 'refresh', label: '刷新状态列表', onTap: () { setState(() => _newMenuOpen = false); unawaited(notifier.refreshBotsAndGroups()); }),
            ]),
          ),
        ),
      ]),
    );
  }

  Widget _buildGroupCard(GroupSummaryView g, MobileAppState st, MobileNotifier notifier, ZiMobilePalette p, Map<String, BotAvatarSpec> botMap) {
    final menuKey = 'grp:${g.group.id}', busy = g.activeCount > 0, waitUser = g.group.waitingForUser || g.limited || g.group.paused;
    final subText = waitUser
        ? (g.group.paused ? '已暂停' : (g.limited ? '已达自动轮次上限' : '等你处理'))
        : (busy ? '${g.activeCount} 位成员协作中…' : ((g.group.lastMessagePreview ?? '').isNotEmpty ? g.group.lastMessagePreview! : '${g.group.members.length} 位成员 · 就绪'));
    final timeLabel = _formatShortTime(g.group.updatedAtMs);
    return _buildRosterCard(
      st: st,
      p: p,
      selected: st.activeGroup?.group.id == g.group.id,
      menuKey: menuKey,
      menuOpen: _cardMenuKey == menuKey,
      onTapCard: () => unawaited(notifier.openGroupChat(g.group.id)),
      avatar: ZiGroupAvatarBase(avatars: [for (final m in g.group.members) botMap[m.key] ?? BotAvatarSpec.forName(m.name)], haloColor: p.surfaceElevated, size: 38, busy: busy),
      titleRow: Row(children: [
        Expanded(child: Text(g.group.name, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 14.5, fontWeight: FontWeight.w700, color: p.fg))),
        if (!busy && g.openTasks > 0) ...[
          const SizedBox(width: 6),
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1),
            decoration: BoxDecoration(color: p.brandSoft, borderRadius: BorderRadius.circular(999)),
            child: Text('${g.openTasks}', style: TextStyle(fontSize: 10.2, fontWeight: FontWeight.w700, color: p.brand)),
          ),
        ] else if (timeLabel.isNotEmpty) ...[
          const SizedBox(width: 6),
          Text(timeLabel, style: TextStyle(fontSize: 10.5, color: p.fgSubtle)),
        ],
      ]),
      subText: subText,
      subBold: busy || waitUser,
      subColor: waitUser ? p.warnAmber : (busy ? p.brand : p.fgMuted),
      menuItems: [
        ziBuildPopoverOption(p, icon: 'chat', label: '打开群聊', onTap: () { setState(() => _cardMenuKey = null); unawaited(notifier.openGroupChat(g.group.id)); }),
        const SizedBox(height: 2),
        ziBuildPopoverOption(p, icon: 'skill', label: '管理成员与统筹', onTap: () => _openCreateGroup(existing: g)),
        const SizedBox(height: 2),
        ziBuildPopoverOption(p, icon: g.group.paused ? 'play' : 'pause', label: g.group.paused ? '恢复自动对话' : '暂停自动对话', onTap: () { setState(() => _cardMenuKey = null); unawaited(notifier.togglePauseGroup(g.group.id, !g.group.paused)); }),
        if (g.limited && !g.group.paused) ...[
          const SizedBox(height: 2),
          ziBuildPopoverOption(p, icon: 'play', label: '继续下一轮自动对话', onTap: () { setState(() => _cardMenuKey = null); unawaited(notifier.continueGroupChat(g.group.id)); }),
        ],
        const SizedBox(height: 2),
        ziBuildPopoverOption(p, icon: 'new-chat', label: '开启新话题（清空历史）', onTap: () { setState(() => _cardMenuKey = null); unawaited(notifier.clearGroupChat(g.group.id)); }),
      ],
      deleteLabel: '删除群聊',
      onDeleteConfirm: () => unawaited(notifier.deleteGroupChat(g.group.id)),
    );
  }

  Widget _buildBotCard(BotSummaryView b, MobileAppState st, MobileNotifier notifier, ZiMobilePalette p) {
    final menuKey = 'bot:${b.key}', timeLabel = _formatShortTime(b.lastActiveAt > 0 ? b.lastActiveAt * 1000 : 0);
    final liveSess = b.activeSessionId != null ? st.sessions[b.activeSessionId!] : null;
    final isBusy = b.busy || (liveSess?.busy ?? false);
    final hasError = b.hasError || (liveSess?.error != null && liveSess!.error!.isNotEmpty);
    final liveAct = b.activity?.trim().isNotEmpty == true ? b.activity!.trim() : (liveSess?.activity?.label.trim().isNotEmpty == true ? liveSess!.activity!.label.trim() : null);
    final (subText, subColor) = hasError
        ? ('运行异常', const Color(0xFFEF4444))
        : isBusy
            ? (liveAct ?? '正在运行…', p.brand)
            : (b.lastTopic ?? '').trim().isNotEmpty
                ? (b.lastTopic!.trim(), b.activeSessionId != null ? p.accentGreen : p.fgMuted)
                : b.activeSessionId != null
                    ? ((b.tagline ?? '').trim().isNotEmpty ? '在线 · ${b.tagline!.trim()}' : '会话活跃中', p.accentGreen)
                    : ((b.tagline ?? '').trim().isNotEmpty ? b.tagline!.trim() : ((b.rolePrompt ?? '').trim().isNotEmpty ? b.rolePrompt!.trim() : b.profile), p.fgMuted);

    return _buildRosterCard(
      st: st,
      p: p,
      selected: st.activeBotName == b.name && st.activeBotScope == b.scope,
      menuKey: menuKey,
      menuOpen: _cardMenuKey == menuKey,
      onTapCard: () => unawaited(notifier.openBotChat(b.scope, b.name)),
      avatar: ZiBotAvatar(spec: b.resolvedAvatar, size: 38, isCoordinator: st.groups.any((g) => g.group.coordinator.key == b.key), busy: isBusy, haloColor: p.surfaceElevated),
      titleRow: Row(children: [
        Flexible(child: Text(b.label, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 14.5, fontWeight: FontWeight.w700, color: p.fg))),
        const SizedBox(width: 6),
        if (b.sessionCount > 0) ...[
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1),
            decoration: BoxDecoration(color: p.brandSoft, borderRadius: BorderRadius.circular(999)),
            child: Text('${b.sessionCount} 会话', style: TextStyle(fontSize: 10.0, fontWeight: FontWeight.w600, color: p.brand)),
          ),
          const SizedBox(width: 4),
        ],
        Container(
          padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1),
          decoration: BoxDecoration(color: p.surfaceSubtle, borderRadius: BorderRadius.circular(999)),
          child: Text(b.scope, style: TextStyle(fontSize: 10.2, color: p.fgMuted)),
        ),
        const Spacer(),
        if (isBusy)
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1.5),
            decoration: BoxDecoration(color: p.brandSoft, borderRadius: BorderRadius.circular(999)),
            child: Text('运行中', style: TextStyle(fontSize: 10, fontWeight: FontWeight.w700, color: p.brand)),
          )
        else if (hasError)
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1.5),
            decoration: BoxDecoration(color: const Color(0x1FEF4444), borderRadius: BorderRadius.circular(999)),
            child: const Text('异常', style: TextStyle(fontSize: 10, fontWeight: FontWeight.w700, color: Color(0xFFEF4444))),
          )
        else if (timeLabel.isNotEmpty)
          Text(timeLabel, style: TextStyle(fontSize: 10.5, color: p.fgSubtle)),
      ]),
      subText: subText,
      subBold: isBusy || hasError,
      subColor: subColor,
      menuItems: [
        ziBuildPopoverOption(p, icon: 'chat', label: '打开单聊', onTap: () { setState(() => _cardMenuKey = null); unawaited(notifier.openBotChat(b.scope, b.name)); }),
        const SizedBox(height: 2),
        ziBuildPopoverOption(p, icon: 'new-chat', label: '开启新话题', onTap: () { setState(() => _cardMenuKey = null); unawaited(notifier.openBotChat(b.scope, b.name, newTopic: true)); }),
        const SizedBox(height: 2),
        ziBuildPopoverOption(p, icon: 'list', label: '历史会话与收纳 (${b.sessionCount})', onTap: () => _openBotHistorySheet(b)),
        const SizedBox(height: 2),
        ziBuildPopoverOption(p, icon: 'plus', label: '拉起新群聊（包含该 Bot）', onTap: () => _openCreateGroup(preselectBot: BotRefView(scope: b.scope, name: b.name))),
        const SizedBox(height: 2),
        ziBuildPopoverOption(p, icon: 'pencil', label: '编辑形象与设定', onTap: () => _openCreateBot(existing: b)),
      ],
      deleteLabel: '删除 Bot',
      onDeleteConfirm: () => unawaited(notifier.deleteBot(b.scope, b.name)),
    );
  }

  Widget _buildRosterCard({
    required MobileAppState st,
    required ZiMobilePalette p,
    required bool selected,
    required String menuKey,
    required bool menuOpen,
    required VoidCallback onTapCard,
    required Widget avatar,
    required Widget titleRow,
    required String subText,
    required bool subBold,
    required Color subColor,
    required List<Widget> menuItems,
    required String deleteLabel,
    required VoidCallback onDeleteConfirm,
  }) =>
      Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        ZiSpringTap(
          onTap: () { setState(() { _cardMenuKey = null; _confirmDeleteCardKey = null; }); onTapCard(); },
          pressDelta: 0.018,
          child: Container(
            margin: const EdgeInsets.only(bottom: 8),
            padding: const EdgeInsets.fromLTRB(12, 11, 6, 11),
            decoration: BoxDecoration(
              gradient: selected ? LinearGradient(begin: Alignment.topLeft, end: Alignment.bottomRight, colors: p.botHiColors) : null,
              color: selected ? null : p.surfaceElevated,
              borderRadius: BorderRadius.circular(16),
              border: Border.all(color: selected ? p.botHiBorder : p.borderSubtle),
              
            ),
            child: Row(children: [
              avatar,
              const SizedBox(width: 12),
              Expanded(
                child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                  titleRow,
                  const SizedBox(height: 2),
                  Text(subText, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 12, fontWeight: subBold ? FontWeight.w600 : FontWeight.w400, color: subColor)),
                ]),
              ),
              ZiMobileMoreMenuButton(
                open: menuOpen,
                palette: p,
                onTap: () => setState(() {
                  _newMenuOpen = false;
                  _confirmDeleteCardKey = null;
                  if (menuOpen) {
                    _cardMenuKey = null;
                  } else {
                    _cardMenuKey = menuKey;
                    _lastCardMenuKey = menuKey;
                  }
                }),
              ),
            ]),
          ),
        ),
        if (menuOpen || (_cardMenuKey == null && _lastCardMenuKey == menuKey))
          Padding(
            padding: const EdgeInsets.only(bottom: 8, left: 24),
            child: ZiLiquidPopover(
              open: menuOpen,
              palette: p,
              auraIntensity: st.auraIntensity,
              alignment: Alignment.topRight,
              padding: const EdgeInsets.all(6),
              borderRadius: BorderRadius.circular(16),
              onClosed: () { if (mounted && _cardMenuKey == null && _lastCardMenuKey == menuKey) setState(() => _lastCardMenuKey = null); },
              child: Column(mainAxisSize: MainAxisSize.min, children: [
                ...menuItems,
                Padding(padding: const EdgeInsets.symmetric(vertical: 4), child: Container(height: 0.5, color: p.borderSubtle)),
                if (_confirmDeleteCardKey == menuKey)
                  ziBuildConfirmDeleteRow(p, onConfirm: () { setState(() { _cardMenuKey = null; _confirmDeleteCardKey = null; }); onDeleteConfirm(); }, onCancel: () => setState(() => _confirmDeleteCardKey = null))
                else
                  ziBuildPopoverOption(p, icon: 'trash', label: deleteLabel, danger: true, onTap: () => setState(() => _confirmDeleteCardKey = menuKey)),
              ]),
            ),
          ),
      ]);

  Widget _buildBotHistorySheet(MobileAppState st, MobileNotifier notifier, ZiMobilePalette p) {
    final bot = _historyBot!;
    final padBot = MediaQuery.paddingOf(context).bottom;
    final topics = st.botSessions[bot.key] ?? const <BotSessionEntryView>[];
    final activeTopics = topics.where((t) => !t.archived).toList(growable: false);
    final archivedTopics = topics.where((t) => t.archived).toList(growable: false);
    Widget topicTile(BotSessionEntryView t, {required bool archived}) {
      final isCurrent = st.activeBotSessionId == t.sessionId;
      final label = t.title.trim().isNotEmpty ? t.title.trim() : t.topic;
      final isRenaming = _renamingTopicId == t.topic;
      return Container(
        margin: const EdgeInsets.only(bottom: 7),
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
        decoration: BoxDecoration(
          color: isCurrent ? p.brandSoft : p.surfaceSubtle,
          borderRadius: BorderRadius.circular(13),
          border: Border.all(color: isCurrent ? p.brandRing : p.borderSubtle),
        ),
        child: Row(
          children: [
            Expanded(
              child: ZiSpringTap(
                onTap: () {
                  setState(() => _historyBot = null);
                  unawaited(notifier.openBotChat(bot.scope, bot.name, topic: t.topic));
                },
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    if (isRenaming)
                      ZiMobileEditableField(
                        palette: p,
                        controller: _topicRenameCtrl,
                        focusNode: _topicRenameFocus,
                        style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w600, color: p.fg),
                        onSubmitted: (val) {
                          final trimmed = val.trim();
                          if (trimmed.isNotEmpty) {
                            unawaited(notifier.renameBotSession(bot.scope, bot.name, t.topic, trimmed));
                          }
                          setState(() => _renamingTopicId = null);
                        },
                      )
                    else
                      Text(label, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 13.5, fontWeight: isCurrent ? FontWeight.w700 : FontWeight.w600, color: archived ? p.fgMuted : p.fg)),
                    const SizedBox(height: 2),
                    Text(
                      '${t.turnCount > 0 ? '${t.turnCount} 次 · ' : ''}${_formatShortTime(t.updatedMs)}',
                      style: TextStyle(fontSize: 11.0, color: p.fgMuted),
                    ),
                  ],
                ),
              ),
            ),
            const SizedBox(width: 6),
            ZiSpringTap(
              onTap: () {
                _topicRenameCtrl.text = label;
                setState(() => _renamingTopicId = t.topic);
                Future.microtask(() => _topicRenameFocus.requestFocus());
              },
              child: Padding(padding: const EdgeInsets.all(5), child: ZiMobileIcon('pencil', size: 13.5, color: p.fgMuted)),
            ),
            ZiSpringTap(
              onTap: () => unawaited(notifier.archiveBotSession(bot.scope, bot.name, t.topic, !archived)),
              child: Padding(padding: const EdgeInsets.all(5), child: ZiMobileIcon('archive', size: 13.5, color: archived ? p.brand : p.fgMuted)),
            ),
            ZiSpringTap(
              onTap: () => unawaited(notifier.deleteBotSession(bot.scope, bot.name, t.topic)),
              child: Padding(padding: const EdgeInsets.all(5), child: ZiMobileIcon('trash', size: 13.5, color: const Color(0xFFEF4444))),
            ),
          ],
        ),
      );
    }

    return Positioned.fill(
      child: GestureDetector(
        onTap: () => setState(() { _historyBot = null; _renamingTopicId = null; }),
        child: Container(
          color: const Color(0x55000000),
          alignment: Alignment.bottomCenter,
          padding: EdgeInsets.fromLTRB(12, 60, 12, padBot + 10),
          child: GestureDetector(
            onTap: () {},
            child: ZiLiquidGlass(
              palette: p,
              isSheet: true,
              borderRadius: BorderRadius.circular(22),
              padding: const EdgeInsets.all(16),
              child: ConstrainedBox(
                constraints: const BoxConstraints(maxHeight: 460),
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    Row(
                      children: [
                        ZiBotAvatar(spec: bot.resolvedAvatar, size: 28),
                        const SizedBox(width: 10),
                        Expanded(
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Text('${bot.label} · 历史会话', style: TextStyle(fontSize: 14.5, fontWeight: FontWeight.w700, color: p.fg)),
                              Text('共 ${topics.length} 个话题（含已收纳 ${archivedTopics.length}）', style: TextStyle(fontSize: 11.2, color: p.fgMuted)),
                            ],
                          ),
                        ),
                        ZiSpringTap(
                          onTap: () {
                            setState(() => _historyBot = null);
                            unawaited(notifier.openBotChat(bot.scope, bot.name, newTopic: true));
                          },
                          child: Container(
                            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
                            decoration: BoxDecoration(color: p.brandSoft, borderRadius: BorderRadius.circular(999), border: Border.all(color: p.brandRing)),
                            child: Text('+ 新会话', style: TextStyle(fontSize: 11.5, fontWeight: FontWeight.w700, color: p.brand)),
                          ),
                        ),
                        const SizedBox(width: 8),
                        ZiSpringTap(onTap: () => setState(() { _historyBot = null; _renamingTopicId = null; }), child: ZiMobileIcon('close', size: 16, color: p.fgMuted)),
                      ],
                    ),
                    const SizedBox(height: 12),
                    Flexible(
                      child: SingleChildScrollView(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.stretch,
                          children: [
                            if (activeTopics.isEmpty && archivedTopics.isEmpty)
                              Padding(
                                padding: const EdgeInsets.symmetric(vertical: 20),
                                child: Center(child: Text('暂无历史会话记录', style: TextStyle(fontSize: 12.8, color: p.fgMuted))),
                              ),
                            for (final t in activeTopics) topicTile(t, archived: false),
                            if (archivedTopics.isNotEmpty) ...[
                              ZiSpringTap(
                                onTap: () => setState(() => _historyShowArchived = !_historyShowArchived),
                                child: Padding(
                                  padding: const EdgeInsets.symmetric(vertical: 8),
                                  child: Row(
                                    children: [
                                      ZiMobileIcon(_historyShowArchived ? 'chev-d' : 'chev-r', size: 13, color: p.fgMuted),
                                      const SizedBox(width: 6),
                                      Text('已收纳 (${archivedTopics.length})', style: TextStyle(fontSize: 12.2, fontWeight: FontWeight.w600, color: p.fgMuted)),
                                    ],
                                  ),
                                ),
                              ),
                              if (_historyShowArchived)
                                for (final t in archivedTopics) topicTile(t, archived: true),
                            ],
                          ],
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
    );
  }
}
