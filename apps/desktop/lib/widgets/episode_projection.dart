import '../protocol/models.dart';

/// 时间线主线的一个「片段」(Episode)：由一轮用户输入开启，包含其后连续的
/// 智能体轮次；纠偏输入开启新片段并把前一片段标为被覆盖（展示层投影，
/// 不写回后端真源）。选块引用卡由 [quoteCard] 确定性生成，不调用模型。
class ZiEpisode {
  const ZiEpisode({
    required this.id,
    required this.index,
    required this.kind,
    this.trigger = 'user',
    this.userItem,
    this.agentTurns = const [],
    this.title = '',
    this.status = 'passed',
    this.elapsedMs,
    this.files = const [],
    this.agentItems = const [],
    this.phase,
    this.dividerLabel = '',
  });

  final String id;
  final int index;
  final String kind; // episode | divider
  final String trigger; // user | steer
  final DisplayItem? userItem;
  final List<ZiGroupedTurn> agentTurns;
  final String title;
  final String status; // passed | failed | stopped | running | superseded
  final int? elapsedMs;
  final List<ZiEpisodeFile> files;
  final List<DisplayItem> agentItems;
  final String? phase;
  final String dividerLabel;

  bool get isDivider => kind == 'divider';
  bool get running => status == 'running';

  int get toolCount => agentTurns.fold(0, (n, t) => n + t.tools.length);

  /// 约一百字的选块结构卡：标题、状态、工具计数、首个错误、改动文件清单。
  String quoteCard({bool en = false}) {
    String clip(String s, int n) {
      final t = s.replaceAll(RegExp(r'\s+'), ' ').trim();
      return t.length <= n ? t : '${t.substring(0, n)}…';
    }

    final counts = <String, int>{};
    String? firstError;
    for (final turn in agentTurns) {
      for (final tool in turn.tools) {
        counts[tool.name] = (counts[tool.name] ?? 0) + 1;
        if (firstError == null && tool.isError && !tool.selfHealed) {
          final firstLine = (tool.result ?? '').split('\n').first.trim();
          firstError = firstLine.isEmpty ? tool.name : '${tool.name}: ${clip(firstLine, 90)}';
        }
      }
    }
    final toolSummary = counts.isEmpty
        ? '—'
        : (counts.entries.map((e) => '${e.key}×${e.value}').join(', '));
    final fileSummary = files.isEmpty
        ? '—'
        : files
            .take(6)
            .map((f) => '${f.file.path} +${f.file.added} -${f.file.removed}')
            .join('; ');
    final lines = <String>[
      en ? '[Episode #${index + 1}] ${clip(title, 40)}' : '[片段 #${index + 1}] ${clip(title, 40)}',
      '${en ? 'Status' : '状态'}: ${en ? status : _statusZh} · ${en ? 'tools' : '工具'}: $toolSummary',
      if (firstError != null) '${en ? 'First error' : '首个错误'}: $firstError',
      '${en ? 'Files' : '改动'}: $fileSummary${files.length > 6 ? ' (+${files.length - 6})' : ''}',
      if (phase != null && phase!.isNotEmpty) '${en ? 'Phase' : '阶段'}: $phase',
    ];
    return lines.join('\n');
  }

  String get _statusZh => switch (status) {
        'failed' => '失败',
        'stopped' => '已停止',
        'running' => '运行中',
        'superseded' => '已被纠偏覆盖',
        _ => '已完成',
      };
}

class ZiEpisodeFile {
  const ZiEpisodeFile(this.file, this.touches);
  final FileDiffView file;
  final int touches;
}

class ZiEpisodeSelection {
  const ZiEpisodeSelection({this.step, this.path});
  final String? step, path;
}

/// 只在展开的片段生成平级行。工具按调用 ID 就地更新，非工具按类型计数，
/// 因此流式文字增长、相同批次内多个工具、跨压缩续写都不需要反查整个批次。
typedef ZiEpisodeEvent = ({String id, DisplayItem item, bool live});

