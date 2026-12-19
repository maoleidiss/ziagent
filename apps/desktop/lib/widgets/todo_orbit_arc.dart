import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart';

import '../protocol/models.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'zi_controls.dart';

/// 居中星轨 To-Do List 拱形轨道（薄桥：接入共享 `ZiStarOrbitTrack` / `ZiTodoStepTooltipBody` / `ZiTodoPlanInspectorBody`）。
class ZiTodoOrbitArc extends StatefulWidget {
  const ZiTodoOrbitArc({
    super.key, required this.todo, required this.palette, required this.frostOpacity,
    this.collapsed = false, this.dockHovered = false, this.busy = false,
    this.showCollapseButton = true, this.externalArrowHovered = false, this.onSummaryHoverChanged, this.onToggleCollapse,
  });

  final TodoList todo;
  final ZiDesignPalette palette;
  final double frostOpacity;
  final bool collapsed, dockHovered, busy, showCollapseButton, externalArrowHovered;
  final ValueChanged<bool>? onSummaryHoverChanged;
  final VoidCallback? onToggleCollapse;

  @override
  State<ZiTodoOrbitArc> createState() => _ZiTodoOrbitArcState();
}

class _ZiTodoOrbitArcState extends State<ZiTodoOrbitArc> {
  Timer? _summaryCloseTimer;
  bool _zoneHovered = false, _arrowHovered = false, _summaryCardHovered = false, _listOpen = false;
  int? _hoveredStepIdx, _selectedStepIdx;

  @override
  void didUpdateWidget(covariant ZiTodoOrbitArc oldWidget) {
    super.didUpdateWidget(oldWidget);
    final total = widget.todo.flatSteps.length;
    if (_selectedStepIdx != null && _selectedStepIdx! >= total) _selectedStepIdx = total > 0 ? 0 : null;
  }

  void _onArrowEnter() {
    _summaryCloseTimer?.cancel();
    if (!_arrowHovered) setState(() => _arrowHovered = true);
  }

  void _onArrowLeave() {
    _summaryCloseTimer?.cancel();
    // 宽限期覆盖从箭头缓慢移向卡片的完整路径（约 25px 间隙），避免半路闪退；
    // 进入卡片或返回箭头都会取消该计时器。
    _summaryCloseTimer = Timer(const Duration(milliseconds: 500), () {
      if (mounted && !_summaryCardHovered && _arrowHovered) setState(() => _arrowHovered = false);
    });
  }

  void _openInspectorAt(List<({TodoPhase phase, TodoStep step})> steps, [int? idx]) {
    if (steps.isEmpty) return;
    var target = idx;
    if (target == null) {
      target = steps.indexWhere((e) => e.step.status == TodoStatus.inProgress);
      if (target < 0) target = steps.indexWhere((e) => e.step.status != TodoStatus.completed);
      if (target < 0) target = 0;
    }
    setState(() {
      _arrowHovered = false;
      _summaryCardHovered = false;
      widget.onSummaryHoverChanged?.call(false);
      if (_listOpen && idx != null && _selectedStepIdx == idx) {
        _listOpen = false;
      } else {
        _selectedStepIdx = target!.clamp(0, steps.length - 1);
        _listOpen = true;
      }
    });
  }

  @override
  void dispose() {
    _summaryCloseTimer?.cancel();
    super.dispose();
  }

  Widget _shell(ZiDesignPalette p, double maxW, double? maxH, Widget child, {EdgeInsetsGeometry pad = const EdgeInsets.all(11)}) => ZiGlassPanel(
        palette: p, frostOpacity: widget.frostOpacity,
        layer: ZiGlassLayer.popover, radius: 14, elevated: true, padding: pad,
        child: ConstrainedBox(constraints: BoxConstraints(maxWidth: maxW, maxHeight: maxH ?? double.infinity), child: child),
      );

