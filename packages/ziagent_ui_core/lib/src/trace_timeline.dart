import 'dart:convert';
import 'dart:math' as math;

import 'package:flutter/gestures.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/widgets.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';

import 'diff_hunk_view.dart';
import 'motion_widgets.dart';
import 'ui_palette.dart';

part 'trace_thought_block.dart';

/// 跨端共享思维链 & 工具执行时间线（与桌面端 `ZiTraceTimeline` 1:1 语义对齐）：
/// - 思考轮次 -> 工具步骤同级左轨时间线 + `_TraceThoughtBlock` 流式单行翻滚 Ticker & 164px 限高滚动视口；
/// - 运行态轻扫光 + `ZiLiveElapsedTimer`；全部步行始终渲染（高度上限滚动框收纳，框内滚动查看）、自愈错误静默收敛、意图摘要 L0 与 L1-L2 渐进披露。
class ZiTraceTimeline extends StatefulWidget {
  const ZiTraceTimeline({
    super.key,
    required this.palette,
    required this.reasoning,
    required this.tools,
    this.rounds = const [],
    this.planningTools = const [],
    this.running = false,
    this.stopped = false,
    this.defaultExpanded = false,
    this.thoughtDefaultExpanded = false,
    this.collapseSelfHealedErrors = true,
    this.elapsedMs,
    this.runStartedMs,
    this.fontScale = 1.0,
    this.activity,
    this.verified = false,
    this.subagents = const [],
    this.toolIntent = '',
    this.onOpenArtifact,
    this.onOpenDiff,
    this.onOpenTerminal,
    this.onOpenAgent,
    this.onYieldActiveTool,
    this.onCopyText,
    this.iconBuilder,
    this.chevronBuilder,
    this.hoverBuilder,
    this.diffCounterBuilder,
    this.monoStyleBuilder,
    this.selectionWrapper,
    this.showThoughtScrollbar = false,
    this.showSubagentSummaryRows = true,
    this.diffOnlyForFileTools = false,
    this.includeBashBackgroundYield = true,
    this.hideSummaryHeader = false,
    this.expandedMaxHeight = 264,
    this.unboundedBody = false,
    this.onStepTap,
    this.onThoughtTap,
  });

  final ZiUiPalette palette;
  final String reasoning;
  final List<DisplayItem> tools;
  final List<ZiTraceRound> rounds;
  final List<DisplayItem> planningTools;
  final bool running;
  final bool stopped;
  final bool defaultExpanded;
  final bool thoughtDefaultExpanded;
  final bool collapseSelfHealedErrors;
  final int? elapsedMs;
  final int? runStartedMs;
  final double fontScale;
  final RunActivityView? activity;
  final bool verified;
  final List<SubagentView> subagents;
  final String toolIntent;
  final void Function(ArtifactRef ref, String label)? onOpenArtifact;
  final ValueChanged<FileDiffView>? onOpenDiff;
  final VoidCallback? onOpenTerminal;
  final void Function(String agentId, String? label)? onOpenAgent;
  final VoidCallback? onYieldActiveTool;
  final ValueChanged<String>? onCopyText;
  final ZiTraceIconBuilder? iconBuilder;
  final ZiTraceChevronBuilder? chevronBuilder;
  final ZiTraceHoverBuilder? hoverBuilder;
  final Widget Function(int added, int removed)? diffCounterBuilder;
  final ZiTraceMonoStyleBuilder? monoStyleBuilder;
  final Widget Function(Widget child)? selectionWrapper;
  final bool showThoughtScrollbar;
  final bool showSubagentSummaryRows;
  final bool diffOnlyForFileTools;
  final bool includeBashBackgroundYield;
  final bool hideSummaryHeader;
  final double expandedMaxHeight;
  final bool unboundedBody;
  final ValueChanged<DisplayItem>? onStepTap;
  final ValueChanged<String>? onThoughtTap;

  /// 只取单行索引需要的显示信息，不构造轨迹面板或其展开状态。
  static ({String icon, String title}) toolLabel(DisplayItem item) {
    final info = _ZiTraceTimelineState._resolveSemanticTool(item);
    return (
      icon: _ZiTraceTimelineState._iconForCategory(info.category, item.name),
      title: info.summary.isNotEmpty ? info.summary : '${info.action} ${info.target}'.trim(),
    );
  }

  @override
  State<ZiTraceTimeline> createState() => _ZiTraceTimelineState();
}

class _ZiTraceTimelineState extends State<ZiTraceTimeline> {
  late bool _expanded;
  bool _userToggled = false;
  final ScrollController _traceScrollCtrl = ScrollController();
  bool _tracePinBottom = true;
  late final ZiSteppedAnimation _spin;
  final Set<String> _openStepIds = {};
  final Set<String> _runningThoughtOpen = {};
  final Map<String, bool> _settledThoughtOverrides = {};

  Color get _activeColor =>
      widget.palette.fg.withValues(alpha: widget.palette.isDark ? 0.88 : 0.84);
  Color get _settledColor =>
      widget.palette.fg.withValues(alpha: widget.palette.isDark ? 0.58 : 0.56);
  Color get _metaColor =>
      widget.palette.fg.withValues(alpha: widget.palette.isDark ? 0.42 : 0.44);
  Color get _railColor =>
      widget.palette.fg.withValues(alpha: widget.palette.isDark ? 0.12 : 0.10);
  Color get _hoverWash =>
      widget.palette.fg.withValues(alpha: widget.palette.isDark ? 0.045 : 0.034);
  Color get _detailWash =>
      widget.palette.fg.withValues(alpha: widget.palette.isDark ? 0.036 : 0.026);

  @override
  void initState() {
    super.initState();
    _expanded = widget.defaultExpanded || widget.running;
    _spin = ZiSteppedAnimation(periodMs: 1400);
    _traceScrollCtrl.addListener(() {
      if (!_traceScrollCtrl.hasClients) return;
      final pos = _traceScrollCtrl.position;
      _tracePinBottom = pos.pixels >= pos.maxScrollExtent - 64;
    });
    if (widget.running) _spin.start();
  }