List<ZiEpisodeEvent> ziEpisodeEvents(ZiEpisode ep, {
  String partialText = '', String partialThought = '',
  List<DisplayItem> active = const [], List<DisplayItem> planning = const [],
}) {
  final events = <ZiEpisodeEvent>[];
  final counts = <String, int>{};
  final tools = <String, int>{};
  void add(DisplayItem item, {bool live = false}) {
    final kind = item.kind;
    final call = kind == 'tool' && item.callId.isNotEmpty;
    if (call && live && tools.containsKey(item.callId)) {
      final i = tools[item.callId]!;
      final old = events[i];
      if (old.item.result == null && !old.live) events[i] = (id: old.id, item: item, live: true);
      return;
    }
    final key = call ? 'tool:${item.callId}' : kind;
    final seq = counts.update(key, (n) => n + 1, ifAbsent: () => 0);
    if (call) tools[item.callId] = events.length;
    events.add((id: '$key:$seq', item: item, live: live));
  }

  void trace(String text, List<ZiTraceRound> rounds, List<DisplayItem> items) {
    if (rounds.isEmpty) {
      if (text.trim().isNotEmpty) add(DisplayItem(kind: 'reasoning_summary', text: text));
      items.forEach(add);
      return;
    }
    for (final r in rounds) {
      if (r.thought.isNotEmpty) add(r.thoughtItem ?? DisplayItem(kind: 'reasoning_summary', text: r.thought, elapsedMs: r.thoughtElapsedMs));
      r.tools.forEach(add);
    }
  }

  for (final t in ep.agentTurns) {
    if (t.isDivider) {
      add(DisplayItem(kind: 'divider', text: t.dividerLabel));
    } else if (t.beats.isEmpty) {
      trace(t.reasoning, t.rounds, t.tools);
      t.milestones.forEach(add);
      t.responses.forEach(add);
    } else {
      for (final beat in t.beats) {
        if (beat.kind == 'trace') {
          trace(beat.reasoning, beat.rounds, beat.tools);
        } else if (beat.item != null) {
          add(beat.item!);
        }
      }
    }
  }
  if (partialThought.trim().isNotEmpty) add(DisplayItem(kind: 'reasoning_summary', text: partialThought), live: true);
  if (partialText.trim().isNotEmpty) add(DisplayItem(kind: 'assistant', text: partialText, isMilestone: planning.isNotEmpty), live: true);
  for (final item in active.followedBy(planning)) {
    add(item, live: true);
  }
  return events;
}

/// 用户轮开启片段；压缩在轮间为分隔线，在轮内则为平级时间标记。
/// 运行中的尾片段在 [liveTail] 时标为运行中，纠偏片段覆盖前一片段状态。
List<ZiEpisode> buildZiEpisodes(
  List<ZiGroupedTurn> turns, {
  bool liveTail = false,
  int? turnLimit,
  List<ZiEpisode>? previous,
}) {
  final out = <ZiEpisode>[];
  DisplayItem? userItem;
  var agentTurns = <ZiGroupedTurn>[];
  var ordinal = 0;

  void flush() {
    if (userItem == null && agentTurns.isEmpty) return;
    out.add(_freeze(ordinal++, userItem, agentTurns));
    userItem = null;
    agentTurns = <ZiGroupedTurn>[];
  }

  final count = turnLimit == null
      ? turns.length
      : (turnLimit < 0 ? 0 : (turnLimit > turns.length ? turns.length : turnLimit));

  // 冻结前缀复用：最后一个用户轮之前的内容不会随流式输出变化，直接沿用上一轮片段，
  // 只重算 live 尾。这样长会话的每帧成本不再与全部历史轮数成正比。
  var tailStart = -1;
  for (var i = count - 1; i >= 0; i--) {
    if (turns[i].isUser) {
      tailStart = i;
      break;
    }
  }
  final frozenTurnCount = tailStart < 0 ? 0 : tailStart;
  final reusable = <ZiEpisode>[];
  var reusedTurns = 0;
  if (previous != null && previous.length > 1) {
    // 上一轮最后一项可能被标为 running，不能直接复用；留一项重算。
    for (var i = 0; i < previous.length - 1; i++) {
      if (reusedTurns >= frozenTurnCount) break;
      final ep = previous[i];
      final t = turns[reusedTurns];
      final matches = ep.isDivider
          ? t.isDivider
          : (ep.userItem != null
              ? t.isUser && _sameDisplayItem(t.userItem, ep.userItem)
              : !t.isUser && !t.isDivider);
      if (!matches) break;
      final span = ep.isDivider ? 1 : ((ep.userItem == null ? 0 : 1) + ep.agentTurns.length);
      if (span <= 0 || reusedTurns + span > frozenTurnCount) break;
      reusable.add(ep);
      reusedTurns += span;
    }
  }
  out.addAll(reusable);
  ordinal = reusable.length;

  for (var i = reusedTurns; i < count; i++) {
    final turn = turns[i];
    if (turn.isDivider) {
      // 同一条用户请求中途压缩，后续步骤仍属于该请求，不能凭空创建“新一轮”。
      var after = i + 1;
      while (after < turns.length && turns[after].isDivider && turns[after].dividerLabel.contains('压缩')) {
        after++;
      }
      final next = after < turns.length ? turns[after] : null;
      if (userItem != null && turn.dividerLabel.contains('压缩') &&
          (next == null ? liveTail : !next.isUser && !next.isDivider)) {
        agentTurns.add(turn);
        continue;
      }
      flush();
      out.add(ZiEpisode(
        id: 'ep-${out.length}-divider',
        index: ordinal,
        kind: 'divider',
        dividerLabel: turn.dividerLabel,
        userItem: turn.userItem,
      ));
      continue;
    }
    if (turn.isUser) {
      flush();
      userItem = turn.userItem;
      continue;
    }
    agentTurns.add(turn);
  }
  flush();

  if (liveTail && (out.isEmpty || out.last.isDivider)) {
    out.add(_freeze(ordinal, null, const []));
  }
  var liveMarked = !liveTail;
  final frozen = <ZiEpisode>[];
  for (var i = 0; i < out.length; i++) {
    var ep = out[i];
    final prev = i > 0 ? out[i - 1] : null;
    if (ep.trigger == 'steer' && prev != null && !prev.isDivider && prev.status == 'passed') {
      frozen[frozen.length - 1] = _withStatus(prev, 'superseded');
    }
    if (!liveMarked && !ep.isDivider && i == out.length - 1) {
      ep = _withStatus(ep, 'running');
      liveMarked = true;
    }
    frozen.add(ep);
  }
  return frozen;
}

