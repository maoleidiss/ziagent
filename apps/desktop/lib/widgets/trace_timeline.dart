import 'package:flutter/widgets.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart' as ui;

import '../protocol/models.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'selectable_area.dart';
import 'zi_controls.dart';

export '../protocol/models.dart' show ZiTraceRound;
export 'zi_controls.dart' show ZiDiffCounter, ZiRadialSpinner;

/// 桌面端思维链时间线（桥接 `ziagent_ui_core.ZiTraceTimeline` 与桌面端矢量图标/悬浮动效/滚动条/等宽字体）。
class ZiTraceTimeline extends StatelessWidget {
  const ZiTraceTimeline({
    super.key,
    required this.palette,
    required this.reasoning,
    required this.tools,
    this.rounds = const [],
    this.planningTools = const [],
    this.running = false,
    this.stopped = false,
    this.defaultExpanded = true,
    this.thoughtDefaultExpanded = false,
    this.elapsedMs,
    this.runStartedMs,
    this.fontScale = 1.0,
    this.onOpenArtifact,
    this.onOpenDiff,
    this.onOpenTerminal,
    this.onOpenAgent,
    this.onYieldActiveTool,
    this.onCopyText,
    this.activity,
    this.verified = false,
    this.subagents = const [],
    this.toolIntent = '',
    this.hideSummaryHeader = false,
    this.expandedMaxHeight = 264,
    this.unboundedBody = false,
    this.onStepTap,
    this.onThoughtTap,
  });

  final ZiDesignPalette palette;
  final String reasoning;
  final List<DisplayItem> tools;
  final List<ZiTraceRound> rounds;
  final List<DisplayItem> planningTools;
  final bool running, stopped, defaultExpanded, thoughtDefaultExpanded, verified;
  final int? elapsedMs, runStartedMs;
  final double fontScale;
  final void Function(ArtifactRef ref, String label)? onOpenArtifact;
  final ValueChanged<FileDiffView>? onOpenDiff;
  final VoidCallback? onOpenTerminal;
  final void Function(String agentId, String? label)? onOpenAgent;
  final VoidCallback? onYieldActiveTool;
  final ValueChanged<String>? onCopyText;
  final RunActivityView? activity;
  final List<SubagentView> subagents;
  final String toolIntent;
  final bool hideSummaryHeader;
  final double expandedMaxHeight;
  final bool unboundedBody;
  final ValueChanged<DisplayItem>? onStepTap;
  final ValueChanged<String>? onThoughtTap;

  @override
  Widget build(BuildContext context) => ui.ZiTraceTimeline(
        palette: palette.toUiPalette(),
        reasoning: reasoning,
        tools: tools,
        rounds: rounds,
        planningTools: planningTools,
        running: running,
        stopped: stopped,
        defaultExpanded: defaultExpanded,
        thoughtDefaultExpanded: thoughtDefaultExpanded,
        elapsedMs: elapsedMs,
        runStartedMs: runStartedMs,
        fontScale: fontScale,
        activity: activity,
        verified: verified,
        subagents: subagents,
        toolIntent: toolIntent,
        hideSummaryHeader: hideSummaryHeader,
        expandedMaxHeight: expandedMaxHeight,
        unboundedBody: unboundedBody,
        onStepTap: onStepTap,
        onThoughtTap: onThoughtTap,
        onOpenArtifact: onOpenArtifact,
        onOpenDiff: onOpenDiff,
        onOpenTerminal: onOpenTerminal,
        onOpenAgent: onOpenAgent,
        onYieldActiveTool: onYieldActiveTool,
        onCopyText: onCopyText,
        iconBuilder: (name, size, color) =>
            ZiIcon(name, size: size, color: color, strokeWidth: 1.55),
        chevronBuilder: (open, size, color) =>
            ziAnimatedChevron(open, size: size, color: color),
        hoverBuilder: ({
          required bool enabled,
          required double pressScale,
          required VoidCallback? onTap,
          required Widget Function(bool hovered) builder,
        }) =>
            ZiHoverTap(
          enabled: enabled,
          pressScale: enabled ? pressScale : null,
          onTap: onTap,
          builder: (_, hovered, _) => builder(hovered),
        ),
        diffCounterBuilder: (added, removed) =>
            ZiDiffCounter(added: added, removed: removed, palette: palette, compact: true),
        monoStyleBuilder: ({
          required double fontSize,
          FontWeight? fontWeight,
          required Color color,
          double? height,
        }) =>
            ZiTypography.mono(
          fontSize: fontSize,
          fontWeight: fontWeight,
          color: color,
          height: height,
        ),
        showThoughtScrollbar: true,
        showSubagentSummaryRows: false,
        diffOnlyForFileTools: true,
        includeBashBackgroundYield: false,
        selectionWrapper: (child) => ZiSelectableArea(child: child),
      );
}
