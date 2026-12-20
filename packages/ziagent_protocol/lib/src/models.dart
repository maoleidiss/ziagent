import 'dart:convert';

part 'diff_models.dart';
part 'domain_models.dart';
part 'model_admin_models.dart';
part 'turn_grouping.dart';

enum TodoStatus { pending, inProgress, completed, blocked, cancelled }

TodoStatus parseTodoStatus(Object? raw) => switch (raw?.toString()) {
  'in_progress' => TodoStatus.inProgress,
  'completed' => TodoStatus.completed,
  'blocked' => TodoStatus.blocked,
  'cancelled' => TodoStatus.cancelled,
  _ => TodoStatus.pending,
};

class TodoStep {
  const TodoStep({
    required this.id,
    required this.title,
    this.detail = '',
    this.status = TodoStatus.pending,
    this.dependsOn = const [],
    this.parallelGroup,
    this.evidence = const [],
    this.owner,
  });

  final String id, title, detail;
  final TodoStatus status;
  final List<String> dependsOn, evidence;
  final String? parallelGroup, owner;

  factory TodoStep.fromMap(Map<Object?, Object?> m) {
    final rawGroup = _str(m['parallel_group']).trim();
    return TodoStep(
      id: _str(m['id']),
      title: _str(m['title']),
      detail: _str(m['detail']),
      status: parseTodoStatus(m['status']),
      dependsOn: _strList(m['depends_on']),
      parallelGroup: rawGroup.isEmpty ? null : rawGroup,
      evidence: _strList(m['evidence']),
      owner: _optStr(m['owner']),
    );
  }

  Map<String, Object?> toJson() => {
    'id': id,
    'title': title,
    'detail': detail,
    'status': switch (status) {
      TodoStatus.inProgress => 'in_progress',
      TodoStatus.completed => 'completed',
      TodoStatus.blocked => 'blocked',
      TodoStatus.cancelled => 'cancelled',
      TodoStatus.pending => 'pending',
    },
    'depends_on': dependsOn,
    if (parallelGroup != null) 'parallel_group': parallelGroup,
    'evidence': evidence,
    if (owner != null) 'owner': owner,
  };
}

class TodoPhase {
  const TodoPhase({required this.id, required this.label, this.summary = '', required this.steps});
  final String id, label, summary;
  final List<TodoStep> steps;

  factory TodoPhase.fromMap(Map<Object?, Object?> m) =>
      TodoPhase(id: _str(m['id']), label: _str(m['label']), summary: _str(m['summary']), steps: _mapList(m['steps'], TodoStep.fromMap));

  Map<String, Object?> toJson() => {
    'id': id,
    'label': label,
    'summary': summary,
    'steps': [for (final s in steps) s.toJson()],
  };
}

class TodoList {
  const TodoList({required this.title, this.goal = '', this.revision = 0, this.collapsed = false, required this.phases});

  final String title, goal;
  final int revision;
  final bool collapsed;
  final List<TodoPhase> phases;

  factory TodoList.fromMap(Map<Object?, Object?> m) =>
      TodoList(title: _str(m['title']), goal: _str(m['goal']), revision: _asInt(m['revision']), collapsed: m['collapsed'] == true, phases: _mapList(m['phases'], TodoPhase.fromMap));

  Map<String, Object?> toJson() => {
    'title': title,
    'goal': goal,
    'revision': revision,
    'collapsed': collapsed,
    'phases': [for (final p in phases) p.toJson()],
  };

  List<({TodoPhase phase, TodoStep step})> get flatSteps => [for (final p in phases) for (final s in p.steps) (phase: p, step: s)];

  ({int total, int done, int running, int blocked, int pending}) get stats {
    var total = 0, done = 0, running = 0, blocked = 0, pending = 0;
    for (final p in phases) {
      for (final s in p.steps) {
        total++;
        switch (s.status) {
          case TodoStatus.completed:
            done++;
          case TodoStatus.inProgress:
            running++;
          case TodoStatus.blocked:
            blocked++;
          case TodoStatus.pending:
            pending++;
          case TodoStatus.cancelled:
            break;
        }
      }
    }
    return (total: total, done: done, running: running, blocked: blocked, pending: pending);
  }

  Set<String> get parallelReadyIds {
    final completed = {for (final p in phases) for (final s in p.steps) if (s.status == TodoStatus.completed) s.id};
    return {for (final p in phases) for (final s in p.steps) if (s.status == TodoStatus.pending && s.dependsOn.every(completed.contains)) s.id};
  }
}

class GoalCriterionView {
  const GoalCriterionView({required this.kind, required this.label});
  final String kind, label;

  factory GoalCriterionView.fromMap(Map<Object?, Object?> m) {
    final kind = _nonEmpty(m['kind'], 'semantic');
    final label = switch (kind) {
      'exit' => '命令 `${m['command'] ?? ''}` 退出码 ${m['code'] ?? 0}',
      'file' => '文件 ${m['path'] ?? ''}',
      'artifact' => '产物 ${(m['reference'] as Map?)?['id'] ?? ''}',
      _ => _str(m['condition']),
    };
    return GoalCriterionView(kind: kind, label: label);
  }

  Map<String, Object?> toJson() => {'kind': 'semantic', 'condition': label};
}

class GoalView {
  const GoalView({required this.id, required this.condition, required this.status, this.criteria = const [], this.reason, this.continuations = 0, this.maxContinuations = 8});

  final String id, condition, status; // active | evaluating | waiting | satisfied | blocked | cancelled | exhausted | replaced
  final List<GoalCriterionView> criteria;
  final String? reason;
  final int continuations, maxContinuations;

  bool get isActive => status == 'active' || status == 'evaluating' || status == 'waiting';
  bool get isAchieved => status == 'satisfied';

  factory GoalView.fromMap(Map<Object?, Object?> m) => GoalView(
        id: _str(m['id']),
        condition: _str(m['condition']),
        status: _nonEmpty(m['status'], 'active'),
        criteria: _mapList(m['criteria'], GoalCriterionView.fromMap),
        reason: _optStr(m['reason']),
        continuations: _asInt(m['continuations']),
        maxContinuations: _asInt(m['max_continuations']),
      );

  Map<String, Object?> toJson() => {
    'id': id,
    'condition': condition,
    'status': status,
    'criteria': [for (final c in criteria) c.toJson()],
    if (reason != null) 'reason': reason,
    'continuations': continuations,
    'max_continuations': maxContinuations,
  };
}

class ShellSpecView {
  const ShellSpecView({required this.kind, required this.program, required this.label});
  final String kind, program, label;

  factory ShellSpecView.fromMap(Map<Object?, Object?> m) =>
      ShellSpecView(kind: _nonEmpty(m['kind'], 'bash'), program: _str(m['program']), label: _nonEmpty(m['label'] ?? m['kind'], 'Shell'));

  Map<String, Object?> toJson() => {'kind': kind, 'program': program, 'label': label};
}

class ShellEnvView {
  const ShellEnvView({required this.os, required this.arch, required this.defaultShell, this.available = const [], this.selectionReason = '', this.userOverride});

  final String os, arch, selectionReason;
  final ShellSpecView defaultShell;
  final List<ShellSpecView> available;
  final String? userOverride;

  factory ShellEnvView.fromMap(Map<Object?, Object?> m) => ShellEnvView(
        os: _str(m['os']),
        arch: _str(m['arch']),
        defaultShell: m['default'] is Map ? ShellSpecView.fromMap(m['default'] as Map) : const ShellSpecView(kind: 'auto', program: '', label: 'Shell'),
        available: _mapList(m['available'], ShellSpecView.fromMap),
        selectionReason: _str(m['selection_reason']),
        userOverride: _optStr(m['user_override']),
      );

  Map<String, Object?> toJson() => {
    'os': os,
    'arch': arch,
    'default': defaultShell.toJson(),
    'available': [for (final s in available) s.toJson()],
    'selection_reason': selectionReason,
    if (userOverride != null) 'user_override': userOverride,
  };
}

