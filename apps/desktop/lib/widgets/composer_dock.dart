import 'dart:async';
import 'dart:ui' as ui;

import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../protocol/models.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'split_workspace.dart';
import 'todo_orbit_arc.dart';
import 'zi_controls.dart';

/// 1:1 Open Design Rev 28 输入框上方三区悬浮 Dock：
/// - 左翼：`JOB` 仅展示仍在运行或等待输入的后台与挂起命令（完成后自动从 Dock 消失）
/// - 中央：独立居中星轨 `ZiTodoOrbitArc`
/// - 右翼：当前请求中的 `AGENT`（整次请求结束后自动从 Dock 消失）
/// - 收起时以输入栏上方、星轨下方的底轴线为枢轴向屏幕后方 3D 翻折收起，仅在轴心保留带状态点的展开手柄；展开时从下方折出向外旋转展开
class ZiComposerDock extends ConsumerStatefulWidget {
  const ZiComposerDock({
    super.key,
    required this.session,
    required this.palette,
    required this.prefs,
  });

  final SessionStateView session;
  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;

  @override
  ConsumerState<ZiComposerDock> createState() => _ZiComposerDockState();
}

enum _DockPopover { none, jobs, agents }

class _ZiComposerDockState extends ConsumerState<ZiComposerDock>
    with SingleTickerProviderStateMixin {
  late final ZiSteppedSpinAnimation _spin;
  late final AnimationController _foldCtrl;
  _DockPopover _popover = _DockPopover.none;
  final Map<String, bool> _collapsedBySession = {};
  bool _dockHovered = false;
  bool _chevronHovered = false;
  bool _summaryCardHovered = false;
  bool _animatingToCollapsed = false;

  bool get _dockCollapsed => _collapsedBySession[widget.session.sessionId] ?? false;

  void _applyDockFold(bool collapsed, {bool animate = true}) {
    _collapsedBySession[widget.session.sessionId] = collapsed;
    _animatingToCollapsed = collapsed;
    if (collapsed) {
      _popover = _DockPopover.none;
      _chevronHovered = false;
      _summaryCardHovered = false;
    }
    if (!animate) {
      _foldCtrl.value = collapsed ? 1.0 : 0.0;
    } else if (collapsed) {
      _foldCtrl.forward();
    } else {
      _foldCtrl.reverse();
    }
  }

  void _setDockCollapsed(bool collapsed) {
    setState(() => _applyDockFold(collapsed));
    if (widget.session.todo != null) {
      unawaited(ref.read(workbenchProvider.notifier).setTodoCollapsed(collapsed, sessionId: widget.session.sessionId));
    }
  }

  void _togglePopover(_DockPopover target) => setState(() {
        _popover = _popover == target ? _DockPopover.none : target;
      });

  void _closePopover() {
    if (_popover != _DockPopover.none) setState(() => _popover = _DockPopover.none);
  }

  @override
  void initState() {
    super.initState();
    _spin = ZiSteppedSpinAnimation(periodMs: 2200);
    if (widget.session.todo != null) {
      _collapsedBySession[widget.session.sessionId] = widget.session.todo!.collapsed;
    }
    _foldCtrl = AnimationController(
      vsync: this,
      duration: const Duration(milliseconds: 300),
      value: _dockCollapsed ? 1.0 : 0.0,
    );
    _animatingToCollapsed = _dockCollapsed;
    _syncSpin();
  }

  @override
  void didUpdateWidget(covariant ZiComposerDock oldWidget) {
    super.didUpdateWidget(oldWidget);
    final s = widget.session;
    final hasJobs = s.activeJobs.isNotEmpty;
    final hasTodo = s.todo != null && s.todo!.flatSteps.isNotEmpty;
    final hasAgents = s.dockSubagents().isNotEmpty;
    final hasOtherWings = hasJobs || hasAgents;
    final sessionChanged = oldWidget.session.sessionId != s.sessionId;
    if (sessionChanged) {
      _popover = _DockPopover.none;
      _chevronHovered = false;
      _summaryCardHovered = false;
      if (s.todo != null) _collapsedBySession[s.sessionId] = s.todo!.collapsed;
      _animatingToCollapsed = _dockCollapsed;
      _foldCtrl.value = _dockCollapsed ? 1.0 : 0.0;
    } else if (hasTodo) {
      final prevCollapsed = oldWidget.session.todo?.collapsed;
      final nextCollapsed = s.todo!.collapsed;
      if (!_collapsedBySession.containsKey(s.sessionId)) {
        _applyDockFold(nextCollapsed, animate: nextCollapsed && !hasOtherWings);
      } else if (prevCollapsed != nextCollapsed) {
        if (!nextCollapsed || !hasOtherWings) {
          _applyDockFold(nextCollapsed);
        }
      } else if (nextCollapsed && !hasOtherWings && !_dockCollapsed) {
        _applyDockFold(true);
      }
    }
    if ((_popover == _DockPopover.jobs && !hasJobs) ||
        (_popover == _DockPopover.agents && !hasAgents)) {
      _popover = _DockPopover.none;
    }
    if (!hasJobs && !hasTodo && !hasAgents) {
      _collapsedBySession.remove(s.sessionId);
      _animatingToCollapsed = false;
      _foldCtrl.value = 0.0;
    }
    _syncSpin();
  }

  void _syncSpin() {
    final s = widget.session;
    final active = s.subagents.any((a) => a.busy) || s.activeJobs.any((j) => j.isActive);
    if (active) {
      _spin.start();
    } else {
      _spin.stop();
    }
  }

  @override
  void dispose() {
    _foldCtrl.dispose();
    _spin.dispose();
    super.dispose();
  }

  Widget _dockWing({
    required int flex,
    required Alignment alignment,
    required Widget child,
  }) =>
      Expanded(
        flex: flex,
        child: Align(
          alignment: alignment,
          child: Padding(padding: const EdgeInsets.only(bottom: 3), child: child),
        ),
      );

  @override
  Widget build(BuildContext context) {
    final s = widget.session;
    final p = widget.palette;
    final activeJobs = s.activeJobs;
    final subagents = s.dockSubagents();
    final hasJobs = activeJobs.isNotEmpty;
    final hasAgents = subagents.isNotEmpty;
    final hasTodo = s.todo != null && s.todo!.flatSteps.isNotEmpty;
    if (!hasJobs && !hasAgents && !hasTodo) return const SizedBox.shrink();

    final collapsed = _dockCollapsed;
    final suspendedCount = activeJobs.where((j) => j.waitingPrompt != null).length;
    final runningAgents = subagents.where((a) => a.busy).length;
    final errAgents = subagents.where((a) => a.error != null || a.status == 'failed').length;
    final jobsOpen = _popover == _DockPopover.jobs && hasJobs && !collapsed;
    final agentsOpen = _popover == _DockPopover.agents && hasAgents && !collapsed;

    final body = MouseRegion(
      onEnter: (_) => setState(() => _dockHovered = true),
      onExit: (_) => setState(() => _dockHovered = false),
      child: LayoutBuilder(
        builder: (context, box) {
          final dockW = box.maxWidth;
          final isTight = dockW < 640;
          final isCompact = dockW < 420;
          final jobPill = hasJobs
              ? _DockPill(
                  palette: p,
                  tight: isTight,
                  active: jobsOpen,
                  suspended: suspendedCount > 0,
                  dotColor: suspendedCount > 0 ? p.ink : p.ink.withValues(alpha: 0.72),
                  pulseAnim: _spin,
                  tag: 'JOB',
                  labelWidget: isCompact
                      ? ZiHopNumber(text: '${activeJobs.length}')
                      : (suspendedCount > 0
                          ? Row(
                              mainAxisSize: MainAxisSize.min,
                              children: [
                                ZiHopNumber(text: '${activeJobs.length}', suffix: ' · '),
                                ZiHopNumber(text: '$suspendedCount', suffix: ' 挂起'),
                              ],
                            )
                          : ZiHopNumber(text: '${activeJobs.length}', suffix: ' 运行中')),
                  onTap: () => _togglePopover(_DockPopover.jobs),
                )
              : null;
          final Widget pillLeft = jobPill ?? const SizedBox.shrink();
          final agentPill = hasAgents
              ? _DockPill(
                  palette: p,
                  tight: isTight,
                  active: agentsOpen,
                  dotColor: errAgents > 0 ? p.danger : p.ink.withValues(alpha: runningAgents > 0 ? 0.85 : 0.50),
                  pulseAnim: _spin,
                  pulseDot: runningAgents > 0,
                  tag: 'AGENT',
                  labelWidget: isCompact
                      ? ZiHopNumber(text: '${subagents.length}')
                      : (runningAgents > 0
                          ? ZiHopNumber(
                              text: subagents.length > runningAgents ? '$runningAgents/${subagents.length}' : '$runningAgents',
                              suffix: ' 运行中',
                            )
                          : ZiHopNumber(
                              text: '${subagents.length}',
                              suffix: errAgents > 0 ? ' 含异常' : ' 已完成',
                            )),
                  onTap: () => _togglePopover(_DockPopover.agents),
                )
              : null;
          final Widget pillRight = agentPill ?? const SizedBox.shrink();

          final arcWidget = hasTodo
              ? (s.todo!.collapsed && !collapsed && (hasJobs || hasAgents)
                  ? ZiDockChevronPill(
                      collapsed: true,
                      opacity: 0.96,
                      palette: p,
                      dots: [
                        if (s.todo!.stats.blocked > 0)
                          p.ink.withValues(alpha: 0.45)
                        else if (s.todo!.stats.running > 0 || s.todo!.stats.pending > 0)
                          p.ink.withValues(alpha: 0.82),
                      ],
                      onTap: () => ref.read(workbenchProvider.notifier).setTodoCollapsed(false, sessionId: s.sessionId),
                    )
                  : ZiTodoOrbitArc(
                      todo: s.todo!,
                      palette: p,
                      frostOpacity: widget.prefs.frostOpacity,
                      collapsed: collapsed,
                      dockHovered: _dockHovered,
                      busy: s.busy,
                      showCollapseButton: false,
                      externalArrowHovered: !collapsed && (_chevronHovered || _summaryCardHovered),
                      onSummaryHoverChanged: (h) {
                        if (_summaryCardHovered != h && mounted) setState(() => _summaryCardHovered = h);
                      },
                    ))
              : const SizedBox.shrink();

          final Widget expandedContent;
          if (hasTodo && !hasJobs && !hasAgents) {
            expandedContent = Padding(
              padding: const EdgeInsets.only(bottom: 4),
              child: Center(
                child: ConstrainedBox(
                  constraints: BoxConstraints(maxWidth: (dockW * 0.64).clamp(220.0, 540.0)),
                  child: arcWidget,
                ),
              ),
            );
          } else if (hasTodo) {
            expandedContent = Padding(
              padding: const EdgeInsets.only(bottom: 4),
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.end,
                children: [
                  _dockWing(flex: 2, alignment: Alignment.bottomLeft, child: pillLeft),
                  SizedBox(width: isTight ? 7 : 11),
                  Expanded(flex: 5, child: Center(child: arcWidget)),
                  SizedBox(width: isTight ? 7 : 11),
                  _dockWing(flex: 2, alignment: Alignment.bottomRight, child: pillRight),
                ],
              ),
            );
          } else {
            expandedContent = Padding(
              padding: const EdgeInsets.only(bottom: 4),
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.end,
                children: [
                  _dockWing(flex: 3, alignment: Alignment.bottomLeft, child: pillLeft),
                  const SizedBox(width: 44),
                  _dockWing(flex: 3, alignment: Alignment.bottomRight, child: pillRight),
                ],
              ),
            );
          }

          final statusDots = <Color>[
            if (hasJobs) p.ink.withValues(alpha: suspendedCount > 0 ? 0.88 : 0.72),
            if (hasTodo && (s.todo!.stats.blocked > 0 || s.todo!.stats.running > 0 || s.todo!.stats.pending > 0))
              p.ink.withValues(alpha: s.todo!.stats.blocked > 0 ? 0.45 : 0.82),
            if (hasAgents && (errAgents > 0 || runningAgents > 0))
              (errAgents > 0 ? p.danger : p.ink.withValues(alpha: 0.80)),
          ];

          final showCollapseBtn = !collapsed && (_dockHovered || _chevronHovered || _summaryCardHovered);

          return AnimatedBuilder(
            animation: _foldCtrl,
            builder: (_, _) {
              final v = _foldCtrl.value;
              final Widget foldedRegion;
              if (v >= 0.999) {
                foldedRegion = const SizedBox.shrink();
              } else if (v <= 0.001) {
                foldedRegion = expandedContent;
              } else {
                late final double heightFactor;
                late final double angle;
                late final double dy;
                late final double opacity;
                if (_animatingToCollapsed) {
                  final t = Curves.easeInOutCubic.transform(v);
                  heightFactor = (1.0 - t).clamp(0.0, 1.0);
                  angle = ui.lerpDouble(0.0, 1.48, t)!;
                  dy = 0.0;
                  opacity = (1.0 - ((v - 0.35) / 0.58).clamp(0.0, 1.0)).clamp(0.0, 1.0);
                } else {
                  final u = 1.0 - v;
                  final hCurve = Curves.easeOutCubic.transform(u);
                  final rotCurve = ZiMotion.springUi.transform(u);
                  heightFactor = hCurve.clamp(0.0, 1.0);
                  angle = ui.lerpDouble(-1.42, 0.0, rotCurve)!;
                  dy = ui.lerpDouble(10.0, 0.0, hCurve)!;
                  opacity = (u / 0.38).clamp(0.0, 1.0);
                }
                final mat = Matrix4.identity()
                  ..setEntry(3, 2, -0.0018)
                  ..translateByDouble(0.0, dy, 0.0, 1.0)
                  ..rotateX(angle);
                foldedRegion = ClipRect(
                  clipper: const _DockAxisClipper(),
                  child: Align(
                    alignment: Alignment.topCenter,
                    heightFactor: heightFactor,
                    child: Transform(
                      alignment: Alignment.bottomCenter,
                      transform: mat,
                      child: Opacity(
                        opacity: opacity,
                        child: IgnorePointer(child: expandedContent),
                      ),
                    ),
                  ),
                );
              }

              if (v >= 0.999) {
                return Padding(
                  padding: const EdgeInsets.only(bottom: 3),
                  child: Center(
                    child: ZiDockChevronPill(
                      collapsed: true,
                      opacity: 0.96,
                      palette: p,
                      dots: statusDots,
                      onTap: () => _setDockCollapsed(false),
                    ),
                  ),
                );
              }

              return Stack(
                clipBehavior: Clip.none,
                alignment: Alignment.bottomCenter,
                children: [
                  foldedRegion,
                  if (v <= 0.45)
                    Positioned(
                      bottom: 2,
                      child: IgnorePointer(
                        ignoring: !showCollapseBtn,
                        child: MouseRegion(
                          onEnter: (_) => setState(() => _chevronHovered = true),
                          onExit: (_) => setState(() => _chevronHovered = false),
                          child: ZiDockChevronPill(
                            collapsed: false,
                            opacity: showCollapseBtn ? 0.96 : 0.0,
                            palette: p,
                            onTap: () => _setDockCollapsed(true),
                          ),
                        ),
                      ),
                    ),
                ],
              );
            },
          );
        },
      ),
    );

    return ZiAnchoredPopover(
      isOpen: jobsOpen || agentsOpen,
      targetAnchor: jobsOpen ? Alignment.topLeft : Alignment.topRight,
      followerAnchor: jobsOpen ? Alignment.bottomLeft : Alignment.bottomRight,
      offset: const Offset(0, -8),
      initialOffset: const Offset(0, 6),
      onTapOutside: _closePopover,
      popoverBuilder: (_) => jobsOpen
          ? _buildJobsPopover(activeJobs, p)
          : _buildSubagentsPopover(subagents, p),
      child: body,
    );
  }

  Widget _buildPopoverShell({
    required ZiDesignPalette p,
    required double maxWidth,
    double? maxHeight,
    required String icon,
    required Color iconColor,
    required Widget titleWidget,
    required VoidCallback onClose,
    required Widget body,
  }) {
    return ZiGlassPanel.fromPrefs(
      palette: p,
      prefs: widget.prefs,
      layer: ZiGlassLayer.popover,
      radius: 16,
      elevated: true,
      padding: const EdgeInsets.all(12),
      child: ConstrainedBox(
        constraints: BoxConstraints(maxWidth: maxWidth, maxHeight: maxHeight ?? double.infinity),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Row(
              children: [
                ZiIcon(icon, size: 14, color: iconColor),
                const SizedBox(width: 6),
                Expanded(
                  child: DefaultTextStyle(
                    style: TextStyle(fontSize: 12.6, fontWeight: FontWeight.w700, color: p.ink),
                    child: titleWidget,
                  ),
                ),
                ZiHoverTap(
                  onTap: onClose,
                  builder: (_, hovered, _) => ZiIcon('close', size: 14, color: hovered ? p.ink : p.muted),
                ),
              ],
            ),
            const SizedBox(height: 8),
            body,
          ],
        ),
      ),
    );
  }

  Widget _dockItemCard(ZiDesignPalette p, Color borderColor, Widget child) => Container(
        margin: const EdgeInsets.only(bottom: 6),
        padding: const EdgeInsets.all(9),
        decoration: BoxDecoration(
          color: p.surface.withValues(alpha: p.isDark ? 0.45 : 0.72),
          borderRadius: BorderRadius.circular(10),
          border: Border.all(color: borderColor),
        ),
        child: child,
      );

  Widget _buildJobsPopover(List<JobView> jobs, ZiDesignPalette p) {
    final notifier = ref.read(workbenchProvider.notifier);
    return _buildPopoverShell(
      p: p,
      maxWidth: 380,
      maxHeight: 260,
      icon: 'terminal',
      iconColor: p.brand,
      titleWidget: ZiHopNumber(prefix: '后台与挂起命令 (', text: '${jobs.length}', suffix: ')'),
      onClose: _closePopover,
      body: Flexible(
        child: SingleChildScrollView(
          child: Column(
            children: [
              for (final job in jobs)
                _dockItemCard(
                  p,
                  job.waitingPrompt != null ? p.warn.withValues(alpha: 0.5) : p.line,
                  Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Row(
                        children: [
                          Expanded(
                            child: Text(
                              job.command,
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: ZiTypography.mono(
                                fontSize: 11.8,
                                fontWeight: FontWeight.w600,
                                color: p.ink,
                              ),
                            ),
                          ),
                          const SizedBox(width: 6),
                          ZiHopNumber(
                            text: ziFormatDuration(job.elapsedSecs * 1000),
                            style: ZiTypography.mono(fontSize: 11, color: p.muted),
                          ),
                        ],
                      ),
                      if (job.waitingPrompt != null)
                        Padding(
                          padding: const EdgeInsets.only(top: 4),
                          child: Text(job.waitingPrompt!, style: TextStyle(fontSize: 11.5, color: p.warn)),
                        ),
                      const SizedBox(height: 6),
                      Row(
                        children: [
                          ZiButton(
                            label: '打开终端',
                            palette: p,
                            variant: ZiButtonVariant.soft,
                            fontSize: 11.5,
                            padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 4),
                            onTap: () {
                              _closePopover();
                              notifier.openTerminalPreview(
                                title: job.command,
                                focusedJobId: job.jobId,
                                sessionId: widget.session.sessionId,
                              );
                            },
                          ),
                          if (job.waitingPrompt != null) ...[
                            const SizedBox(width: 6),
                            ZiButton(
                              label: '确认 (y)',
                              palette: p,
                              variant: ZiButtonVariant.primary,
                              fontSize: 11.5,
                              padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 4),
                              onTap: () => notifier.sendJobInput(job.jobId, 'y', sessionId: widget.session.sessionId),
                            ),
                          ],
                          if (job.status == 'running' || job.waitingPrompt != null) ...[
                            const SizedBox(width: 6),
                            ZiButton(
                              label: '终止',
                              palette: p,
                              variant: ZiButtonVariant.soft,
                              fontSize: 11.5,
                              padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 4),
                              onTap: () => notifier.killJob(job.jobId, sessionId: widget.session.sessionId),
                            ),
                          ],
                        ],
                      ),
                    ],
                  ),
                ),
            ],
          ),
        ),
      ),
    );
  }

  Widget _buildSubagentsPopover(List<SubagentView> subagents, ZiDesignPalette p) {
    final notifier = ref.read(workbenchProvider.notifier);
    final runningCount = subagents.where((a) => a.busy).length;

    return _buildPopoverShell(
      p: p,
      maxWidth: 400,
      maxHeight: 280,
      icon: 'activity',
      iconColor: runningCount > 0 ? p.brand : p.success,
      titleWidget: ZiHopNumber(prefix: '子代理协作 (', text: '${subagents.length}', suffix: ')'),
      onClose: _closePopover,
      body: Flexible(
        child: SingleChildScrollView(
          child: Column(
            children: [
              for (final sub in subagents)
                ZiDraggable<ZiPaneDragPayload>(
                  data: ZiPaneDragPayload.subagent(widget.session.sessionId, sub.agentId, title: sub.name),
                  onDragStarted: _closePopover,
                  feedback: ziDragGhost(sub.name, p),
                  child: GestureDetector(
                    onSecondaryTapUp: (d) {
                      _closePopover();
                      final content = SplitPaneContent.agent(widget.session.sessionId, sub.agentId, title: sub.name);
                      final wbNow = ref.read(workbenchProvider);
                      showZiTabContextMenu(
                        context: context,
                        globalPosition: d.globalPosition,
                        palette: p,
                        prefs: widget.prefs,
                        onOpenNewWindow: () => unawaited(notifier.openTabInNewWindow(content, detachFromCurrent: false)),
                        onSplitRight: wbNow.split.activeColumns.length < 3
                            ? () => notifier.splitRightFrom(wbNow.split.focused, content)
                            : null,
                        onSplitDown: wbNow.split.activeRows(wbNow.split.focused.col).length < 2
                            ? () => notifier.splitDownFrom(wbNow.split.focused, content)
                            : null,
                      );
                    },
                    child: ZiHoverTap(
                      onTap: () {
                        _closePopover();
                        notifier.openAgentPreview(sub.agentId, title: sub.name, sessionId: widget.session.sessionId);
                      },
                    builder: (_, hovered, _) {
                      final borderColor = hovered
                          ? p.brandRing
                          : (sub.busy ? p.brandRing : (sub.error != null ? p.danger.withValues(alpha: 0.4) : p.line));
                      final cardDesc = sub.goal.isNotEmpty ? sub.goal : sub.report;
                      return AnimatedContainer(
                        duration: const Duration(milliseconds: 130),
                        margin: const EdgeInsets.only(bottom: 6),
                        padding: const EdgeInsets.all(9),
                        decoration: BoxDecoration(
                          color: hovered
                              ? (p.isDark ? p.surface.withValues(alpha: 0.68) : const Color(0xFFFFFFFF).withValues(alpha: 0.92))
                              : p.surface.withValues(alpha: p.isDark ? 0.45 : 0.72),
                          borderRadius: BorderRadius.circular(10),
                          border: Border.all(color: borderColor),
                        ),
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            ZiSubagentHeaderRow(sub: sub, palette: p),
                            if (cardDesc.isNotEmpty) ...[
                              const SizedBox(height: 5),
                              Text(
                                cardDesc,
                                maxLines: 2,
                                overflow: TextOverflow.ellipsis,
                                style: TextStyle(fontSize: 11.4, height: 1.4, color: p.muted),
                              ),
                            ],
                            if (sub.error != null) ...[
                              const SizedBox(height: 4),
                              Text(
                                sub.error!,
                                maxLines: 2,
                                overflow: TextOverflow.ellipsis,
                                style: TextStyle(fontSize: 11.2, color: p.danger),
                              ),
                            ],
                            const SizedBox(height: 6),
                            Row(
                              children: [
                                Expanded(
                                  child: Wrap(
                                    spacing: 8,
                                    runSpacing: 3,
                                    children: [
                                      if (sub.activeTools.isNotEmpty)
                                        Text(
                                          '执行中: ${sub.activeTools.join(', ')}',
                                          style: ZiTypography.mono(fontSize: 10.5, fontWeight: FontWeight.w600, color: p.brand),
                                        ),
                                      if (sub.turns > 0)
                                        ZiHopNumber(
                                          text: '${sub.turns}',
                                          suffix: ' 次',
                                          style: ZiTypography.mono(fontSize: 10.5, color: p.muted),
                                        ),
                                      if (sub.elapsedSecs > 0)
                                        ZiHopNumber(
                                          text: ziFormatDuration(sub.elapsedSecs * 1000),
                                          style: ZiTypography.mono(fontSize: 10.5, color: p.muted),
                                        ),
                                      if (sub.tokens != null)
                                        ZiHopNumber(
                                          text: ziFmtTokens(sub.tokens!),
                                          suffix: ' tok',
                                          style: ZiTypography.mono(fontSize: 10.5, color: p.muted),
                                        ),
                                    ],
                                  ),
                                ),
                                const SizedBox(width: 6),
                                ZiIconLabelChip(
                                  icon: 'panel',
                                  label: '分屏',
                                  palette: p,
                                  onTap: () {
                                    _closePopover();
                                    notifier.openAgentInSplit(widget.session.sessionId, sub.agentId, title: sub.name);
                                  },
                                ),
                                const SizedBox(width: 6),
                                Row(
                                  mainAxisSize: MainAxisSize.min,
                                  children: [
                                    Text(
                                      '查看对话',
                                      style: TextStyle(
                                        fontSize: 10.8,
                                        fontWeight: FontWeight.w600,
                                        color: hovered ? p.brand : p.muted,
                                      ),
                                    ),
                                    const SizedBox(width: 3),
                                    ZiIcon('up-right', size: 11.5, color: hovered ? p.brand : p.muted),
                                  ],
                                ),
                              ],
                            ),
                          ],
                        ),
                      );
                    },
                  ),
                  ),
                ),
            ],
          ),
        ),
      ),
    );
  }
}

