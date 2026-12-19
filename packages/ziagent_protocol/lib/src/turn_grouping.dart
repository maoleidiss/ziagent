part of 'models.dart';

/// 单轮思考 + 工具调用分组（多轮模型调用中用于 R1 / R2 折叠块与并行工具批次聚合）。
class ZiTraceRound {
  const ZiTraceRound({
    required this.index,
    required this.thought,
    required this.tools,
    this.elapsedMs,
    this.thoughtElapsedMs,
    this.thoughtItem,
    this.running = false,
  });

  final int index;
  final String thought;
  final List<DisplayItem> tools;
  final int? elapsedMs;
  final int? thoughtElapsedMs;
  final DisplayItem? thoughtItem;
  final bool running;
}

/// 三轨交替节拍：按真实时间顺序组织思维链/工具段、阶段里程碑播报与最终交付正文。
class ZiTurnBeat {
  const ZiTurnBeat.trace({required this.reasoning, required this.tools, required this.rounds, this.elapsedMs})
      : kind = 'trace',
        item = null;
  const ZiTurnBeat.milestone(this.item)
      : kind = 'milestone',
        reasoning = '',
        tools = const [],
        rounds = const [],
        elapsedMs = null;
  const ZiTurnBeat.answer(this.item)
      : kind = 'answer',
        reasoning = '',
        tools = const [],
        rounds = const [],
        elapsedMs = null;

  final String kind; // trace | milestone | answer
  final DisplayItem? item;
  final String reasoning;
  final List<DisplayItem> tools;
  final List<ZiTraceRound> rounds;
  final int? elapsedMs;
}

class ZiGroupedTurn {
  const ZiGroupedTurn({
    this.isUser = false,
    this.isDivider = false,
    this.dividerLabel = '',
    this.userItem,
    this.reasoning = '',
    this.tools = const [],
    this.rounds = const [],
    this.milestones = const [],
    this.responses = const [],
    this.beats = const [],
    this.elapsedMs,
    this.stopped = false,
  });

  final bool isUser, isDivider, stopped;
  final String dividerLabel, reasoning;
  final DisplayItem? userItem;
  final List<DisplayItem> tools, milestones, responses;
  final List<ZiTraceRound> rounds;
  final List<ZiTurnBeat> beats;
  final int? elapsedMs;

  bool get canMergeIntoLive => !isUser && !isDivider && !stopped && responses.isEmpty;
}

({
  String reasoning,
  List<DisplayItem> tools,
  List<ZiTraceRound> rounds,
  List<DisplayItem> planningTools,
  bool running,
  int? elapsedMs,
  List<ZiTurnBeat> settledPrefixBeats,
}) ziMergeLiveTrace({
  ZiGroupedTurn? settled,
  required bool busy,
  required String partialText,
  required String partialReasoning,
  required List<DisplayItem> activeTools,
  List<DisplayItem> planningTools = const [],
  int elapsedSecs = 0,
}) {
  final running = busy && (partialText.isEmpty || activeTools.isNotEmpty || planningTools.isNotEmpty);
  // 若已落盘节拍中包含阶段里程碑，则保留其前面所有已结算节拍，仅把最后一个活跃 trace 段与实时流合并
  final allBeats = settled?.beats ?? const <ZiTurnBeat>[];
  final hasMilestone = settled?.milestones.isNotEmpty ?? false;
  List<ZiTurnBeat> prefixBeats = const [];
  List<ZiTraceRound> baseRounds = settled?.rounds ?? const <ZiTraceRound>[];
  List<DisplayItem> baseTools = settled?.tools ?? const <DisplayItem>[];
  String baseReasoning = settled?.reasoning ?? '';
  int settledMs = settled?.elapsedMs ?? 0;

  if (hasMilestone && allBeats.isNotEmpty) {
    if (allBeats.last.kind == 'trace') {
      prefixBeats = allBeats.sublist(0, allBeats.length - 1);
      final tail = allBeats.last;
      baseRounds = tail.rounds;
      baseTools = tail.tools;
      baseReasoning = tail.reasoning;
      settledMs = tail.elapsedMs ?? 0;
    } else {
      prefixBeats = allBeats;
      baseRounds = const [];
      baseTools = const [];
      baseReasoning = '';
      settledMs = 0;
    }
  }

  final hasLiveRound = partialReasoning.isNotEmpty || activeTools.isNotEmpty || planningTools.isNotEmpty;
  final mergedRounds = (baseRounds.isNotEmpty || hasLiveRound)
      ? [
          ...baseRounds,
          if (hasLiveRound)
            ZiTraceRound(
              index: baseRounds.length + 1,
              thought: partialReasoning,
              tools: [...activeTools, ...planningTools],
              running: running,
            ),
        ]
      : const <ZiTraceRound>[];
  final mergedTools = baseRounds.isNotEmpty ? [...baseTools, ...activeTools, ...planningTools] : [...baseTools, ...activeTools];
  final mergedPlanning = mergedRounds.isNotEmpty ? const <DisplayItem>[] : planningTools;
  final mergedReasoning = [
    if (baseReasoning.trim().isNotEmpty) baseReasoning.trim(),
    if (partialReasoning.trim().isNotEmpty) partialReasoning.trim(),
  ].join('\n\n');
  final liveMs = elapsedSecs * 1000;
  final ms = settledMs > liveMs ? settledMs : liveMs;
  return (
    reasoning: mergedReasoning,
    tools: mergedTools,
    rounds: mergedRounds,
    planningTools: mergedPlanning,
    running: running,
    elapsedMs: ms > 0 ? ms : null,
    settledPrefixBeats: prefixBeats,
  );
}

