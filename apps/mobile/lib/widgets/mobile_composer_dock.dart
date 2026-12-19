import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart';

import '../state/mobile_state.dart';
import '../theme/mobile_theme.dart';
import 'mobile_glass_motion.dart';
import 'mobile_icon.dart';

enum _MobileDockPop { none, todo, jobs, agents, goal }

/// 移动端/平板端悬浮 Dock（紧贴输入胶囊上方）：
/// - `Stack` 最底层绘制矮化拱形星轨（`ZiStarOrbitTrack`），保证星轨线条始终在悬浮角标与悬浮弹层下方；
/// - 角落悬浮琉璃微胶囊：`JOB` / 进行中步骤（左上）与 `AGENT` / `/goal` / 进度折叠（右上）；
/// - 顶部弹出富详情卡片，并内置 `ZiQuestionCard` 联动。
class ZiMobileComposerDock extends StatefulWidget {
  const ZiMobileComposerDock({
    super.key,
    required this.session,
    required this.palette,
    required this.uiPalette,
    required this.notifier,
    this.onOpenAgent,
  });

  final SessionStateView session;
  final ZiMobilePalette palette;
  final ZiUiPalette uiPalette;
  final MobileNotifier notifier;
  final ValueChanged<SubagentView>? onOpenAgent;

  @override
  State<ZiMobileComposerDock> createState() => _ZiMobileComposerDockState();
}

class _ZiMobileComposerDockState extends State<ZiMobileComposerDock> with SingleTickerProviderStateMixin {
  late final AnimationController _spin = AnimationController(vsync: this, duration: const Duration(milliseconds: 2200));
  final Map<String, bool> _collapsedBySession = {};
  final Set<String> _expandedJobIds = {};
  final Map<String, TextEditingController> _jobInputCtrls = {};
  final Map<String, FocusNode> _jobInputFocus = {};
  _MobileDockPop _pop = _MobileDockPop.none;
  int _selectedStepIdx = 0;

  bool get _collapsed => _collapsedBySession[widget.session.sessionId] ?? (widget.session.todo?.collapsed ?? false);

  @override
  void initState() {
    super.initState();
    if (widget.session.todo != null) {
      _collapsedBySession[widget.session.sessionId] = widget.session.todo!.collapsed;
    }
    _syncSpin();
  }

  @override
  void didUpdateWidget(covariant ZiMobileComposerDock oldWidget) {
    super.didUpdateWidget(oldWidget);
    final s = widget.session;
    if (oldWidget.session.sessionId != s.sessionId) {
      _pop = _MobileDockPop.none;
      _selectedStepIdx = 0;
      if (s.todo != null) _collapsedBySession[s.sessionId] = s.todo!.collapsed;
    } else if (s.todo != null && oldWidget.session.todo?.collapsed != s.todo!.collapsed) {
      _collapsedBySession[s.sessionId] = s.todo!.collapsed;
    }
    final hasTodo = s.todo != null && s.todo!.flatSteps.isNotEmpty;
    if ((_pop == _MobileDockPop.jobs && s.activeJobs.isEmpty) ||
        (_pop == _MobileDockPop.agents && s.dockSubagents().isEmpty) ||
        (_pop == _MobileDockPop.goal && !(s.goal?.isActive ?? false)) ||
        (_pop == _MobileDockPop.todo && !hasTodo)) {
      _pop = _MobileDockPop.none;
    }
    if (s.activeJobs.isEmpty && !hasTodo && !(s.goal?.isActive ?? false) && s.dockSubagents().isEmpty) {
      _collapsedBySession.remove(s.sessionId);
    }
    if (hasTodo && _selectedStepIdx >= s.todo!.flatSteps.length) _selectedStepIdx = 0;
    _syncSpin();
  }

  void _syncSpin() {
    final s = widget.session;
    final active = s.dockSubagents().any((a) => a.busy) || s.activeJobs.any((j) => j.isActive) || (s.busy && (s.goal?.isActive ?? false));
    if (active && !_spin.isAnimating) {
      _spin.repeat();
    } else if (!active && _spin.isAnimating) {
      _spin.stop();
    }
  }

