part of 'conversation_pane.dart';

double _timeGutter(double width) => width < 480 ? 44 : 56;

class _TimelineSurface extends StatelessWidget {
  const _TimelineSurface({required this.palette, required this.child});
  final ZiDesignPalette palette;
  final Widget child;

  @override
  Widget build(BuildContext context) => Container(
    clipBehavior: Clip.antiAlias,
    decoration: BoxDecoration(
      color: Color.alphaBlend(palette.ink.withValues(alpha: 0.025), palette.paper),
      borderRadius: BorderRadius.circular(11),
      border: Border.all(color: palette.line, width: 0.8),
    ),
    child: child,
  );
}

/// 一条用户消息就是一个局部工作区。只有正在运行的节点订阅尚未落盘的内容。
class ZiEpisodeTimelineNode extends ConsumerWidget {
  const ZiEpisodeTimelineNode({
    super.key,
    required this.episode,
    required this.isFirst,
    required this.isLast,
    required this.sessionId,
    this.agentSub,
    required this.palette,
    required this.prefs,
    required this.heightLimit,
    required this.expanded,
    required this.selection,
    required this.onToggle,
    required this.onSelect,
    required this.onOpenAgentOverlay,
  });
  final ZiEpisode episode;
  final bool isFirst, isLast, expanded;
  final String? sessionId;
  final SubagentView? agentSub;
  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final double heightLimit;
  final ZiEpisodeSelection selection;
  final VoidCallback onToggle;
  final ValueChanged<ZiEpisodeSelection> onSelect;
  final void Function(String id, String? label) onOpenAgentOverlay;
  bool get en => prefs.language == 'en';