List<ZiGroupedTurn> ziGroupDisplayTurns(
  List<DisplayItem> items, {
  bool Function(String)? isStoppedText,
}) {
  final out = <ZiGroupedTurn>[];
  var reasoningBuf = StringBuffer();
  var tools = <DisplayItem>[];
  var milestones = <DisplayItem>[];
  var responses = <DisplayItem>[];
  var rounds = <ZiTraceRound>[];
  var beats = <ZiTurnBeat>[];

  // 当前节拍片段（位于两个里程碑之间的一段连续思考/工具链）
  var segReasoning = StringBuffer();
  var segTools = <DisplayItem>[];
  var segRounds = <ZiTraceRound>[];
  int? segElapsed;

  DisplayItem? curThought;
  var curTools = <DisplayItem>[];
  int? curRoundElapsed;
  int? curThoughtElapsed;
  int? totalElapsed;
  var stopped = false;

  void flushRound() {
    if (curThought == null && curTools.isEmpty) return;
    final round = ZiTraceRound(
      index: rounds.length + 1,
      thought: curThought?.text.trim() ?? '',
      thoughtItem: curThought,
      tools: List.of(curTools),
      elapsedMs: curRoundElapsed,
      thoughtElapsedMs: curThoughtElapsed,
    );
    rounds.add(round);
    segRounds.add(ZiTraceRound(
      index: segRounds.length + 1,
      thought: round.thought,
      thoughtItem: round.thoughtItem,
      tools: round.tools,
      elapsedMs: round.elapsedMs,
      thoughtElapsedMs: round.thoughtElapsedMs,
    ));
    curThought = null;
    curTools = [];
    curRoundElapsed = null;
    curThoughtElapsed = null;
  }

  void flushTraceBeat() {
    flushRound();
    if (segReasoning.isEmpty && segTools.isEmpty && segRounds.isEmpty) return;
    beats.add(ZiTurnBeat.trace(reasoning: segReasoning.toString().trim(), tools: List.of(segTools), rounds: List.of(segRounds), elapsedMs: segElapsed));
    segReasoning = StringBuffer();
    segTools = [];
    segRounds = [];
    segElapsed = null;
  }

  void flushAgent() {
    flushTraceBeat();
    if (reasoningBuf.isEmpty && tools.isEmpty && milestones.isEmpty && responses.isEmpty && !stopped) return;
    out.add(ZiGroupedTurn(
      reasoning: reasoningBuf.toString().trim(),
      tools: List.of(tools),
      rounds: List.of(rounds),
      milestones: List.of(milestones),
      responses: List.of(responses),
      beats: List.of(beats),
      elapsedMs: totalElapsed,
      stopped: stopped,
    ));
    reasoningBuf = StringBuffer();
    tools = [];
    milestones = [];
    responses = [];
    rounds = [];
    beats = [];
    totalElapsed = null;
    stopped = false;
  }

  void addElapsed(DisplayItem item) {
    if (item.elapsedMs == null) return;
    totalElapsed = (totalElapsed ?? 0) + item.elapsedMs!;
    curRoundElapsed = (curRoundElapsed ?? 0) + item.elapsedMs!;
    segElapsed = (segElapsed ?? 0) + item.elapsedMs!;
  }

  for (final item in items) {
    if (item.kind == 'user') {
      if (item.text.trim() == '__ZIAGENT_COMPACTED__') {
        flushAgent();
        out.add(const ZiGroupedTurn(isDivider: true, dividerLabel: '以上历史已压缩（仅本地回溯）'));
        continue;
      }
      if (isStoppedText != null && isStoppedText(item.text)) {
        if (reasoningBuf.isNotEmpty || tools.isNotEmpty || milestones.isNotEmpty || responses.isNotEmpty) {
          stopped = true;
          flushAgent();
        } else if (out.isNotEmpty && !out.last.isUser && !out.last.isDivider) {
          final prev = out.removeLast();
          out.add(ZiGroupedTurn(
            reasoning: prev.reasoning, tools: prev.tools, rounds: prev.rounds,
            milestones: prev.milestones, responses: prev.responses, beats: prev.beats,
            elapsedMs: prev.elapsedMs, stopped: true,
          ));
        } else {
          out.add(const ZiGroupedTurn(isDivider: true, dividerLabel: '已手动停止请求'));
        }
        continue;
      }
      flushAgent();
      out.add(ZiGroupedTurn(isUser: true, userItem: item));
    } else if (item.kind == 'reasoning_summary') {
      if (curTools.isNotEmpty || curThought != null) flushRound();
      if (reasoningBuf.isNotEmpty) reasoningBuf.writeln();
      reasoningBuf.write(item.text);
      if (segReasoning.isNotEmpty) segReasoning.writeln();
      segReasoning.write(item.text);
      if (item.text.isNotEmpty) curThought = item;
      if (item.elapsedMs != null) {
        curThoughtElapsed = (curThoughtElapsed ?? 0) + item.elapsedMs!;
      }
      addElapsed(item);
    } else if (item.kind == 'tool') {
      tools.add(item);
      segTools.add(item);
      curTools.add(item);
      addElapsed(item);
    } else {
      flushTraceBeat();
      if (item.isMilestone) {
        milestones.add(item);
        beats.add(ZiTurnBeat.milestone(item));
      } else {
        responses.add(item);
        beats.add(ZiTurnBeat.answer(item));
      }
    }
  }
  flushAgent();
  return out;
}

