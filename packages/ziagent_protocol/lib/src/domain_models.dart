part of 'models.dart';

// ── Bot / 群聊 DTO ──────────────────────────────────────────────────────────

class BotAvatarSpec {
  const BotAvatarSpec({this.shape = 'blob', this.color = 'orange', this.eyes = 'marks'});
  final String shape, color, eyes;

  static const List<String> shapes = ['blob', 'pill', 'drop', 'pebble', 'flower', 'cloud', 'cat', 'hex', 'bean', 'tri'];
  static const List<String> colors = ['orange', 'amber', 'coral', 'sky', 'mint', 'indigo', 'rose', 'slate'];
  static const List<String> eyeStyles = ['marks', 'dot', 'oval', 'pixel', 'sleepy'];

  factory BotAvatarSpec.forName(String name) {
    var h = 0x811c9dc5;
    for (final code in name.codeUnits) {
      h = ((h ^ code) * 0x01000193) & 0xFFFFFFFF;
    }
    return BotAvatarSpec(shape: shapes[h % shapes.length], color: colors[(h >> 8) % colors.length], eyes: eyeStyles[(h >> 16) % eyeStyles.length]);
  }

  factory BotAvatarSpec.fromMap(Map<Object?, Object?> m, {String fallbackName = ''}) {
    final shape = _str(m['shape']), color = _str(m['color']), eyes = _str(m['eyes']), def = BotAvatarSpec.forName(fallbackName);
    return BotAvatarSpec(shape: shapes.contains(shape) ? shape : def.shape, color: colors.contains(color) ? color : def.color, eyes: eyeStyles.contains(eyes) ? eyes : def.eyes);
  }

  Map<String, String> toMap() => {'shape': shape, 'color': color, 'eyes': eyes};
  BotAvatarSpec copyWith({String? shape, String? color, String? eyes}) => BotAvatarSpec(shape: shape ?? this.shape, color: color ?? this.color, eyes: eyes ?? this.eyes);
}

const int kDefaultGroupRoundLimit = 999;

int? parseGroupRoundLimit(Object? value) {
  final limit = value is int ? value : int.tryParse(value?.toString() ?? '', radix: 10);
  return limit != null && limit >= 2 && limit <= 999 ? limit : null;
}

class BotGlobalSettingsView {
  const BotGlobalSettingsView({this.defaultWorkspace, this.defaultGroupRoundLimit = kDefaultGroupRoundLimit, this.isolateGroupWorktrees = false, this.effectiveDefaultWorkspace = ''});
  final String? defaultWorkspace;
  final int defaultGroupRoundLimit;
  final bool isolateGroupWorktrees;
  final String effectiveDefaultWorkspace;

  factory BotGlobalSettingsView.fromMap(Map<Object?, Object?> m) {
    return BotGlobalSettingsView(
      defaultWorkspace: _optStr(m['default_workspace']), defaultGroupRoundLimit: parseGroupRoundLimit(m['default_group_round_limit']) ?? kDefaultGroupRoundLimit,
      isolateGroupWorktrees: m['isolate_group_worktrees'] == true, effectiveDefaultWorkspace: _str(m['effective_default_workspace']),
    );
  }

  Map<String, Object?> toJson() => {
    if (defaultWorkspace != null) 'default_workspace': defaultWorkspace,
    'default_group_round_limit': defaultGroupRoundLimit,
    'isolate_group_worktrees': isolateGroupWorktrees,
    'effective_default_workspace': effectiveDefaultWorkspace,
  };
}

class BotSummaryView {
  const BotSummaryView({
    required this.name, required this.scope, this.profile = 'general',
    this.displayName, this.tagline, this.avatar, this.rolePrompt, this.model, this.effort,
    this.contextLimit, this.maxOutputTokens,
    this.skills = const [], this.canDelegate, this.defaultWorkspace, this.effectiveWorkspace = '',
    this.starterPrompts = const [], this.outputStyle, this.pinnedConstraints = const [],
    this.verifyGate, this.compactionSummaryPercent, this.compactionKeepPercent, this.lastActiveAt = 0,
    this.sessionCount = 0, this.lastTopic,
    this.activeSessionId, this.busy = false, this.activity, this.hasError = false,
  });

  final String name, scope, profile, effectiveWorkspace;
  final String? displayName, tagline, rolePrompt, model, effort, defaultWorkspace, outputStyle, lastTopic, activeSessionId, activity;
  final BotAvatarSpec? avatar;
  final List<String> skills, starterPrompts, pinnedConstraints;
  final bool? canDelegate, verifyGate;
  final int? contextLimit, maxOutputTokens, compactionSummaryPercent, compactionKeepPercent;
  final int lastActiveAt, sessionCount;
  final bool busy, hasError;

  String get key => '$scope:$name';
  String get label => (displayName ?? '').trim().isNotEmpty ? displayName!.trim() : name;
  BotAvatarSpec get resolvedAvatar => avatar ?? BotAvatarSpec.forName(name);