bool _sameDisplayItem(DisplayItem? a, DisplayItem? b) {
  if (identical(a, b)) return true;
  if (a == null || b == null) return false;
  return (a.messageId != null && a.messageId == b.messageId) ||
      (a.clientId != null && a.clientId == b.clientId);
}

ZiEpisode _withStatus(ZiEpisode ep, String status) => ZiEpisode(
      id: ep.id,
      index: ep.index,
      kind: ep.kind,
      trigger: ep.trigger,
      userItem: ep.userItem,
      agentTurns: ep.agentTurns,
      title: ep.title,
      status: status,
      elapsedMs: ep.elapsedMs,
      files: ep.files,
      agentItems: ep.agentItems,
      phase: ep.phase,
      dividerLabel: ep.dividerLabel,
    );

ZiEpisode _freeze(
  int index,
  DisplayItem? userItem,
  List<ZiGroupedTurn> agentTurns,
) {
  String cleanTitle() {
    final text = userItem?.text.trimLeft() ?? '';
    final end = text.indexOf('\n');
    if (text.isNotEmpty) return (end < 0 ? text : text.substring(0, end)).trimRight();
    final attTitle = userItem?.attachments.firstOrNull?.title ?? '';
    return attTitle.isNotEmpty ? attTitle : (userItem == null ? '会话续段' : '新一轮');
  }

  final trigger =
      (userItem?.modes.contains('steer') ?? false) ? 'steer' : 'user';
  var status = 'passed';
  int? elapsed;
  String? phase;
  final merged = <String, FileDiffView>{};
  final touches = <String, int>{};
  final agentItems = <DisplayItem>[];
  for (final turn in agentTurns) {
    if (turn.stopped) status = 'stopped';
    if (turn.elapsedMs != null) elapsed = (elapsed ?? 0) + turn.elapsedMs!;
    for (final tool in turn.tools) {
      if (tool.isError && !tool.selfHealed && status != 'stopped') {
        status = 'failed';
      }
      phase ??= (tool.phase != null && tool.phase!.isNotEmpty) ? tool.phase : null;
      if (tool.name == 'agent') agentItems.add(tool);
      final paths = <String>{};
      for (final ch in tool.changes) {
        paths.add(ch.path);
        final prev = merged[ch.path];
        merged[ch.path] = prev == null ? ch : prev.mergeWith(ch);
      }
      for (final p in paths) {
        touches[p] = (touches[p] ?? 0) + 1;
      }
    }
  }
  final files = [
    for (final e in merged.entries) ZiEpisodeFile(e.value, touches[e.key] ?? 1),
  ]..sort((a, b) => b.file.added + b.file.removed - (a.file.added + a.file.removed));
  final idPart = userItem?.clientId ?? userItem?.messageId ??
      (userItem?.sentMs != null ? '${userItem!.sentMs}-${userItem.text.hashCode}' : 'turn$index');
  return ZiEpisode(
    id: 'ep-$idPart',
    index: index,
    kind: 'episode',
    trigger: trigger,
    userItem: userItem,
    agentTurns: agentTurns,
    title: cleanTitle(),
    status: status,
    elapsedMs: elapsed,
    files: files,
    agentItems: agentItems,
    phase: phase,
  );
}