  @override
  void didUpdateWidget(covariant ZiTraceTimeline oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.running != oldWidget.running) {
      if (widget.running) {
        if (!_userToggled) _expanded = true;
        _spin.start();
      } else {
        _spin.stop();
        if (!_userToggled && !widget.defaultExpanded && !widget.stopped) {
          _expanded = false;
        }
      }
    } else if (widget.defaultExpanded != oldWidget.defaultExpanded && !_userToggled) {
      _expanded = widget.defaultExpanded;
    }
  }

  void _pinTraceToBottomIfNear() {
    if (!widget.running || !_expanded || !_tracePinBottom) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || !_traceScrollCtrl.hasClients) return;
      _traceScrollCtrl.jumpTo(_traceScrollCtrl.position.maxScrollExtent);
    });
  }
  
  @override
  void dispose() {
    _spin.dispose();
    _traceScrollCtrl.dispose();
    super.dispose();
  }

  Widget _icon(String name, double size, Color color) => widget.iconBuilder != null
      ? widget.iconBuilder!(name, size, color)
      : _TraceGlyph(name, size: size, color: color);

  Widget _chevron(bool open, double size, Color color) =>
      widget.chevronBuilder != null
          ? widget.chevronBuilder!(open, size, color)
          : _TraceAnimatedChevron(open: open, size: size, color: color);

  TextStyle _mono(double size, Color color,
          {FontWeight? fontWeight, double? height}) =>
      widget.monoStyleBuilder != null
          ? widget.monoStyleBuilder!(
              fontSize: size,
              fontWeight: fontWeight,
              color: color,
              height: height,
            )
          : TextStyle(
              fontFamily: 'monospace',
              fontSize: size,
              fontWeight: fontWeight,
              color: color,
              height: height,
            );

  Widget _wrapHover({
    required bool enabled,
    required double pressScale,
    required VoidCallback? onTap,
    required Widget Function(bool hovered) builder,
  }) =>
      widget.hoverBuilder != null
          ? widget.hoverBuilder!(
              enabled: enabled,
              pressScale: pressScale,
              onTap: onTap,
              builder: builder,
            )
          : GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTap: enabled ? onTap : null,
              child: builder(false),
            );

  Widget _leadGlyph({
    required bool isRunning,
    required bool hasErr,
    required double size,
    String idleIcon = 'brain',
    Color? idleColor,
  }) {
    final p = widget.palette;
    if (isRunning) {
      return ZiRadialSpinner(animation: _spin, color: _activeColor, size: size);
    }
    if (hasErr) {
      return _icon('alert', size, p.dangerRed);
    }
    return _icon(idleIcon, size, idleColor ?? _settledColor);
  }

  @override
  Widget build(BuildContext context) {
    _pinTraceToBottomIfNear();
    final p = widget.palette;
    final allTools = [...widget.tools, ...widget.planningTools];
    final errCount = allTools.where((t) => t.isError && !t.selfHealed).length;
    final healedCount = allTools.where((t) => t.selfHealed).length;
    final hasErr = errCount > 0;
    final toolCount = allTools.length;
    final rawLiveLabel =
        (widget.activity != null && widget.activity!.label.trim().isNotEmpty)
            ? widget.activity!.label.trim()
            : '正在思考';
    final liveLabel = switch (rawLiveLabel) {
      '正在分析' || '正在分析请求' || '正在分析工具结果' => '正在思考',
      _ => rawLiveLabel,
    };

    final String? durValue =
        (!widget.running && widget.elapsedMs != null && widget.elapsedMs! > 0)
            ? ziFormatDuration(widget.elapsedMs!, tenthsBelowMinute: true)
            : null;

    final hasAnyThought = widget.reasoning.trim().isNotEmpty ||
        widget.rounds.any((r) => r.thought.trim().isNotEmpty);
    final thinkCount = widget.rounds.isNotEmpty
        ? (hasAnyThought
            ? widget.rounds
                .where((r) => r.thought.trim().isNotEmpty || r.running)
                .length
            : 0)
        : (widget.reasoning.trim().isNotEmpty ? 1 : 0);

    final hasBodyContent = widget.rounds.isNotEmpty ||
        widget.reasoning.trim().isNotEmpty ||
        widget.tools.isNotEmpty ||
        widget.planningTools.isNotEmpty ||
        (widget.showSubagentSummaryRows && widget.subagents.isNotEmpty);

    InlineSpan hop(String txt, {String suffix = '', TextStyle? style}) =>
        WidgetSpan(
          alignment: PlaceholderAlignment.middle,
          child: ZiHopNumber(
            text: txt,
            suffix: suffix,
            style: style ??
                TextStyle(
                  fontSize: 12.2 * widget.fontScale,
                  fontWeight: FontWeight.w500,
                  color: _settledColor,
                  height: 1.35,
                ),
          ),
        );

    var readCount = 0;
    var editCount = 0;
    var searchCount = 0;
    var cmdCount = 0;
    var scriptCount = 0;
    var ptcSubcallTotal = 0;
    final ptcCatCounts = <String, int>{};
    var agentCount = 0;
    var otherCount = 0;
    String? primaryEditTarget;
    for (final item in allTools) {
      switch (item.name) {
        case 'read' || 'artifact':
          readCount++;
        case 'edit' || 'write':
          editCount++;
          if (primaryEditTarget == null) {
            final t = _resolveSemanticTool(item).target;
            if (t.isNotEmpty) primaryEditTarget = t;
          }
        case 'search' ||
              'code_nav' ||
              'web_search' ||
              'web_fetch' ||
              'arxiv_search' ||
              'tool_search' ||
              'memory':
          searchCount++;
        case 'bash' || 'bash_background':
          cmdCount++;
        case 'ptc':
          scriptCount++;
          for (final st in item.ptcSteps) {
            final c = st.count < 1 ? 1 : st.count;
            ptcSubcallTotal += c;
            final label = _ptcCategoryLabel(st.name);
            ptcCatCounts[label] = (ptcCatCounts[label] ?? 0) + c;
          }
        case 'agent':
          agentCount++;
        default:
          otherCount++;
      }
    }

    final ptcCatDetail = () {
      final entries = ptcCatCounts.entries.toList()..sort((a, b) => b.value.compareTo(a.value));
      return entries.take(3).map((e) => '${e.key} ${e.value}').join(' · ');
    }();

    Widget buildSummaryHeader(bool hovered) {
      final textColor =
          (widget.running || hovered) ? _activeColor : _settledColor;
      final metaCol = hovered ? _settledColor : _metaColor;
      final summaryStyle = TextStyle(
        fontSize: (widget.hoverBuilder != null ? 12.4 : 12.2) * widget.fontScale,
        fontWeight: FontWeight.w500,
        color: textColor,
        height: 1.35,
      );
      final metaStyle = summaryStyle.copyWith(
        fontWeight: FontWeight.w400,
        color: metaCol,
      );
      final settledClauses = <List<InlineSpan>>[
        if (thinkCount > 0) [const TextSpan(text: '思考 '), hop('$thinkCount', style: summaryStyle), const TextSpan(text: ' 次')],
        if (readCount > 0) [const TextSpan(text: '读取 '), hop('$readCount', style: summaryStyle), const TextSpan(text: ' 个文件')],
        if (editCount > 0)
          [
            const TextSpan(text: '修改 '),
            hop('$editCount', style: summaryStyle),
            TextSpan(
              text: (editCount == 1 && primaryEditTarget != null && primaryEditTarget.length <= 22)
                  ? ' 个文件 ($primaryEditTarget)'
                  : ' 个文件',
            ),
          ],
        if (searchCount > 0) [const TextSpan(text: '搜索 '), hop('$searchCount', style: summaryStyle), const TextSpan(text: ' 次')],
        if (cmdCount > 0) [const TextSpan(text: '运行 '), hop('$cmdCount', style: summaryStyle), const TextSpan(text: ' 条命令')],
        if (scriptCount > 0) [
          TextSpan(text: ptcSubcallTotal > 0 ? 'PTC 编排 · 调用 ' : 'PTC 运行脚本 '),
          hop('${ptcSubcallTotal > 0 ? ptcSubcallTotal : scriptCount}', style: summaryStyle),
          TextSpan(text: ptcSubcallTotal > 0 ? ' 个工具${ptcCatDetail.isEmpty ? '' : '（$ptcCatDetail）'}' : ' 次'),
        ],
        if (agentCount > 0) [const TextSpan(text: '子代理 '), hop('$agentCount', style: summaryStyle), const TextSpan(text: ' 次')],
        if (otherCount > 0) [const TextSpan(text: '调用 '), hop('$otherCount', style: summaryStyle), const TextSpan(text: ' 个工具')],
      ];

      final spans = <InlineSpan>[
        if (widget.running) ...[
          WidgetSpan(
            alignment: PlaceholderAlignment.middle,
            child: _MistShimmer(
              animation: _spin,
              baseColor: _settledColor,
              highlightColor: _activeColor,
              text: liveLabel,
              style: summaryStyle,
            ),
          ),
          TextSpan(text: ' (', style: metaStyle),
          WidgetSpan(
            alignment: PlaceholderAlignment.middle,
            child: ZiLiveElapsedTimer(
              running: widget.running,
              elapsedMs: widget.elapsedMs,
              runStartedMs: widget.runStartedMs,
              style: summaryStyle.copyWith(
                fontFeatures: const [FontFeature.tabularFigures()],
                color: textColor,
              ),
            ),
          ),
          TextSpan(text: ')', style: metaStyle),
          if (thinkCount > 0) ...[
            TextSpan(text: ' · 思考 ', style: metaStyle),
            hop('$thinkCount', style: metaStyle),
            TextSpan(text: ' 次', style: metaStyle),
          ],
          if (toolCount > 0) ...[
            TextSpan(text: ' · 调用 ', style: metaStyle),
            hop('$toolCount', style: metaStyle),
            TextSpan(text: ' 次工具', style: metaStyle),
          ],
        ] else ...[
          if (widget.stopped) ...[
            TextSpan(text: '已停止', style: summaryStyle),
            if (settledClauses.isNotEmpty || durValue != null)
              TextSpan(text: ' · ', style: metaStyle),
          ],
          for (var ci = 0; ci < settledClauses.length; ci++) ...[
            if (ci > 0) const TextSpan(text: '，'),
            ...settledClauses[ci],
          ],
          if (durValue != null) ...[
            if (settledClauses.isNotEmpty) TextSpan(text: ' · ', style: metaStyle),
            hop(durValue, style: settledClauses.isEmpty ? summaryStyle : metaStyle),
          ],
          if (!widget.stopped &&
              settledClauses.isEmpty &&
              durValue == null &&
              errCount == 0)
            const TextSpan(text: '思考过程'),
        ],
        if (errCount > 0) ...[
          TextSpan(text: ' · 含 ', style: metaStyle.copyWith(color: p.dangerRed)),
          hop('$errCount', style: summaryStyle.copyWith(color: p.dangerRed)),
          TextSpan(text: ' 项失败', style: metaStyle.copyWith(color: p.dangerRed)),
        ] else if (!widget.running && healedCount > 0 && !widget.collapseSelfHealedErrors) ...[
          TextSpan(text: ' · 已自愈 ', style: metaStyle),
          hop('$healedCount', style: metaStyle),
        ],
        if (!widget.running && !widget.stopped && widget.verified && !hasErr) ...[
          TextSpan(text: ' · ', style: metaStyle),
          TextSpan(
            text: '✓ 已验证',
            style: metaStyle.copyWith(
              color: p.fg.withValues(alpha: p.isDark ? 0.62 : 0.58),
              fontWeight: FontWeight.w500,
            ),
          ),
        ],
      ];

      final row = Row(
        mainAxisSize:
            widget.hoverBuilder != null ? MainAxisSize.min : MainAxisSize.max,
        children: [
          _leadGlyph(
            isRunning: widget.running,
            hasErr: hasErr,
            size: 14.0,
            idleIcon: 'brain',
            idleColor: hovered ? _activeColor : _settledColor,
          ),
          const SizedBox(width: 7),
          Flexible(
            child: Text.rich(
              TextSpan(style: summaryStyle, children: spans),
              maxLines: 2,
              overflow: TextOverflow.ellipsis,
            ),
          ),
          if (hasBodyContent) ...[
            const SizedBox(width: 6),
            AnimatedOpacity(
              duration: const Duration(milliseconds: 140),
              opacity: _expanded ? 0.92 : 0.68,
              child: _chevron(
                _expanded,
                12.0,
                hovered ? _activeColor : metaCol,
              ),
            ),
          ],
        ],
      );

      if (widget.hoverBuilder == null) {
        return Padding(
          padding: const EdgeInsets.symmetric(vertical: 4),
          child: row,
        );
      }
      return AnimatedContainer(
        duration: const Duration(milliseconds: 55),
        curve: const Cubic(0.23, 1.0, 0.32, 1.0),
        padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 3.5),
        transform: Matrix4.translationValues(-6, 0, 0),
        decoration: BoxDecoration(
          color: hovered ? _hoverWash : _hoverWash.withValues(alpha: 0.0),
          borderRadius: BorderRadius.circular(7),
        ),
        child: row,
      );
    }

    return Padding(
      padding: const EdgeInsets.only(bottom: 10),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (!widget.hideSummaryHeader)
            Row(
              children: [
                Flexible(
                  child: _wrapHover(
                  enabled: hasBodyContent,
                  pressScale: 0.985,
                  onTap: hasBodyContent
                      ? () => setState(() {
                            _userToggled = true;
                            _expanded = !_expanded;
                            if (_expanded) _tracePinBottom = false;
                          })
                      : null,
                  builder: buildSummaryHeader,
                ),
              ),
            ],
          ),
          AnimatedSize(
            duration: const Duration(milliseconds: 200),
            curve: const Cubic(0.20, 0.96, 0.30, 1.0),
            alignment: Alignment.topCenter,
            child: AnimatedOpacity(
              duration: const Duration(milliseconds: 165),
              curve: const Cubic(0.20, 0.96, 0.30, 1.0),
              opacity: _expanded && hasBodyContent ? 1.0 : 0.0,
              child: _expanded && hasBodyContent
                  ? Container(
                      margin: const EdgeInsets.fromLTRB(6.5, 4, 0, 2),
                      padding: const EdgeInsets.fromLTRB(13, 1, 0, 2),
                      decoration: BoxDecoration(
                        border:
                            Border(left: BorderSide(color: _railColor, width: 1.0)),
                      ),
                      child: widget.unboundedBody
                          ? Column(
                              crossAxisAlignment: CrossAxisAlignment.stretch,
                              children: _buildTimelineChildren(p),
                            )
                          : ConstrainedBox(
                              constraints: BoxConstraints(maxHeight: widget.expandedMaxHeight * widget.fontScale),
                              child: RawScrollbar(
                                controller: _traceScrollCtrl,
                                thumbVisibility: true,
                                thickness: 4,
                                radius: const Radius.circular(999),
                                child: SingleChildScrollView(
                                  controller: _traceScrollCtrl,
                                  child: Column(
                                    crossAxisAlignment: CrossAxisAlignment.stretch,
                                    children: _buildTimelineChildren(p),
                                  ),
                                ),
                              ),
                            ),
                    )
                  : const SizedBox.shrink(),
            ),
          ),
        ],
      ),
    );
  }

  Widget _thoughtItem(
    ZiUiPalette p, {
    required Key key,
    required String tKey,
    required String thought,
    required bool running,
    int? elapsedMs,
  }) {
    if (!running) _runningThoughtOpen.remove(tKey);
    final isOpen = widget.thoughtDefaultExpanded
        ? (_settledThoughtOverrides[tKey] ?? true)
        : (running ? _runningThoughtOpen.contains(tKey) : (_settledThoughtOverrides[tKey] ?? false));
    return _TraceThoughtBlock(
      key: key,
      palette: p,
      fontScale: widget.fontScale,
      spinAnimation: _spin,
      thought: thought,
      isRunning: running,
      isOpen: isOpen,
      elapsedMs: elapsedMs,
      activeColor: _activeColor,
      settledColor: _settledColor,
      metaColor: _metaColor,
      railColor: _railColor,
      hoverWash: _hoverWash,
      iconBuilder: widget.iconBuilder,
      chevronBuilder: widget.chevronBuilder,
      hoverBuilder: widget.hoverBuilder,
      monoStyleBuilder: widget.monoStyleBuilder,
      selectionWrapper: widget.selectionWrapper,
      showScrollbar: widget.showThoughtScrollbar,
      onToggle: () {
        widget.onThoughtTap?.call(tKey);
        setState(() {
          if (running && !widget.thoughtDefaultExpanded) {
            if (!_runningThoughtOpen.remove(tKey)) _runningThoughtOpen.add(tKey);
          } else {
            _settledThoughtOverrides[tKey] = !isOpen;
          }
        });
      },
    );
  }

  Widget _railWrapper(Widget child, {EdgeInsetsGeometry margin = const EdgeInsets.fromLTRB(6.0, 2, 0, 4)}) => Container(
        margin: margin,
        padding: const EdgeInsets.only(left: 13.0),
        decoration: BoxDecoration(border: Border(left: BorderSide(color: _railColor, width: 1.0))),
        child: child,
      );

  List<Widget> _buildTimelineChildren(ZiUiPalette p) {
    // 前序窗口收纳（展开前序 N 步）已删除：全部步行始终渲染，高度上限滚动框承担收纳，框内滑轮滚动查看。
    final out = <Widget>[];
    void addGap() {
      if (out.isNotEmpty) out.add(const SizedBox(height: 3));
    }

    if (widget.rounds.isNotEmpty) {
      for (var ri = 0; ri < widget.rounds.length; ri++) {
        final r = widget.rounds[ri];
        final isLast = ri == widget.rounds.length - 1;
        final thoughtText = r.thought.trim();
        final thoughtRunning = (r.running || (widget.running && isLast)) && r.tools.isEmpty;
        if (thoughtText.isNotEmpty) {
          addGap();
          out.add(_thoughtItem(
            p,
            key: ValueKey('thought-$ri'),
            tKey: 'r-$ri',
            thought: thoughtText,
            running: thoughtRunning,
            elapsedMs: r.thoughtElapsedMs ?? (r.tools.isEmpty ? r.elapsedMs : null),
          ));
        }
        if (r.tools.isNotEmpty) {
          addGap();
          for (var ti = 0; ti < r.tools.length; ti++) {
            out.add(_buildStepRow(r.tools[ti], false, idx: ri * 100 + ti));
          }
        }
      }
    } else {
      final legacyText = widget.reasoning.trim();
      if (legacyText.isNotEmpty) {
        final legacyRunning = widget.running && widget.tools.isEmpty && widget.planningTools.isEmpty;
        out.add(_thoughtItem(
          p,
          key: const ValueKey('thought-legacy'),
          tKey: 'legacy',
          thought: legacyText,
          running: legacyRunning,
          elapsedMs: (widget.tools.isEmpty && widget.planningTools.isEmpty) ? widget.elapsedMs : null,
        ));
      }
      if (widget.tools.isNotEmpty) {
        addGap();
        for (var ti = 0; ti < widget.tools.length; ti++) {
          out.add(_buildStepRow(widget.tools[ti], false, idx: ti));
        }
      }
    }
    if (widget.planningTools.isNotEmpty) {
      addGap();
      for (var pi = 0; pi < widget.planningTools.length; pi++) {
        out.add(_buildStepRow(widget.planningTools[pi], true, idx: 9000 + pi));
      }
    }

    if (widget.showSubagentSummaryRows) {
      for (final sa in widget.subagents) {
      addGap();
      out.add(Padding(
        padding: const EdgeInsets.symmetric(vertical: 3),
        child: Row(
          children: [
            if (sa.busy)
              ZiRadialSpinner(animation: _spin, color: p.brand, size: 11.5)
            else
              Container(
                width: 6,
                height: 6,
                decoration: BoxDecoration(
                  shape: BoxShape.circle,
                  color: sa.status == 'failed' ? p.dangerRed : p.accentGreen,
                ),
              ),
            const SizedBox(width: 7),
            Expanded(
              child: Text(
                '子代理 ${sa.name}${sa.goal.isNotEmpty ? ' · ${sa.goal}' : ''}',
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(
                  fontSize: 11.6 * widget.fontScale,
                  color: _settledColor,
                ),
              ),
            ),
            if (widget.onOpenAgent != null)
              GestureDetector(
                onTap: () => widget.onOpenAgent!(sa.agentId, sa.name),
                child: Text(
                  '查看对话',
                  style: TextStyle(
                    fontSize: 10.8 * widget.fontScale,
                    fontWeight: FontWeight.w500,
                    color: _metaColor,
                  ),
                ),
              ),
          ],
        ),
      ));
    }
    }
    return out;
  }

  Widget _buildStepRow(DisplayItem item, bool isPlanning, {required int idx}) {
    final p = widget.palette;
    final key =
        item.callId.isNotEmpty ? item.callId : '${item.name}#$idx';
    final agentTargets = item.name == 'agent'
        ? extractAgentTargetsFromToolItem(item, knownSubagents: widget.subagents)
        : const <({String agentId, String label})>[];
    final isUnresolvedErr = item.isError && (!item.selfHealed || !widget.collapseSelfHealedErrors);
    final hasDetails = item.arguments.isNotEmpty ||
        (item.result != null && item.result!.trim().isNotEmpty) ||
        item.changes.isNotEmpty ||
        item.artifact != null ||
        item.name == 'bash' ||
        agentTargets.isNotEmpty;
    final isOpen = hasDetails && (_openStepIds.contains(key) || isUnresolvedErr);
    final stepDiffs = (!isOpen || isUnresolvedErr) ? const <FileDiffView>[] : ziDiffViewsForToolItem(item);
    final hasLineDiff = isOpen && stepDiffs.any((d) => d.hunks.isNotEmpty);
    final isFileDiffTool = (item.name == 'edit' || item.name == 'write') &&
        (isOpen ? hasLineDiff : (!isUnresolvedErr && ziToolHasDiffPreview(item)));
    final isRunning = isPlanning || (item.result == null && widget.running);
    final semantic = _resolveSemanticTool(item);
    var totalAdd = 0, totalDel = 0;
    for (final ch in item.changes) {
      totalAdd += ch.added;
      totalDel += ch.removed;
    }
    final showInlineDiff = (!widget.diffOnlyForFileTools ||
            item.name == 'edit' ||
            item.name == 'write') &&
        (totalAdd > 0 || totalDel > 0) &&
        !isUnresolvedErr;
    final liveTail = (isRunning &&
            !isPlanning &&
            item.liveTail != null &&
            item.liveTail!.trim().isNotEmpty)
        ? item.liveTail!.trim()
        : null;
    final ptcAggregated = item.name == 'ptc' ? _aggregatePtcSteps(item.ptcSteps) : const <({String name, String status, int count})>[];
    final ptcShownSteps = ptcAggregated.take(12).toList();
    final ptcHiddenKinds = ptcAggregated.length - ptcShownSteps.length;

    Widget buildStepHeader(bool hovered) {
      final actionColor = isUnresolvedErr ? p.dangerRed : ((isRunning || hovered || isOpen) ? _activeColor : _settledColor);
      final targetColor = isUnresolvedErr ? p.dangerRed.withValues(alpha: 0.82) : ((hovered || isOpen) ? _settledColor : _metaColor);
      final metaColor = (hovered || isOpen) ? _settledColor : _metaColor;
      final summaryText = semantic.summary;
      final headText = summaryText.isNotEmpty ? summaryText : (semantic.target.isNotEmpty ? '${semantic.action} ${semantic.target}' : semantic.action);
      final row = Row(
        children: [
          _leadGlyph(isRunning: isRunning, hasErr: isUnresolvedErr, size: 13.0, idleIcon: _iconForCategory(semantic.category, item.name), idleColor: (hovered || isOpen) ? _activeColor : _settledColor),
          const SizedBox(width: 7),
          Expanded(
            child: isRunning && !isUnresolvedErr
                ? _MistShimmer(
                    animation: _spin,
                    baseColor: _settledColor,
                    highlightColor: _activeColor,
                    text: headText,
                    style: TextStyle(fontSize: 11.9 * widget.fontScale, fontWeight: FontWeight.w500, color: _settledColor),
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                  )
                : Text.rich(
                    TextSpan(
                      children: [
                        if (summaryText.isNotEmpty)
                          TextSpan(text: headText, style: TextStyle(fontSize: 11.9 * widget.fontScale, fontWeight: FontWeight.w500, color: actionColor))
                        else ...[
                          TextSpan(text: semantic.action, style: TextStyle(fontSize: 11.9 * widget.fontScale, fontWeight: FontWeight.w500, color: actionColor)),
                          if (semantic.target.isNotEmpty)
                            TextSpan(text: ' ${semantic.target}', style: TextStyle(fontSize: 11.7 * widget.fontScale, fontWeight: FontWeight.w400, color: targetColor)),
                        ],
                      ],
                    ),
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                  ),
          ),
          if (item.selfHealed) ...[
            const SizedBox(width: 6),
            Text('已自愈', style: TextStyle(fontSize: 10.0 * widget.fontScale, color: _metaColor)),
          ] else if (showInlineDiff) ...[
            const SizedBox(width: 6),
            if (widget.diffCounterBuilder != null)
              widget.diffCounterBuilder!(totalAdd, totalDel)
            else
              GestureDetector(
                onTap: widget.onOpenDiff != null && item.changes.isNotEmpty ? () => widget.onOpenDiff!(item.changes.first) : null,
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    if (totalAdd > 0) ZiHopNumber(prefix: '+', text: '$totalAdd', style: _mono(10.5, p.accentGreen, fontWeight: FontWeight.w600)),
                    if (totalAdd > 0 && totalDel > 0) const SizedBox(width: 5),
                    if (totalDel > 0) ZiHopNumber(prefix: '-', text: '$totalDel', style: _mono(10.5, p.dangerRed, fontWeight: FontWeight.w600)),
                  ],
                ),
              ),
          ] else if (semantic.outcome != null && semantic.outcome!.isNotEmpty && !isUnresolvedErr) ...[
            const SizedBox(width: 6),
            Text(semantic.outcome!, style: _mono(10.2, metaColor)),
          ],
          if (isRunning && !isPlanning && (item.name == 'bash' || (widget.includeBashBackgroundYield && item.name == 'bash_background')) && widget.onYieldActiveTool != null) ...[
            const SizedBox(width: 6),
            _wrapHover(
              enabled: true,
              pressScale: 0.96,
              onTap: widget.onYieldActiveTool,
              builder: (h) => Container(
                padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1.5),
                decoration: BoxDecoration(
                  color: h ? _hoverWash : _detailWash,
                  borderRadius: BorderRadius.circular(999),
                  border: Border.all(color: h ? p.fg.withValues(alpha: 0.28) : p.resolvedLine),
                ),
                child: Text('转后台', style: TextStyle(fontSize: 10.0 * widget.fontScale, fontWeight: FontWeight.w500, color: h ? _activeColor : _settledColor)),
              ),
            ),
          ],
          if (agentTargets.length == 1 && widget.onOpenAgent != null) ...[
            const SizedBox(width: 8),
            _wrapHover(
              enabled: true,
              pressScale: 0.96,
              onTap: () => widget.onOpenAgent!(agentTargets.single.agentId, agentTargets.single.label),
              builder: (linkHover) => Text('查看对话', style: TextStyle(fontSize: (widget.hoverBuilder != null ? 11.0 : 10.8) * widget.fontScale, fontWeight: FontWeight.w500, color: linkHover ? _activeColor : metaColor, decoration: linkHover ? TextDecoration.underline : null)),
            ),
          ],
          if (item.elapsedMs != null) ...[
            const SizedBox(width: 6),
            ZiHopNumber(text: ziFormatDuration(item.elapsedMs!, tenthsBelowMinute: true), style: _mono(10.4, metaColor)),
          ],
          if (hasDetails) ...[const SizedBox(width: 5), _chevron(isOpen, 11.5, metaColor)],
        ],
      );
      if (widget.hoverBuilder == null) return Padding(padding: const EdgeInsets.symmetric(vertical: 3), child: row);
      return AnimatedContainer(
        duration: const Duration(milliseconds: 55),
        curve: const Cubic(0.23, 1.0, 0.32, 1.0),
        constraints: const BoxConstraints(minHeight: 24),
        padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 3),
        transform: Matrix4.translationValues(-6, 0, 0),
        decoration: BoxDecoration(color: (hovered || isOpen) && hasDetails ? _hoverWash : _hoverWash.withValues(alpha: 0.0), borderRadius: BorderRadius.circular(6)),
        child: row,
      );
    }

    Widget actionLink(String icon, String label, VoidCallback onTap) {
      if (widget.iconBuilder == null && widget.hoverBuilder == null) {
        return GestureDetector(onTap: onTap, child: Text(label, style: TextStyle(fontSize: 11.0 * widget.fontScale, fontWeight: FontWeight.w500, color: p.brand)));
      }
      return _wrapHover(
        enabled: true,
        pressScale: 0.96,
        onTap: onTap,
        builder: (h) {
          final col = h ? _activeColor : _settledColor;
          return Padding(
            padding: const EdgeInsets.symmetric(vertical: 2),
            child: Row(mainAxisSize: MainAxisSize.min, children: [_icon(icon, 11.5, col), const SizedBox(width: 4), Text(label, style: TextStyle(fontSize: 11.0 * widget.fontScale, fontWeight: FontWeight.w500, color: col))]),
          );
        },
      );
    }

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        _wrapHover(
          enabled: hasDetails || widget.onStepTap != null,
          pressScale: hasDetails ? 0.992 : 1.0,
          onTap: (hasDetails || widget.onStepTap != null)
              ? () {
                  widget.onStepTap?.call(item);
                  if (hasDetails && widget.onStepTap == null) {
                    setState(() {
                      if (!_openStepIds.remove(key)) _openStepIds.add(key);
                    });
                  }
                }
              : null,
          builder: buildStepHeader,
        ),
        AnimatedSize(
          duration: const Duration(milliseconds: 185),
          curve: const Cubic(0.20, 0.96, 0.30, 1.0),
          alignment: Alignment.topCenter,
          child: isOpen
              ? _railWrapper(
                  margin: const EdgeInsets.fromLTRB(6.0, 2, 0, 5),
                  Container(
                    padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 7),
                    decoration: BoxDecoration(
                      color: _detailWash,
                      borderRadius: BorderRadius.circular(7),
                      border: isUnresolvedErr ? Border.all(color: p.dangerRed.withValues(alpha: 0.28)) : null,
                    ),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        if (hasLineDiff)
                          Padding(
                            padding: const EdgeInsets.only(bottom: 4),
                            child: ZiLineDiffView(
                              files: stepDiffs,
                              palette: p,
                              fontScale: widget.fontScale,
                              compact: true,
                              maxHeight: 220,
                              showFileHeaders: stepDiffs.length > 1,
                              monoStyleBuilder: ({
                                required double fontSize,
                                FontWeight? fontWeight,
                                required Color color,
                                double? height,
                              }) =>
                                  _mono(fontSize, color, fontWeight: fontWeight, height: height),
                              chevronBuilder: _chevron,
                              textSelectionWrapper: widget.selectionWrapper,
                            ),
                          ),
                        if (!isFileDiffTool && item.arguments.isNotEmpty)
                          Padding(
                            padding: EdgeInsets.only(bottom: (item.result != null && item.result!.trim().isNotEmpty) ? 5 : 0),
                            child: widget.selectionWrapper?.call(Text(_prettyJson(item.arguments), maxLines: 5, overflow: TextOverflow.ellipsis, style: _mono(10.8, _metaColor, height: 1.48))) ??
                                Text(_prettyJson(item.arguments), maxLines: 5, overflow: TextOverflow.ellipsis, style: _mono(10.8, _metaColor, height: 1.48)),
                          ),
                        if (!isFileDiffTool && item.result != null && item.result!.trim().isNotEmpty)
                          widget.selectionWrapper?.call(Text(item.result!.trim(), maxLines: 8, overflow: TextOverflow.ellipsis, style: _mono(11.0, isUnresolvedErr ? p.dangerRed : _settledColor, height: 1.48))) ??
                              Text(item.result!.trim(), maxLines: 8, overflow: TextOverflow.ellipsis, style: _mono(11.0, isUnresolvedErr ? p.dangerRed : _settledColor, height: 1.48)),
                        if (item.changes.isNotEmpty || item.artifact != null || (item.name == 'bash' && (widget.onOpenTerminal != null || (widget.onCopyText != null && (item.arguments['command']?.toString().trim().isNotEmpty ?? false)))) || (agentTargets.isNotEmpty && widget.onOpenAgent != null))
                          Padding(
                            padding: const EdgeInsets.only(top: 6),
                            child: Wrap(
                              spacing: 10,
                              runSpacing: 4,
                              children: [
                                for (final ch in item.changes) actionLink('code', '打开文件 · ${ziPathLeaf(ch.path)}', () => widget.onOpenDiff?.call(ch)),
                                if (item.artifact != null)
                                  actionLink('file', '查看产物 (${(item.artifact!.bytes / 1024).toStringAsFixed(1)} KB)', () => widget.onOpenArtifact?.call(item.artifact!, '${item.name} · ${item.artifact!.id}')),
                                if (item.name == 'bash' && widget.onCopyText != null && (item.arguments['command']?.toString().trim().isNotEmpty ?? false))
                                  actionLink('copy', '复制命令', () => widget.onCopyText!(item.arguments['command']!.toString().trim())),
                                if (item.name == 'bash' && widget.onOpenTerminal != null) actionLink('terminal', '查看终端', widget.onOpenTerminal!),
                                if (widget.onOpenAgent != null)
                                  for (final t in agentTargets) actionLink('chat', '查看对话 · ${t.label}', () => widget.onOpenAgent!(t.agentId, t.label)),
                              ],
                            ),
                          ),
                      ],
                    ),
                  ),
                )
              : const SizedBox.shrink(),
        ),
        if (liveTail != null)
          _railWrapper(
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 5),
              decoration: BoxDecoration(color: _detailWash, borderRadius: BorderRadius.circular(6)),
              child: Text(liveTail, maxLines: 3, overflow: TextOverflow.ellipsis, style: _mono(10.4, _settledColor, height: 1.4)),
            ),
          ),
        if (item.ptcSteps.isNotEmpty)
          _railWrapper(
            Wrap(
              spacing: 5,
              runSpacing: 4,
              children: [
                for (final st in ptcShownSteps)
                  Container(
                    padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1.5),
                    decoration: BoxDecoration(
                      color: _detailWash,
                      borderRadius: BorderRadius.circular(999),
                      border: Border.all(
                        color: st.status == 'failed'
                            ? p.dangerRed.withValues(alpha: 0.35)
                            : p.resolvedLine,
                      ),
                    ),
                    child: Text(
                      '${switch (st.status) { 'done' => '✓', 'failed' => '×', 'running' => '●', _ => '○' }} ${st.name}${st.count > 1 ? ' ×${st.count}' : ''}',
                      style: _mono(10.0, switch (st.status) { 'done' => _settledColor, 'failed' => p.dangerRed, 'running' => _activeColor, _ => _metaColor }),
                    ),
                  ),
                if (ptcHiddenKinds > 0)
                  Container(
                    padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1.5),
                    decoration: BoxDecoration(
                      color: _detailWash,
                      borderRadius: BorderRadius.circular(999),
                      border: Border.all(color: p.resolvedLine),
                    ),
                    child: Text('+$ptcHiddenKinds 类子调用', style: _mono(10.0, _metaColor)),
                  ),
              ],
            ),
          ),
        if (agentTargets.length > 1 && widget.onOpenAgent != null)
          _railWrapper(
            Wrap(
              spacing: 6,
              runSpacing: 4,
              children: [
                for (final t in agentTargets)
                  _wrapHover(
                    enabled: true,
                    pressScale: 0.96,
                    onTap: () => widget.onOpenAgent!(t.agentId, t.label),
                    builder: (h) => Container(
                      padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
                      decoration: BoxDecoration(color: h ? _hoverWash : _detailWash, borderRadius: BorderRadius.circular(999), border: Border.all(color: h ? p.fg.withValues(alpha: 0.28) : p.resolvedLine)),
                      child: Text('@${t.label}', style: TextStyle(fontSize: 10.4 * widget.fontScale, color: h ? _activeColor : _settledColor)),
                    ),
                  ),
              ],
            ),
          ),
      ],
    );
  }

  /// 脚本糖衣别名 → 常驻工具名（与后端 `ptc_display_name` 口径一致）。
  /// 用户不该在步骤芯片里看到 `readRaw ×3` / `bashSafe ×2` 这类脚本内部叫法。
  static String _ptcDisplayName(String name) => switch (name) {
        'readRaw' || 'readJson' => 'read',
        'bashSafe' => 'bash',
        'readArtifact' || 'readArtifactText' => 'artifact',
        'safeFetch' || 'fetchJson' => 'web_fetch',
        _ => name,
      };

  /// 子调用工具名 → 通俗类别词（与后端步骤头口径一致，只在活动过程中呈现）。
  static String _ptcCategoryLabel(String name) => switch (_ptcDisplayName(name)) {
        'read' || 'artifact' => '读取',
        'search' || 'code_nav' || 'web_search' || 'web_fetch' || 'arxiv_search' => '搜索',
        'bash' || 'bash_background' => '命令',
        'edit' || 'write' => '修改',
        'agent' => '子代理',
        'memory' || 'tool_search' || 'context_ctl' => '检索',
        _ => '其他工具',
      };

  /// PTC 子步按 (名称,状态) 聚合：失败组优先、其余按计数降序，供步骤头与子步芯片共用。
  static List<({String name, String status, int count})> _aggregatePtcSteps(List<PtcStepView> steps) {
    final byKey = <String, ({String name, String status, int count})>{};
    for (final st in steps) {
      // 名称先归一：readRaw/readJson 归到 read、bashSafe 归到 bash，再按 (名, 状态) 聚合计数。
      final name = _ptcDisplayName(st.name);
      final key = '${st.status}\u0000$name';
      final c = st.count < 1 ? 1 : st.count;
      final prev = byKey[key];
      byKey[key] = (name: name, status: st.status, count: (prev?.count ?? 0) + c);
    }
    final out = byKey.values.toList()
      ..sort((a, b) {
        final af = a.status == 'failed' ? 0 : 1;
        final bf = b.status == 'failed' ? 0 : 1;
        if (af != bf) return af.compareTo(bf);
        return b.count.compareTo(a.count);
      });
    return out;
  }

  static ({String action, String target, String category, String? outcome, String summary})
      _resolveSemanticTool(DisplayItem item) {
    final pres = item.presentation;
    if (pres != null && pres.action.isNotEmpty) {
      return (
        action: pres.action,
        target: pres.target,
        category: pres.category,
        outcome: pres.outcome,
        summary: pres.summary,
      );
    }
    const fallback = <String, (String, String)>{
      'read': ('读取', 'file'),
      'write': ('写入', 'edit'),
      'edit': ('修改', 'edit'),
      'search': ('搜索', 'search'),
      'bash': ('执行命令', 'terminal'),
      'ptc': ('PTC 编排', 'code'),
      'tool_search': ('检索工具', 'skill'),
      'todo': ('更新任务清单', 'todo'),
      'agent': ('委派子代理', 'chat'),
      'web_search': ('联网搜索', 'globe'),
      'web_fetch': ('抓取网页', 'globe'),
      'code_nav': ('代码导航', 'code'),
      'memory': ('检索记忆', 'brain'),
      'verify': ('校验结果', 'todo'),
      'artifact': ('读取产物', 'file'),
    };
    final (action, category) =
        fallback[item.name] ?? (item.name.isEmpty ? '执行工具' : item.name, 'tool');
    var target = '';
    for (final k in const [
      'path',
      'command',
      'pattern',
      'query',
      'name',
      'url',
      'title',
      'task',
    ]) {
      final v = item.arguments[k]?.toString().trim();
      if (v != null && v.isNotEmpty) {
        target = v;
        break;
      }
    }
    if ((item.name == 'read' ||
            item.name == 'edit' ||
            item.name == 'write') &&
        target.isNotEmpty) {
      target = ziPathLeaf(target);
    }
    if (item.name == 'ptc' && item.ptcSteps.isNotEmpty) {
      // 无后端 presentation 时端侧同样用通俗类别词聚合（与后端文案口径一致）。
      final catCounts = <String, int>{};
      var total = 0;
      for (final st in item.ptcSteps) {
        final c = st.count < 1 ? 1 : st.count;
        total += c;
        final label = _ptcCategoryLabel(st.name);
        catCounts[label] = (catCounts[label] ?? 0) + c;
      }
      final sorted = catCounts.entries.toList()..sort((a, b) => b.value.compareTo(a.value));
      final detail = sorted.map((e) => '${e.key} ${e.value}').join(' · ');
      return (action: 'PTC 编排', target: '调用 $total 个工具（$detail）', category: 'code', outcome: null, summary: '');
    }
    return (
      action: action,
      target: target.isNotEmpty ? target : item.text,
      category: category,
      outcome: null,
      summary: '',
    );
  }

  static String _iconForCategory(String category, String toolName) {
    const byCat = {
      'terminal': 'terminal',
      'file': 'file',
      'edit': 'edit',
      'search': 'search',
      'code': 'code',
      'chat': 'chat',
      'skill': 'skill',
      'todo': 'check-circle',
      'globe': 'globe',
      'brain': 'brain',
    };
    return byCat[category] ??
        switch (toolName) {
          'bash' || 'bash_background' || 'desktop' => 'terminal',
          'read' || 'artifact' => 'file',
          'edit' || 'write' => 'edit',
          'search' => 'search',
          'ptc' || 'code_nav' => 'code',
          'agent' || 'ask_user_question' => 'chat',
          'tool_search' => 'skill',
          'todo' || 'verify' => 'check-circle',
          'web_search' || 'web_fetch' || 'arxiv_search' => 'globe',
          'memory' || 'context_ctl' => 'brain',
          _ => 'bolt',
        };
  }

  String _prettyJson(Map<Object?, Object?> m) {
    try {
      return const JsonEncoder.withIndent('  ')
          .convert(m.map((k, v) => MapEntry(k.toString(), v)));
    } catch (_) {
      return m.toString();
    }
  }
}