  @override
  void dispose() {
    _spin.dispose();
    for (final c in _jobInputCtrls.values) {
      c.dispose();
    }
    for (final f in _jobInputFocus.values) {
      f.dispose();
    }
    super.dispose();
  }

  void _togglePop(_MobileDockPop target) {
    setState(() => _pop = _pop == target ? _MobileDockPop.none : target);
  }

  void _openTodoAt(List<({TodoPhase phase, TodoStep step})> steps, [int? idx]) {
    if (steps.isEmpty) return;
    var target = idx;
    if (target == null) {
      target = steps.indexWhere((e) => e.step.status == TodoStatus.inProgress);
      if (target < 0) target = steps.indexWhere((e) => e.step.status != TodoStatus.completed);
      if (target < 0) target = 0;
    }
    setState(() {
      if (_pop == _MobileDockPop.todo && idx != null && _selectedStepIdx == idx) {
        _pop = _MobileDockPop.none;
      } else {
        _selectedStepIdx = target!.clamp(0, steps.length - 1);
        _pop = _MobileDockPop.todo;
      }
    });
  }

  void _setCollapsed(bool v) {
    setState(() {
      _collapsedBySession[widget.session.sessionId] = v;
      if (v) _pop = _MobileDockPop.none;
    });
    if (widget.session.todo != null) {
      unawaited(widget.notifier.setTodoCollapsed(widget.session.sessionId, v));
    }
  }

  Widget _pill({
    required ZiMobilePalette p, required bool active, bool suspended = false,
    EdgeInsetsGeometry padding = const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
    VoidCallback? onTap, required Widget child,
  }) => GestureDetector(
        onTap: onTap,
        child: AnimatedContainer(
          duration: const Duration(milliseconds: 140),
          constraints: const BoxConstraints(minHeight: 22),
          padding: padding,
          decoration: BoxDecoration(
            borderRadius: BorderRadius.circular(999),
            color: p.surfaceElevated.withValues(alpha: p.isDark ? 0.80 : 0.92),
            border: Border.all(color: active ? p.brandRing : (suspended ? p.warnAmber.withValues(alpha: 0.40) : p.borderSoft)),
            
          ),
          child: child,
        ),
      );