  Widget _header(double width) {
    final p = palette;
    final ep = episode;
    final tiny = width < 460;
    final sent = ep.userItem?.sentMs;
    final at = sent != null && sent > 0 && sent <= 8640000000000000 ? DateTime.fromMillisecondsSinceEpoch(sent) : null;
    final clock = at?.toString().substring(11, 16);
    final status = switch (ep.status) {
      'failed' => en ? 'Failed' : '失败',
      'stopped' => en ? 'Stopped' : '已停止',
      'running' => en ? 'Running' : '工作中',
      'superseded' => en ? 'Superseded' : '已纠偏',
      _ => '',
    };
    final meta = ZiTypography.mono(fontSize: tiny ? 10.5 : 11.8, fontWeight: FontWeight.w500, color: p.muted, lang: prefs.language);
    return ZiHoverTap(
      key: ValueKey('head-${ep.id}'),
      onTap: onToggle,
      builder: (_, hovered, _) => Row(
        children: [
          SizedBox(
            width: _timeGutter(width),
            child: Align(
              alignment: Alignment.centerLeft,
              child: clock == null
                  ? null
                  : ZiHoverTooltip(
                      tooltip: at!.toString().split('.').first,
                      palette: p,
                      wrapChrome: false,
                      child: Text(clock, style: meta, maxLines: 1),
                    ),
            ),
          ),
          ZiHoverTooltip(
            palette: p,
            wrapChrome: false,
            tooltip: en ? 'View message and attachments' : '查看消息和附件',
            child: GestureDetector(
              key: ValueKey('message-${ep.id}'),
              behavior: HitTestBehavior.opaque,
              onTap: ep.userItem == null
                  ? onToggle
                  : () {
                      if (!expanded) onToggle();
                      onSelect(
                        ZiEpisodeSelection(step: expanded && selection.step == 'user' && selection.path == null ? null : 'user'),
                      );
                    },
              child: Container(
                width: 28,
                height: 28,
                alignment: Alignment.center,
                decoration: BoxDecoration(
                  shape: BoxShape.circle,
                  color: Color.alphaBlend(
                    (expanded && selection.step == 'user' ? p.brand : p.muted).withValues(alpha: 0.13),
                    p.paper,
                  ),
                ),
                // 中途插入（steer）不在行首做任何标记，与普通用户消息同一呈现。
                child: CustomPaint(size: const Size(17, 17), painter: _PersonGlyphPainter(p.muted)),
              ),
            ),
          ),
          const SizedBox(width: 10),
          Expanded(
            child: Row(
              children: [
                Flexible(
                  child: Text(
                    ep.title,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(fontSize: 14, fontWeight: FontWeight.w600, color: hovered ? p.brand : p.ink),
                  ),
                ),
                const SizedBox(width: 6),
                AnimatedRotation(
                  turns: expanded ? 0.25 : 0,
                  duration: const Duration(milliseconds: 135),
                  child: ZiIcon('chevron', size: 14, color: p.muted),
                ),
              ],
            ),
          ),
          const SizedBox(width: 8),
          if (!tiny) ...[
            if (status.isNotEmpty)
              Padding(
                padding: const EdgeInsets.only(right: 10),
                child: Text(
                  status,
                  style: TextStyle(
                    fontSize: 12,
                    color: ep.status == 'failed'
                        ? p.danger
                        : ep.running
                        ? p.brand
                        : p.muted,
                  ),
                ),
              ),
            if (!ep.running && ep.elapsedMs != null) ...[
              Text('${en ? 'Worked' : '工作了'} ${ziFormatDuration(ep.elapsedMs!, tenthsBelowMinute: true)}', style: meta),
              const SizedBox(width: 10),
            ],
          ],
          Text('#${ep.index + 1}', style: meta.copyWith(fontWeight: FontWeight.w700)),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final ep = episode;
    final p = palette;
    return LayoutBuilder(
      builder: (context, box) {
        final gutter = _timeGutter(box.maxWidth);
        return Stack(
          children: [
            Positioned(
              left: gutter + 13.5,
              width: 1,
              top: isFirst ? 14 : 0,
              bottom: isLast ? 12 : 0,
              child: ColoredBox(color: p.line),
            ),
            if (ep.isDivider)
              Padding(
                padding: EdgeInsets.only(left: gutter + 38),
                child: _CompactionHairlineDivider(
                  palette: p,
                  running: false,
                  lang: prefs.language,
                  label: ep.dividerLabel.contains('压缩') ? (en ? 'Compacted' : '已压缩') : ep.dividerLabel,
                  tooltip: ep.dividerLabel,
                ),
              )
            else
              Padding(
                padding: const EdgeInsets.only(bottom: 20),
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    _header(box.maxWidth),
                    if (expanded)
                      Padding(
                        padding: EdgeInsets.only(left: box.maxWidth < 540 ? gutter + 25 : gutter + 38, top: 13, bottom: 4),
                        child: Consumer(builder: (context, inner, _) => _body(context, inner)),
                      ),
                  ],
                ),
              ),
          ],
        );
      },
    );
  }

  Widget _body(BuildContext context, WidgetRef ref) {
    final ep = episode;
    final p = palette;
    final sub = agentSub;
    final stream = ep.running && sub == null
        ? ref.watch(
            workbenchProvider.select((s) {
              final view = s.sessions[sessionId];
              return (
                partialReasoningSummary: view?.partialReasoningSummary,
                partialText: view?.partialText,
                activeTools: view?.activeTools,
                planningTools: view?.planningTools,
              );
            }),
          )
        : null;
    final rows = ziEpisodeEvents(
      ep,
      partialThought: sub?.partialReasoningSummary ?? stream?.partialReasoningSummary ?? '',
      partialText: sub?.partialText ?? stream?.partialText ?? '',
      active: sub == null
          ? stream?.activeTools ?? const []
          : sub.activeToolItems.isNotEmpty
          ? sub.activeToolItems
          : [for (final n in sub.activeTools) DisplayItem(kind: 'tool', name: n)],
      planning: stream?.planningTools ?? const [],
    );
    final user = ep.userItem;
    final selected = selection.step == 'user' && user != null
        ? (id: 'user', item: user, live: false)
        : rows.where((row) => row.id == selection.step).firstOrNull;
    final file = ep.files.where((f) => f.file.path == selection.path).firstOrNull;
    final agents = ep.agentItems.isEmpty && selected?.item.name != 'agent'
        ? const <SubagentView>[]
        : ref.watch(workbenchProvider.select((s) => s.sessions[sessionId]?.subagents ?? const <SubagentView>[]));
    SubagentView? agent;
    if (selected == null && file == null && agents.isNotEmpty) {
      for (final tool in ep.agentItems) {
        final targets = extractAgentTargetsFromToolItem(tool, knownSubagents: agents);
        agent = agents.where((a) => targets.any((t) => t.agentId == a.agentId)).firstOrNull;
        if (agent != null) break;
      }
    }
    final notifier = ref.read(workbenchProvider.notifier);
    Widget? detail;
    if (file != null) {
      detail = _EpisodeSidePanel(
        title: file.file.path,
        icon: 'file',
        palette: p,
        prefs: prefs,
        onClose: () => onSelect(ZiEpisodeSelection(step: selection.step)),
        child: KeyedSubtree(
          key: ValueKey(file.file.path),
          child: _episodeFileDetailWidget(sel: file, sessionId: sessionId, p: p, en: en, notifier: notifier),
        ),
      );
    } else if (selected != null) {
      detail = _EpisodeDetail(
        key: ValueKey(selected.id),
        event: selected,
        palette: p,
        prefs: prefs,
        sessionId: sessionId,
        agents: agents,
        onOpenAgent: onOpenAgentOverlay,
        onClose: () => onSelect(const ZiEpisodeSelection()),
      );
    } else if (agent != null) {
      detail = _agentPreview(agent);
    }
    final files = ep.files.isEmpty
        ? null
        : _TimelineSurface(
            palette: p,
            child: _EpisodeFilesPanel(
              episode: ep,
              selectedPath: selection.path,
              palette: p,
              onSelect: (f) => onSelect(ZiEpisodeSelection(step: selection.step, path: f.path == selection.path ? null : f.path)),
            ),
          );
    if (rows.isEmpty && !ep.running && detail == null) return const SizedBox.shrink();
    return LayoutBuilder(
      builder: (context, box) {
        final w = box.maxWidth;
        final narrow = w < 630;
        final gap = w >= 980 ? 22.0 : 16.0;
        final rowHeight = math.max(34.0, MediaQuery.textScalerOf(context).scale(14) + 17);
        final fileHeight = math.min(heightLimit, 56.0 + 35 * ep.files.length);
        final stepsHeight = rows.isEmpty && !ep.running ? 0.0 : math.min(heightLimit, math.max(1, rows.length) * rowHeight);
        Widget boxOf(Widget child, double height) => SizedBox(height: height, child: child);
        final steps = boxOf(
          _ActivityIndex(
            key: PageStorageKey('steps-$sessionId-${ep.id}'),
            rows: rows,
            rowHeight: rowHeight,
            palette: p,
            selected: selected?.id,
            running: ep.running,
            en: en,
            onSelect: (id) => onSelect(ZiEpisodeSelection(step: selected?.id == id ? null : id)),
          ),
          stepsHeight,
        );
        final fileBox = files == null ? null : boxOf(files, fileHeight);
        final middle = detail == null
            ? null
            : ConstrainedBox(
                constraints: BoxConstraints(maxHeight: heightLimit),
                child: detail,
              );
        // 右栏选文件时按样例让差异占满左中两栏；关闭后回到此前的步骤。
        if (narrow) {
          final showIndex = file == null && selected == null;
          return Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              if (showIndex) steps,
              if (middle != null) ...[if (showIndex) const SizedBox(height: 12), middle],
              if (fileBox != null) ...[const SizedBox(height: 12), fileBox],
            ],
          );
        }
        final stackFiles = file == null && middle != null && fileBox != null && w < 850;
        final fileWidth = (w * 0.29).clamp(242.0, 328.0);
        final main = Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            if (file == null) ...[
              SizedBox(width: (w * 0.33).clamp(246.0, 360.0), child: steps),
              if (middle == null) const Spacer() else SizedBox(width: gap),
            ],
            if (middle != null) Expanded(child: middle),
            if (fileBox != null && !stackFiles) ...[SizedBox(width: gap), SizedBox(width: fileWidth, child: fileBox)],
          ],
        );
        if (!stackFiles) return main;
        return Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [main, const SizedBox(height: 14), fileBox],
        );
      },
    );
  }

  Widget _agentPreview(SubagentView agent) {
    final p = palette;
    final items = agent.items.isNotEmpty
        ? agent.items
        : [
            if (agent.goal.isNotEmpty || agent.request.isNotEmpty)
              DisplayItem(kind: 'user', text: agent.goal.isNotEmpty ? agent.goal : agent.request),
            if (agent.report.isNotEmpty) DisplayItem(kind: 'assistant', text: agent.report),
          ];
    final messages = items.where((m) => (m.kind == 'user' || m.kind == 'assistant') && m.text.isNotEmpty).toList();
    void open() => onOpenAgentOverlay(agent.agentId, agent.name);
    return Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        ZiHoverTap(
          onTap: open,
          builder: (_, hover, _) => Row(
            children: [
              CustomPaint(size: const Size(17, 17), painter: _BotGlyphPainter(p.brand)),
              const SizedBox(width: 8),
              Expanded(
                child: Text(
                  agent.name,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(color: hover ? p.brand : p.ink, fontSize: 13.4, fontWeight: FontWeight.w600),
                ),
              ),
              Text(en ? '${messages.length} messages' : '子会话 ${messages.length} 条', style: TextStyle(color: p.muted, fontSize: 12)),
              ZiIconButton(icon: 'up-right', palette: p, onTap: open),
            ],
          ),
        ),
        Flexible(
          child: ListView.builder(
            shrinkWrap: true,
            primary: false,
            padding: const EdgeInsets.only(top: 8),
            itemCount: messages.length,
            itemBuilder: (_, i) {
              final msg = messages[i];
              final user = msg.kind == 'user';
              return ZiHoverTap(
                onTap: open,
                builder: (_, hover, _) => Container(
                  padding: const EdgeInsets.all(12),
                  margin: EdgeInsets.only(bottom: 9, left: user ? 16 : 0, right: user ? 0 : 16),
                  decoration: BoxDecoration(
                    color: user ? p.brand.withValues(alpha: 0.11) : p.hover,
                    borderRadius: BorderRadius.circular(12),
                  ),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(
                        msg.text,
                        maxLines: user ? 5 : 12,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(fontSize: 13.2, height: 1.55, color: hover ? p.brand : p.ink),
                      ),
                      if (msg.text.length > (user ? 80 : 240) || msg.textArtifact != null)
                        Text(en ? 'View full message ↗' : '查看完整消息 ↗', style: TextStyle(fontSize: 11.5, height: 1.8, color: p.brand)),
                    ],
                  ),
                ),
              );
            },
          ),
        ),
      ],
    );
  }
}