  BotSummaryView withLiveState({
    String? activeSessionId,
    bool clearActiveSessionId = false,
    bool? busy,
    String? activity,
    bool clearActivity = false,
    bool? hasError,
    int? sessionCount,
    String? lastTopic,
  }) =>
      BotSummaryView(
        name: name,
        scope: scope,
        profile: profile,
        displayName: displayName,
        tagline: tagline,
        avatar: avatar,
        rolePrompt: rolePrompt,
        model: model,
        effort: effort,
        contextLimit: contextLimit,
        maxOutputTokens: maxOutputTokens,
        skills: skills,
        canDelegate: canDelegate,
        defaultWorkspace: defaultWorkspace,
        effectiveWorkspace: effectiveWorkspace,
        starterPrompts: starterPrompts,
        outputStyle: outputStyle,
        pinnedConstraints: pinnedConstraints,
        verifyGate: verifyGate,
        compactionSummaryPercent: compactionSummaryPercent,
        compactionKeepPercent: compactionKeepPercent,
        lastActiveAt: lastActiveAt,
        sessionCount: sessionCount ?? this.sessionCount,
        lastTopic: lastTopic ?? this.lastTopic,
        activeSessionId: clearActiveSessionId ? null : (activeSessionId ?? this.activeSessionId),
        busy: busy ?? this.busy,
        activity: clearActivity ? null : (activity ?? this.activity),
        hasError: hasError ?? this.hasError,
      );

  Map<String, Object?> toUpsertMap() => {
        'name': name, 'scope': scope, 'display_name': displayName ?? '', 'tagline': tagline ?? '',
        if (avatar != null) 'avatar': avatar!.toMap(), 'profile': profile, 'role_prompt': rolePrompt ?? '',
        'model': model ?? '', 'effort': effort ?? '', 'skills': skills,
        if (contextLimit != null) 'context_limit': contextLimit,
        if (maxOutputTokens != null) 'max_output_tokens': maxOutputTokens,
        if (canDelegate != null) 'can_delegate': canDelegate, 'default_workspace': defaultWorkspace ?? '',
        'starter_prompts': starterPrompts,
        'output_style': outputStyle ?? '',
        'pinned_constraints': pinnedConstraints,
        if (verifyGate != null) 'verify_gate': verifyGate,
        if (compactionSummaryPercent != null) 'compaction_summary_percent': compactionSummaryPercent,
        if (compactionKeepPercent != null) 'compaction_keep_percent': compactionKeepPercent,
        'replace_overrides': true,
      };

  factory BotSummaryView.fromMap(Map<Object?, Object?> m) {
    final name = _str(m['name']);
    return BotSummaryView(
      name: name, scope: _nonEmpty(m['scope'], 'global'), profile: _nonEmpty(m['profile'], 'general'),
      displayName: _optStr(m['display_name']), tagline: _optStr(m['tagline']),
      avatar: m['avatar'] is Map ? BotAvatarSpec.fromMap(m['avatar'] as Map, fallbackName: name) : BotAvatarSpec.forName(name),
      rolePrompt: _optStr(m['role_prompt']), model: _optStr(m['model']), effort: _optStr(m['effort']),
      contextLimit: _asNullableInt(m['context_limit']), maxOutputTokens: _asNullableInt(m['max_output_tokens']),
      skills: _strList(m['skills']), canDelegate: m['can_delegate'] is bool ? m['can_delegate'] as bool : null,
      defaultWorkspace: _optStr(m['default_workspace']), effectiveWorkspace: _str(m['effective_workspace']),
      starterPrompts: _strList(m['starter_prompts']), outputStyle: _optStr(m['output_style']),
      pinnedConstraints: _strList(m['pinned_constraints']),
      verifyGate: m['verify_gate'] is bool ? m['verify_gate'] as bool : null,
      compactionSummaryPercent: _asNullableInt(m['compaction_summary_percent']),
      compactionKeepPercent: _asNullableInt(m['compaction_keep_percent']),
      lastActiveAt: _asInt(m['last_active_at']),
      sessionCount: _asInt(m['session_count']),
      lastTopic: _optStr(m['last_topic']),
      activeSessionId: _optStr(m['active_session_id']),
      busy: m['busy'] == true,
      activity: _optStr(m['activity']),
      hasError: m['has_error'] == true,
    );
  }

  Map<String, Object?> toJson() => {
    ...toUpsertMap(),
    'effective_workspace': effectiveWorkspace,
    'last_active_at': lastActiveAt,
    'session_count': sessionCount,
    if (lastTopic != null) 'last_topic': lastTopic,
    if (activeSessionId != null) 'active_session_id': activeSessionId,
    'busy': busy,
    if (activity != null) 'activity': activity,
    'has_error': hasError,
  };
}

class BotSessionEntryView {
  const BotSessionEntryView({
    required this.topic,
    required this.title,
    required this.sessionId,
    this.updatedMs = 0,
    this.turnCount = 0,
    this.busy = false,
    this.archived = false,
  });

  final String topic, title, sessionId;
  final int updatedMs, turnCount;
  final bool busy, archived;

  factory BotSessionEntryView.fromMap(Map<Object?, Object?> m) => BotSessionEntryView(
        topic: _str(m['topic']),
        title: _str(m['title']),
        sessionId: _str(m['session_id']),
        updatedMs: _asInt(m['updated_ms']),
        turnCount: _asInt(m['turn_count']),
        busy: m['busy'] == true,
        archived: m['archived'] == true,
      );