  Widget _tagPill({
    required ZiMobilePalette p, required bool active, required Color dotColor, required Widget label,
    required VoidCallback onTap, String? tag, String? icon, bool suspended = false, bool spinIcon = false, bool pulseDot = true,
  }) {
    final dot = Container(width: 5.5, height: 5.5, decoration: BoxDecoration(shape: BoxShape.circle, color: dotColor));
    return _pill(
      p: p, active: active, suspended: suspended,
      padding: const EdgeInsets.fromLTRB(7, 2.5, 8.5, 2.5),
      onTap: onTap,
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          if (tag != null) ...[
            if (pulseDot) RepaintBoundary(child: AnimatedBuilder(animation: _spin, builder: (_, _) => Opacity(opacity: (0.48 + 0.52 * (0.5 + 0.5 * (_spin.value * 2 - 1).abs())).clamp(0.45, 1.0), child: dot))) else dot,
            const SizedBox(width: 4),
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 0.5),
              decoration: BoxDecoration(
                color: p.fg.withValues(alpha: p.isDark ? 0.08 : 0.055),
                borderRadius: BorderRadius.circular(999),
                border: Border.all(color: p.borderSoft),
              ),
              child: Text(tag, style: TextStyle(fontFamily: 'monospace', fontSize: 9.2, fontWeight: FontWeight.w700, color: p.fg.withValues(alpha: 0.82))),
            ),
            const SizedBox(width: 4),
          ] else if (icon != null) ...[
            spinIcon ? RepaintBoundary(child: RotationTransition(turns: _spin, child: ZiMobileIcon(icon, size: 11.5, color: dotColor))) : ZiMobileIcon(icon, size: 11.5, color: dotColor),
            const SizedBox(width: 4),
          ],
          Flexible(child: DefaultTextStyle(maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 10.5, fontWeight: FontWeight.w500, color: suspended ? p.warnAmber : (active ? p.fg : p.fgMuted)), child: label)),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.session;
    final p = widget.palette;
    final uiPal = widget.uiPalette;
    final n = widget.notifier;
    final activeJobs = s.activeJobs;
    final subagents = s.dockSubagents();
    final hasJobs = activeJobs.isNotEmpty;
    final hasAgents = subagents.isNotEmpty;
    final hasTodo = s.todo != null && s.todo!.flatSteps.isNotEmpty;
    final hasGoal = s.goal != null && s.goal!.isActive;
    final hasDock = hasJobs || hasAgents || hasTodo || hasGoal;
    final qCard = s.pendingQuestion != null
        ? ZiQuestionCard(
            question: s.pendingQuestion!,
            palette: uiPal,
            onAnswer: (_) {},
            onAnswerDetailed: (ans, customOnly) => unawaited(
              n.answerQuestion(s.sessionId, s.pendingQuestion!.batchId, s.pendingQuestion!.questionId, [ans], custom: customOnly),
            ),
            onSkip: () => unawaited(n.skipQuestion(s.sessionId, s.pendingQuestion!.batchId)),
          )
        : null;
    if (!hasDock) {
      if (qCard == null) return const SizedBox.shrink();
      return qCard;
    }

    final suspendedCount = activeJobs.where((j) => j.waitingPrompt != null).length;
    final runningAgents = subagents.where((a) => a.busy).length;
    final errAgents = subagents.where((a) => a.error != null || a.status == 'failed').length;
    final dots = <Color>[
      if (hasJobs) p.fg.withValues(alpha: suspendedCount > 0 ? 0.90 : 0.72),
      if (hasTodo && (s.todo!.stats.blocked > 0 || s.todo!.stats.running > 0 || s.todo!.stats.pending > 0))
        p.fg.withValues(alpha: s.todo!.stats.blocked > 0 ? 0.45 : 0.82),
      if (hasAgents && (errAgents > 0 || runningAgents > 0))
        (errAgents > 0 ? const Color(0xFFEF4444) : p.fg.withValues(alpha: 0.80)),
      if (hasGoal && !(s.goal?.isAchieved ?? false)) p.fg.withValues(alpha: 0.75),
    ];

    final Widget dockBody;
    if (_collapsed) {
      dockBody = Padding(
        padding: const EdgeInsets.only(bottom: 5),
        child: Center(
          child: _pill(
            p: p, active: false, onTap: () => _setCollapsed(false),
            child: Row(mainAxisSize: MainAxisSize.min, children: [
              for (var i = 0; i < dots.length; i++) ...[if (i > 0) const SizedBox(width: 3), Container(width: 5, height: 5, decoration: BoxDecoration(shape: BoxShape.circle, color: dots[i]))],
              if (dots.isNotEmpty) const SizedBox(width: 5),
              Transform.rotate(angle: 3.14159, child: ZiMobileIcon('chev-d', size: 11, color: p.fgMuted)),
            ]),
          ),
        ),
      );
    } else {
      final steps = hasTodo ? s.todo!.flatSteps : const <({TodoPhase phase, TodoStep step})>[];
      final activeStep = hasTodo ? steps.firstWhere((e) => e.step.status == TodoStatus.inProgress, orElse: () => steps.firstWhere((e) => e.step.status != TodoStatus.completed, orElse: () => steps.last)) : null;
      final leftPills = <Widget>[
        if (hasJobs) _tagPill(p: p, active: _pop == _MobileDockPop.jobs, suspended: suspendedCount > 0, dotColor: suspendedCount > 0 ? p.warnAmber : p.brand, tag: 'JOB', label: ZiHopNumber(text: '${activeJobs.length}', suffix: suspendedCount > 0 ? ' · $suspendedCount挂起' : ' 运行中'), onTap: () => _togglePop(_MobileDockPop.jobs)),
        if (hasTodo && activeStep != null)
          _pill(
            p: p, active: _pop == _MobileDockPop.todo, padding: const EdgeInsets.fromLTRB(7, 3, 9, 3), onTap: () => _openTodoAt(steps),
            child: ConstrainedBox(
              constraints: BoxConstraints(maxWidth: hasJobs ? 114 : 168),
              child: Row(mainAxisSize: MainAxisSize.min, children: [
                SizedBox(width: 8.5, height: 8.5, child: CustomPaint(painter: ZiConcaveStarPainter(color: ziTodoStatusSpec(activeStep.step.status, uiPal).color, filled: activeStep.step.status != TodoStatus.pending, spinTurns: 0))),
                const SizedBox(width: 5),
                Flexible(child: Text(activeStep.step.title, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 10.6, fontWeight: FontWeight.w600, color: p.fg))),
              ]),
            ),
          ),
      ];
      final rightPills = <Widget>[
        if (hasAgents)
          _tagPill(
            p: p, active: _pop == _MobileDockPop.agents,
            dotColor: errAgents > 0 ? const Color(0xFFEF4444) : p.fg.withValues(alpha: runningAgents > 0 ? 0.85 : 0.55), pulseDot: runningAgents > 0, tag: 'AGENT',
            label: ZiHopNumber(text: runningAgents > 0 ? (subagents.length > runningAgents ? '$runningAgents/${subagents.length}' : '$runningAgents') : '${subagents.length}', suffix: runningAgents > 0 ? ' 运行中' : (errAgents > 0 ? ' 异常' : ' 完成')),
            onTap: () => _togglePop(_MobileDockPop.agents),
          ),
        if (hasGoal)
          _tagPill(
            p: p, active: _pop == _MobileDockPop.goal, dotColor: s.goal!.isAchieved ? p.accentGreen : p.brand, spinIcon: s.goal!.isActive, icon: 'spark',
            label: s.goal!.isAchieved ? const Text('/goal 达成') : ZiHopNumber(prefix: '/goal ', text: '${s.goal!.continuations}/${s.goal!.maxContinuations}'),
            onTap: () => _togglePop(_MobileDockPop.goal),
          ),
        if (hasTodo)
          _pill(
            p: p, active: _pop == _MobileDockPop.todo, padding: const EdgeInsets.fromLTRB(8, 3, 6, 3),
            child: Row(mainAxisSize: MainAxisSize.min, children: [
              GestureDetector(onTap: () => _openTodoAt(steps), behavior: HitTestBehavior.opaque, child: ZiHopNumber(text: '${s.todo!.stats.done}/${s.todo!.stats.total}', style: TextStyle(fontFamily: 'monospace', fontSize: 10.5, fontWeight: FontWeight.w700, color: p.fg.withValues(alpha: 0.88)))),
              const SizedBox(width: 5),
              GestureDetector(onTap: () => _setCollapsed(true), behavior: HitTestBehavior.opaque, child: Padding(padding: const EdgeInsets.symmetric(horizontal: 2), child: ZiMobileIcon('chev-d', size: 11, color: p.fgMuted))),
            ]),
          )
        else
          _pill(p: p, active: false, padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 3), onTap: () => _setCollapsed(true), child: ZiMobileIcon('chev-d', size: 11, color: p.fgMuted)),
      ];

      final cornersRow = Row(
        crossAxisAlignment: CrossAxisAlignment.start, mainAxisAlignment: MainAxisAlignment.spaceBetween,
        children: [
          if (leftPills.isNotEmpty) Flexible(child: Align(alignment: Alignment.centerLeft, child: Wrap(spacing: 5, runSpacing: 4, crossAxisAlignment: WrapCrossAlignment.center, children: leftPills))) else const SizedBox.shrink(),
          if (leftPills.isNotEmpty && rightPills.isNotEmpty) const SizedBox(width: 6),
          if (rightPills.isNotEmpty) Flexible(child: Align(alignment: Alignment.centerRight, child: Wrap(alignment: WrapAlignment.end, spacing: 5, runSpacing: 4, crossAxisAlignment: WrapCrossAlignment.center, children: rightPills))),
        ],
      );

      dockBody = TapRegion(
        onTapOutside: (_) { if (_pop != _MobileDockPop.none) setState(() => _pop = _MobileDockPop.none); },
        child: Stack(
          clipBehavior: Clip.none, alignment: Alignment.bottomCenter,
          children: [
            if (hasTodo) // 先绘制矮化拱形星轨（始终处于悬浮角标与悬浮弹层之下）
              Positioned(
                left: 0, right: 0, bottom: 1,
                child: ZiStarOrbitTrack(
                  todo: s.todo!, palette: uiPal, arcHeight: 24.0, endYOffset: 4.5, ctrlY: -5.5, compactStars: true, busy: s.busy, collapsed: _collapsed,
                  selectedStepIdx: _pop == _MobileDockPop.todo ? _selectedStepIdx : null, onTapTrack: () => _openTodoAt(steps), onTapStep: (idx) => _openTodoAt(steps, idx),
                ),
              ),
            Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
              if (_pop != _MobileDockPop.none) Padding(padding: const EdgeInsets.only(bottom: 6), child: _buildPopover(p, uiPal, s, steps)),
              Padding(padding: EdgeInsets.only(bottom: hasTodo ? 24 : 5), child: cornersRow),
            ]),
          ],
        ),
      );
    }

    return Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [dockBody, ?qCard]);
  }

  Widget _buildPopover(ZiMobilePalette p, ZiUiPalette uiPal, SessionStateView s, List<({TodoPhase phase, TodoStep step})> steps) {
    final n = widget.notifier;
    final title = switch (_pop) {
      _MobileDockPop.todo => s.todo!.title.isNotEmpty ? s.todo!.title : 'To-Do List',
      _MobileDockPop.jobs => '后台与挂起命令 (${s.activeJobs.length})',
      _MobileDockPop.agents => '子代理协作 (${s.dockSubagents().length})',
      _MobileDockPop.goal => '/goal 目标核验 · ${s.goal!.continuations}/${s.goal!.maxContinuations}',
      _MobileDockPop.none => '',
    };
    final body = switch (_pop) {
      _MobileDockPop.todo => _todoBody(p, uiPal, s.todo!, steps),
      _MobileDockPop.jobs => _jobsBody(p, s.sessionId, s.activeJobs, n),
      _MobileDockPop.agents => _agentsBody(p, s.dockSubagents()),
      _MobileDockPop.goal => _goalBody(p, s.sessionId, s.goal!, n),
      _MobileDockPop.none => const SizedBox.shrink(),
    };
    return ZiLiquidGlass(
      palette: p,
      isSheet: true,
      borderRadius: BorderRadius.circular(18),
      padding: const EdgeInsets.all(11),
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxHeight: 244),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Row(
              children: [
                ZiMobileIcon(_pop == _MobileDockPop.jobs ? 'terminal' : 'spark', size: 13.5, color: p.brand),
                const SizedBox(width: 6),
                Expanded(child: Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 12.6, fontWeight: FontWeight.w700, color: p.fg))),
                GestureDetector(
                  onTap: () => setState(() => _pop = _MobileDockPop.none),
                  behavior: HitTestBehavior.opaque,
                  child: Padding(padding: const EdgeInsets.all(3), child: ZiMobileIcon('close', size: 13.5, color: p.fgMuted)),
                ),
              ],
            ),
            const SizedBox(height: 8),
            Flexible(child: SingleChildScrollView(child: body)),
          ],
        ),
      ),
    );
  }

  Widget _cardBox(ZiMobilePalette p, Color borderColor, Widget child) => Container(
        margin: const EdgeInsets.only(bottom: 5),
        padding: const EdgeInsets.all(9),
        decoration: BoxDecoration(color: p.surface.withValues(alpha: p.isDark ? 0.55 : 0.85), borderRadius: BorderRadius.circular(10), border: Border.all(color: borderColor)),
        child: child,
      );

  Widget _actionBtn(ZiMobilePalette p, String label, {bool primary = false, required VoidCallback onTap}) => GestureDetector(
        onTap: onTap,
        child: Container(
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
          decoration: BoxDecoration(color: primary ? p.brand : p.surfaceSubtle, borderRadius: BorderRadius.circular(999), border: primary ? null : Border.all(color: p.borderSubtle)),
          child: Text(label, style: TextStyle(fontSize: 11.2, fontWeight: FontWeight.w600, color: primary ? p.onBrand : p.fg)),
        ),
      );

  Widget _todoBody(ZiMobilePalette p, ZiUiPalette uiPal, TodoList todo, List<({TodoPhase phase, TodoStep step})> steps) =>
      ZiTodoPlanInspectorBody(
        todo: todo,
        palette: uiPal,
        interactive: true,
        selectedStepIdx: _selectedStepIdx.clamp(0, steps.length - 1),
        onTapStep: (idx) => setState(() => _selectedStepIdx = idx),
        leadingIcon: ZiMobileIcon('spark', size: 13.5, color: p.brand),
      );

  Widget _jobsBody(ZiMobilePalette p, String sid, List<JobView> jobs, MobileNotifier n) => Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          for (final job in jobs)
            Builder(builder: (_) {
              final expanded = _expandedJobIds.contains(job.jobId);
              final ctrl = _jobInputCtrls.putIfAbsent(job.jobId, TextEditingController.new);
              final focus = _jobInputFocus.putIfAbsent(job.jobId, FocusNode.new);
              return _cardBox(
                p,
                job.waitingPrompt != null ? p.warnAmber.withValues(alpha: 0.5) : p.borderSubtle,
                Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Row(children: [
                      Expanded(child: Text(job.command, maxLines: expanded ? 3 : 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontFamily: 'monospace', fontSize: 11.4, fontWeight: FontWeight.w600, color: p.fg))),
                      const SizedBox(width: 6),
                      Text(ziFormatDuration(job.elapsedSecs * 1000), style: TextStyle(fontFamily: 'monospace', fontSize: 10.6, color: p.fgMuted)),
                    ]),
                    if (job.waitingPrompt != null) ...[const SizedBox(height: 4), Text(job.waitingPrompt!, style: TextStyle(fontSize: 11.2, color: p.warnAmber))],
                    if (job.tail.trim().isNotEmpty) ...[
                      const SizedBox(height: 4),
                      GestureDetector(
                        onTap: () => setState(() => expanded ? _expandedJobIds.remove(job.jobId) : _expandedJobIds.add(job.jobId)),
                        child: Text(
                          job.tail.trim(),
                          maxLines: expanded ? 18 : 2,
                          overflow: TextOverflow.ellipsis,
                          style: TextStyle(fontFamily: 'monospace', fontSize: 10.2, color: p.fgMuted, height: 1.4),
                        ),
                      ),
                    ],
                    if (job.waitingPrompt != null) ...[
                      const SizedBox(height: 6),
                      Row(children: [
                        Expanded(
                          child: Container(
                            padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 5),
                            decoration: BoxDecoration(color: p.surfaceSubtle, borderRadius: BorderRadius.circular(8), border: Border.all(color: p.borderSubtle)),
                            child: EditableText(
                              controller: ctrl,
                              focusNode: focus,
                              style: TextStyle(fontSize: 11.4, color: p.fg),
                              cursorColor: p.brand,
                              backgroundCursorColor: p.brandSoft,
                              onSubmitted: (v) {
                                final t = v.trim();
                                if (t.isNotEmpty) {
                                  ctrl.clear();
                                  unawaited(n.sendJobInput(sid, job.jobId, t));
                                }
                              },
                            ),
                          ),
                        ),
                        const SizedBox(width: 6),
                        _actionBtn(p, '发送', primary: true, onTap: () {
                          final t = ctrl.text.trim();
                          ctrl.clear();
                          unawaited(n.sendJobInput(sid, job.jobId, t.isEmpty ? 'y' : t));
                        }),
                      ]),
                    ],
                    const SizedBox(height: 6),
                    Row(children: [
                      if (job.waitingPrompt != null) ...[_actionBtn(p, '确认 (y)', primary: true, onTap: () => unawaited(n.sendJobInput(sid, job.jobId, 'y'))), const SizedBox(width: 6)],
                      if (job.tail.trim().isNotEmpty) ...[_actionBtn(p, expanded ? '收起日志' : '完整日志', onTap: () => setState(() => expanded ? _expandedJobIds.remove(job.jobId) : _expandedJobIds.add(job.jobId))), const SizedBox(width: 6)],
                      if (job.isActive) _actionBtn(p, '终止', onTap: () => unawaited(n.killJob(sid, job.jobId))),
                    ]),
                  ],
                ),
              );
            }),
        ],
      );

  Widget _agentsBody(ZiMobilePalette p, List<SubagentView> subagents) => Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          for (final sub in subagents)
            GestureDetector(
              onTap: widget.onOpenAgent == null
                  ? null
                  : () {
                      setState(() => _pop = _MobileDockPop.none);
                      widget.onOpenAgent!(sub);
                    },
              behavior: HitTestBehavior.opaque,
              child: _cardBox(
                p,
                sub.busy ? p.brandRing : (sub.error != null ? const Color(0x66EF4444) : p.borderSubtle),
                Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Row(children: [
                      Container(width: 6, height: 6, decoration: BoxDecoration(shape: BoxShape.circle, color: sub.error != null ? const Color(0xFFEF4444) : (sub.busy ? p.brand : p.accentGreen))),
                      const SizedBox(width: 6),
                      Expanded(child: Text(sub.name, style: TextStyle(fontSize: 12.0, fontWeight: FontWeight.w700, color: p.fg))),
                      if (sub.elapsedSecs > 0) Text(ziFormatDuration(sub.elapsedSecs * 1000), style: TextStyle(fontFamily: 'monospace', fontSize: 10.4, color: p.fgMuted)),
                      if (widget.onOpenAgent != null) ...[const SizedBox(width: 5), ZiMobileIcon('chev-r', size: 11.5, color: p.fgMuted)],
                    ]),
                    if (sub.goal.isNotEmpty || sub.report.isNotEmpty) ...[const SizedBox(height: 4), Text(sub.goal.isNotEmpty ? sub.goal : sub.report, maxLines: 2, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.2, color: p.fgMuted))],
                    if (sub.activeTools.isNotEmpty) ...[const SizedBox(height: 4), Text('执行中: ${sub.activeTools.join(', ')}', style: TextStyle(fontFamily: 'monospace', fontSize: 10.2, color: p.brand))],
                  ],
                ),
              ),
            ),
        ],
      );

  Widget _goalBody(ZiMobilePalette p, String sid, GoalView goal, MobileNotifier n) => Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(goal.condition, style: TextStyle(fontSize: 12.2, color: p.fg, height: 1.4)),
          for (final c in goal.criteria) ...[
            const SizedBox(height: 4),
            Row(children: [ZiMobileIcon('check', size: 11.5, color: goal.isAchieved ? p.accentGreen : p.fgMuted), const SizedBox(width: 6), Expanded(child: Text(c.label, style: TextStyle(fontSize: 11.4, color: p.fgMuted)))]),
          ],
          const SizedBox(height: 8),
          Align(alignment: Alignment.centerRight, child: _actionBtn(p, '关闭 /goal', onTap: () { setState(() => _pop = _MobileDockPop.none); unawaited(n.clearGoal(sid)); })),
        ],
      );
}