class _ActivityIndex extends StatefulWidget {
  const _ActivityIndex({
    super.key,
    required this.rows,
    required this.rowHeight,
    required this.selected,
    required this.onSelect,
    required this.palette,
    required this.running,
    required this.en,
  });
  final List<ZiEpisodeEvent> rows;
  final double rowHeight;
  final String? selected;
  final ValueChanged<String> onSelect;
  final ZiDesignPalette palette;
  final bool running, en;

  @override
  State<_ActivityIndex> createState() => _ActivityIndexState();
}

class _ActivityIndexState extends State<_ActivityIndex> {
  final _scroll = ScrollController();
  bool _follow = true;

  @override
  void initState() {
    super.initState();
    _scroll.addListener(() => _follow = _scroll.position.extentAfter < 8);
    if (widget.running) _followLatest();
  }

  @override
  void didUpdateWidget(_ActivityIndex oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.rows.length != widget.rows.length && (oldWidget.running || widget.running)) _followLatest();
  }

  void _followLatest() => WidgetsBinding.instance.addPostFrameCallback((_) {
    if (mounted && _scroll.hasClients && _follow && widget.selected == null) _scroll.jumpTo(_scroll.position.maxScrollExtent);
  });

  @override
  void dispose() {
    _scroll.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    if (widget.rows.isEmpty) {
      return Align(
        alignment: Alignment.centerLeft,
        child: Text(widget.en ? 'Working…' : '工作中…', style: TextStyle(fontSize: 13, color: p.muted)),
      );
    }
    return RawScrollbar(
      controller: _scroll,
      thickness: 3,
      radius: const Radius.circular(4),
      thumbColor: p.muted.withValues(alpha: 0.4),
      child: ListView.builder(
        controller: _scroll,
        primary: false,
        padding: EdgeInsets.zero,
        itemExtent: widget.rowHeight,
        itemCount: widget.rows.length,
        itemBuilder: (_, i) {
          final row = widget.rows[i];
          final item = row.item;
          if (item.kind == 'divider') {
            return Row(
              children: [
                Expanded(child: Container(height: 1, color: p.line)),
                Padding(
                  padding: const EdgeInsets.symmetric(horizontal: 10),
                  child: Text(widget.en ? 'Compacted' : '已压缩', style: TextStyle(color: p.muted, fontSize: 11)),
                ),
                Expanded(child: Container(height: 1, color: p.line)),
              ],
            );
          }
          final selected = widget.selected == row.id;
          final tool = item.kind == 'tool' ? ui.ZiTraceTimeline.toolLabel(item) : null;
          final label = _episodeFirstLine(tool?.title ?? item.text);
          final icon = tool?.icon ?? (item.kind == 'reasoning_summary' ? 'brain' : 'chat');
          final failed = item.isError && !item.selfHealed;
          return ZiHoverTap(
            key: ValueKey('activity-${row.id}'),
            onTap: () => widget.onSelect(row.id),
            builder: (_, hover, _) {
              final color = failed
                  ? p.danger
                  : (selected || row.live)
                  ? p.brand
                  : hover
                  ? p.ink
                  : Color.lerp(p.ink, p.muted, 0.55)!;
              return Container(
                margin: const EdgeInsets.only(top: 3, bottom: 3, right: 6),
                padding: const EdgeInsets.symmetric(horizontal: 6),
                decoration: BoxDecoration(
                  color: selected
                      ? p.brand.withValues(alpha: 0.10)
                      : hover
                      ? p.hover
                      : null,
                  borderRadius: BorderRadius.circular(7),
                ),
                child: Row(
                  children: [
                    ZiIcon(icon, size: 14, color: color, strokeWidth: 1.6),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Text(
                        label.isEmpty ? item.attachments.firstOrNull?.title ?? '…' : label,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(fontSize: 13.2, color: color, fontWeight: selected ? FontWeight.w600 : FontWeight.w400),
                      ),
                    ),
                    if (failed || item.selfHealed)
                      Text(
                        failed ? (widget.en ? 'Failed' : '失败') : (widget.en ? 'Recovered' : '已自愈'),
                        style: TextStyle(color: color, fontSize: 11),
                      ),
                    if (row.live) ...[const SizedBox(width: 5), ZiIcon('clock', size: 12, color: color)],
                    if (hover || selected) ...[const SizedBox(width: 4), ZiIcon('chevron', size: 12, color: color)],
                  ],
                ),
              );
            },
          );
        },
      ),
    );
  }
}