  Map<String, Object?> toJson() => {
        'topic': topic,
        'title': title,
        'session_id': sessionId,
        'updated_ms': updatedMs,
        'turn_count': turnCount,
        'busy': busy,
        'archived': archived,
      };
}

class BotRefView {
  const BotRefView({this.scope = 'global', required this.name});
  final String scope, name;
  String get key => '$scope:$name';
  Map<String, String> toMap() => {'scope': scope, 'name': name};
  factory BotRefView.fromMap(Map<Object?, Object?> m) => BotRefView(scope: _nonEmpty(m['scope'], 'global'), name: _str(m['name']));
}

class GroupRecordView {
  const GroupRecordView({required this.id, required this.name, required this.members, required this.coordinator, this.autoRoundLimit = kDefaultGroupRoundLimit, this.paused = false, this.updatedAtMs = 0, this.lastMessagePreview, this.waitingForUser = false});
  final String id, name;
  final List<BotRefView> members;
  final BotRefView coordinator;
  final int autoRoundLimit, updatedAtMs;
  final bool paused, waitingForUser;
  final String? lastMessagePreview;

  factory GroupRecordView.fromMap(Map<Object?, Object?> m) {
    return GroupRecordView(
      id: _str(m['id']), name: _str(m['name']), members: _mapList(m['members'], BotRefView.fromMap),
      coordinator: m['coordinator'] is Map ? BotRefView.fromMap(m['coordinator'] as Map) : const BotRefView(name: ''),
      autoRoundLimit: parseGroupRoundLimit(m['auto_round_limit']) ?? kDefaultGroupRoundLimit, paused: m['paused'] == true,
      updatedAtMs: _asInt(m['updated_at_ms']), lastMessagePreview: _optStr(m['last_message_preview']), waitingForUser: m['waiting_for_user'] == true,
    );
  }

  Map<String, Object?> toJson() => {
    'id': id,
    'name': name,
    'members': [for (final m in members) m.toMap()],
    'coordinator': coordinator.toMap(),
    'auto_round_limit': autoRoundLimit,
    'paused': paused,
    'updated_at_ms': updatedAtMs,
    if (lastMessagePreview != null) 'last_message_preview': lastMessagePreview,
    'waiting_for_user': waitingForUser,
  };
}

class GroupMessageView {
  const GroupMessageView({this.seq = 0, required this.id, required this.senderKind, this.senderBot, required this.senderLabel, required this.kind, required this.content, this.sourceGroupName, this.createdAtMs = 0, this.traceSummary});
  final int seq, createdAtMs;
  final String id, senderKind, senderLabel, kind, content;
  final BotRefView? senderBot;
  final String? sourceGroupName, traceSummary;

  factory GroupMessageView.fromMap(Map<Object?, Object?> m) => GroupMessageView(
        seq: _asInt(m['seq']), id: _str(m['id']), senderKind: _str(m['sender_kind']),
        senderBot: _optMap(m['sender_bot'], BotRefView.fromMap), senderLabel: _str(m['sender_label']),
        kind: _str(m['kind']), content: _str(m['content']), sourceGroupName: _optStr(m['source_group_name']),
        createdAtMs: _asInt(m['created_at_ms']), traceSummary: _optStr(m['trace_summary']),
      );
}

class GroupTaskView {
  const GroupTaskView({required this.id, required this.title, required this.instructions, required this.assignee, this.createdBy, required this.status, this.resultSummary});
  final String id, title, instructions, status;
  final BotRefView assignee;
  final BotRefView? createdBy;
  final String? resultSummary;

  factory GroupTaskView.fromMap(Map<Object?, Object?> m) => GroupTaskView(
        id: _str(m['id']), title: _str(m['title']), instructions: _str(m['instructions']),
        assignee: m['assignee'] is Map ? BotRefView.fromMap(m['assignee'] as Map) : const BotRefView(name: ''),
        createdBy: _optMap(m['created_by'], BotRefView.fromMap), status: _nonEmpty(m['status'], 'open'), resultSummary: _optStr(m['result_summary']),
      );
}

class GroupCycleView {
  const GroupCycleView({this.autoRoundsUsed = 0, this.limited = false});
  final int autoRoundsUsed;
  final bool limited;
  factory GroupCycleView.fromMap(Map<Object?, Object?> m) => GroupCycleView(autoRoundsUsed: _asInt(m['auto_rounds_used']), limited: m['limited'] == true);
}

class MemberLiveStateView {
  const MemberLiveStateView({required this.botKey, this.running = false, this.queued = 0, this.partialText = '', this.partialReasoning = '', this.activeTools = const [], this.currentTaskTitle});
  final String botKey, partialText, partialReasoning;
  final bool running;
  final int queued;
  final List<String> activeTools;
  final String? currentTaskTitle;

  factory MemberLiveStateView.fromMap(Map<Object?, Object?> m) => MemberLiveStateView(
        botKey: _str(m['bot_key']), running: m['running'] == true, queued: _asInt(m['queued']),
        partialText: _str(m['partial_text']), partialReasoning: _str(m['partial_reasoning']),
        activeTools: _strList(m['active_tools']), currentTaskTitle: _optStr(m['current_task_title']),
      );
}