typedef ZiTurnDeliverable = ({ArtifactRef art, String label, int added, int removed});

/// 从单个已分组回合中汇总全部文件改动列表与可交付产物条目（桌面与手机对话流共享真源）。
({List<FileDiffView> changedFiles, List<ZiTurnDeliverable> deliverables})
    ziCollectTurnArtifacts(
  ZiGroupedTurn turn, {
  bool includeDeliverables = true,
}) {
  final diffMap = <String, FileDiffView>{};
  for (final t in turn.tools) {
    for (final ch in t.changes) {
      if (ch.path.isNotEmpty) {
        final prev = diffMap[ch.path];
        diffMap[ch.path] = prev == null ? ch : prev.mergeWith(ch);
      }
    }
  }
  final changedFiles = diffMap.values.toList(growable: false);
  final deliverables = <ZiTurnDeliverable>[];
  if (includeDeliverables) {
    for (final t in turn.tools) {
      if (!isDeliverableToolArtifact(t)) continue;
      var add = 0;
      var del = 0;
      if (t.changes.isNotEmpty) {
        for (final ch in t.changes) {
          add += ch.added;
          del += ch.removed;
        }
      } else {
        final rawPath = cleanDisplayPath((t.arguments['path'] ?? '').toString());
        final matched = diffMap[rawPath];
        if (matched != null) {
          add = matched.added;
          del = matched.removed;
        }
      }
      deliverables.add((
        art: t.artifact!,
        label: '${t.name} · ${t.artifact!.id}',
        added: add,
        removed: del,
      ));
    }
  }
  return (changedFiles: changedFiles, deliverables: deliverables);
}