class _DockPill extends StatelessWidget {
  const _DockPill({
    required this.palette,
    required this.active,
    required this.dotColor,
    required this.pulseAnim,
    required this.labelWidget,
    required this.onTap,
    this.tag,
    this.tight = false,
    this.suspended = false,
    this.pulseDot = true,
  });

  final ZiDesignPalette palette;
  final bool active;
  final Color dotColor;
  final Animation<double> pulseAnim;
  final String? tag;
  final Widget labelWidget;
  final VoidCallback onTap;
  final bool tight;
  final bool suspended;
  final bool pulseDot;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final dot = Container(
      width: 5,
      height: 5,
      decoration: BoxDecoration(shape: BoxShape.circle, color: dotColor.withValues(alpha: 0.78)),
    );
    return ZiHoverTap(
      pressScale: 0.96,
      hoverScale: 1.015,
      scaleDuration: const Duration(milliseconds: 180),
      onTap: onTap,
      builder: (_, hovered, _) => AnimatedContainer(
        duration: const Duration(milliseconds: 150),
        constraints: BoxConstraints(minHeight: tight ? 21 : 22),
        padding: EdgeInsets.fromLTRB(tight ? 6 : 7, tight ? 1.5 : 2, tight ? 7.5 : 8.5, tight ? 1.5 : 2),
        decoration: BoxDecoration(
          borderRadius: BorderRadius.circular(999),
          color: p.isDark
              ? (p.presetId == 'pureBlack' ? const Color(0xFF1A1A1A) : const Color(0xFF1F242D))
                  .withValues(alpha: active || hovered ? 0.78 : 0.56)
              : p.surface.withValues(alpha: active || hovered ? 0.88 : 0.72),
          border: Border.all(
            color: active || hovered
                ? p.paneBorder
                : (suspended ? p.warn.withValues(alpha: 0.28) : p.seamSoft),
          ),
          boxShadow: active || hovered
              ? [
                  BoxShadow(
                    color: Color.fromRGBO(0, 0, 0, p.isDark ? 0.22 : 0.05),
                    blurRadius: 10,
                    spreadRadius: -3,
                    offset: const Offset(0, 2),
                  ),
                ]
              : const [],
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            if (tag != null) ...[
              if (pulseDot)
                RepaintBoundary(
                  child: AnimatedBuilder(
                    animation: pulseAnim,
                    builder: (_, _) => Opacity(
                      opacity: (0.48 + 0.52 * (0.5 + 0.5 * (pulseAnim.value * 2 - 1).abs())).clamp(0.45, 1.0),
                      child: dot,
                    ),
                  ),
                )
              else
                dot,
              const SizedBox(width: 4.5),
              Text(
                tag!,
                style: ZiTypography.mono(
                  fontSize: 9.8,
                  fontWeight: FontWeight.w600,
                  color: active || hovered ? p.ink.withValues(alpha: 0.78) : p.muted.withValues(alpha: 0.86),
                ),
              ),
              const SizedBox(width: 5),
            ],
            Flexible(
              child: DefaultTextStyle(
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(
                  fontSize: tight ? 10.5 : 11.0,
                  fontWeight: FontWeight.w500,
                  color: suspended
                      ? (p.isDark ? const Color(0xFFFDE68A) : const Color(0xFF92400E))
                      : (active || hovered ? p.ink : p.muted),
                ),
                child: labelWidget,
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _DockAxisClipper extends CustomClipper<Rect> {
  const _DockAxisClipper();
  @override
  Rect getClip(Size size) => Rect.fromLTRB(-60, -40, size.width + 60, size.height);
  @override
  bool shouldReclip(covariant _DockAxisClipper oldClipper) => false;
}