class GroupSummaryView {
  const GroupSummaryView({required this.group, this.activeCount = 0, this.autoRoundsUsed = 0, this.limited = false, this.openTasks = 0});
  final GroupRecordView group;
  final int activeCount, autoRoundsUsed, openTasks;
  final bool limited;

  factory GroupSummaryView.fromMap(Map<Object?, Object?> m) => GroupSummaryView(
        group: m['group'] is Map ? GroupRecordView.fromMap(m['group'] as Map) : const GroupRecordView(id: '', name: '', members: [], coordinator: BotRefView(name: '')),
        activeCount: _asInt(m['active_count']), autoRoundsUsed: _asInt(m['auto_rounds_used']),
        limited: m['limited'] == true, openTasks: _asInt(m['open_tasks']),
      );

  Map<String, Object?> toJson() => {
    'group': group.toJson(),
    'active_count': activeCount,
    'auto_rounds_used': autoRoundsUsed,
    'limited': limited,
    'open_tasks': openTasks,
  };
}

class GroupViewState {
  const GroupViewState({required this.group, this.messages = const [], this.tasks = const [], this.cycle = const GroupCycleView(), this.activeMembers = const []});
  final GroupRecordView group;
  final List<GroupMessageView> messages;
  final List<GroupTaskView> tasks;
  final GroupCycleView cycle;
  final List<MemberLiveStateView> activeMembers;

  GroupViewState copyWith({
    GroupRecordView? group,
    List<GroupMessageView>? messages,
    List<GroupTaskView>? tasks,
    GroupCycleView? cycle,
    List<MemberLiveStateView>? activeMembers,
  }) =>
      GroupViewState(
        group: group ?? this.group,
        messages: messages ?? this.messages,
        tasks: tasks ?? this.tasks,
        cycle: cycle ?? this.cycle,
        activeMembers: activeMembers ?? this.activeMembers,
      );

  GroupViewState withMemberStream(MemberLiveStateView next) => GroupViewState(
        group: group, messages: messages, tasks: tasks, cycle: cycle,
        activeMembers: [for (final m in activeMembers) if (m.botKey != next.botKey) m, if (next.running || next.queued > 0) next],
      );

  factory GroupViewState.fromMap(Map<Object?, Object?> m) => GroupViewState(
        group: m['group'] is Map ? GroupRecordView.fromMap(m['group'] as Map) : const GroupRecordView(id: '', name: '', members: [], coordinator: BotRefView(name: '')),
        messages: _mapList(m['messages'], GroupMessageView.fromMap), tasks: _mapList(m['tasks'], GroupTaskView.fromMap),
        cycle: m['cycle'] is Map ? GroupCycleView.fromMap(m['cycle'] as Map) : const GroupCycleView(),
        activeMembers: _mapList(m['active_members'], MemberLiveStateView.fromMap),
      );
}

// ── 模型供应、用量统计与单价配置 DTO ────────────────────────────────────────

class ModelPricingRuleView {
  const ModelPricingRuleView({required this.pattern, this.provider, this.currency = 'USD', required this.inputPerMillion, required this.outputPerMillion, this.cacheReadPerMillion, this.cacheWritePerMillion, this.updatedAtMs = 0});
  final String pattern, currency;
  final String? provider;
  final double inputPerMillion, outputPerMillion;
  final double? cacheReadPerMillion, cacheWritePerMillion;
  final int updatedAtMs;

  Map<String, Object?> toMap() => {
        'pattern': pattern, if (provider != null && provider!.isNotEmpty) 'provider': provider, 'currency': currency,
        'input_per_million': inputPerMillion, 'output_per_million': outputPerMillion,
        if (cacheReadPerMillion != null) 'cache_read_per_million': cacheReadPerMillion,
        if (cacheWritePerMillion != null) 'cache_write_per_million': cacheWritePerMillion,
        'updated_at_ms': updatedAtMs,
      };

  factory ModelPricingRuleView.fromMap(Map<Object?, Object?> m) => ModelPricingRuleView(
        pattern: _str(m['pattern']), provider: _optStr(m['provider']), currency: _nonEmpty(m['currency'], 'USD'),
        inputPerMillion: _asNullableDouble(m['input_per_million']) ?? 0.0, outputPerMillion: _asNullableDouble(m['output_per_million']) ?? 0.0,
        cacheReadPerMillion: _asNullableDouble(m['cache_read_per_million']), cacheWritePerMillion: _asNullableDouble(m['cache_write_per_million']),
        updatedAtMs: _asInt(m['updated_at_ms']),
      );
}

class CurrencyTotalView {
  const CurrencyTotalView({required this.currency, required this.amount});
  final String currency;
  final double amount;
  factory CurrencyTotalView.fromMap(Map<Object?, Object?> m) => CurrencyTotalView(currency: _nonEmpty(m['currency'], 'USD'), amount: _asNullableDouble(m['amount']) ?? 0.0);
}

