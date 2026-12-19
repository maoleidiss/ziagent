import 'package:flutter/widgets.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';

import 'rich_markdown.dart';
import 'trace_timeline.dart';
import 'ui_palette.dart';

/// 跨端共享交付产物列表卡片（支持图片/文档图标、体积与 `+N / -M` 变更统计，桌面与手机共用）。
class ZiDeliverableListCard extends StatelessWidget {
  const ZiDeliverableListCard({
    super.key,
    required this.entries,
    required this.palette,
    this.onTapEntry,
    this.compact = false,
    this.showHeader = false,
    this.headerTitle,
    this.iconBuilder,
    this.cardWrapper,
    this.rowWrapper,
    this.trailingBuilder,
    this.monoStyle,
  });

  final List<({ArtifactRef art, String label, int added, int removed})> entries;
  final ZiUiPalette palette;
  final void Function(ArtifactRef art, String label)? onTapEntry;
  final bool compact;
  final bool showHeader;
  final String? headerTitle;
  final Widget Function(String name, double size, Color color)? iconBuilder;
  final Widget Function(Widget child)? cardWrapper;
  final Widget Function(VoidCallback? onTap, Widget Function(bool hovered) builder)? rowWrapper;
  final Widget Function(bool hovered)? trailingBuilder;
  final TextStyle? monoStyle;

  Widget _icon(String name, double size, Color color) =>
      iconBuilder?.call(name, size, color) ??
      Text(name == 'image' ? '▣' : '▤', style: TextStyle(fontSize: size, height: 1, color: color));

  Widget _diffCount(int added, int removed, ZiUiPalette p) => Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          if (added > 0)
            Text(
              '+$added',
              style: (monoStyle ?? const TextStyle(fontFamily: 'monospace'))
                  .copyWith(fontSize: 10.6, fontWeight: FontWeight.w700, color: p.accentGreen),
            ),
          if (added > 0 && removed > 0) const SizedBox(width: 4),
          if (removed > 0)
            Text(
              '-$removed',
              style: (monoStyle ?? const TextStyle(fontFamily: 'monospace'))
                  .copyWith(fontSize: 10.6, fontWeight: FontWeight.w700, color: p.dangerRed),
            ),
        ],
      );

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final body = Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (showHeader)
          Padding(
            padding: const EdgeInsets.fromLTRB(11, 8, 11, 6),
            child: Text(
              headerTitle ?? '交付产物 (${entries.length})',
              style: TextStyle(fontSize: 11.8, fontWeight: FontWeight.w700, color: p.fgMuted),
            ),
          ),
        for (var i = 0; i < entries.length; i++) ...[
          if (i > 0 || showHeader) Container(height: 0.6, color: p.borderSubtle),
          Builder(
            builder: (_) {
              final e = entries[i];
              final isImg = e.art.mediaType.startsWith('image/');
              final iconName = isImg ? 'image' : 'doc';
              final onTap = onTapEntry == null ? null : () => onTapEntry!(e.art, e.label);
              Widget buildRow(bool hovered) => Container(
                    padding: EdgeInsets.symmetric(horizontal: compact ? 11 : 13, vertical: compact ? 8 : 10),
                    color: hovered ? p.resolvedHover : const Color(0x00000000),
                    child: Row(
                      children: [
                        if (compact)
                          _icon(iconName, 14, p.brand)
                        else
                          Container(
                            width: 30,
                            height: 30,
                            decoration: BoxDecoration(color: p.brandSoft, borderRadius: BorderRadius.circular(8)),
                            child: Center(child: _icon(iconName, 15, p.brand)),
                          ),
                        SizedBox(width: compact ? 8 : 10),
                        Expanded(
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Text(
                                e.label,
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                                style: TextStyle(fontSize: compact ? 12.0 : 12.8, fontWeight: FontWeight.w600, color: p.fg),
                              ),
                              if (!compact) const SizedBox(height: 1),
                              Text(
                                '${e.art.mediaType} · ${(e.art.bytes / 1024).toStringAsFixed(1)} KB',
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                                style: (monoStyle ?? const TextStyle(fontFamily: 'monospace'))
                                    .copyWith(fontSize: compact ? 10.2 : 10.6, color: p.fgMuted),
                              ),
                            ],
                          ),
                        ),
                        if (e.added > 0 || e.removed > 0) ...[
                          const SizedBox(width: 8),
                          _diffCount(e.added, e.removed, p),
                        ],
                        if (trailingBuilder != null) ...[
                          const SizedBox(width: 8),
                          trailingBuilder!(hovered),
                        ],
                      ],
                    ),
                  );
              if (rowWrapper != null) return rowWrapper!(onTap, buildRow);
              return GestureDetector(onTap: onTap, behavior: HitTestBehavior.opaque, child: buildRow(false));
            },
          ),
        ],
      ],
    );
    if (cardWrapper != null) return cardWrapper!(body);
    return Container(
      margin: const EdgeInsets.only(top: 6, bottom: 6),
      decoration: BoxDecoration(
        color: p.surfaceElevated,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: p.borderSubtle),
      ),
      clipBehavior: Clip.antiAlias,
      child: body,
    );
  }
}

