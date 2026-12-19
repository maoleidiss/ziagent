part of 'conversation_pane.dart';

/// 明细只接受一个事件，不能接收整轮工具或整组轨迹。
class _EpisodeDetail extends StatefulWidget {
  const _EpisodeDetail({
    super.key,
    required this.event,
    required this.palette,
    required this.prefs,
    required this.sessionId,
    required this.agents,
    required this.onOpenAgent,
    required this.onClose,
  });
  final ZiEpisodeEvent event;
  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final String? sessionId;
  final List<SubagentView> agents;
  final void Function(String, String?) onOpenAgent;
  final VoidCallback onClose;

  @override
  State<_EpisodeDetail> createState() => _EpisodeDetailState();
}

class _EpisodeDetailState extends State<_EpisodeDetail> {
  Future<String?>? _full;
  String? _request;

  @override
  Widget build(BuildContext context) => Consumer(
    builder: (context, ref, _) {
      final notifier = ref.read(workbenchProvider.notifier);
      final sid = widget.sessionId;
      final item = widget.event.item;
      final en = widget.prefs.language == 'en';
      final p = widget.palette;
      final art = item.textArtifact;
      final request = art == null || sid == null ? null : '$sid:${art.uri}';
      if (request != _request) {
        _request = request;
        _full = art != null && sid != null ? notifier.readTimelineText(sid, art) : null;
      }
      final thought = item.kind == 'reasoning_summary';
      final title = item.kind == 'user'
          ? (en ? 'Your message' : '我的消息')
          : thought
          ? (en ? 'Thought summary' : '思考摘要')
          : item.isMilestone
          ? (en ? 'Progress' : '阶段说明')
          : (en ? 'Response' : '回复');
      final ws = ref.read(workbenchProvider).sessionWorkspaces[sid] ?? ref.read(workbenchProvider).workspace;
      return FutureBuilder<String?>(
        key: ValueKey(request),
        future: _full,
        builder: (_, snap) {
          final text = snap.data ?? item.text;
          final loading = snap.connectionState == ConnectionState.waiting;
          final notice = loading
              ? Text(en ? 'Loading full text…' : '正在载入全文…', style: TextStyle(color: p.muted, fontSize: 12))
              : art != null && snap.data == null
              ? ZiButton(
                  label: en ? 'Excerpt only · Open original' : '当前为摘录 · 打开原文',
                  palette: p,
                  onTap: () => notifier.openArtifactPreview(art, sessionId: sid, label: item.kind == 'tool' ? item.name : title),
                )
              : null;
          if (item.kind == 'tool') return _tool(item, notifier, en, snap.data, notice);
          return _EpisodeSidePanel(
            title: item.elapsedMs == null ? title : '$title · ${ziFormatDuration(item.elapsedMs!)}',
            icon: thought ? 'brain' : 'chat',
            palette: p,
            prefs: widget.prefs,
            onClose: widget.onClose,
            onCopy: text.isEmpty || loading ? null : () => _copy(text, notifier, en),
            child: ListView(
              shrinkWrap: true,
              primary: false,
              padding: const EdgeInsets.fromLTRB(16, 14, 16, 18),
              children: [
                ?notice,
                if (text.isNotEmpty && item.kind == 'user')
                  ZiSelectableArea(
                    child: Text(text, style: ZiTypography.ui(fontSize: 13.4, height: 1.6, color: p.ink)),
                  )
                else if (text.isNotEmpty)
                  ZiSelectableArea(
                    child: ZiRichMarkdown(
                      data: text,
                      palette: p,
                      streaming: widget.event.live,
                      workspace: ws,
                      onTapImage: (src, alt, bytes) => notifier.openMarkdownImagePreview(src, alt, bytes, sessionId: sid),
                      onOpenLocalPath: (path) => notifier.openPathSmart(path, sessionId: sid),
                      localPathExists: (path) => notifier.localPathExists(path, sessionId: sid),
                      onCopyToast: notifier.showToast,
                    ),
                  ),
                if (item.attachments.isNotEmpty)
                  _buildUserAttachmentStrip(
                    attachments: item.attachments,
                    sessionId: sid,
                    palette: p,
                    lang: widget.prefs.language,
                    notifier: notifier,
                  ),
              ],
            ),
          );
        },
      );
    },
  );

  void _copy(String text, WorkbenchNotifier notifier, bool en) {
    Clipboard.setData(ClipboardData(text: text));
    notifier.showToast(en ? 'Copied' : '已复制');
  }