class UsageSummaryView {
  const UsageSummaryView({this.totalTokens = 0, this.inputTokens = 0, this.outputTokens = 0, this.cachedTokens = 0, this.cacheCreationTokens = 0, this.reasoningTokens = 0, this.cacheHitPercent = 0.0, this.totalCalls = 0, this.errorCalls = 0, this.activeDays = 0, this.streakDays = 0, this.dailyAvgTokens = 0, this.totalSessions = 0, this.pricedCalls = 0, this.costs = const []});
  final int totalTokens, inputTokens, outputTokens, cachedTokens, cacheCreationTokens, reasoningTokens, totalCalls, errorCalls, activeDays, streakDays, dailyAvgTokens, totalSessions, pricedCalls;
  final double cacheHitPercent;
  final List<CurrencyTotalView> costs;

  factory UsageSummaryView.fromMap(Map<Object?, Object?> m) => UsageSummaryView(
        totalTokens: _asInt(m['total_tokens']), inputTokens: _asInt(m['input_tokens']), outputTokens: _asInt(m['output_tokens']),
        cachedTokens: _asInt(m['cached_tokens']), cacheCreationTokens: _asInt(m['cache_creation_tokens']), reasoningTokens: _asInt(m['reasoning_tokens']),
        cacheHitPercent: _asNullableDouble(m['cache_hit_percent']) ?? 0.0, totalCalls: _asInt(m['total_calls']), errorCalls: _asInt(m['error_calls']),
        activeDays: _asInt(m['active_days']), streakDays: _asInt(m['streak_days']), dailyAvgTokens: _asInt(m['daily_avg_tokens']),
        totalSessions: _asInt(m['total_sessions']), pricedCalls: _asInt(m['priced_calls']), costs: _mapList(m['costs'], CurrencyTotalView.fromMap),
      );
}

class ProviderSupplyStatView {
  const ProviderSupplyStatView({required this.id, this.protocol = '', this.endpointHost = '', this.hasKey = false, this.isDefault = false, this.configuredModels = const [], this.calls = 0, this.errorCalls = 0, this.inputTokens = 0, this.cachedTokens = 0, this.cacheCreationTokens = 0, this.outputTokens = 0, this.totalTokens = 0, this.cacheHitPercent = 0.0, this.avgTtftMs, this.sharePercent = 0.0, this.costs = const []});
  final String id, protocol, endpointHost;
  final bool hasKey, isDefault;
  final List<String> configuredModels;
  final int calls, errorCalls, inputTokens, cachedTokens, cacheCreationTokens, outputTokens, totalTokens;
  final int? avgTtftMs;
  final double cacheHitPercent, sharePercent;
  final List<CurrencyTotalView> costs;

  factory ProviderSupplyStatView.fromMap(Map<Object?, Object?> m) => ProviderSupplyStatView(
        id: _str(m['id']), protocol: _str(m['protocol']), endpointHost: _str(m['endpoint_host']),
        hasKey: m['has_key'] == true, isDefault: m['is_default'] == true, configuredModels: _strList(m['configured_models']),
        calls: _asInt(m['calls']), errorCalls: _asInt(m['error_calls']), inputTokens: _asInt(m['input_tokens']),
        cachedTokens: _asInt(m['cached_tokens']), cacheCreationTokens: _asInt(m['cache_creation_tokens']), outputTokens: _asInt(m['output_tokens']),
        totalTokens: _asInt(m['total_tokens']), cacheHitPercent: _asNullableDouble(m['cache_hit_percent']) ?? 0.0,
        avgTtftMs: _asNullableInt(m['avg_ttft_ms']), sharePercent: _asNullableDouble(m['share_percent']) ?? 0.0,
        costs: _mapList(m['costs'], CurrencyTotalView.fromMap),
      );
}

class ModelUsageStatView {
  const ModelUsageStatView({required this.model, this.catalogId = '', this.provider = '', this.protocol = '', this.configured = false, this.calls = 0, this.errorCalls = 0, this.inputTokens = 0, this.cachedTokens = 0, this.cacheCreationTokens = 0, this.outputTokens = 0, this.reasoningTokens = 0, this.totalTokens = 0, this.cacheHitPercent = 0.0, this.avgTtftMs, this.sharePercent = 0.0, this.pricing, this.cost, this.currency});
  final String model, catalogId, provider, protocol;
  final bool configured;
  final int calls, errorCalls, inputTokens, cachedTokens, cacheCreationTokens, outputTokens, reasoningTokens, totalTokens;
  final int? avgTtftMs;
  final double cacheHitPercent, sharePercent;
  final ModelPricingRuleView? pricing;
  final double? cost;
  final String? currency;

  String get displayName => catalogId.isNotEmpty ? catalogId : model;

  factory ModelUsageStatView.fromMap(Map<Object?, Object?> m) => ModelUsageStatView(
        model: _str(m['model']), catalogId: _str(m['catalog_id']), provider: _str(m['provider']), protocol: _str(m['protocol']),
        configured: m['configured'] == true, calls: _asInt(m['calls']), errorCalls: _asInt(m['error_calls']),
        inputTokens: _asInt(m['input_tokens']), cachedTokens: _asInt(m['cached_tokens']), cacheCreationTokens: _asInt(m['cache_creation_tokens']),
        outputTokens: _asInt(m['output_tokens']), reasoningTokens: _asInt(m['reasoning_tokens']), totalTokens: _asInt(m['total_tokens']),
        cacheHitPercent: _asNullableDouble(m['cache_hit_percent']) ?? 0.0, avgTtftMs: _asNullableInt(m['avg_ttft_ms']),
        sharePercent: _asNullableDouble(m['share_percent']) ?? 0.0, pricing: _optMap(m['pricing'], ModelPricingRuleView.fromMap),
        cost: _asNullableDouble(m['cost']), currency: _optStr(m['currency']),
      );
}