  Widget _planCard(List<({TodoPhase phase, TodoStep step})> steps, ZiDesignPalette p, {required bool interactive}) => _shell(
        p, interactive ? 380 : 356, interactive ? 320 : 272,
        ZiTodoPlanInspectorBody(
          todo: widget.todo, palette: p.toUiPalette(), interactive: interactive, selectedStepIdx: _selectedStepIdx,
          leadingIcon: ZiIcon('spark', size: 12.5, color: p.ink.withValues(alpha: 0.85)),
          monoStyle: ZiTypography.mono(fontSize: 11.0, fontWeight: FontWeight.w700, color: p.ink.withValues(alpha: 0.88)),
          closeButton: ZiHoverTap(onTap: () => setState(() => _listOpen = false), builder: (_, h, _) => ZiIcon('close', size: 13.5, color: h ? p.ink : p.muted)),
          rowWrapper: (onTap, builder) => ZiHoverTap(onTap: onTap, builder: (_, h, _) => builder(h)),
          onTapStep: (i) => !interactive ? _openInspectorAt(steps, i) : setState(() => _selectedStepIdx = _selectedStepIdx == i ? null : i),
        ),
      );

  @override
  Widget build(BuildContext context) {
    final steps = widget.todo.flatSteps;
    if (steps.isEmpty) return const SizedBox.shrink();
    final p = widget.palette;
    final showOverview = !_listOpen && (_arrowHovered || widget.externalArrowHovered || _summaryCardHovered);
    final showStep = !_listOpen && !showOverview && _hoveredStepIdx != null && _hoveredStepIdx! < steps.length;
    final showArrow = widget.showCollapseButton && (_zoneHovered || _arrowHovered || _summaryCardHovered || widget.dockHovered);

    return ZiAnchoredPopover(
      isOpen: _listOpen || showOverview || showStep, targetAnchor: Alignment.topCenter, followerAnchor: Alignment.bottomCenter,
      offset: const Offset(0, -8), initialOffset: const Offset(0, 6),
      onTapOutside: () { if (_listOpen) setState(() => _listOpen = false); },
      popoverBuilder: (_) => _listOpen
          ? _planCard(steps, p, interactive: true)
          : showOverview
              ? MouseRegion(
                  onEnter: (_) { _summaryCloseTimer?.cancel(); if (!_summaryCardHovered) setState(() { _summaryCardHovered = true; _arrowHovered = true; }); widget.onSummaryHoverChanged?.call(true); },
                  onExit: (_) { setState(() => _summaryCardHovered = false); widget.onSummaryHoverChanged?.call(false); _onArrowLeave(); },
                  child: _planCard(steps, p, interactive: false),
                )
              : _shell(p, 310, null, pad: const EdgeInsets.symmetric(horizontal: 11, vertical: 8), ZiTodoStepTooltipBody(
                  entry: steps[_hoveredStepIdx!], index: _hoveredStepIdx!, total: steps.length, palette: p.toUiPalette(),
                  monoStyle: ZiTypography.mono(fontSize: 10.4, fontWeight: FontWeight.w700, color: p.ink.withValues(alpha: 0.88)),
                )),
      child: MouseRegion(
        onEnter: (_) => setState(() => _zoneHovered = true),
        onExit: (_) => setState(() { _zoneHovered = false; _hoveredStepIdx = null; }),
        child: ZiStarOrbitTrack(
          todo: widget.todo, palette: p.toUiPalette(), arcHeight: 34.0, endYOffset: 6.0, ctrlY: -6.0,
          busy: widget.busy, collapsed: widget.collapsed, hoveredStepIdx: _hoveredStepIdx,
          onHoverStep: (idx) { if (_hoveredStepIdx != idx) setState(() => _hoveredStepIdx = idx); },
          onTapTrack: widget.collapsed ? widget.onToggleCollapse : () => _openInspectorAt(steps),
          onTapStep: (idx) => _openInspectorAt(steps, idx),
          overlayChild: (widget.onToggleCollapse != null && widget.showCollapseButton)
              ? Positioned(
                  top: 17.0,
                  child: IgnorePointer(
                    ignoring: !showArrow,
                    child: MouseRegion(
                      onEnter: (_) => _onArrowEnter(), onExit: (_) => _onArrowLeave(),
                      child: ZiDockChevronPill(collapsed: widget.collapsed, opacity: showArrow ? 0.96 : 0.0, palette: p, onTap: () { _arrowHovered = false; _summaryCardHovered = false; widget.onToggleCollapse?.call(); }),
                    ),
                  ),
                )
              : null,
        ),
      ),
    );
  }
}