  Widget _tool(DisplayItem item, WorkbenchNotifier notifier, bool en, String? full, Widget? notice) {
    final p = widget.palette;
    final sid = widget.sessionId;
    final label = ui.ZiTraceTimeline.toolLabel(item);
    final cmd = item.arguments['command']?.toString() ?? '';
    final shell = item.name == 'bash' || item.name == 'bash_background';
    final args = Map.of(item.toJson()['arguments'] as Map)..remove('intent_summary');
    final params = args.isEmpty ? '' : const JsonEncoder.withIndent('  ').convert(args);
    var output = full ?? item.result ?? item.liveTail ?? '';
    String? exit;
    if (shell && output.trimLeft().startsWith('{')) {
      try {
        final result = jsonDecode(output);
        if (result is Map && result['job'] is Map && result['output'] is String) {
          exit = result['job']['exit_code']?.toString();
          output = result['output'] as String;
        }
      } on FormatException {
        // 部分旧会话只保存了工具输出摘录；保留可读部分，不虚构退出码。
      }
    }
    if (shell && exit == null) {
      final marker = RegExp(r'(?:^|\n)\[exit code (-?\d+)\]\s*$').firstMatch(output);
      if (marker != null) {
        exit = marker[1];
        output = output.substring(0, marker.start).trimRight();
      }
    }
    final diffs = item.isError ? const <FileDiffView>[] : ui.ziDiffViewsForToolItem(item);
    final hasDiff = diffs.any((f) => f.hunks.isNotEmpty);
    final targets = item.name == 'agent'
        ? extractAgentTargetsFromToolItem(item, knownSubagents: widget.agents)
        : const <({String agentId, String label})>[];
    final shortCommand = shell && cmd.isNotEmpty && cmd.length <= 36 && !cmd.contains('\n');
    final title = shortCommand ? '\$ $cmd' : label.title;
    final contents = [if (shell && cmd.isNotEmpty) cmd else if (params.isNotEmpty) params, if (output.isNotEmpty) output].join('\n\n');
    final status = exit != null
        ? 'exit $exit'
        : item.selfHealed
        ? (en ? 'Recovered' : '已自愈')
        : item.isError
        ? (en ? 'Failed' : '失败')
        : widget.event.live
        ? (en ? 'Running' : '运行中')
        : item.presentation?.outcome ?? (item.result != null ? (en ? 'Completed' : '已完成') : (en ? 'No result' : '暂无结果'));
    final color = item.isError && !item.selfHealed || exit != null && exit != '0'
        ? p.danger
        : widget.event.live
        ? p.brand
        : exit == '0'
        ? p.success
        : p.muted;
    Widget block(String heading, String value) => Padding(
      padding: const EdgeInsets.only(bottom: 15),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (heading.isNotEmpty) ...[
            Text(
              heading,
              style: TextStyle(fontSize: 11.5, color: p.muted, fontWeight: FontWeight.w600),
            ),
            const SizedBox(height: 6),
          ],
          ZiSelectableArea(
            child: Text(value, style: ZiTypography.mono(fontSize: 12.4, color: p.ink, height: 1.6)),
          ),
        ],
      ),
    );
    return _EpisodeSidePanel(
      title: title,
      palette: p,
      prefs: widget.prefs,
      icon: label.icon,
      onClose: widget.onClose,
      onCopy: contents.isEmpty || notice != null ? null : () => _copy(contents, notifier, en),
      command: shortCommand ? cmd : null,
      footer: Padding(
        padding: const EdgeInsets.fromLTRB(14, 4, 8, 8),
        child: Row(
          children: [
            Container(
              width: 6,
              height: 6,
              decoration: BoxDecoration(color: color, shape: BoxShape.circle),
            ),
            const SizedBox(width: 7),
            Expanded(
              child: Text(
                exit == null ? '${item.name} · $status' : status,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: ZiTypography.mono(fontSize: 11.8, color: p.muted),
              ),
            ),
            if (shell)
              ZiIconButton(
                icon: label.icon,
                size: 24,
                iconSize: 14,
                palette: p,
                tooltip: en ? 'Terminal' : '终端',
                onTap: () => notifier.openTerminalPreview(sessionId: sid),
              ),
          ],
        ),
      ),
      child: ListView(
        shrinkWrap: true,
        primary: false,
        padding: const EdgeInsets.fromLTRB(15, 12, 15, 0),
        children: [
          ?notice,
          if (shell && cmd.isNotEmpty && !shortCommand)
            block(en ? 'Command' : '命令', cmd)
          else if (!shortCommand && params.isNotEmpty && !hasDiff)
            block(en ? 'Arguments' : '调用参数', params),
          if (hasDiff)
            Padding(
              padding: const EdgeInsets.only(bottom: 12),
              child: ui.ZiLineDiffView(
                files: diffs,
                palette: p.toUiPalette(),
                showFileHeaders: true,
                textSelectionWrapper: (child) => ZiSelectableArea(child: child),
              ),
            ),
          if (item.ptcSteps.isNotEmpty)
            block(en ? 'Subcalls' : '内部调用', item.ptcSteps.map((s) => '${s.name} ×${s.count} · ${s.status}').join('\n')),
          if (output.isNotEmpty)
            block(
              shortCommand
                  ? ''
                  : en
                  ? 'Output'
                  : '输出',
              output,
            ),
          if (item.attachments.isNotEmpty)
            _buildUserAttachmentStrip(
              attachments: item.attachments,
              sessionId: sid,
              palette: p,
              lang: widget.prefs.language,
              notifier: notifier,
            ),
          Wrap(
            spacing: 10,
            runSpacing: 8,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              if (shell && widget.event.live && item.name == 'bash')
                ZiButton(
                  palette: p,
                  label: en ? 'Background' : '转后台',
                  onTap: () => notifier.yieldActiveTool(sessionId: sid),
                ),
              if (item.artifact != null)
                ZiButton(
                  palette: p,
                  label: en ? 'Open artifact' : '查看产物',
                  onTap: () => notifier.openArtifactPreview(item.artifact!, sessionId: sid),
                ),
              for (final a in targets)
                ZiButton(
                  palette: p,
                  label: a.label.isEmpty ? (en ? 'Subagent' : '子会话') : a.label,
                  onTap: () => widget.onOpenAgent(a.agentId, a.label),
                ),
            ],
          ),
        ],
      ),
    );
  }
}