class DailyUsagePointView {
  const DailyUsagePointView({required this.date, this.weekdayMon0 = 0, this.calls = 0, this.totalTokens = 0, this.inputTokens = 0, this.outputTokens = 0, this.cachedTokens = 0, this.tokenLevel = 0, this.callLevel = 0});
  final String date;
  final int weekdayMon0, calls, totalTokens, inputTokens, outputTokens, cachedTokens, tokenLevel, callLevel;

  factory DailyUsagePointView.fromMap(Map<Object?, Object?> m) => DailyUsagePointView(
        date: _str(m['date']), weekdayMon0: _asInt(m['weekday_mon0']), calls: _asInt(m['calls']),
        totalTokens: _asInt(m['total_tokens']), inputTokens: _asInt(m['input_tokens']), outputTokens: _asInt(m['output_tokens']),
        cachedTokens: _asInt(m['cached_tokens']), tokenLevel: _asInt(m['token_level']), callLevel: _asInt(m['call_level']),
      );
}

class ModelDaySliceView {
  const ModelDaySliceView({required this.model, this.provider = '', this.totalTokens = 0, this.inputTokens = 0, this.outputTokens = 0, this.cachedTokens = 0, this.calls = 0, this.cost, this.currency});
  final String model, provider;
  final int totalTokens, inputTokens, outputTokens, cachedTokens, calls;
  final double? cost;
  final String? currency;

  factory ModelDaySliceView.fromMap(Map<Object?, Object?> m) => ModelDaySliceView(
        model: _str(m['model']), provider: _str(m['provider']), totalTokens: _asInt(m['total_tokens']),
        inputTokens: _asInt(m['input_tokens']), outputTokens: _asInt(m['output_tokens']), cachedTokens: _asInt(m['cached_tokens']),
        calls: _asInt(m['calls']), cost: _asNullableDouble(m['cost']), currency: _optStr(m['currency']),
      );
}

class DailyModelUsagePointView {
  const DailyModelUsagePointView({required this.date, this.totalTokens = 0, this.calls = 0, this.models = const []});
  final String date;
  final int totalTokens, calls;
  final List<ModelDaySliceView> models;

  factory DailyModelUsagePointView.fromMap(Map<Object?, Object?> m) => DailyModelUsagePointView(
        date: _str(m['date']), totalTokens: _asInt(m['total_tokens']), calls: _asInt(m['calls']),
        models: _mapList(m['models'], ModelDaySliceView.fromMap),
      );
}

class SessionModelShareView {
  const SessionModelShareView({required this.model, this.provider = '', this.tokens = 0, this.calls = 0, this.percent = 0.0});
  final String model, provider;
  final int tokens, calls;
  final double percent;

  factory SessionModelShareView.fromMap(Map<Object?, Object?> m) => SessionModelShareView(
        model: _str(m['model']), provider: _str(m['provider']), tokens: _asInt(m['tokens']),
        calls: _asInt(m['calls']), percent: _asNullableDouble(m['percent']) ?? 0.0,
      );
}

class SessionUsageItemView {
  const SessionUsageItemView({required this.sessionId, required this.name, required this.title, this.workspace = '', this.sessionDir = '', this.kind = 'chat', this.calls = 0, this.lastActiveMs = 0, this.totalTokens = 0, this.inputTokens = 0, this.outputTokens = 0, this.cachedTokens = 0, this.sharePercent = 0.0, this.cost, this.currency, this.models = const []});
  final String sessionId, name, title, workspace, sessionDir, kind;
  final int calls, lastActiveMs, totalTokens, inputTokens, outputTokens, cachedTokens;
  final double sharePercent;
  final double? cost;
  final String? currency;
  final List<SessionModelShareView> models;

  factory SessionUsageItemView.fromMap(Map<Object?, Object?> m) => SessionUsageItemView(
        sessionId: _str(m['session_id']), name: _str(m['name']), title: _str(m['title']),
        workspace: _str(m['workspace']), sessionDir: _str(m['session_dir']), kind: _nonEmpty(m['kind'], 'chat'),
        calls: _asInt(m['calls']), lastActiveMs: _asInt(m['last_active_ms']), totalTokens: _asInt(m['total_tokens']),
        inputTokens: _asInt(m['input_tokens']), outputTokens: _asInt(m['output_tokens']), cachedTokens: _asInt(m['cached_tokens']),
        sharePercent: _asNullableDouble(m['share_percent']) ?? 0.0, cost: _asNullableDouble(m['cost']),
        currency: _optStr(m['currency']), models: _mapList(m['models'], SessionModelShareView.fromMap),
      );
}

class UsageReportView {
  const UsageReportView({this.generatedAtMs = 0, this.defaultModel = '', this.summary = const UsageSummaryView(), this.providers = const [], this.models = const [], this.heatmap = const [], this.dailySeries = const [], this.sessions = const [], this.pricingRules = const []});
  final int generatedAtMs;
  final String defaultModel;
  final UsageSummaryView summary;
  final List<ProviderSupplyStatView> providers;
  final List<ModelUsageStatView> models;
  final List<DailyUsagePointView> heatmap;
  final List<DailyModelUsagePointView> dailySeries;
  final List<SessionUsageItemView> sessions;
  final List<ModelPricingRuleView> pricingRules;