String cleanDisplayPath(String raw) {
  if (raw.startsWith(r'\\?\UNC\')) return r'\\' + raw.substring(8);
  if (raw.startsWith(r'\\?\')) return raw.substring(4);
  return raw;
}

class DisplayAttachment {
  const DisplayAttachment({
    required this.kind,
    this.mediaType,
    this.uri,
    this.title,
    this.sizeBytes,
    this.artifact,
  });
  final String kind;
  final String? mediaType, uri, title;
  final int? sizeBytes;
  final ArtifactRef? artifact;

  factory DisplayAttachment.fromMap(Map<Object?, Object?> m) => DisplayAttachment(
    kind: _str(m['kind']),
    mediaType: _optStr(m['media_type']),
    uri: _optStr(m['uri']),
    title: _optStr(m['title']),
    sizeBytes: _asNullableInt(m['size_bytes']),
    artifact: _optMap(m['artifact'], ArtifactRef.fromMap),
  );

  Map<String, Object?> toJson() => {
    'kind': kind,
    if (mediaType != null) 'media_type': mediaType,
    if (uri != null) 'uri': uri,
    if (title != null) 'title': title,
    if (sizeBytes != null) 'size_bytes': sizeBytes,
    if (artifact != null) 'artifact': artifact!.toMap(),
  };
}

class ArtifactRef {
  const ArtifactRef({
    required this.id,
    required this.mediaType,
    required this.bytes,
    required this.sha256,
    this.schemaVersion = 1,
    String? uri,
  }) : _uri = uri;

  final String id, mediaType, sha256;
  final int bytes, schemaVersion;
  final String? _uri;

  String get uri {
    if (_uri != null && _uri.isNotEmpty) return _uri;
    if (id.startsWith('blob:')) return id;
    if (sha256.isNotEmpty) return 'blob:$sha256.artifact';
    return id;
  }

  factory ArtifactRef.fromMap(Map<Object?, Object?> m) {
    final rawUri = _str(m['uri']);
    final rawId = _str(m['id']);
    final rawHash = _str(m['hash']);
    final rawSha = _str(m['sha256']);
    final resolvedSha = rawHash.isNotEmpty ? rawHash : rawSha;
    final resolvedUri = rawUri.isNotEmpty
        ? rawUri
        : (rawId.startsWith('blob:')
            ? rawId
            : (resolvedSha.isNotEmpty ? 'blob:$resolvedSha.artifact' : rawId));
    final resolvedId = rawId.isNotEmpty ? rawId : (resolvedUri.isNotEmpty ? resolvedUri : resolvedSha);
    return ArtifactRef(
      schemaVersion: _asNullableInt(m['schema_version']) ?? 1,
      id: resolvedId,
      uri: resolvedUri,
      mediaType: _nonEmpty(m['media_type'], 'application/octet-stream'),
      bytes: _asInt(m['bytes']),
      sha256: resolvedSha,
    );
  }

  Map<String, Object?> toMap() => {
    'schema_version': schemaVersion,
    'uri': uri,
    'hash': sha256,
    'bytes': bytes,
    'media_type': mediaType,
  };
}

class ToolPresentationView {
  const ToolPresentationView({
    required this.action,
    this.target = '',
    this.category = '',
    this.outcome,
    this.summary = '',
  });

  final String action, target, category;
  final String? outcome;
  final String summary;

  factory ToolPresentationView.fromMap(Map<Object?, Object?> m) => ToolPresentationView(
        action: _str(m['action']),
        target: _str(m['target']),
        category: _str(m['category']),
        outcome: _optStr(m['outcome']),
        summary: _str(m['summary']),
      );

  Map<String, Object?> toJson() => {
    'action': action,
    'target': target,
    'category': category,
    if (outcome != null) 'outcome': outcome,
    if (summary.isNotEmpty) 'summary': summary,
  };
}

class PtcStepView {
  const PtcStepView({required this.name, this.status = 'pending', this.count = 1});
  final String name, status; // done | running | failed | pending
  /// 同名工具聚合调用次数（后端按调用点聚合；缺省 1）。
  final int count;
  factory PtcStepView.fromMap(Map<Object?, Object?> m) {
    final rawCount = (m['count'] as num?)?.toInt() ?? 1;
    return PtcStepView(
      name: _str(m['name']),
      status: _nonEmpty(m['status'], 'pending'),
      count: rawCount < 1 ? 1 : rawCount,
    );
  }

  Map<String, Object?> toJson() => {
        'name': name,
        'status': status,
        if (count > 1) 'count': count,
      };
}

class RunActivityView {
  const RunActivityView({this.label = '', this.waiting = false, this.activeCount = 0, this.settledTools = 0, this.failedTools = 0});
  final String label;
  final bool waiting;
  final int activeCount, settledTools, failedTools;
  factory RunActivityView.fromMap(Map<Object?, Object?> m) => RunActivityView(
        label: _str(m['label']), waiting: m['waiting'] == true, activeCount: _asInt(m['active_count']),
        settledTools: _asInt(m['settled_tools']), failedTools: _asInt(m['failed_tools']),
      );

  Map<String, Object?> toJson() => {
    'label': label,
    'waiting': waiting,
    'active_count': activeCount,
    'settled_tools': settledTools,
    'failed_tools': failedTools,
  };
}

class SessionQualityView {
  const SessionQualityView({
    this.verified = false, this.verificationPasses = 0, this.verificationGates = 0, this.prematureStopCatches = 0,
    this.toolTotal = 0, this.toolFirstPassOk = 0, this.toolSelfHealed = 0, this.toolUnresolvedErrors = 0,
    this.avgToolsPerTurn = 0.0, this.todoCompleted = 0, this.todoTotal = 0, this.pinnedConstraints = 0,
    this.cacheBreakCount = 0, this.lastCacheBreakReason,
  });
  final bool verified;
  final int verificationPasses, verificationGates, prematureStopCatches, toolTotal, toolFirstPassOk, toolSelfHealed,
      toolUnresolvedErrors, todoCompleted, todoTotal, pinnedConstraints, cacheBreakCount;
  final double avgToolsPerTurn;
  final String? lastCacheBreakReason;

  factory SessionQualityView.fromMap(Map<Object?, Object?> m) => SessionQualityView(
        verified: m['verified'] == true, verificationPasses: _asInt(m['verification_passes']),
        verificationGates: _asInt(m['verification_gates']), prematureStopCatches: _asInt(m['premature_stop_catches']),
        toolTotal: _asInt(m['tool_total']), toolFirstPassOk: _asInt(m['tool_first_pass_ok']),
        toolSelfHealed: _asInt(m['tool_self_healed']), toolUnresolvedErrors: _asInt(m['tool_unresolved_errors']),
        avgToolsPerTurn: _asNullableDouble(m['avg_tools_per_turn']) ?? 0.0, todoCompleted: _asInt(m['todo_completed']),
        todoTotal: _asInt(m['todo_total']), pinnedConstraints: _asInt(m['pinned_constraints']),
        cacheBreakCount: _asInt(m['cache_break_count']), lastCacheBreakReason: _optStr(m['last_cache_break_reason']),
      );

  Map<String, Object?> toJson() => {
    'verified': verified,
    'verification_passes': verificationPasses,
    'verification_gates': verificationGates,
    'premature_stop_catches': prematureStopCatches,
    'tool_total': toolTotal,
    'tool_first_pass_ok': toolFirstPassOk,
    'tool_self_healed': toolSelfHealed,
    'tool_unresolved_errors': toolUnresolvedErrors,
    'avg_tools_per_turn': avgToolsPerTurn,
    'todo_completed': todoCompleted,
    'todo_total': todoTotal,
    'pinned_constraints': pinnedConstraints,
    'cache_break_count': cacheBreakCount,
    if (lastCacheBreakReason != null) 'last_cache_break_reason': lastCacheBreakReason,
  };
}

class DisplayItem {
  const DisplayItem({
    required this.kind, this.text = '', this.messageId, this.clientId, this.phase, this.isMilestone = false,
    this.elapsedMs, this.callId = '', this.name = '', this.arguments = const {}, this.result, this.isError = false,
    this.changes = const [], this.attachments = const [], this.modes = const [], this.artifact, this.presentation,
    this.batchId, this.selfHealed = false, this.liveTail, this.ptcSteps = const [],
    this.sentMs, this.textArtifact,
  });

  final String kind, text, callId, name; // user | assistant | reasoning_summary | tool
  final String? messageId, clientId, phase, result, liveTail;
  final int? elapsedMs, batchId, sentMs;
  final ArtifactRef? textArtifact;
  final Map<Object?, Object?> arguments;
  final bool isError, isMilestone, selfHealed;
  final List<FileDiffView> changes;
  final List<DisplayAttachment> attachments;
  final List<String> modes;
  final ArtifactRef? artifact;
  final ToolPresentationView? presentation;
  final List<PtcStepView> ptcSteps;

  factory DisplayItem.fromMap(Map<Object?, Object?> m) => DisplayItem(
    kind: _nonEmpty(m['kind'], 'assistant'),
    text: _str(m['text']),
    messageId: _optStr(m['message_id']),
    clientId: _optStr(m['client_id']),
    phase: _optStr(m['phase']),
    isMilestone: m['is_milestone'] == true,
    elapsedMs: _asNullableInt(m['elapsed_ms']),
    sentMs: _asNullableInt(m['sent_ms']),
    textArtifact: _optMap(m['text_artifact'], ArtifactRef.fromMap),
    callId: _str(m['call_id']),
    name: _str(m['name']),
    arguments: (m['arguments'] as Map?) ?? const {},
    result: _optStr(m['result']),
    isError: m['is_error'] == true,
    changes: _mapList(m['changes'], FileDiffView.fromChangeMap),
    attachments: _mapList(m['attachments'], DisplayAttachment.fromMap),
    modes: _strList(m['modes']),
    artifact: _optMap(m['artifact'], ArtifactRef.fromMap),
    presentation: _optMap(m['presentation'], ToolPresentationView.fromMap),
    batchId: _asNullableInt(m['batch_id']),
    selfHealed: m['self_healed'] == true,
    liveTail: _optStr(m['live_tail']),
    ptcSteps: _mapList(m['ptc_steps'], PtcStepView.fromMap),
  );

  Map<String, Object?> toJson() => {
    'kind': kind,
    'text': text,
    if (messageId != null) 'message_id': messageId,
    if (clientId != null) 'client_id': clientId,
    if (phase != null) 'phase': phase,
    'is_milestone': isMilestone,
    if (elapsedMs != null) 'elapsed_ms': elapsedMs,
    if (sentMs != null) 'sent_ms': sentMs,
    if (textArtifact != null) 'text_artifact': textArtifact!.toMap(),
    'call_id': callId,
    'name': name,
    'arguments': _jsonSafeValue(arguments),
    if (result != null) 'result': result,
    'is_error': isError,
    'changes': [for (final c in changes) c.toJson()],
    'attachments': [for (final a in attachments) a.toJson()],
    if (modes.isNotEmpty) 'modes': modes,
    if (artifact != null) 'artifact': artifact!.toMap(),
    if (presentation != null) 'presentation': presentation!.toJson(),
    if (batchId != null) 'batch_id': batchId,
    'self_healed': selfHealed,
    if (liveTail != null) 'live_tail': liveTail,
    'ptc_steps': [for (final s in ptcSteps) s.toJson()],
  };
}

const Set<String> _internalArtifactTools = {
  'todo', 'tool_search', 'search', 'ptc', 'agent', 'read',
  'code_nav', 'memory', 'web_search', 'web_fetch', 'arxiv_search', 'verify', 'artifact',
};

bool isDeliverableArtifactRef(ArtifactRef art) =>
    art.mediaType != 'application/json' && art.mediaType != 'application/vnd.ziagent.tool-result+json';

bool isDeliverableToolArtifact(DisplayItem item) {
  final art = item.artifact;
  if (art == null || !isDeliverableArtifactRef(art)) return false;
  const internalTools = {..._internalArtifactTools, 'bash', 'desktop'};
  return !(internalTools.contains(item.name) && !art.mediaType.startsWith('image/'));
}

class QuestionOption {
  const QuestionOption({required this.label, this.description = ''});
  final String label, description;

  factory QuestionOption.fromMap(Map<Object?, Object?> m) =>
      QuestionOption(label: _str(m['label']), description: _str(m['description']));

  Map<String, Object?> toJson() => {'label': label, 'description': description};
}

class QuestionView {
  const QuestionView({
    required this.batchId,
    required this.agentId,
    required this.index,
    required this.total,
    required this.questionId,
    required this.questionText,
    this.header = '',
    this.options = const [],
    this.multiSelect = false,
  });

  final String batchId, agentId, questionId, questionText, header;
  final int index, total;
  final List<QuestionOption> options;
  final bool multiSelect;

  factory QuestionView.fromMap(Map<Object?, Object?> m) {
    final q = (m['question'] as Map?) ?? const {};
    return QuestionView(
      batchId: _str(m['batch_id']),
      agentId: _str(m['agent_id']),
      index: _asInt(m['index']),
      total: _asInt(m['total']),
      questionId: _str(q['id']),
      questionText: _str(q['question']),
      header: _str(q['header']),
      options: _mapList(q['options'], QuestionOption.fromMap),
      multiSelect: q['multi_select'] == true,
    );
  }

  Map<String, Object?> toJson() => {
    'batch_id': batchId,
    'agent_id': agentId,
    'index': index,
    'total': total,
    'question': {
      'id': questionId,
      'question': questionText,
      'header': header,
      'options': [for (final o in options) o.toJson()],
      'multi_select': multiSelect,
    },
  };
}

class PendingInputView {
  const PendingInputView({
    required this.id,
    this.requestId,
    required this.mode,
    required this.text,
    this.imageCount = 0,
    this.attachments = const [],
    this.modes = const [],
    this.createdMs = 0,
  });

  final String id, mode, text;
  final String? requestId;
  final int imageCount, createdMs;
  final List<DisplayAttachment> attachments;
  final List<String> modes;

  factory PendingInputView.fromMap(Map<Object?, Object?> m) => PendingInputView(
    id: _str(m['id']),
    requestId: _optStr(m['request_id']),
    mode: _nonEmpty(m['mode'], 'steer'),
    text: _str(m['text']),
    imageCount: _asInt(m['image_count']),
    attachments: _mapList(m['attachments'], DisplayAttachment.fromMap),
    modes: _strList(m['modes']),
    createdMs: _asInt(m['created_ms']),
  );

  Map<String, Object?> toJson() => {
    'id': id,
    if (requestId != null) 'request_id': requestId,
    'mode': mode,
    'text': text,
    'image_count': imageCount,
    if (attachments.isNotEmpty) 'attachments': [for (final a in attachments) a.toJson()],
    if (modes.isNotEmpty) 'modes': modes,
    'created_ms': createdMs,
  };
}

class JobView {
  const JobView({
    required this.jobId,
    required this.command,
    required this.cwd,
    required this.status,
    required this.elapsedSecs,
    this.exitCode,
    this.error,
    this.tail = '',
    this.waitingPrompt,
  });

  final String jobId, command, cwd, status, tail;
  final int elapsedSecs;
  final int? exitCode;
  final String? error, waitingPrompt;

  bool get isActive => status == 'running' || waitingPrompt != null;

  factory JobView.fromMap(Map<Object?, Object?> m) => JobView(
    jobId: _str(m['job_id'] ?? m['id']),
    command: _str(m['command']),
    cwd: _str(m['cwd']),
    status: _nonEmpty(m['status'], 'running'),
    elapsedSecs: m.containsKey('elapsed_secs') ? _asInt(m['elapsed_secs']) : (_asInt(m['elapsed_ms']) / 1000).round(),
    exitCode: _asNullableInt(m['exit_code']),
    error: _optStr(m['error']),
    tail: _str(m['tail']),
    waitingPrompt: _optStr(m['waiting_prompt']),
  );

  Map<String, Object?> toJson() => {
    'job_id': jobId,
    'command': command,
    'cwd': cwd,
    'status': status,
    'elapsed_secs': elapsedSecs,
    if (exitCode != null) 'exit_code': exitCode,
    if (error != null) 'error': error,
    'tail': tail,
    if (waitingPrompt != null) 'waiting_prompt': waitingPrompt,
  };
}

class CapabilityItem {
  const CapabilityItem({required this.name, required this.kind});
  final String name, kind;

  factory CapabilityItem.fromMap(Map<Object?, Object?> m) =>
      CapabilityItem(name: _str(m['name']), kind: _nonEmpty(m['kind'], 'native'));

  Map<String, Object?> toJson() => {'name': name, 'kind': kind};
}

class ProviderCatalogEntry {
  const ProviderCatalogEntry({
    required this.id,
    this.name = '',
    this.protocol = '',
    this.baseUrl = '',
    this.hasApiKey = false,
    this.apiKeySource = 'none',
    this.enabled = true,
  });
  final String id, name, protocol, baseUrl, apiKeySource;
  final bool hasApiKey;
  final bool enabled;

  String get displayName => name.trim().isNotEmpty ? name.trim() : id;

  factory ProviderCatalogEntry.fromMap(Map<Object?, Object?> m) => ProviderCatalogEntry(
        id: _str(m['id']),
        name: _str(m['name'] ?? m['id']),
        protocol: _str(m['protocol']),
        baseUrl: _str(m['base_url']),
        hasApiKey: m['has_api_key'] == true,
        apiKeySource: _nonEmpty(m['api_key_source'], 'none'),
        enabled: m['enabled'] != false,
      );

  Map<String, Object?> toJson() => {
    'id': id,
    'name': name,
    'protocol': protocol,
    'base_url': baseUrl,
    'has_api_key': hasApiKey,
    'api_key_source': apiKeySource,
    'enabled': enabled,
  };
}

class ModelCatalogEntry {
  const ModelCatalogEntry({
    required this.id,
    required this.name,
    this.displayName = '',
    this.requestId = '',
    this.provider = '',
    this.protocol = '',
    this.baseUrl = '',
    this.contextWindow,
    this.maxOutputTokens,
    this.supportsImage = true,
    this.supportsAudio = false,
    this.supportsVideo = false,
    this.supportsPdf = true,
    this.efforts = const [],
    this.pricing,
  });

  final String id, name, displayName, requestId, provider, protocol, baseUrl;
  final int? contextWindow, maxOutputTokens;
  final bool supportsImage, supportsAudio, supportsVideo, supportsPdf;
  final List<String> efforts;
  final ModelPricingRuleView? pricing;

  String get preferredLabel {
    if (displayName.trim().isNotEmpty) return displayName.trim();
    if (name.trim().isNotEmpty) return name.trim();
    if (requestId.trim().isNotEmpty) return requestId.trim();
    return ziShortModelId(id);
  }

  factory ModelCatalogEntry.fromMap(Map<Object?, Object?> m) {
    final reasoning = m['reasoning'];
    var efforts = _strList(m['efforts']);
    if (efforts.isEmpty && reasoning is Map) efforts = _strList(reasoning['levels']);
    final id = _str(m['id'] ?? m['reference'] ?? m['name']);
    final displayName = _str(m['display_name']);
    final requestId = _str(m['request_id'] ?? m['name'] ?? m['id']);
    final name = _str(m['name'] ?? (displayName.isNotEmpty ? displayName : requestId));
    final provider = _str(m['provider']);
    final pMap = m['pricing'] is Map ? (m['pricing'] as Map) : null;
    return ModelCatalogEntry(
      id: id,
      name: name,
      displayName: displayName,
      requestId: requestId,
      provider: provider,
      protocol: _str(m['protocol']),
      baseUrl: _str(m['base_url']),
      contextWindow: _asNullableInt(m['context_window']),
      maxOutputTokens: _asNullableInt(m['max_output_tokens']),
      supportsImage: m['image_input'] is bool ? m['image_input'] as bool : true,
      supportsAudio: m['audio_input'] == true,
      supportsVideo: m['video_input'] == true,
      supportsPdf: m['pdf_input'] is bool ? m['pdf_input'] as bool : true,
      efforts: efforts,
      pricing: pMap == null
          ? null
          : ModelPricingRuleView(
              pattern: ziShortModelId(id),
              provider: provider.isEmpty ? null : provider,
              currency: _nonEmpty(pMap['currency'], 'USD'),
              inputPerMillion: _asNullableDouble(pMap['input']) ?? 0.0,
              outputPerMillion: _asNullableDouble(pMap['output']) ?? 0.0,
              cacheReadPerMillion: _asNullableDouble(pMap['cache_read']),
              cacheWritePerMillion: _asNullableDouble(pMap['cache_write']),
            ),
    );
  }

  bool matchesModel(String? raw) {
    final target = (raw ?? '').trim();
    if (target.isEmpty) return false;
    final shortTarget = ziShortModelId(target);
    final shortId = ziShortModelId(id);
    return id == target ||
        name == target ||
        (displayName.isNotEmpty && displayName == target) ||
        (requestId.isNotEmpty && requestId == target) ||
        shortId == shortTarget ||
        (name.isNotEmpty && name == shortTarget) ||
        (displayName.isNotEmpty && displayName == shortTarget) ||
        (requestId.isNotEmpty && requestId == shortTarget);
  }

  Map<String, Object?> toJson() => {
    'id': id,
    'name': name,
    'display_name': displayName,
    'request_id': requestId,
    'provider': provider,
    'protocol': protocol,
    'base_url': baseUrl,
    if (contextWindow != null) 'context_window': contextWindow,
    if (maxOutputTokens != null) 'max_output_tokens': maxOutputTokens,
    'efforts': efforts,
    if (pricing != null)
      'pricing': {
        'currency': pricing!.currency,
        'input': pricing!.inputPerMillion,
        'output': pricing!.outputPerMillion,
        if (pricing!.cacheReadPerMillion != null) 'cache_read': pricing!.cacheReadPerMillion,
        if (pricing!.cacheWritePerMillion != null) 'cache_write': pricing!.cacheWritePerMillion,
      },
  };
}

class SubagentArtifactView {
  const SubagentArtifactView({required this.reference, this.source = ''});
  final ArtifactRef reference;
  final String source;

  static SubagentArtifactView? tryFromMap(Map<Object?, Object?> m) {
    final ref = ArtifactRef.fromMap(m['reference'] is Map ? (m['reference'] as Map) : m);
    return ref.id.isEmpty ? null : SubagentArtifactView(reference: ref, source: _str(m['source']));
  }
}

class SubagentHandoffView {
  const SubagentHandoffView({required this.turn, this.summary = '', this.modelCalls, this.tokens});
  final int turn;
  final String summary;
  final int? modelCalls, tokens;

  factory SubagentHandoffView.fromMap(Map<Object?, Object?> m) {
    final payload = m['payload'] is Map ? (m['payload'] as Map) : const <Object?, Object?>{};
    final usage = payload['usage'] is Map ? (payload['usage'] as Map) : const <Object?, Object?>{};
    return SubagentHandoffView(
      turn: _asInt(m['turn'] ?? payload['turn']),
      summary: _str(payload['summary']),
      modelCalls: _asNullableInt(usage['model_calls']),
      tokens: _asNullableInt(usage['tokens']),
    );
  }
}

class SubagentView {
  const SubagentView({
    required this.agentId,
    required this.name,
    required this.status,
    required this.busy,
    this.retired = false,
    this.handle,
    this.lifetime = '',
    this.profile = '',
    this.goal = '',
    this.acceptance = const [],
    this.contextRefs = const [],
    this.request = '',
    this.report = '',
    this.activeSince = 0,
    this.turns = 0,
    this.elapsedSecs = 0,
    this.tokens,
    this.cacheHitPercent,
    this.tokensPerSecond,
    this.contextTokens,
    this.sessionTokens,
    this.compaction,
    this.activeTools = const [],
    this.handoffs = const [],
    this.artifacts = const [],
    this.worktreeNote,
    this.items = const [],
    this.partialText = '',
    this.partialReasoningSummary = '',
    this.activeToolItems = const [],
    this.error,
  });

  final String agentId, name, status, lifetime, profile, goal, request, report, partialText, partialReasoningSummary;
  final bool busy, retired;
  final String? handle, worktreeNote, error;
  final List<String> acceptance, contextRefs, activeTools;
  final int activeSince, turns, elapsedSecs;
  final int? tokens;
  final double? cacheHitPercent, tokensPerSecond;
  final int? contextTokens, sessionTokens;
  final CompactionStateView? compaction;
  final List<SubagentHandoffView> handoffs;
  final List<SubagentArtifactView> artifacts;
  final List<DisplayItem> items, activeToolItems;

  String get dockSignature => '$status|$turns|$retired|$busy';

  String statusLabel({bool en = false}) {
    if (busy) return en ? 'Running' : '运行中';
    return switch (status) {
      'completed' || 'done' => en ? 'Done' : '已完成',
      'failed' || 'error' => en ? 'Failed' : '失败',
      'cancelled' || 'stopped' => en ? 'Cancelled' : '已取消',
      _ => retired ? (en ? 'Archived' : '已归档') : (en ? 'Idle' : '空闲'),
    };
  }

  static SubagentView? tryFromRaw(Map<Object?, Object?> m) {
    final task = m['task'] is Map ? (m['task'] as Map) : null;
    final resumeMeta = m['resume_meta'] is Map ? (m['resume_meta'] as Map) : null;
    final retired = m['retired'] == true;
    final topRole = _str(m['role']).trim().toLowerCase();
    final parent = _str(task?['parent'] ?? m['parent']).trim();
    if (topRole == 'root' || (!retired && task != null && parent.isEmpty && topRole.isEmpty)) return null;

    final id = _str(m['agent_id'] ?? m['id']);
    final rawHandle = _str(m['handle'] ?? task?['handle'] ?? resumeMeta?['handle']).trim();
    final handle = rawHandle.isEmpty ? null : (rawHandle.startsWith('@') ? rawHandle : '@$rawHandle');
    final botName = _str(task?['bot_name'] ?? resumeMeta?['bot_name'] ?? m['bot_name']).trim();
    final title = _str(task?['title'] ?? resumeMeta?['title'] ?? m['title']).trim();
    final profile = _str(task?['profile'] ?? resumeMeta?['profile'] ?? m['profile']).trim();
    final explicitName = _str(m['name']).trim();
    final shortId = id.length > 8 ? id.substring(0, 8) : id;
    final displayName = [botName, title, explicitName, profile, shortId].firstWhere((s) => s.isNotEmpty, orElse: () => 'agent');

    final contract = (task?['contract'] is Map ? task!['contract'] : resumeMeta?['contract']) as Map?;
    final reqText = _str(task?['request']).trim();
    final reportText = _str(task?['report']).trim();
    final goal = [
      _str(contract?['goal']).trim(),
      _str(m['summary']).trim(),
      if (m['task'] is String) (m['task'] as String).trim(),
      reqText,
    ].firstWhere((s) => s.isNotEmpty, orElse: () => '');

    final handoffs = <SubagentHandoffView>[
      if (task?['handoffs'] is Map)
        for (final rawH in (task!['handoffs'] as Map).values)
          if (rawH is Map) SubagentHandoffView.fromMap(rawH),
    ]..sort((a, b) => a.turn.compareTo(b.turn));

    final seenArt = <String>{};
    final arts = <SubagentArtifactView>[];
    for (final list in [m['artifacts'], task?['artifacts']]) {
      if (list is! List) continue;
      for (final raw in list) {
        if (raw is Map) {
          final parsed = SubagentArtifactView.tryFromMap(raw);
          if (parsed != null && seenArt.add(parsed.reference.id)) arts.add(parsed);
        }
      }
    }

    final busy = !retired && m['busy'] == true;
    final rawStatus = _str(task?['status'] ?? m['status']).trim().toLowerCase();
    final status = rawStatus.isNotEmpty ? rawStatus : (busy ? 'running' : (retired ? 'completed' : 'idle'));
    final err = (task?['bot_checkpoint_error'] ?? m['error'])?.toString().trim();

    return SubagentView(
      agentId: id,
      name: displayName,
      status: status,
      busy: !retired && (busy || status == 'running'),
      retired: retired,
      handle: handle,
      lifetime: _str(task?['lifetime'] ?? m['lifetime']).trim(),
      profile: profile,
      goal: goal,
      acceptance: _strList(contract?['acceptance']),
      contextRefs: _strList(contract?['context_refs']),
      request: reqText,
      report: reportText,
      activeSince: _asInt(task?['active_since'] ?? m['active_since']),
      turns: _asInt(m['turns'] ?? task?['model_calls']),
      elapsedSecs: _asInt(m['elapsed_secs']),
      tokens: _asNullableInt(m['tokens'] ?? task?['tokens']),
      cacheHitPercent: (m['cache_hit_percent'] as num?)?.toDouble(),
      tokensPerSecond: (m['tokens_per_second'] as num?)?.toDouble(),
      contextTokens: _asNullableInt(m['context_tokens']),
      sessionTokens: _asNullableInt(m['session_tokens']),
      compaction: m['compaction'] is Map ? CompactionStateView.fromMap(m['compaction'] as Map) : null,
      activeTools: _strList(m['active_tools']),
      handoffs: handoffs,
      artifacts: arts,
      worktreeNote: _optStr(m['worktree_note']),
      items: _mapList(m['items'], DisplayItem.fromMap),
      partialText: _str(m['partial_text']),
      partialReasoningSummary: _str(m['partial_reasoning_summary']),
      activeToolItems: _mapList(m['active_tool_items'], DisplayItem.fromMap),
      error: (err != null && err.isNotEmpty) ? err : null,
    );
  }
}

List<({String agentId, String label})> extractAgentTargetsFromToolItem(
  DisplayItem item, {
  List<SubagentView> knownSubagents = const [],
}) {
  if (item.name != 'agent') return const [];
  final out = <({String agentId, String label})>[];
  final seen = <String>{};

  void addHit(String rawId, [String? rawLabel]) {
    var id = rawId.trim();
    if (id.isEmpty) return;
    SubagentView? match;
    for (final s in knownSubagents) {
      if (s.agentId == id ||
          (s.handle != null && (s.handle == id || s.handle == '@$id' || '@${s.handle}' == id))) {
        match = s;
        break;
      }
    }
    if (match != null) id = match.agentId;
    if (!seen.add(id)) return;
    final fallback = id.length > 10 ? id.substring(0, 10) : id;
    final label = (rawLabel ?? '').trim().isNotEmpty
        ? rawLabel!.trim()
        : (match?.name ?? fallback);
    out.add((agentId: id, label: label));
  }

  final res = item.result?.trim();
  if (res != null && res.startsWith('{')) {
    try {
      final decoded = jsonDecode(res);
      void addFromObj(Map obj) {
        final aid = obj['agent_id']?.toString() ?? '';
        if (aid.isNotEmpty) {
          final taskMap = obj['task'] is Map ? (obj['task'] as Map) : null;
          addHit(aid, taskMap?['title']?.toString());
        }
      }
      if (decoded is Map) {
        addFromObj(decoded);
        for (final key in const ['spawned', 'agents']) {
          final list = decoded[key];
          if (list is List) {
            for (final el in list) {
              if (el is Map) addFromObj(el);
            }
          }
        }
      }
    } catch (_) {}
  }

  final argId = item.arguments['agent_id']?.toString() ?? '';
  if (argId.isNotEmpty) {
    addHit(argId);
  }
  final argIds = item.arguments['agent_ids'];
  if (argIds is List) {
    for (final raw in argIds) {
      final s = raw?.toString() ?? '';
      if (s.isNotEmpty) addHit(s);
    }
  }
  if (out.isEmpty && (item.arguments['action']?.toString() ?? '') == 'spawn') {
    final title = item.arguments['title']?.toString().trim() ?? '';
    final handle = item.arguments['handle']?.toString().trim() ?? '';
    for (final s in knownSubagents) {
      if ((title.isNotEmpty && s.name == title) ||
          (handle.isNotEmpty && (s.handle == handle || s.handle == '@$handle'))) {
        addHit(s.agentId, s.name);
      }
    }
  }
  return out;
}

class PreviewDirectiveView {
  const PreviewDirectiveView({
    required this.seq,
    required this.kind,
    required this.title,
    this.action,
    this.tabId,
    this.path,
    this.url,
    this.content,
    this.language,
    this.jobId,
    this.cwd,
    this.target,
    this.openKind,
    this.targetId,
  });
  final int seq;
  final String kind, title;
  final String? action, tabId, path, url, content, language, jobId, cwd, target, openKind, targetId;

  factory PreviewDirectiveView.fromMap(Map<Object?, Object?> m) => PreviewDirectiveView(
        seq: _asInt(m['seq']),
        action: _optStr(m['action']),
        kind: _nonEmpty(m['kind'], 'code'),
        title: _str(m['title']),
        tabId: _optStr(m['tab_id']),
        path: _optStr(m['path']),
        url: _optStr(m['url']),
        content: _optStr(m['content']),
        language: _optStr(m['language']),
        jobId: _optStr(m['job_id']),
        cwd: _optStr(m['cwd']),
        target: _optStr(m['target']),
        openKind: _optStr(m['open_kind']),
        targetId: _optStr(m['target_id']),
      );

  Map<String, Object?> toJson() => {
    'seq': seq,
    if (action != null) 'action': action,
    'kind': kind,
    'title': title,
    if (tabId != null) 'tab_id': tabId,
    if (path != null) 'path': path,
    if (url != null) 'url': url,
    if (content != null) 'content': content,
    if (language != null) 'language': language,
    if (jobId != null) 'job_id': jobId,
    if (cwd != null) 'cwd': cwd,
    if (target != null) 'target': target,
    if (openKind != null) 'open_kind': openKind,
    if (targetId != null) 'target_id': targetId,
  };
}

class ContextBreakdownView {
  const ContextBreakdownView({this.system = 0, this.memory = 0, this.tools = 0, this.skills = 0, this.conversation = 0, this.total = 0});
  final int system, memory, tools, skills, conversation, total;

  factory ContextBreakdownView.fromMap(Map<Object?, Object?> m) => ContextBreakdownView(
        system: _asInt(m['system']), memory: _asInt(m['memory']), tools: _asInt(m['tools']),
        skills: _asInt(m['skills']), conversation: _asInt(m['conversation']), total: _asInt(m['total']),
      );

  Map<String, Object?> toJson() => {
    'system': system,
    'memory': memory,
    'tools': tools,
    'skills': skills,
    'conversation': conversation,
    'total': total,
  };
}

class CompactionStateView {
  const CompactionStateView({this.status = '', this.clearedOutputs = 0, this.summaries = 0, this.error, this.lastFreedTokens});
  final String status;
  final int clearedOutputs, summaries;
  final String? error;
  final int? lastFreedTokens;

  factory CompactionStateView.fromMap(Map<Object?, Object?> m) => CompactionStateView(
        status: _str(m['status']),
        clearedOutputs: _asInt(m['cleared_outputs']),
        summaries: _asInt(m['summaries']),
        error: _optStr(m['error']),
        lastFreedTokens: _asNullableInt(m['last_freed_tokens']),
      );

  Map<String, Object?> toJson() => {
    'status': status,
    'cleared_outputs': clearedOutputs,
    'summaries': summaries,
    if (error != null) 'error': error,
    if (lastFreedTokens != null) 'last_freed_tokens': lastFreedTokens,
  };
}

class SessionStateView {
  const SessionStateView({
    required this.sessionId,
    this.sessionTitle = '',
    this.model = '',
    this.modelReference,
    this.contextLimit, this.contextLimitOverride,
    this.autoCompact = true,
    this.compactionSummaryPercent = 95, this.compactionKeepPercent = 8,
    this.modelCatalog = const [], this.configuredProviders = const [],
    this.effort, this.tokensPerSecond, this.cacheHitPercent, this.contextTokens,
    this.contextBreakdown, this.compaction,
    this.taskTokens, this.taskElapsedSecs = 0, this.sessionTokens = 0,
    this.modes = const [], this.explorePhase,
    this.todo, this.goal, this.shellEnv,
    this.items = const [], this.runItemStart = 0, this.runStartedMs,
    this.itemsOffset = 0, this.totalItems = 0, this.serverItemsOffset = 0,
    this.partialText = '', this.partialReasoningSummary = '',
    this.activeTools = const [], this.planningTools = const [],
    this.busy = false,
    this.jobs = const [], this.agents = const [], this.capabilities = const [],
    this.pendingQuestion, this.pendingInputs = const [], this.previewDirective,
    this.previewDirectives = const [],
    this.activity, this.outputStyle = 'milestone', this.contentStyle = 'product', this.pinnedConstraints = const [],
    this.quality = const SessionQualityView(), this.outcome, this.error,
    this.eventRevision = 0, this.lastRequestMs = 0,
  });

  final String sessionId, sessionTitle, model, partialText, partialReasoningSummary, outputStyle, contentStyle;
  final int? contextLimit, contextLimitOverride, contextTokens, taskTokens, runStartedMs;
  final bool autoCompact, busy;
  final int compactionSummaryPercent, compactionKeepPercent, taskElapsedSecs, sessionTokens, runItemStart, itemsOffset, totalItems, serverItemsOffset, eventRevision, lastRequestMs;
  final List<ModelCatalogEntry> modelCatalog;
  final List<ProviderCatalogEntry> configuredProviders;
  final String? effort, modelReference, explorePhase, outcome, error;
  final double? tokensPerSecond, cacheHitPercent;
  final ContextBreakdownView? contextBreakdown;
  final CompactionStateView? compaction;
  final List<String> modes, pinnedConstraints;
  final TodoList? todo;
  final GoalView? goal;
  final ShellEnvView? shellEnv;
  final List<DisplayItem> items, activeTools, planningTools;
  final List<JobView> jobs;
  final List<Map<Object?, Object?>> agents;
  final List<CapabilityItem> capabilities;
  final QuestionView? pendingQuestion;
  final List<PendingInputView> pendingInputs;
  final PreviewDirectiveView? previewDirective;
  final List<PreviewDirectiveView> previewDirectives;
  final RunActivityView? activity;
  final SessionQualityView quality;

  static final Expando<List<JobView>> _activeJobsCache = Expando<List<JobView>>('zi_active_jobs');
  static final Expando<List<SubagentView>> _subagentsCache = Expando<List<SubagentView>>('zi_subagents');

  List<JobView> get activeJobs {
    if (jobs.isEmpty) return const <JobView>[];
    try {
      final cached = _activeJobsCache[jobs];
      if (cached != null) return cached;
      final built = List<JobView>.unmodifiable([for (final j in jobs) if (j.isActive) j]);
      _activeJobsCache[jobs] = built;
      return built;
    } on ArgumentError {
      return List<JobView>.unmodifiable([for (final j in jobs) if (j.isActive) j]);
    }
  }

  List<SubagentView> get subagents {
    if (agents.isEmpty) return const <SubagentView>[];
    try {
      final cached = _subagentsCache[agents];
      if (cached != null) return cached;
      final built = List<SubagentView>.unmodifiable([for (final raw in agents) ?SubagentView.tryFromRaw(raw)]);
      _subagentsCache[agents] = built;
      return built;
    } on ArgumentError {
      return List<SubagentView>.unmodifiable([for (final raw in agents) ?SubagentView.tryFromRaw(raw)]);
    }
  }

  Set<String> referencedAgentIdsInCurrentRun() {
    final subs = subagents, start = runItemStart.clamp(0, items.length);
    return {
      for (final it in [...items.skip(start).where((it) => it.kind == 'tool'), ...activeTools, ...planningTools])
        if (it.name == 'agent')
          for (final hit in extractAgentTargetsFromToolItem(it, knownSubagents: subs)) hit.agentId,
    };
  }

  List<SubagentView> dockSubagents({Map<String, String> settledSignatures = const {}}) {
    final subs = subagents;
    if (subs.isEmpty) return const [];
    return [for (final a in subs) if (a.busy) a];
  }

  factory SessionStateView.fromFullView(Map<Object?, Object?> wrapper) {
    final s = (wrapper['session'] as Map?) ?? wrapper;
    final rev = _asInt(s['event_revision'] ?? wrapper['event_revision']);
    return SessionStateView(
      sessionId: _str(s['session_id']),
      items: _mapList(s['items'], DisplayItem.fromMap),
      error: _optStr(wrapper['error']),
      eventRevision: rev,
    )._applyMap(s, isSnapshot: true);
  }

  bool get hasEarlierHistory => itemsOffset > 0;

  SessionStateView prependHistoryPage({
    required int pageOffset,
    required int totalCount,
    required List<DisplayItem> pageItems,
  }) {
    final take = itemsOffset - pageOffset;
    // 过期页、空页或断页绝不能越过未下载的条目。
    if (pageOffset < 0 || take <= 0 || take > pageItems.length) return this;
    final prefix = pageItems.sublist(0, take);
    final merged = <DisplayItem>[...prefix, ...items];
    return SessionStateView(
      sessionId: sessionId,
      sessionTitle: sessionTitle,
      model: model,
      modelReference: modelReference,
      contextLimit: contextLimit,
      contextLimitOverride: contextLimitOverride,
      autoCompact: autoCompact,
      compactionSummaryPercent: compactionSummaryPercent,
      compactionKeepPercent: compactionKeepPercent,
      modelCatalog: modelCatalog,
      configuredProviders: configuredProviders,
      effort: effort,
      tokensPerSecond: tokensPerSecond,
      cacheHitPercent: cacheHitPercent,
      contextTokens: contextTokens,
      contextBreakdown: contextBreakdown,
      compaction: compaction,
      taskTokens: taskTokens,
      taskElapsedSecs: taskElapsedSecs,
      sessionTokens: sessionTokens,
      modes: modes,
      explorePhase: explorePhase,
      todo: todo,
      goal: goal,
      shellEnv: shellEnv,
      items: merged,
      itemsOffset: pageOffset,
      totalItems: totalCount > totalItems ? totalCount : totalItems,
      serverItemsOffset: serverItemsOffset,
      runItemStart: runItemStart + prefix.length,
      runStartedMs: runStartedMs,
      partialText: partialText,
      partialReasoningSummary: partialReasoningSummary,
      activeTools: activeTools,
      planningTools: planningTools,
      busy: busy,
      jobs: jobs,
      agents: agents,
      capabilities: capabilities,
      pendingQuestion: pendingQuestion,
      pendingInputs: pendingInputs,
      previewDirective: previewDirective,
      previewDirectives: previewDirectives,
      activity: activity,
      outputStyle: outputStyle, contentStyle: contentStyle,
      pinnedConstraints: pinnedConstraints,
      quality: quality,
      outcome: outcome,
      error: error,
      eventRevision: eventRevision,
      lastRequestMs: lastRequestMs,
    );
  }

  SessionStateView trimItemsToTail(int maxKeep, {bool preserveActiveRun = true}) {
    if (maxKeep <= 0 || items.length <= maxKeep) return this;
    var cut = items.length - maxKeep;
    if (preserveActiveRun && busy) {
      final safeStart = runItemStart.clamp(0, items.length);
      if (cut > safeStart) cut = safeStart;
    }
    if (cut <= 0) return this;
    final trimmed = List<DisplayItem>.unmodifiable(items.sublist(cut));
    final nextRunStart = (runItemStart - cut).clamp(0, trimmed.length);
    return SessionStateView(
      sessionId: sessionId,
      sessionTitle: sessionTitle,
      model: model,
      modelReference: modelReference,
      contextLimit: contextLimit,
      contextLimitOverride: contextLimitOverride,
      autoCompact: autoCompact,
      compactionSummaryPercent: compactionSummaryPercent,
      compactionKeepPercent: compactionKeepPercent,
      modelCatalog: modelCatalog,
      configuredProviders: configuredProviders,
      effort: effort,
      tokensPerSecond: tokensPerSecond,
      cacheHitPercent: cacheHitPercent,
      contextTokens: contextTokens,
      contextBreakdown: contextBreakdown,
      compaction: compaction,
      taskTokens: taskTokens,
      taskElapsedSecs: taskElapsedSecs,
      sessionTokens: sessionTokens,
      modes: modes,
      explorePhase: explorePhase,
      todo: todo,
      goal: goal,
      shellEnv: shellEnv,
      items: trimmed,
      itemsOffset: itemsOffset + cut,
      totalItems: totalItems,
      serverItemsOffset: serverItemsOffset,
      runItemStart: nextRunStart,
      runStartedMs: runStartedMs,
      partialText: partialText,
      partialReasoningSummary: partialReasoningSummary,
      activeTools: activeTools,
      planningTools: planningTools,
      busy: busy,
      jobs: jobs,
      agents: agents,
      capabilities: capabilities,
      pendingQuestion: pendingQuestion,
      pendingInputs: pendingInputs,
      previewDirective: previewDirective,
      previewDirectives: previewDirectives,
      activity: activity,
      outputStyle: outputStyle, contentStyle: contentStyle,
      pinnedConstraints: pinnedConstraints,
      quality: quality,
      outcome: outcome,
      error: error,
      eventRevision: eventRevision,
      lastRequestMs: lastRequestMs,
    );
  }

  /// 多会话复用全局 `defaultModelCatalog` / `defaultProviders` 不可变引用，避免 6 分屏持有 6 份重复模型目录对象图。
  SessionStateView sharingCatalogFrom({
    List<ModelCatalogEntry> defaultCatalog = const [],
    List<ProviderCatalogEntry> defaultProviders = const [],
  }) {
    final sameCatalog = defaultCatalog.isNotEmpty &&
        !identical(modelCatalog, defaultCatalog) &&
        modelCatalog.length == defaultCatalog.length &&
        modelCatalog.first.id == defaultCatalog.first.id &&
        modelCatalog.last.id == defaultCatalog.last.id;
    final sameProviders = defaultProviders.isNotEmpty &&
        !identical(configuredProviders, defaultProviders) &&
        configuredProviders.length == defaultProviders.length &&
        configuredProviders.first.id == defaultProviders.first.id &&
        configuredProviders.last.id == defaultProviders.last.id;
    if (!sameCatalog && !sameProviders) return this;
    return SessionStateView(
      sessionId: sessionId,
      sessionTitle: sessionTitle,
      model: model,
      modelReference: modelReference,
      contextLimit: contextLimit,
      contextLimitOverride: contextLimitOverride,
      autoCompact: autoCompact,
      compactionSummaryPercent: compactionSummaryPercent,
      compactionKeepPercent: compactionKeepPercent,
      modelCatalog: sameCatalog ? defaultCatalog : modelCatalog,
      configuredProviders: sameProviders ? defaultProviders : configuredProviders,
      effort: effort,
      tokensPerSecond: tokensPerSecond,
      cacheHitPercent: cacheHitPercent,
      contextTokens: contextTokens,
      contextBreakdown: contextBreakdown,
      compaction: compaction,
      taskTokens: taskTokens,
      taskElapsedSecs: taskElapsedSecs,
      sessionTokens: sessionTokens,
      modes: modes,
      explorePhase: explorePhase,
      todo: todo,
      goal: goal,
      shellEnv: shellEnv,
      items: items,
      itemsOffset: itemsOffset,
      totalItems: totalItems,
      serverItemsOffset: serverItemsOffset,
      runItemStart: runItemStart,
      runStartedMs: runStartedMs,
      partialText: partialText,
      partialReasoningSummary: partialReasoningSummary,
      activeTools: activeTools,
      planningTools: planningTools,
      busy: busy,
      jobs: jobs,
      agents: agents,
      capabilities: capabilities,
      pendingQuestion: pendingQuestion,
      pendingInputs: pendingInputs,
      previewDirective: previewDirective,
      previewDirectives: previewDirectives,
      activity: activity,
      outputStyle: outputStyle, contentStyle: contentStyle,
      pinnedConstraints: pinnedConstraints,
      quality: quality,
      outcome: outcome,
      error: error,
      eventRevision: eventRevision,
      lastRequestMs: lastRequestMs,
    );
  }

  SessionStateView applyDelta(Map<Object?, Object?> d) => _applyMap(d);

  SessionStateView _applyMap(Map<Object?, Object?> d, {bool isSnapshot = false}) {
    List<DisplayItem> nextItems;
    final nextServerOffset = isSnapshot
        ? _asInt(d['items_offset'])
        : (d.containsKey('items_offset') ? _asInt(d['items_offset']) : serverItemsOffset);
    var nextItemsOffset = isSnapshot ? nextServerOffset : itemsOffset;
    // 允许有符号偏移：当客户端主动滑窗裁剪本地旧条目（itemsOffset > nextServerOffset）时，
    // 早于本地窗口的 updated_items 会自然落入 idx < 0 并安全忽略，绝不误覆盖窗口首条。
    final shift = isSnapshot ? 0 : (nextServerOffset - itemsOffset);
    var nextRunItemStart = isSnapshot
        ? _asInt(d['run_item_start'])
        : (d.containsKey('run_item_start') ? (_asInt(d['run_item_start']) + shift).clamp(0, 1 << 24) : runItemStart);
    final nextRunStartedMs = d.containsKey('run') ? (d['run'] is Map ? _asNullableInt((d['run'] as Map)['started_ms']) : null) : runStartedMs;

    if (isSnapshot) {
      nextItems = items;
    } else {
      final hasLast = d['updated_last_item'] is Map && items.isNotEmpty;
      final rawPatched = d['updated_items'] is List ? (d['updated_items'] as List) : const [];
      final appended = d['appended_items'] is List ? _mapList(d['appended_items'], DisplayItem.fromMap) : const <DisplayItem>[];
      if (!hasLast && rawPatched.isEmpty && appended.isEmpty) {
        nextItems = items;
      } else {
        nextItems = List<DisplayItem>.of(items);
        for (final entry in rawPatched) {
          if (entry is List && entry.length == 2 && entry[1] is Map) {
            final idx = _asInt(entry[0]) + shift;
            if (idx >= 0 && idx < nextItems.length) nextItems[idx] = DisplayItem.fromMap(entry[1] as Map);
          }
        }
        if (hasLast) nextItems[nextItems.length - 1] = DisplayItem.fromMap(d['updated_last_item'] as Map);
        if (appended.isNotEmpty) nextItems.addAll(appended);
      }
      if (!d.containsKey('run_item_start')) {
        final userAppendedIdx = appended.indexWhere((it) => it.kind == 'user');
        if (userAppendedIdx >= 0) {
          nextRunItemStart = items.length + userAppendedIdx;
        } else if (nextRunStartedMs != null && nextRunStartedMs != runStartedMs) {
          nextRunItemStart = items.length;
        }
      }
    }

    T pick<T>(String k, T cur, T Function(Object?) parse) => d.containsKey(k) ? parse(d[k]) : cur;
    int pickInt(String k, int cur) => d.containsKey(k) ? (_asNullableInt(d[k]) ?? cur) : cur;
    final nextTotalItems = d.containsKey('total_items')
        ? (_asNullableInt(d['total_items']) ?? (nextItemsOffset + nextItems.length))
        : (isSnapshot
            ? ((_asNullableInt(d['total_items']) ?? 0) > 0 ? _asInt(d['total_items']) : (nextItemsOffset + nextItems.length))
            : (nextItemsOffset + nextItems.length));
    final nextPartialText = d.containsKey('partial_text_append') ? '$partialText${_str(d['partial_text_append'])}' : pick('partial_text', partialText, _str);
    final nextPartialReasoning = d.containsKey('partial_reasoning_append') ? '$partialReasoningSummary${_str(d['partial_reasoning_append'])}' : pick('partial_reasoning_summary', partialReasoningSummary, _str);
    // 本地镜像滑窗：条目过多时裁剪最旧条目保留尾窗，偏移同步递增；
    // 向上翻页经 LoadHistoryBefore 按 itemsOffset 回补，功能与显示不变。
    // 手动回补的前缀归阅读窗口管理，流式心跳不能把正在阅读的历史裁回尾窗。
    if (nextItems.length > 700 && (isSnapshot || itemsOffset >= serverItemsOffset)) {
      final drop = nextItems.length - 400;
      nextItems = nextItems.sublist(drop);
      nextItemsOffset += drop;
      nextRunItemStart = nextRunItemStart < drop ? 0 : nextRunItemStart - drop;
    }

    return SessionStateView(
      sessionId: sessionId,
      sessionTitle: pick('session_title', sessionTitle, _str),
      model: pick('model', model, _str),
      modelReference: pick('model_reference', modelReference, _optStr),
      contextLimit: pick('context_limit', contextLimit, _asNullableInt),
      contextLimitOverride: pick('context_limit_override', contextLimitOverride, _asNullableInt),
      autoCompact: true,
      compactionSummaryPercent: pickInt('compaction_summary_percent', compactionSummaryPercent).clamp(60, 100),
      compactionKeepPercent: pickInt('compaction_keep_percent', compactionKeepPercent).clamp(1, 40),
      modelCatalog: pick('model_catalog', modelCatalog, (v) => _mapList(v, ModelCatalogEntry.fromMap)),
      configuredProviders: pick('configured_providers', configuredProviders, (v) => _mapList(v, ProviderCatalogEntry.fromMap)),
      effort: pick('effort', effort, _optStr),
      tokensPerSecond: pick('tokens_per_second', tokensPerSecond, _asNullableDouble),
      cacheHitPercent: pick('cache_hit_percent', cacheHitPercent, _asNullableDouble),
      contextTokens: pick('context_tokens', contextTokens, _asNullableInt),
      contextBreakdown: pick('context_breakdown', contextBreakdown, (v) => _optMap(v, ContextBreakdownView.fromMap)),
      compaction: pick('compaction', compaction, (v) => _optMap(v, CompactionStateView.fromMap)),
      taskTokens: pick('task_tokens', taskTokens, _asNullableInt),
      taskElapsedSecs: pick('task_elapsed_secs', taskElapsedSecs, _asInt),
      sessionTokens: pickInt('session_tokens', sessionTokens),
      modes: pick('modes', modes, _strList),
      explorePhase: pick('explore_phase', explorePhase, _optStr),
      todo: pick('todo', todo, (v) => _optMap(v, TodoList.fromMap)),
      goal: pick('goal', goal, (v) => _optMap(v, GoalView.fromMap)),
      shellEnv: pick('shell_env', shellEnv, (v) => _optMap(v, ShellEnvView.fromMap)),
      items: nextItems,
      itemsOffset: nextItemsOffset,
      totalItems: nextTotalItems,
      serverItemsOffset: nextServerOffset,
      runItemStart: nextRunItemStart,
      runStartedMs: nextRunStartedMs,
      partialText: nextPartialText,
      partialReasoningSummary: nextPartialReasoning,
      activeTools: pick('active_tools', activeTools, (v) => _mapList(v, DisplayItem.fromMap)),
      planningTools: pick('planning_tools', planningTools, (v) => _mapList(v, DisplayItem.fromMap)),
      busy: pick('busy', busy, (v) => v == true),
      jobs: pick('jobs', jobs, (v) => _mapList(v, JobView.fromMap)),
      agents: pick('agents', agents, _rawMapList),
      capabilities: pick('capabilities', capabilities, (v) => _mapList(v, CapabilityItem.fromMap)),
      pendingQuestion: pick('pending_question', pendingQuestion, (v) => _optMap(v, QuestionView.fromMap)),
      pendingInputs: pick('pending_inputs', pendingInputs, (v) => _mapList(v, PendingInputView.fromMap)),
      previewDirective: pick('preview_directive', previewDirective, (v) => _optMap(v, PreviewDirectiveView.fromMap)),
      previewDirectives: pick('preview_directives', previewDirectives, (v) => _mapList(v, PreviewDirectiveView.fromMap)),
      activity: pick('activity', activity, (v) => _optMap(v, RunActivityView.fromMap)),
      outputStyle: pick('output_style', outputStyle, (v) => _nonEmpty(v, 'milestone')),
      contentStyle: pick('content_style', contentStyle, (v) => _nonEmpty(v, 'product')),
      pinnedConstraints: pick('pinned_constraints', pinnedConstraints, _strList),
      quality: pick('quality', quality, (v) => v is Map ? SessionQualityView.fromMap(v) : const SessionQualityView()),
      outcome: pick('outcome', outcome, _optStr),
      error: isSnapshot ? error : pick('error', error, _optStr),
      eventRevision: pickInt('event_revision', eventRevision),
      lastRequestMs: pickInt('last_request_ms', lastRequestMs),
    );
  }

  Map<String, Object?> toJson() => {
    'session_id': sessionId,
    'session_title': sessionTitle,
    'model': model,
    if (modelReference != null) 'model_reference': modelReference,
    if (contextLimit != null) 'context_limit': contextLimit,
    if (contextLimitOverride != null) 'context_limit_override': contextLimitOverride,
    'auto_compact': autoCompact,
    'compaction_summary_percent': compactionSummaryPercent,
    'compaction_keep_percent': compactionKeepPercent,
    'model_catalog': [for (final m in modelCatalog) m.toJson()],
    'configured_providers': [for (final p in configuredProviders) p.toJson()],
    if (effort != null) 'effort': effort,
    if (tokensPerSecond != null) 'tokens_per_second': tokensPerSecond,
    if (cacheHitPercent != null) 'cache_hit_percent': cacheHitPercent,
    if (contextTokens != null) 'context_tokens': contextTokens,
    if (contextBreakdown != null) 'context_breakdown': contextBreakdown!.toJson(),
    if (compaction != null) 'compaction': compaction!.toJson(),
    if (taskTokens != null) 'task_tokens': taskTokens,
    'task_elapsed_secs': taskElapsedSecs,
    'session_tokens': sessionTokens,
    'modes': modes,
    if (explorePhase != null) 'explore_phase': explorePhase,
    if (todo != null) 'todo': todo!.toJson(),
    if (goal != null) 'goal': goal!.toJson(),
    if (shellEnv != null) 'shell_env': shellEnv!.toJson(),
    'items': [for (final it in items) it.toJson()],
    if (itemsOffset > 0) 'items_offset': itemsOffset,
    if (totalItems > 0) 'total_items': totalItems,
    'run_item_start': runItemStart,
    if (runStartedMs != null) 'run': {'started_ms': runStartedMs},
    'partial_text': partialText,
    'partial_reasoning_summary': partialReasoningSummary,
    'active_tools': [for (final it in activeTools) it.toJson()],
    'planning_tools': [for (final it in planningTools) it.toJson()],
    'busy': busy,
    'jobs': [for (final j in jobs) j.toJson()],
    'agents': _jsonSafeValue(agents),
    'capabilities': [for (final c in capabilities) c.toJson()],
    if (pendingQuestion != null) 'pending_question': pendingQuestion!.toJson(),
    'pending_inputs': [for (final i in pendingInputs) i.toJson()],
    if (previewDirective != null) 'preview_directive': previewDirective!.toJson(),
    if (previewDirectives.isNotEmpty) 'preview_directives': [for (final d in previewDirectives) d.toJson()],
    if (activity != null) 'activity': activity!.toJson(),
    'output_style': outputStyle,
    'content_style': contentStyle,
    'pinned_constraints': pinnedConstraints,
    'quality': quality.toJson(),
    if (outcome != null) 'outcome': outcome,
    if (error != null) 'error': error,
    'event_revision': eventRevision,
    if (lastRequestMs > 0) 'last_request_ms': lastRequestMs,
  };
}

class SessionSummary {
  const SessionSummary({required this.sessionId, required this.name, required this.title, required this.workspace, required this.model, this.effort, this.sessionDir = '', this.busy = false});
  final String sessionId, name, title, workspace, model, sessionDir;
  final String? effort;
  final bool busy;

  factory SessionSummary.fromMap(Map<Object?, Object?> m) => SessionSummary(
        sessionId: _nonEmpty(m['session_id'] ?? m['unique_key'], ''),
        name: _str(m['name']),
        title: _str(m['title']),
        workspace: cleanDisplayPath(_str(m['workspace'])),
        model: _str(m['model']),
        effort: _optStr(m['effort']),
        sessionDir: cleanDisplayPath(_str(m['session_dir'])),
        busy: m['busy'] == true,
      );

  Map<String, Object?> toJson() => {
    'session_id': sessionId,
    'name': name,
    'title': title,
    'workspace': workspace,
    'model': model,
    if (effort != null) 'effort': effort,
    if (sessionDir.isNotEmpty) 'session_dir': sessionDir,
    if (busy) 'busy': true,
  };
}

class SavedSessionEntry {
  const SavedSessionEntry({
    required this.name,
    this.title = '',
    this.updatedMs = 0,
    this.isOpen = false,
    this.sessionId,
    this.workspace = '',
    this.sessionDir = '',
    this.source = '',
    this.summary = '',
  });
  final String name, title, workspace, sessionDir, source, summary;
  final int updatedMs;
  final bool isOpen;
  final String? sessionId;
  String get displayTitle => title.trim().isNotEmpty ? title.trim() : name;
  String get uniqueKey => sessionDir.isNotEmpty ? sessionDir : (workspace.isNotEmpty ? '$workspace::$name' : name);

  factory SavedSessionEntry.fromMap(Map<Object?, Object?> m) => SavedSessionEntry(
        name: _str(m['name']),
        title: _str(m['title']),
        updatedMs: _asInt(m['updated_ms']),
        isOpen: m['is_open'] == true,
        sessionId: _optStr(m['session_id']),
        workspace: cleanDisplayPath(_str(m['workspace'])),
        sessionDir: cleanDisplayPath(_str(m['session_dir'])),
        source: _str(m['source']),
        summary: _str(m['summary']),
      );

  Map<String, Object?> toJson() => {
    'name': name,
    'title': title,
    'updated_ms': updatedMs,
    'is_open': isOpen,
    if (sessionId != null) 'session_id': sessionId,
    'workspace': workspace,
    'session_dir': sessionDir,
    if (source.isNotEmpty) 'source': source,
    if (summary.isNotEmpty) 'summary': summary,
  };
}

class SessionCatalog {
  const SessionCatalog({required this.workspace, required this.open, this.saved = const [], this.openUpdatedMs = const {}});
  final String workspace;
  final List<SessionSummary> open;
  final List<SavedSessionEntry> saved;
  final Map<String, int> openUpdatedMs;

  SessionCatalog copyWith({
    String? workspace,
    List<SessionSummary>? open,
    List<SavedSessionEntry>? saved,
    Map<String, int>? openUpdatedMs,
  }) =>
      SessionCatalog(
        workspace: workspace ?? this.workspace,
        open: open ?? this.open,
        saved: saved ?? this.saved,
        openUpdatedMs: openUpdatedMs ?? this.openUpdatedMs,
      );

  factory SessionCatalog.fromMap(Map<Object?, Object?> m) {
    final open = _mapList(m['open'], SessionSummary.fromMap);
    final saved = <SavedSessionEntry>[], openUpdatedMs = <String, int>{};
    for (final raw in (m['saved'] as List?) ?? const []) {
      if (raw is! Map) continue;
      final entry = SavedSessionEntry.fromMap(raw);
      if (raw['is_open'] == true) {
        if ((entry.sessionId ?? '').isNotEmpty && entry.updatedMs > 0) openUpdatedMs[entry.sessionId!] = entry.updatedMs;
      } else if (entry.name.isNotEmpty) {
        saved.add(entry);
      }
    }
    return SessionCatalog(workspace: cleanDisplayPath(_str(m['workspace'])), open: open, saved: saved, openUpdatedMs: openUpdatedMs);
  }

  Map<String, Object?> toJson() => {
    'workspace': workspace,
    'open': [for (final s in open) s.toJson()],
    'saved': [
      for (final s in saved) s.toJson(),
      for (final e in openUpdatedMs.entries)
        {'name': e.key, 'is_open': true, 'session_id': e.key, 'updated_ms': e.value},
    ],
  };
}

String _str(Object? raw) => (raw ?? '').toString();
String _nonEmpty(Object? raw, String fallback) {
  final s = _str(raw);
  return s.isEmpty ? fallback : s;
}
String? _optStr(Object? raw) => raw?.toString();

List<String> _strList(Object? raw) =>
    raw is List ? raw.map((e) => e.toString()).toList() : const [];

List<T> _mapList<T>(Object? raw, T Function(Map<Object?, Object?>) fn) =>
    raw is List ? raw.whereType<Map>().map(fn).toList() : const [];

List<Map<Object?, Object?>> _rawMapList(Object? raw) =>
    raw is List ? raw.whereType<Map>().toList() : const [];

Object? _jsonSafeValue(Object? raw) {
  if (raw == null || raw is num || raw is bool || raw is String) return raw;
  if (raw is List) return [for (final item in raw) _jsonSafeValue(item)];
  if (raw is Map) {
    return <String, Object?>{
      for (final entry in raw.entries)
        if (entry.key != null) entry.key.toString(): _jsonSafeValue(entry.value),
    };
  }
  return raw.toString();
}

T? _optMap<T>(Object? raw, T Function(Map<Object?, Object?>) fn) =>
    raw is Map ? fn(raw) : null;

int _asInt(Object? raw) {
  if (raw is int) return raw;
  if (raw is num) return raw.toInt();
  return int.tryParse(raw?.toString() ?? '') ?? 0;
}

int? _asNullableInt(Object? raw) {
  if (raw == null) return null;
  if (raw is int) return raw;
  if (raw is num) return raw.toInt();
  return int.tryParse(raw.toString());
}

double? _asNullableDouble(Object? raw) {
  if (raw == null) return null;
  if (raw is double) return raw;
  if (raw is num) return raw.toDouble();
  return double.tryParse(raw.toString());
}

String ziPathLeaf(String raw) {
  final clean = raw.trim().replaceAll(RegExp(r'[\\/]+$'), '');
  return clean.split(RegExp(r'[/\\]')).where((s) => s.isNotEmpty).lastOrNull ?? clean;
}

String ziFmtTokens(int n) {
  if (n >= 1000000) return '${(n / 1000000).toStringAsFixed(1)}M';
  if (n >= 1000) return '${(n / 1000).toStringAsFixed(1)}K';
  return '$n';
}

final RegExp ziCombinableSlashRe = RegExp(
  r'^\/(goal|plan|normal|todo)\s+([\s\S]*)$',
  caseSensitive: false,
);

String ziShortModelId(String raw) =>
    raw.startsWith('configured/') ? raw.substring(11) : raw;

({List<String> cmds, String rest}) ziStripCombinableSlashes(String input) {
  var rem = input;
  final cmds = <String>[];
  while (true) {
    final m = ziCombinableSlashRe.firstMatch(rem);
    if (m == null) break;
    final cmd = m.group(1)!.toLowerCase();
    if (!cmds.contains(cmd)) cmds.add(cmd);
    rem = m.group(2) ?? '';
  }
  return (cmds: cmds, rest: rem);
}