/// 跨端共享子代理详情与转录视图（目标、运行态思维链、工具记录、交付报告与产物）。
class ZiSubagentDetailBody extends StatelessWidget {
  const ZiSubagentDetailBody({
    super.key,
    required this.subagent,
    required this.palette,
    this.fontScale = 1.0,
    this.thoughtDefaultExpanded = false,
    this.onOpenDiff,
    this.onOpenArtifact,
    this.onOpenUrl,
    this.onCopyToast,
    this.iconBuilder,
    this.chevronBuilder,
    this.horizontalScrollWrapper,
  });

  final SubagentView subagent;
  final ZiUiPalette palette;
  final double fontScale;
  final bool thoughtDefaultExpanded;
  final ValueChanged<FileDiffView>? onOpenDiff;
  final void Function(ArtifactRef ref, String label)? onOpenArtifact;
  final ValueChanged<String>? onOpenUrl;
  final ValueChanged<String>? onCopyToast;
  final Widget Function(String name, double size, Color color)? iconBuilder;
  final Widget Function(bool open, double size, Color color)? chevronBuilder;
  final Widget Function(bool isHorizontalOverflowing, Widget child)? horizontalScrollWrapper;

  Widget _md(String text, {bool streaming = false}) => ZiRichMarkdown(
        data: text,
        palette: palette,
        fontScale: fontScale,
        streaming: streaming,
        onOpenUrl: onOpenUrl,
        onCopyToast: onCopyToast,
        horizontalScrollWrapper: horizontalScrollWrapper,
      );

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final sub = subagent;
    final statusCol = sub.error != null || sub.status == 'failed'
        ? p.dangerRed
        : (sub.busy ? p.brand : p.accentGreen);
    final statusText = sub.error != null || sub.status == 'failed'
        ? '异常'
        : (sub.busy ? '运行中' : '已完成');
    final turns = sub.items.isNotEmpty
        ? ziGroupDisplayTurns(sub.items, isStoppedText: ziIsStoppedMarkerText)
        : const <ZiGroupedTurn>[];
    final canMergeLive = sub.busy && turns.isNotEmpty && turns.last.canMergeIntoLive;
    final settledTurns = canMergeLive ? turns.sublist(0, turns.length - 1) : turns;
    final liveTools = sub.activeToolItems.isNotEmpty
        ? sub.activeToolItems
        : [for (var i = 0; i < sub.activeTools.length; i++) DisplayItem(kind: 'tool', name: sub.activeTools[i], callId: 'sub_${sub.agentId}_$i')];
    final liveMerge = sub.busy
        ? ziMergeLiveTrace(
            settled: canMergeLive ? turns.last : null,
            busy: sub.busy,
            partialText: sub.partialText,
            partialReasoning: sub.partialReasoningSummary,
            activeTools: liveTools,
            elapsedSecs: sub.elapsedSecs,
          )
        : null;
    final visibleArtifacts = [
      for (final art in sub.artifacts)
        if (isDeliverableArtifactRef(art.reference))
          (
            art: art.reference,
            label: art.source.isNotEmpty ? '${art.source} · ${art.reference.id}' : art.reference.id,
            added: 0,
            removed: 0,
          ),
    ];

    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Wrap(
          spacing: 6,
          runSpacing: 4,
          crossAxisAlignment: WrapCrossAlignment.center,
          children: [
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
              decoration: BoxDecoration(color: statusCol.withValues(alpha: 0.14), borderRadius: BorderRadius.circular(999)),
              child: Text(statusText, style: TextStyle(fontSize: 10.6, fontWeight: FontWeight.w700, color: statusCol)),
            ),
            if (sub.elapsedSecs > 0)
              Text(ziFormatDuration(sub.elapsedSecs * 1000), style: TextStyle(fontFamily: 'monospace', fontSize: 10.8, color: p.fgMuted)),
            if (sub.turns > 0)
              Text('${sub.turns} 次', style: TextStyle(fontFamily: 'monospace', fontSize: 10.8, color: p.fgMuted)),
            if (sub.tokens != null && sub.tokens! > 0)
              Text('${ziFmtTokens(sub.tokens!)} tok', style: TextStyle(fontFamily: 'monospace', fontSize: 10.8, color: p.fgMuted)),
          ],
        ),
        if (sub.goal.trim().isNotEmpty || sub.request.trim().isNotEmpty) ...[
          const SizedBox(height: 8),
          Container(
            padding: const EdgeInsets.all(10),
            decoration: BoxDecoration(
              color: p.surfaceSubtle,
              borderRadius: BorderRadius.circular(10),
              border: Border.all(color: p.borderSubtle),
            ),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(
                  sub.goal.trim().isNotEmpty ? sub.goal.trim() : sub.request.trim(),
                  style: TextStyle(fontSize: 12.4, height: 1.45, color: p.fg),
                ),
                if (sub.acceptance.isNotEmpty) ...[
                  const SizedBox(height: 5),
                  for (final acc in sub.acceptance)
                    Text('✓ $acc', style: TextStyle(fontSize: 11.2, height: 1.4, color: p.fgMuted)),
                ],
              ],
            ),
          ),
        ],
        const SizedBox(height: 10),
        if (settledTurns.isNotEmpty)
          for (final t in settledTurns)
            if (t.isUser && (t.userItem?.text.trim().isNotEmpty ?? false))
              Padding(
                padding: const EdgeInsets.only(bottom: 8),
                child: Container(
                  padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 7),
                  decoration: BoxDecoration(color: p.brandSoft, borderRadius: BorderRadius.circular(10)),
                  child: Text(t.userItem!.text.trim(), style: TextStyle(fontSize: 12.2, height: 1.45, color: p.fg)),
                ),
              )
            else ...[
              if (t.reasoning.trim().isNotEmpty || t.tools.isNotEmpty || t.rounds.isNotEmpty || t.stopped)
                ZiTraceTimeline(
                  palette: p,
                  reasoning: t.reasoning,
                  tools: t.tools,
                  rounds: t.rounds,
                  running: false,
                  stopped: t.stopped,
                  defaultExpanded: true,
                  thoughtDefaultExpanded: thoughtDefaultExpanded,
                  elapsedMs: t.elapsedMs,
                  fontScale: fontScale,
                  iconBuilder: iconBuilder,
                  chevronBuilder: chevronBuilder,
                  onOpenDiff: onOpenDiff,
                  onOpenArtifact: onOpenArtifact,
                ),
              for (final r in t.responses)
                if (r.text.trim().isNotEmpty) Padding(padding: const EdgeInsets.only(bottom: 8), child: _md(r.text)),
            ]
        else ...[
          for (final h in sub.handoffs)
            if (h.summary.trim().isNotEmpty) Padding(padding: const EdgeInsets.only(bottom: 8), child: _md(h.summary.trim())),
          if (sub.report.trim().isNotEmpty && !sub.handoffs.any((h) => h.summary.trim() == sub.report.trim()))
            Padding(padding: const EdgeInsets.only(bottom: 8), child: _md(sub.report.trim())),
        ],
        if (liveMerge != null) ...[
          if (liveMerge.reasoning.isNotEmpty || liveMerge.tools.isNotEmpty || liveMerge.running)
            ZiTraceTimeline(
              palette: p,
              reasoning: liveMerge.reasoning,
              tools: liveMerge.tools,
              rounds: liveMerge.rounds,
              running: liveMerge.running,
              defaultExpanded: true,
              thoughtDefaultExpanded: thoughtDefaultExpanded,
              elapsedMs: liveMerge.elapsedMs,
              runStartedMs: sub.activeSince > 0 ? sub.activeSince * 1000 : null,
              fontScale: fontScale,
              iconBuilder: iconBuilder,
              chevronBuilder: chevronBuilder,
              onOpenDiff: onOpenDiff,
              onOpenArtifact: onOpenArtifact,
            ),
          if (sub.partialText.trim().isNotEmpty) _md('${sub.partialText} ▍', streaming: true),
        ],
        if (sub.error != null && sub.error!.trim().isNotEmpty)
          Container(
            margin: const EdgeInsets.only(top: 6),
            padding: const EdgeInsets.all(10),
            decoration: BoxDecoration(
              color: p.dangerRed.withValues(alpha: 0.10),
              borderRadius: BorderRadius.circular(10),
              border: Border.all(color: p.dangerRed.withValues(alpha: 0.35)),
            ),
            child: Text(sub.error!.trim(), style: TextStyle(fontSize: 12.0, height: 1.45, color: p.dangerRed)),
          ),
        if (!sub.busy && visibleArtifacts.isNotEmpty)
          ZiDeliverableListCard(
            entries: visibleArtifacts,
            palette: p,
            compact: true,
            showHeader: true,
            iconBuilder: iconBuilder,
            onTapEntry: onOpenArtifact,
          ),
      ],
    );
  }
}