  factory UsageReportView.fromMap(Map<Object?, Object?> m) => UsageReportView(
        generatedAtMs: _asInt(m['generated_at_ms']), defaultModel: _str(m['default_model']),
        summary: m['summary'] is Map ? UsageSummaryView.fromMap(m['summary'] as Map) : const UsageSummaryView(),
        providers: _mapList(m['providers'], ProviderSupplyStatView.fromMap), models: _mapList(m['models'], ModelUsageStatView.fromMap),
        heatmap: _mapList(m['heatmap'], DailyUsagePointView.fromMap), dailySeries: _mapList(m['daily_series'], DailyModelUsagePointView.fromMap),
        sessions: _mapList(m['sessions'], SessionUsageItemView.fromMap), pricingRules: _mapList(m['pricing_rules'], ModelPricingRuleView.fromMap),
      );
}

// ── 定时任务 DTO ─────────────────────────────────────────────────────────────

class ScheduleTriggerSpec {
  const ScheduleTriggerSpec({required this.kind, this.hour = 9, this.minute = 0, this.weekdays = const [0], this.everyMinutes = 720, this.expr = '0 9 * * *', this.atMs = 0});
  final String kind, expr;
  final int hour, minute, everyMinutes, atMs;
  final List<int> weekdays;

  Map<String, Object?> toMap() => switch (kind) {
        'weekly' => {'kind': 'weekly', 'weekdays': weekdays, 'hour': hour, 'minute': minute},
        'interval' => {'kind': 'interval', 'every_minutes': everyMinutes},
        'cron' => {'kind': 'cron', 'expr': expr},
        'once' => {'kind': 'once', 'at_ms': atMs},
        _ => {'kind': 'daily', 'hour': hour, 'minute': minute},
      };

  factory ScheduleTriggerSpec.fromMap(Map<Object?, Object?> m) => ScheduleTriggerSpec(
        kind: _nonEmpty(m['kind'], 'daily'), hour: _asInt(m['hour']), minute: _asInt(m['minute']),
        weekdays: m['weekdays'] is List ? [for (final x in (m['weekdays'] as List)) _asInt(x)] : const [0],
        everyMinutes: _asInt(m['every_minutes']) > 0 ? _asInt(m['every_minutes']) : 720,
        expr: _nonEmpty(m['expr'], '0 9 * * *'), atMs: _asInt(m['at_ms']),
      );
}

class ScheduleTargetSpec {
  const ScheduleTargetSpec({this.kind = 'isolated_session', this.scope = 'global', this.name = '', this.newTopic = false, this.groupId = ''});
  final String kind, scope, name, groupId;
  final bool newTopic;

  Map<String, Object?> toMap() => switch (kind) {
        'persistent_bot' => {'kind': 'persistent_bot', 'scope': scope, 'name': name, 'new_topic': newTopic},
        'group_chat' => {'kind': 'group_chat', 'group_id': groupId},
        _ => {'kind': 'isolated_session'},
      };

  factory ScheduleTargetSpec.fromMap(Map<Object?, Object?> m) => ScheduleTargetSpec(
        kind: _nonEmpty(m['kind'], 'isolated_session'), scope: _nonEmpty(m['scope'], 'global'),
        name: _str(m['name']), newTopic: m['new_topic'] == true, groupId: _str(m['group_id']),
      );
}

class ScheduledRunView {
  const ScheduledRunView({required this.runId, required this.jobId, this.scheduledForMs, this.startedAtMs = 0, this.finishedAtMs, this.durationMs, this.status = 'running', this.catchUp = false, this.sessionId, this.sessionDir, this.workspace, this.summary, this.error, this.tokens, this.modelCalls});
  final String runId, jobId, status;
  final int? scheduledForMs, finishedAtMs, durationMs, tokens, modelCalls;
  final int startedAtMs;
  final bool catchUp;
  final String? sessionId, sessionDir, workspace, summary, error;

  factory ScheduledRunView.fromMap(Map<Object?, Object?> m) => ScheduledRunView(
        runId: _str(m['run_id']), jobId: _str(m['job_id']), scheduledForMs: _asNullableInt(m['scheduled_for_ms']),
        startedAtMs: _asInt(m['started_at_ms']), finishedAtMs: _asNullableInt(m['finished_at_ms']), durationMs: _asNullableInt(m['duration_ms']),
        status: _nonEmpty(m['status'], 'running'), catchUp: m['catch_up'] == true, sessionId: _optStr(m['session_id']),
        sessionDir: _optStr(m['session_dir']), workspace: _optStr(m['workspace']), summary: _optStr(m['summary']),
        error: _optStr(m['error']), tokens: _asNullableInt(m['tokens']), modelCalls: _asNullableInt(m['model_calls']),
      );
}

class ScheduledJobView {
  const ScheduledJobView({required this.id, required this.name, this.project = '', this.workspace = '', this.enabled = true, this.color = 'blue', required this.trigger, this.target = const ScheduleTargetSpec(), this.prompt = '', this.model, this.effort, this.misfirePolicy = 'catch_up_once', this.createdAtMs = 0, this.lastRunAtMs, this.lastDurationMs, this.lastStatus, this.lastSessionId, this.lastSummary, this.nextRunAtMs, this.overdueMissedSlotMs, this.running = false});
  final String id, name, project, workspace, color, prompt, misfirePolicy;
  final bool enabled, running;
  final ScheduleTriggerSpec trigger;
  final ScheduleTargetSpec target;
  final String? model, effort, lastStatus, lastSessionId, lastSummary;
  final int createdAtMs;
  final int? lastRunAtMs, lastDurationMs, nextRunAtMs, overdueMissedSlotMs;

  factory ScheduledJobView.fromMap(Map<Object?, Object?> m) => ScheduledJobView(
        id: _str(m['id']), name: _str(m['name']), project: _str(m['project']), workspace: _str(m['workspace']),
        enabled: m['enabled'] != false, color: _nonEmpty(m['color'], 'blue'),
        trigger: m['trigger'] is Map ? ScheduleTriggerSpec.fromMap(m['trigger'] as Map) : const ScheduleTriggerSpec(kind: 'daily'),
        target: m['target'] is Map ? ScheduleTargetSpec.fromMap(m['target'] as Map) : const ScheduleTargetSpec(),
        prompt: _str(m['prompt']), model: _optStr(m['model']), effort: _optStr(m['effort']),
        misfirePolicy: _nonEmpty(m['misfire_policy'], 'catch_up_once'), createdAtMs: _asInt(m['created_at_ms']),
        lastRunAtMs: _asNullableInt(m['last_run_at_ms']), lastDurationMs: _asNullableInt(m['last_duration_ms']),
        lastStatus: _optStr(m['last_status']), lastSessionId: _optStr(m['last_session_id']), lastSummary: _optStr(m['last_summary']),
        nextRunAtMs: _asNullableInt(m['next_run_at_ms']), overdueMissedSlotMs: _asNullableInt(m['overdue_missed_slot_ms']),
        running: m['running'] == true,
      );
}

class ScheduleTimelineSlotView {
  const ScheduleTimelineSlotView({required this.timestampMs, this.state = 'planned', this.isOnce = false, this.run});
  final int timestampMs;
  final String state;
  final bool isOnce;
  final ScheduledRunView? run;

  factory ScheduleTimelineSlotView.fromMap(Map<Object?, Object?> m) => ScheduleTimelineSlotView(
        timestampMs: _asInt(m['timestamp_ms']), state: _nonEmpty(m['state'], 'planned'),
        isOnce: m['is_once'] == true, run: _optMap(m['run'], ScheduledRunView.fromMap),
      );
}

class ScheduleTimelineRowView {
  const ScheduleTimelineRowView({required this.job, this.triggerLabel = '', this.slots = const [], this.extraRuns = const []});
  final ScheduledJobView job;
  final String triggerLabel;
  final List<ScheduleTimelineSlotView> slots;
  final List<ScheduledRunView> extraRuns;

  factory ScheduleTimelineRowView.fromMap(Map<Object?, Object?> m) => ScheduleTimelineRowView(
        job: m['job'] is Map ? ScheduledJobView.fromMap(m['job'] as Map) : const ScheduledJobView(id: '', name: '', trigger: ScheduleTriggerSpec(kind: 'daily')),
        triggerLabel: _str(m['trigger_label']), slots: _mapList(m['slots'], ScheduleTimelineSlotView.fromMap),
        extraRuns: _mapList(m['extra_runs'], ScheduledRunView.fromMap),
      );
}

class ScheduleTimelineView {
  const ScheduleTimelineView({this.rangeStartMs = 0, this.rangeEndMs = 0, this.nowMs = 0, this.totalCount = 0, this.enabledCount = 0, this.pausedCount = 0, this.projects = const [], this.rows = const []});
  final int rangeStartMs, rangeEndMs, nowMs, totalCount, enabledCount, pausedCount;
  final List<String> projects;
  final List<ScheduleTimelineRowView> rows;

  factory ScheduleTimelineView.fromMap(Map<Object?, Object?> m) => ScheduleTimelineView(
        rangeStartMs: _asInt(m['range_start_ms']), rangeEndMs: _asInt(m['range_end_ms']), nowMs: _asInt(m['now_ms']),
        totalCount: _asInt(m['total_count']), enabledCount: _asInt(m['enabled_count']), pausedCount: _asInt(m['paused_count']),
        projects: _strList(m['projects']), rows: _mapList(m['rows'], ScheduleTimelineRowView.fromMap),
      );
}

String ziFmtCost(String currency, double amount) {
  final sym = switch (currency.toUpperCase()) { 'CNY' || 'RMB' || '¥' => '¥', 'EUR' || '€' => '€', _ => '\$' };
  if (amount >= 100) return '$sym${amount.toStringAsFixed(1)}';
  if (amount >= 1) return '$sym${amount.toStringAsFixed(2)}';
  if (amount >= 0.01) return '$sym${amount.toStringAsFixed(3)}';
  return '$sym${amount.toStringAsFixed(4)}';
}
