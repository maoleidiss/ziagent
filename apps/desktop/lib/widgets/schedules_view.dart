import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../protocol/models.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'remote_dir_picker.dart';
import 'zi_controls.dart';

Color _scheduleColor(String key, ZiDesignPalette p) => switch (key) {
      'emerald' || 'green' => p.isDark ? const Color(0xFF34D399) : const Color(0xFF2D8A68),
      'amber' || 'gold' => p.isDark ? const Color(0xFFFBBF24) : const Color(0xFFC28336),
      'orange' => p.brand,
      'violet' || 'purple' => p.isDark ? const Color(0xFFA78BFA) : const Color(0xFF7C3AED),
      _ => p.isDark ? const Color(0xFF60A5FA) : const Color(0xFF3B66A8),
    };

String _fmtDurationMs(int? ms, bool en) {
  if (ms == null || ms <= 0) return en ? '<1s' : '<1秒';
  if (ms < 1000) return '${ms}ms';
  final secs = ms / 1000.0;
  if (secs < 60) return '${secs.toStringAsFixed(1)}s';
  final mins = (ms / 60000).floor();
  final remS = ((ms % 60000) / 1000).round();
  return en ? '${mins}m${remS}s' : '$mins分$remS秒';
}

String _fmtHhMm(int ms) {
  final dt = DateTime.fromMillisecondsSinceEpoch(ms);
  return '${dt.hour.toString().padLeft(2, '0')}:${dt.minute.toString().padLeft(2, '0')}';
}

String _fmtMdHm(int ms) {
  final dt = DateTime.fromMillisecondsSinceEpoch(ms);
  return '${dt.month.toString().padLeft(2, '0')}-${dt.day.toString().padLeft(2, '0')} ${_fmtHhMm(ms)}';
}

/// 相对今天的日常称谓（今天/明天/昨天），非三者返回空串。
String _relDayWord(int ms, bool en, int nowMs) {
  final d = DateTime.fromMillisecondsSinceEpoch(ms);
  final n = DateTime.fromMillisecondsSinceEpoch(nowMs);
  final day = DateTime(d.year, d.month, d.day);
  final today = DateTime(n.year, n.month, n.day);
  final diff = day.difference(today).inDays;
  if (diff == 0) return en ? 'today' : '今天';
  if (diff == 1) return en ? 'tomorrow' : '明天';
  if (diff == -1) return en ? 'yesterday' : '昨天';
  return '';
}

/// 触发方式的自解释文案：优先用任务自身的触发规格计算，
/// 这样列表视图与工具提示不依赖时间轴窗口范围（窗口外的一次性任务同样可读）。
String _triggerSummary(ScheduledJobView job, bool en) {
  final t = job.trigger;
  final hm = '${t.hour.toString().padLeft(2, '0')}:${t.minute.toString().padLeft(2, '0')}';
  switch (t.kind) {
    case 'weekly':
      const wdZh = ['周一', '周二', '周三', '周四', '周五', '周六', '周日'];
      const wdEn = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
      final days = ([...t.weekdays]..sort()).where((i) => i >= 0 && i < 7).map((i) => en ? wdEn[i] : wdZh[i]).join('、');
      return en ? 'Weekly $days $hm' : '每周 $days $hm';
    case 'interval':
      final m = t.everyMinutes;
      if (m > 0 && m % 1440 == 0) return en ? 'Every ${m ~/ 1440} day(s)' : '每隔 ${m ~/ 1440} 天';
      if (m > 0 && m % 60 == 0) return en ? 'Every ${m ~/ 60} hour(s)' : '每隔 ${m ~/ 60} 小时';
      return en ? 'Every $m min' : '每隔 $m 分钟';
    case 'cron':
      return 'Cron ${t.expr}';
    case 'once':
      if (t.atMs <= 0) return en ? 'One-time' : '一次性';
      return en ? 'Once ${_fmtMdHm(t.atMs)}' : '一次性 ${_fmtMdHm(t.atMs)}';
    default:
      return en ? 'Daily $hm' : '每天 $hm';
  }
}

/// 下次执行文案（列表视图）：优先服务端给出的 next_run_at_ms，
/// 缺失时回退到时间轴窗口内首个未来槽位。
String _nextRunLabel(ScheduleTimelineRowView row, bool en, int nowMs) {
  final job = row.job;
  if (!job.enabled) return en ? 'Paused' : '已暂停';
  int? next = job.nextRunAtMs;
  if (next == null || next <= 0) {
    for (final s in row.slots) {
      if (s.timestampMs >= nowMs && s.run == null) { next = s.timestampMs; break; }
    }
  }
  if (next == null || next <= 0) return en ? 'No upcoming run' : '暂无下次执行';
  final rel = _relDayWord(next, en, nowMs);
  final base = en ? 'Next ${_fmtMdHm(next)}' : '下次 ${_fmtMdHm(next)}';
  return rel.isEmpty ? base : '$base · $rel';
}

/// 上次执行文案（列表视图）。
String _lastRunLabel(ScheduleTimelineRowView row, bool en) {
  final job = row.job;
  final at = job.lastRunAtMs;
  if (at == null || at <= 0) return en ? 'Never run yet' : '尚未执行';
  final dur = _fmtDurationMs(job.lastDurationMs, en);
  final status = switch (job.lastStatus) {
    'succeeded' => en ? 'done' : '已完成',
    'failed' => en ? 'failed' : '失败',
    'running' => en ? 'running' : '执行中',
    'interrupted' => en ? 'interrupted' : '已中断',
    final s? => s,
    null => '',
  };
  return en ? 'Last ${_fmtMdHm(at)} · $status · $dur' : '上次 ${_fmtMdHm(at)} · $status · 用时 $dur';
}

/// 定时任务视图（规划任务）：默认甘特时间轴，可切换为列表；
/// 项目分组 / 3天·周粒度 / 起始·执行时长·待执行·周期连接·一次性标识 / 当前红线 / 自动超时补跑
class ZiSchedulesView extends ConsumerStatefulWidget {
  const ZiSchedulesView({super.key, required this.palette, required this.lang});

  final ZiDesignPalette palette;
  final String lang;

  @override
  ConsumerState<ZiSchedulesView> createState() => _ZiSchedulesViewState();
}

class _ZiSchedulesViewState extends ConsumerState<ZiSchedulesView> {
  String _statusFilter = 'all'; // all | enabled | paused
  String _projectFilter = 'all';
  String _viewMode = 'gantt'; // gantt（默认）| list
  String _granularity = '3day'; // 3day | week
  int _windowOffset = 0; // 0 = current window
  bool _projectMenuOpen = false;
  Timer? _clockTimer;
  int _nowMs = DateTime.now().millisecondsSinceEpoch;

  String? _hoverRowJobId;
  ({int ts, String title, String subtitle, String? sessionId, String? sessionDir, String? workspace})? _hoverSlot;
  Offset? _hoverLocalPos;
  final GlobalKey _timelineBodyKey = GlobalKey();

  @override
  void initState() {
    super.initState();
    _clockTimer = Timer.periodic(const Duration(seconds: 30), (_) {
      if (mounted) setState(() => _nowMs = DateTime.now().millisecondsSinceEpoch);
    });
    Future.microtask(() {
      if (mounted) _loadWindow();
    });
  }

  @override
  void dispose() {
    _clockTimer?.cancel();
    super.dispose();
  }

  ({int startMs, int endMs, String label}) _computeWindow() {
    final now = DateTime.now();
    final todayStart = DateTime(now.year, now.month, now.day);
    final en = widget.lang == 'en';
    String rangeLabel(DateTime a, DateTime b) => en
        ? '${a.month}/${a.day} – ${b.month}/${b.day}'
        : '${a.month}月${a.day}日 – ${b.month}月${b.day}日';
    if (_granularity == '3day') {
      // 3 天窗：昨天–今天–明天（翻页每次平移 3 天），起始时刻标识可读、对照最近三天。
      final start = todayStart.add(Duration(days: _windowOffset * 3 - 1));
      final endDay = start.add(const Duration(days: 2));
      final endMs = start.add(const Duration(days: 3)).millisecondsSinceEpoch - 1;
      return (startMs: start.millisecondsSinceEpoch, endMs: endMs, label: rangeLabel(start, endDay));
    }
    // 周窗：今天所在周的周一至周日（翻页每次平移一周）。
    final thisMonday = todayStart.subtract(Duration(days: todayStart.weekday - 1));
    final start = thisMonday.add(Duration(days: _windowOffset * 7));
    final endDay = start.add(const Duration(days: 6));
    final endMs = start.add(const Duration(days: 7)).millisecondsSinceEpoch - 1;
    return (startMs: start.millisecondsSinceEpoch, endMs: endMs, label: rangeLabel(start, endDay));
  }

  Future<void> _loadWindow() {
    final w = _computeWindow();
    return ref.read(workbenchProvider.notifier).refreshScheduleTimeline(
          rangeStartMs: w.startMs,
          rangeEndMs: w.endMs,
          project: _projectFilter,
          status: _statusFilter,
        );
  }

  void _openEditor({ScheduledJobView? edit}) {
    final p = widget.palette;
    final en = widget.lang == 'en';
    final wb = ref.read(workbenchProvider);
    ziShowCenteredDialog<void>(
      context,
      barrierLabel: 'schedule-editor',
      builder: (ctx) => _ScheduleEditorModal(
        palette: p,
        en: en,
        existing: edit,
        defaultWorkspace: wb.workspace,
        bots: wb.bots,
        groups: wb.groups,
        catalog: wb.effectiveCatalogFor(wb.activeSession),
        onSave: (req) => ref.read(workbenchProvider.notifier).upsertSchedule(req),
        onDelete: edit == null ? null : () => ref.read(workbenchProvider.notifier).deleteSchedule(edit.id),
        onRunNow: edit == null ? null : () => ref.read(workbenchProvider.notifier).runScheduleNow(edit.id),
        onFetchRuns: edit == null ? null : () => ref.read(workbenchProvider.notifier).getScheduleRuns(edit.id),
        onOpenRunSession: (run) async {
          Navigator.of(ctx).pop();
          await ref.read(workbenchProvider.notifier).openExistingSession(
                sessionId: run.sessionId,
                workspace: run.workspace,
                sessionDir: run.sessionDir,
              );
        },
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final en = widget.lang == 'en';
    final notifier = ref.read(workbenchProvider.notifier);
    final tl = ref.watch(workbenchProvider.select((s) => s.scheduleTimeline));
    final loading = ref.watch(workbenchProvider.select((s) => s.schedulesLoading));
    final win = _computeWindow();

    final rows = tl?.rows ?? const <ScheduleTimelineRowView>[];
    final projects = tl?.projects ?? const <String>[];
    final totalCount = tl?.totalCount ?? 0;
    final enabledCount = tl?.enabledCount ?? 0;
    final pausedCount = tl?.pausedCount ?? 0;

    // 按项目分组
    final grouped = <String, List<ScheduleTimelineRowView>>{};
    for (final r in rows) {
      final proj = r.job.project.isNotEmpty ? r.job.project : (en ? 'Default' : '默认项目');
      grouped.putIfAbsent(proj, () => []).add(r);
    }

    final spanMs = math.max(1, win.endMs - win.startMs);
    final nowFrac = ((_nowMs - win.startMs) / spanMs).clamp(-1.0, 2.0);
    final showNowLine = nowFrac >= 0.0 && nowFrac <= 1.0;

    return LayoutBuilder(
      builder: (context, box) {
        final narrow = box.maxWidth < 740;
        final leftColW = narrow ? 156.0 : 214.0;

        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            // ── 顶部状态 Tab + 项目下拉 + 新建按钮 ─────────────────────────
            Row(children: [
              _FilterTab(label: en ? 'All' : '全部', count: totalCount, selected: _statusFilter == 'all', palette: p, onTap: () { setState(() => _statusFilter = 'all'); _loadWindow(); }),
              const SizedBox(width: 6),
              _FilterTab(label: en ? 'Enabled' : '已启用', count: enabledCount, selected: _statusFilter == 'enabled', palette: p, onTap: () { setState(() => _statusFilter = 'enabled'); _loadWindow(); }),
              const SizedBox(width: 6),
              _FilterTab(label: en ? 'Paused' : '暂停', count: pausedCount, selected: _statusFilter == 'paused', palette: p, onTap: () { setState(() => _statusFilter = 'paused'); _loadWindow(); }),
              const Spacer(),
              // 视图切换：默认甘特图，可切换为列表视图（与筛选/项目过滤共享）
              ZiSegmentControl<String>(value: _viewMode, palette: p, options: [('list', en ? 'List' : '列表'), ('gantt', en ? 'Gantt' : '甘特')], onChanged: (v) => setState(() => _viewMode = v)),
              const SizedBox(width: 8),
              ZiAnchoredPopover(
                isOpen: _projectMenuOpen, targetAnchor: Alignment.bottomRight, followerAnchor: Alignment.topRight, offset: const Offset(0, 5),
                onTapOutside: () => setState(() => _projectMenuOpen = false),
                popoverBuilder: (_) => ziPopupMenuCard(palette: p, prefs: ref.read(themePrefsProvider), width: 176, children: [
                  ZiMenuRow(label: en ? 'All Projects' : '全部项目', selected: _projectFilter == 'all', showCheck: true, palette: p, onTap: () { setState(() { _projectFilter = 'all'; _projectMenuOpen = false; }); _loadWindow(); }),
                  for (final proj in projects)
                    ZiMenuRow(label: proj, selected: _projectFilter == proj, showCheck: true, palette: p, onTap: () { setState(() { _projectFilter = proj; _projectMenuOpen = false; }); _loadWindow(); }),
                ]),
                child: ZiHoverTap(
                  onTap: () => setState(() => _projectMenuOpen = !_projectMenuOpen),
                  builder: (_, hovered, _) => Container(
                    padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
                    decoration: BoxDecoration(color: hovered ? p.hover : p.surface.withValues(alpha: 0.72), borderRadius: BorderRadius.circular(8), border: Border.all(color: p.line)),
                    child: Row(mainAxisSize: MainAxisSize.min, children: [
                      Text(_projectFilter == 'all' ? (en ? 'All Projects' : '全部项目') : _projectFilter, style: TextStyle(fontSize: 12, fontWeight: FontWeight.w500, color: p.ink)),
                      const SizedBox(width: 5),
                      ziAnimatedChevron(_projectMenuOpen, icon: 'down', openTurns: 0.5, color: p.muted),
                    ]),
                  ),
                ),
              ),
              const SizedBox(width: 8),
              ZiButton(label: en ? 'New Schedule' : '新建任务', icon: 'plus', variant: ZiButtonVariant.primary, palette: p, onTap: () => _openEditor()),
            ]),
            const SizedBox(height: 12),

            // ── 主卡片：甘特时间轴（默认）/ 列表视图 ─────────────────────────
            if (_viewMode == 'list')
              _buildListView(grouped, p, en, notifier, narrow)
            else
            ZiGlassCard(
              palette: p, useGradient: true,
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  // 工具栏：日期翻页 + 今天 | 日/周 + 图例
                  Padding(
                    padding: const EdgeInsets.fromLTRB(14, 11, 14, 11),
                    child: Wrap(
                      spacing: 10, runSpacing: 8, alignment: WrapAlignment.spaceBetween, crossAxisAlignment: WrapCrossAlignment.center,
                      children: [
                        Row(mainAxisSize: MainAxisSize.min, children: [
                          _SmallNavBtn(icon: 'left', palette: p, onTap: () { setState(() => _windowOffset--); _loadWindow(); }),
                          const SizedBox(width: 6),
                          Text(win.label, style: TextStyle(fontSize: 13.0, fontWeight: FontWeight.w700, color: p.ink)),
                          const SizedBox(width: 6),
                          _SmallNavBtn(icon: 'right', palette: p, onTap: () { setState(() => _windowOffset++); _loadWindow(); }),
                          const SizedBox(width: 8),
                          ZiButton(label: en ? 'Today' : '今天', padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4), fontSize: 11.4, palette: p, onTap: () { setState(() => _windowOffset = 0); _loadWindow(); }),
                          if (loading) ...[const SizedBox(width: 8), ZiSpinIcon(size: 13, color: p.muted)],
                        ]),
                        Wrap(spacing: 12, runSpacing: 6, crossAxisAlignment: WrapCrossAlignment.center, children: [
                          ZiSegmentControl<String>(value: _granularity, palette: p, options: [('3day', en ? '3 Days' : '3天'), ('week', en ? 'Week' : '周')], onChanged: (g) { setState(() { _granularity = g; _windowOffset = 0; }); _loadWindow(); }),
                          _LegendItem(palette: p, glyph: Container(width: 2.2, height: 11, decoration: BoxDecoration(color: const Color(0xFF3B66A8), borderRadius: BorderRadius.circular(2))), label: en ? 'Start' : '起始'),
                          _LegendItem(palette: p, glyph: Container(width: 11, height: 6, decoration: BoxDecoration(color: const Color(0xFF3B66A8).withValues(alpha: 0.55), borderRadius: BorderRadius.circular(99))), label: en ? 'Executed' : '执行时长'),
                          _LegendItem(palette: p, glyph: SizedBox(width: 13, height: 8, child: CustomPaint(painter: _DashedPillPainter(const Color(0xFF3B66A8)))), label: en ? 'Pending' : '待执行'),
                          _LegendItem(palette: p, glyph: Container(width: 12, height: 3, decoration: BoxDecoration(color: const Color(0xFF3B66A8).withValues(alpha: 0.25), borderRadius: BorderRadius.circular(2))), label: en ? 'Recurring link' : '周期连接'),
                          _LegendItem(palette: p, glyph: Container(width: 3, height: 11, decoration: BoxDecoration(color: const Color(0xFF3B66A8), borderRadius: BorderRadius.circular(2), boxShadow: [BoxShadow(color: const Color(0xFF3B66A8).withValues(alpha: 0.45), blurRadius: 3)])), label: en ? 'Once' : '一次性'),
                        ]),
                      ],
                    ),
                  ),
                  ziDivider(p),

                  // 列头行（项目/任务 + 日/周格子头 + 红色当前时间徽章）
                  SizedBox(
                    height: 44,
                    child: Row(children: [
                      Container(
                        width: leftColW, padding: const EdgeInsets.symmetric(horizontal: 14), alignment: Alignment.centerLeft,
                        decoration: BoxDecoration(border: Border(right: BorderSide(color: p.line))),
                        child: Text(en ? 'Project / Task' : '项目 / 任务', style: TextStyle(fontSize: 11.2, fontWeight: FontWeight.w500, color: p.muted)),
                      ),
                      Expanded(
                        child: LayoutBuilder(builder: (_, hbox) => Stack(clipBehavior: Clip.none, children: [
                          CustomPaint(size: Size(hbox.maxWidth, 44), painter: _TimelineHeaderPainter(startMs: win.startMs, endMs: win.endMs, granularity: _granularity, palette: p, en: en, nowMs: _nowMs)),
                          if (showNowLine)
                            Positioned(
                              // 当前时刻徽章骑在列头下沿，与下方红线同 x 对齐（参考图：红徽章压线）
                              left: (nowFrac * hbox.maxWidth - 20).clamp(2.0, math.max(2.0, hbox.maxWidth - 42)), bottom: -9,
                              child: Container(padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 1), decoration: BoxDecoration(color: p.danger, borderRadius: BorderRadius.circular(4)), child: Text(_fmtHhMm(_nowMs), style: ZiTypography.mono(fontSize: 9.8, fontWeight: FontWeight.w700, color: const Color(0xFFFFFFFF)))),
                            ),
                        ])),
                      ),
                    ]),
                  ),
                  ziDivider(p),

                  // 主体任务分组列表
                  if (grouped.isEmpty)
                    Padding(
                      padding: const EdgeInsets.symmetric(vertical: 42, horizontal: 20),
                      child: Column(children: [
                        ZiIcon('calendar', size: 28, color: p.muted.withValues(alpha: 0.65)),
                        const SizedBox(height: 10),
                        Text(en ? 'No scheduled tasks yet' : '暂无定时任务', style: TextStyle(fontSize: 13.8, fontWeight: FontWeight.w600, color: p.ink)),
                        const SizedBox(height: 5),
                        Text(en ? 'Create daily, weekly, interval, Cron, or one-time tasks. Missed runs automatically catch up once on daemon start.' : '支持每天、每周、固定间隔、Cron 或一次性定时执行；后台错过且未完成时会在重新启动后自动补跑一次。', textAlign: TextAlign.center, style: TextStyle(fontSize: 12.0, color: p.muted, height: 1.45)),
                        const SizedBox(height: 14),
                        ZiButton(label: en ? 'Create First Task' : '创建第一个定时任务', icon: 'plus', variant: ZiButtonVariant.primary, palette: p, onTap: () => _openEditor()),
                      ]),
                    )
                  else
                    Stack(key: _timelineBodyKey, clipBehavior: Clip.none, children: [
                      Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
                        for (final entry in grouped.entries) ...[
                          _buildProjectHeaderRow(entry.key, entry.value, leftColW, win, p),
                          for (final row in entry.value) _buildTaskRow(row, leftColW, win, p, en, notifier),
                        ],
                      ]),
                      if (_hoverSlot != null && _hoverLocalPos != null)
                        Positioned(
                          left: math.max(leftColW + 8, _hoverLocalPos!.dx - 88), top: math.max(4, _hoverLocalPos!.dy - 46),
                          child: IgnorePointer(
                            child: Container(
                              constraints: const BoxConstraints(maxWidth: 260), padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
                              decoration: BoxDecoration(color: p.isDark ? const Color(0xEE181B24) : const Color(0xEE1F2430), borderRadius: BorderRadius.circular(10), boxShadow: const [BoxShadow(color: Color(0x33000000), blurRadius: 12, offset: Offset(0, 4))]),
                              child: Column(crossAxisAlignment: CrossAxisAlignment.start, mainAxisSize: MainAxisSize.min, children: [
                                Text(_hoverSlot!.title, style: const TextStyle(fontSize: 11.4, fontWeight: FontWeight.w600, color: Color(0xFFFFFFFF))),
                                if (_hoverSlot!.subtitle.isNotEmpty) Text(_hoverSlot!.subtitle, maxLines: 2, overflow: TextOverflow.ellipsis, style: const TextStyle(fontSize: 10.2, color: Color(0xFFD1D5DB))),
                              ]),
                            ),
                          ),
                        ),
                    ]),
                ],
              ),
            ),
          ],
        );
      },
    );
  }

  /// 列表视图（参考图右侧「列表」形态）：按项目分组平铺，
  /// 每行给出触发方式、下次执行、上次执行与状态，并常驻立即执行/暂停/编辑动作。
  Widget _buildListView(
    Map<String, List<ScheduleTimelineRowView>> grouped,
    ZiDesignPalette p,
    bool en,
    WorkbenchNotifier notifier,
    bool narrow,
  ) {
    if (grouped.isEmpty) {
      return ZiGlassCard(
        palette: p,
        useGradient: true,
        child: Padding(
          padding: const EdgeInsets.symmetric(vertical: 42, horizontal: 20),
          child: Column(children: [
            ZiIcon('calendar', size: 28, color: p.muted.withValues(alpha: 0.65)),
            const SizedBox(height: 10),
            Text(en ? 'No scheduled tasks yet' : '暂无定时任务', style: TextStyle(fontSize: 13.8, fontWeight: FontWeight.w600, color: p.ink)),
            const SizedBox(height: 5),
            Text(en ? 'Create daily, weekly, interval, Cron, or one-time tasks. Missed runs automatically catch up once on daemon start.' : '支持每天、每周、固定间隔、Cron 或一次性定时执行；后台错过且未完成时会在重新启动后自动补跑一次。', textAlign: TextAlign.center, style: TextStyle(fontSize: 12.0, color: p.muted, height: 1.45)),
            const SizedBox(height: 14),
            ZiButton(label: en ? 'Create First Task' : '创建第一个定时任务', icon: 'plus', variant: ZiButtonVariant.primary, palette: p, onTap: () => _openEditor()),
          ]),
        ),
      );
    }
    return ZiGlassCard(
      palette: p,
      useGradient: true,
      child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        // 列头
        Padding(
          padding: const EdgeInsets.fromLTRB(14, 11, 14, 9),
          child: Row(children: [
            const SizedBox(width: 18),
            Expanded(flex: 3, child: Text(en ? 'Project / Task' : '项目 / 任务', style: TextStyle(fontSize: 11.2, fontWeight: FontWeight.w500, color: p.muted))),
            if (!narrow) ...[
              Expanded(flex: 2, child: Text(en ? 'Next run' : '下次执行', style: TextStyle(fontSize: 11.2, fontWeight: FontWeight.w500, color: p.muted))),
              Expanded(flex: 2, child: Text(en ? 'Last run' : '上次执行', style: TextStyle(fontSize: 11.2, fontWeight: FontWeight.w500, color: p.muted))),
            ],
            const SizedBox(width: 86),
          ]),
        ),
        ziDivider(p),
        for (final entry in grouped.entries) ...[
          Padding(
            padding: const EdgeInsets.fromLTRB(14, 10, 14, 2),
            child: Row(children: [
              ziDot(_scheduleColor(entry.value.first.job.color, p), size: 7),
              const SizedBox(width: 7),
              Expanded(child: Text(entry.key, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 12.0, fontWeight: FontWeight.w700, color: p.ink))),
              ZiHopNumber(text: '${entry.value.length}', style: ZiTypography.mono(fontSize: 11.0, color: p.muted)),
            ]),
          ),
          for (final row in entry.value) _buildListRow(row, p, en, notifier, narrow),
        ],
        const SizedBox(height: 6),
      ]),
    );
  }

  Widget _buildListRow(
    ScheduleTimelineRowView row,
    ZiDesignPalette p,
    bool en,
    WorkbenchNotifier notifier,
    bool narrow,
  ) {
    final job = row.job;
    final accent = _scheduleColor(job.color, p);
    final isHovered = _hoverRowJobId == job.id;
    final triggerText = job.trigger.kind == 'once' && job.trigger.atMs > 0
        ? '${_triggerSummary(job, en)}${_relDayWord(job.trigger.atMs, en, _nowMs).isEmpty ? '' : ' · ${_relDayWord(job.trigger.atMs, en, _nowMs)}'}'
        : _triggerSummary(job, en);
    return MouseRegion(
      onEnter: (_) => setState(() => _hoverRowJobId = job.id),
      onExit: (_) => setState(() {
        if (_hoverRowJobId == job.id) _hoverRowJobId = null;
      }),
      child: Container(
        decoration: BoxDecoration(
          color: isHovered ? p.hover.withValues(alpha: 0.35) : const Color(0x00000000),
          border: Border(bottom: BorderSide(color: p.seamSoft, width: 0.8)),
        ),
        padding: const EdgeInsets.fromLTRB(14, 9, 8, 9),
        child: Row(crossAxisAlignment: CrossAxisAlignment.center, children: [
          Expanded(
            child: GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTap: () => _openEditor(edit: job),
              child: Row(crossAxisAlignment: CrossAxisAlignment.center, children: [
                ziDot(accent, size: 8),
                const SizedBox(width: 10),
                Expanded(
                  flex: 3,
                  child: Column(crossAxisAlignment: CrossAxisAlignment.start, mainAxisSize: MainAxisSize.min, children: [
                    Row(children: [
                      Expanded(
                        child: Text(
                          job.name,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: TextStyle(fontSize: 12.8, fontWeight: FontWeight.w600, color: job.enabled ? p.ink : p.muted),
                        ),
                      ),
                      const SizedBox(width: 6),
                      if (job.running)
                        ZiBadge(label: en ? 'Running' : '执行中', color: p.brand, backgroundColor: p.brandSoft, fontSize: 9.2)
                      else if (job.overdueMissedSlotMs != null && job.enabled)
                        ZiBadge(label: en ? 'Catch-up' : '待补跑', color: p.warn, backgroundColor: p.warn.withValues(alpha: 0.14), fontSize: 9.2)
                      else if (!job.enabled)
                        ZiBadge(label: en ? 'Paused' : '已暂停', color: p.muted, backgroundColor: p.hover, fontSize: 9.2),
                    ]),
                    const SizedBox(height: 2),
                    Text(
                      job.enabled ? triggerText : (en ? 'Paused · $triggerText' : '已暂停 · $triggerText'),
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(fontSize: 11.0, color: p.muted.withValues(alpha: job.enabled ? 0.95 : 0.75)),
                    ),
                  ]),
                ),
                if (!narrow) ...[
                  const SizedBox(width: 12),
                  Expanded(
                    flex: 2,
                    child: Text(
                      _nextRunLabel(row, en, _nowMs),
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(fontSize: 11.8, fontWeight: FontWeight.w500, color: job.enabled ? p.ink : p.muted),
                    ),
                  ),
                  const SizedBox(width: 12),
                  Expanded(
                    flex: 2,
                    child: Text(
                      _lastRunLabel(row, en),
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(fontSize: 11.2, color: p.muted),
                    ),
                  ),
                ] else ...[
                  const SizedBox(width: 8),
                  Expanded(
                    flex: 2,
                    child: Text(
                      _nextRunLabel(row, en, _nowMs),
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      textAlign: TextAlign.end,
                      style: TextStyle(fontSize: 11.2, color: job.enabled ? p.ink : p.muted),
                    ),
                  ),
                ],
              ]),
            ),
          ),
          const SizedBox(width: 4),
          ZiIconButton(icon: 'play', palette: p, size: 24, iconSize: 11, onTap: () => notifier.runScheduleNow(job.id)),
          ZiIconButton(icon: job.enabled ? 'pause' : 'refresh', palette: p, size: 24, iconSize: 11, onTap: () => notifier.toggleSchedule(job.id, !job.enabled)),
          ZiIconButton(icon: 'edit', palette: p, size: 24, iconSize: 11, onTap: () => _openEditor(edit: job)),
        ]),
      ),
    );
  }

  Widget _buildProjectHeaderRow(
    String project,
    List<ScheduleTimelineRowView> rows,
    double leftColW,
    ({int startMs, int endMs, String label}) win,
    ZiDesignPalette p,
  ) {
    final accent = _scheduleColor(rows.first.job.color, p);
    return Container(
      height: 32,
      decoration: BoxDecoration(border: Border(bottom: BorderSide(color: p.seamSoft, width: 0.8))),
      child: Row(
        children: [
          Container(
            width: leftColW,
            padding: const EdgeInsets.symmetric(horizontal: 14),
            decoration: BoxDecoration(border: Border(right: BorderSide(color: p.line))),
            child: Row(
              children: [
                ziDot(accent, size: 7),
                const SizedBox(width: 7),
                Expanded(
                  child: Text(
                    project,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(fontSize: 12.0, fontWeight: FontWeight.w700, color: p.ink),
                  ),
                ),
                ZiHopNumber(
                  text: '${rows.length}',
                  style: ZiTypography.mono(fontSize: 11.0, color: p.muted),
                ),
              ],
            ),
          ),
          Expanded(
            child: CustomPaint(
              size: const Size(double.infinity, 32),
              painter: _TimelineGridBgPainter(
                startMs: win.startMs,
                endMs: win.endMs,
                granularity: _granularity,
                palette: p,
                nowMs: _nowMs,
              ),
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildTaskRow(
    ScheduleTimelineRowView row,
    double leftColW,
    ({int startMs, int endMs, String label}) win,
    ZiDesignPalette p,
    bool en,
    WorkbenchNotifier notifier,
  ) {
    final job = row.job;
    final accent = _scheduleColor(job.color, p);
    final isHovered = _hoverRowJobId == job.id;
    // 左列副标题优先服务端触发文案；一次性任务改用本地计算的完整日期时间，
    // 保证「一次性 12-11 04:50」这类起始时间标识在任何窗口下都可读。
    final baseLabel = job.trigger.kind == 'once' ? _triggerSummary(job, en) : (row.triggerLabel.isNotEmpty ? row.triggerLabel : _triggerSummary(job, en));
    final subLabel = job.enabled ? baseLabel : (en ? 'Paused · $baseLabel' : '已暂停 · $baseLabel');

    return MouseRegion(
      onEnter: (_) => setState(() => _hoverRowJobId = job.id),
      onExit: (_) => setState(() {
        if (_hoverRowJobId == job.id) _hoverRowJobId = null;
      }),
      child: Container(
        height: 54,
        decoration: BoxDecoration(
          color: isHovered ? p.hover.withValues(alpha: 0.35) : const Color(0x00000000),
          border: Border(bottom: BorderSide(color: p.seamSoft, width: 0.8)),
        ),
        child: Row(
          children: [
            // 左侧任务信息与快捷动作
            GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTap: () => _openEditor(edit: job),
              child: Container(
                width: leftColW,
                padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 6),
                decoration: BoxDecoration(border: Border(right: BorderSide(color: p.line))),
                child: Row(
                  children: [
                    Expanded(
                      child: Column(
                        mainAxisAlignment: MainAxisAlignment.center,
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Row(
                            children: [
                              Expanded(
                                child: Text(
                                  job.name,
                                  maxLines: 1,
                                  overflow: TextOverflow.ellipsis,
                                  style: TextStyle(
                                    fontSize: 12.6,
                                    fontWeight: FontWeight.w500,
                                    color: job.enabled ? p.ink : p.muted,
                                  ),
                                ),
                              ),
                              if (job.running)
                                ZiBadge(label: en ? 'Running' : '执行中', color: p.brand, backgroundColor: p.brandSoft, fontSize: 9.2)
                              else if (job.overdueMissedSlotMs != null && job.enabled)
                                ZiBadge(label: en ? 'Catch-up' : '待补跑', color: p.warn, backgroundColor: p.warn.withValues(alpha: 0.14), fontSize: 9.2),
                            ],
                          ),
                          const SizedBox(height: 2),
                          Text(
                            subLabel,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: TextStyle(fontSize: 10.6, color: p.muted.withValues(alpha: job.enabled ? 0.9 : 0.68)),
                          ),
                        ],
                      ),
                    ),
                    if (isHovered) ...[
                      ZiIconButton(
                        icon: 'play',
                        palette: p,
                        size: 22,
                        iconSize: 11,
                        onTap: () => notifier.runScheduleNow(job.id),
                      ),
                      ZiIconButton(
                        icon: job.enabled ? 'pause' : 'refresh',
                        palette: p,
                        size: 22,
                        iconSize: 11,
                        onTap: () => notifier.toggleSchedule(job.id, !job.enabled),
                      ),
                    ],
                  ],
                ),
              ),
            ),

            // 右侧甘特轨道
            Expanded(
              child: LayoutBuilder(
                builder: (ctx, trackBox) {
                  final trackW = math.max(10.0, trackBox.maxWidth);
                  return MouseRegion(
                    onExit: (_) {
                      if (_hoverSlot != null) setState(() => _hoverSlot = null);
                    },
                    onHover: (ev) => _handleTrackHover(row, ev, trackW, ctx),
                    child: GestureDetector(
                      behavior: HitTestBehavior.opaque,
                      onTapUp: (details) => _handleTrackTap(row, details.localPosition.dx, trackW, notifier),
                      child: CustomPaint(
                        size: Size(trackW, 54),
                        painter: _TaskTrackPainter(
                          row: row,
                          accent: accent,
                          startMs: win.startMs,
                          endMs: win.endMs,
                          granularity: _granularity,
                          palette: p,
                          nowMs: _nowMs,
                        ),
                      ),
                    ),
                  );
                },
              ),
            ),
          ],
        ),
      ),
    );
  }

  ({int ts, String title, String subtitle, String? sessionId, String? sessionDir, String? workspace})? _hitTestSlot(
    ScheduleTimelineRowView row,
    double dx,
    double trackW,
  ) {
    final w = _computeWindow();
    final span = math.max(1, w.endMs - w.startMs);
    final en = widget.lang == 'en';

    for (final slot in row.slots) {
      final sx = ((slot.timestampMs - w.startMs) / span) * trackW;
      if ((dx - sx).abs() <= 14.0) {
        final run = slot.run;
        final timeStr = _fmtMdHm(slot.timestampMs);
        if (run != null) {
          final dur = _fmtDurationMs(run.durationMs, en);
          final statusTxt = switch (run.status) {
            'succeeded' => run.catchUp ? (en ? 'Catch-up done · $dur' : '已补跑完成 · 用时 $dur') : (en ? 'Done · $dur' : '已完成 · 用时 $dur'),
            'running' => en ? 'Running...' : '正在执行...',
            'failed' => en ? 'Failed' : '执行失败',
            'interrupted' => en ? 'Interrupted (awaiting catch-up)' : '曾中断（待补跑）',
            _ => run.status,
          };
          return (
            ts: slot.timestampMs,
            title: '${row.job.name} · $timeStr · $statusTxt',
            subtitle: run.summary ?? run.error ?? (run.tokens != null ? '${ziFmtTokens(run.tokens!)} tokens' : ''),
            sessionId: run.sessionId,
            sessionDir: run.sessionDir,
            workspace: run.workspace ?? row.job.workspace,
          );
        }
        final rel = _relDayWord(slot.timestampMs, en, _nowMs);
        final relTxt = rel.isEmpty ? '' : ' · $rel';
        final countdown = slot.timestampMs > _nowMs ? (en ? ' · in ${_fmtDurationMs(slot.timestampMs - _nowMs, en)}' : ' · 还有 ${_fmtDurationMs(slot.timestampMs - _nowMs, en)}') : '';
        final stateTxt = slot.state == 'missed'
            ? (en ? 'Overdue (pending catch-up)' : '已超时未完成（待自动补跑）')
            : (slot.isOnce ? (en ? 'One-time trigger' : '一次性计划触发') : (en ? 'Scheduled trigger' : '周期计划触发'));
        return (
          ts: slot.timestampMs,
          title: '${row.job.name} · $timeStr$relTxt',
          subtitle: '$stateTxt$countdown',
          sessionId: null,
          sessionDir: null,
          workspace: row.job.workspace,
        );
      }
    }
    for (final run in row.extraRuns) {
      final rx = ((run.startedAtMs - w.startMs) / span) * trackW;
      if ((dx - rx).abs() <= 14.0) {
        return (
          ts: run.startedAtMs,
          title: '${row.job.name} · ${_fmtMdHm(run.startedAtMs)} · ${_fmtDurationMs(run.durationMs, en)}',
          subtitle: run.summary ?? run.error ?? '',
          sessionId: run.sessionId,
          sessionDir: run.sessionDir,
          workspace: run.workspace ?? row.job.workspace,
        );
      }
    }
    return null;
  }

  void _handleTrackHover(ScheduleTimelineRowView row, PointerHoverEvent ev, double trackW, BuildContext trackCtx) {
    final hit = _hitTestSlot(row, ev.localPosition.dx, trackW);
    if (hit == null) {
      if (_hoverSlot != null) setState(() => _hoverSlot = null);
      return;
    }
    final ro = trackCtx.findRenderObject();
    final parentRo = _timelineBodyKey.currentContext?.findRenderObject();
    Offset local = ev.localPosition;
    if (ro is RenderBox && parentRo is RenderBox) {
      local = parentRo.globalToLocal(ro.localToGlobal(ev.localPosition));
    }
    setState(() {
      _hoverSlot = hit;
      _hoverLocalPos = local;
    });
  }

  void _handleTrackTap(ScheduleTimelineRowView row, double dx, double trackW, WorkbenchNotifier notifier) {
    final hit = _hitTestSlot(row, dx, trackW);
    if (hit != null && ((hit.sessionDir ?? '').isNotEmpty || (hit.sessionId ?? '').isNotEmpty)) {
      notifier.openExistingSession(
        sessionId: hit.sessionId,
        workspace: hit.workspace,
        sessionDir: hit.sessionDir,
      );
    } else {
      _openEditor(edit: row.job);
    }
  }
}

/// 虚线圆角矩形描边（待执行胶囊 / 图例）：沿路径度量切分虚段绘制。
void _drawDashedRRect(Canvas canvas, Rect rect, Radius radius, Paint paint) {
  final path = Path()..addRRect(RRect.fromRectAndRadius(rect, radius));
  const dash = 3.0;
  const gap = 2.2;
  for (final metric in path.computeMetrics()) {
    var d = 0.0;
    while (d < metric.length) {
      final end = math.min(d + dash, metric.length);
      canvas.drawPath(metric.extractPath(d, end), paint);
      d = end + gap;
    }
  }
}

/// 图例「待执行」虚线空胶囊画笔。
class _DashedPillPainter extends CustomPainter {
  const _DashedPillPainter(this.color);
  final Color color;
  @override
  void paint(Canvas canvas, Size size) {
    _drawDashedRRect(
      canvas,
      Rect.fromLTWH(0.5, 0.5, size.width - 1, size.height - 1),
      const Radius.circular(4),
      Paint()
        ..color = color.withValues(alpha: 0.75)
        ..style = PaintingStyle.stroke
        ..strokeWidth = 1.1,
    );
  }

  @override
  bool shouldRepaint(covariant _DashedPillPainter old) => old.color != color;
}

class _TimelineHeaderPainter extends CustomPainter {
  const _TimelineHeaderPainter({
    required this.startMs,
    required this.endMs,
    required this.granularity,
    required this.palette,
    required this.en,
    required this.nowMs,
  });

  final int startMs, endMs, nowMs;
  final String granularity;
  final ZiDesignPalette palette;
  final bool en;

  @override
  void paint(Canvas canvas, Size size) {
    final cols = granularity == '3day' ? 3 : 7;
    final colW = size.width / cols;
    final gridPaint = Paint()
      ..color = palette.line.withValues(alpha: 0.7)
      ..strokeWidth = 0.7;
    final startDt = DateTime.fromMillisecondsSinceEpoch(startMs);
    final nowDt = DateTime.fromMillisecondsSinceEpoch(nowMs);
    const wdEn = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
    const wdZhFull = ['周一', '周二', '周三', '周四', '周五', '周六', '周日'];

    for (var i = 0; i < cols; i++) {
      final x = i * colW;
      if (i > 0) canvas.drawLine(Offset(x, 0), Offset(x, size.height), gridPaint);
      final d = startDt.add(Duration(days: i));
      final topLbl = en ? wdEn[d.weekday - 1] : wdZhFull[d.weekday - 1];
      final botLbl = '${d.day}';
      final isNowCol = d.year == nowDt.year && d.month == nowDt.month && d.day == nowDt.day;
      final topTp = TextPainter(
        text: TextSpan(
          text: topLbl,
          style: TextStyle(fontSize: 10.2, fontWeight: isNowCol ? FontWeight.w700 : FontWeight.w500, color: isNowCol ? palette.brand : palette.muted),
        ),
        textDirection: TextDirection.ltr,
      )..layout();
      topTp.paint(canvas, Offset(x + (colW - topTp.width) * 0.5, botLbl.isEmpty ? 15 : 6));
      topTp.dispose();
      if (botLbl.isNotEmpty) {
        final botTp = TextPainter(
          text: TextSpan(
            text: botLbl,
            style: ZiTypography.mono(fontSize: 11.4, fontWeight: isNowCol ? FontWeight.w700 : FontWeight.w600, color: isNowCol ? palette.brand : palette.ink),
          ),
          textDirection: TextDirection.ltr,
        )..layout();
        botTp.paint(canvas, Offset(x + (colW - botTp.width) * 0.5, 22));
        botTp.dispose();
      }
    }
  }

  @override
  bool shouldRepaint(covariant _TimelineHeaderPainter old) =>
      old.startMs != startMs || old.granularity != granularity || old.palette != palette || old.nowMs ~/ 60000 != nowMs ~/ 60000;
}

void _paintScheduleGrid(Canvas canvas, Size size, String granularity, ZiDesignPalette palette) {
  // 3 天窗按 6 小时细分网格，周窗按天分列
  final cols = granularity == '3day' ? 12 : 7, colW = size.width / cols;
  final gridPaint = Paint()..color = palette.line.withValues(alpha: 0.45)..strokeWidth = 0.7;
  for (var i = 1; i < cols; i++) {
    canvas.drawLine(Offset(i * colW, 0), Offset(i * colW, size.height), gridPaint);
  }
}

void _paintScheduleNowLine(Canvas canvas, Size size, int nowMs, int startMs, int span, ZiDesignPalette palette) {
  final nowFrac = (nowMs - startMs) / span;
  if (nowFrac >= 0 && nowFrac <= 1) {
    final nx = nowFrac * size.width;
    canvas.drawLine(Offset(nx, 0), Offset(nx, size.height), Paint()..color = palette.danger.withValues(alpha: 0.85)..strokeWidth = 1.2);
  }
}

class _TimelineGridBgPainter extends CustomPainter {
  const _TimelineGridBgPainter({required this.startMs, required this.endMs, required this.granularity, required this.palette, required this.nowMs});
  final int startMs, endMs, nowMs;
  final String granularity;
  final ZiDesignPalette palette;

  @override
  void paint(Canvas canvas, Size size) {
    _paintScheduleGrid(canvas, size, granularity, palette);
    _paintScheduleNowLine(canvas, size, nowMs, startMs, math.max(1, endMs - startMs), palette);
  }

  @override
  bool shouldRepaint(covariant _TimelineGridBgPainter old) =>
      old.startMs != startMs || old.granularity != granularity || old.palette != palette || old.nowMs ~/ 60000 != nowMs ~/ 60000;
}

class _TaskTrackPainter extends CustomPainter {
  const _TaskTrackPainter({required this.row, required this.accent, required this.startMs, required this.endMs, required this.granularity, required this.palette, required this.nowMs});
  final ScheduleTimelineRowView row;
  final Color accent;
  final int startMs, endMs, nowMs;
  final String granularity;
  final ZiDesignPalette palette;

  @override
  void paint(Canvas canvas, Size size) {
    _paintScheduleGrid(canvas, size, granularity, palette);
    final cy = size.height * 0.5, job = row.job, span = math.max(1, endMs - startMs);

    // 水平间隔轨道（暂停状态绘制虚线，启用状态实线，一次性无横贯线）
    if (!job.enabled) {
      final dashPaint = Paint()
        ..color = palette.muted.withValues(alpha: 0.35)
        ..strokeWidth = 1.3;
      for (var x = 8.0; x < size.width - 8; x += 7.0) {
        canvas.drawLine(Offset(x, cy), Offset(math.min(size.width - 8, x + 3.5), cy), dashPaint);
      }
    } else if (job.trigger.kind != 'once' && row.slots.isNotEmpty) {
      final firstX = ((row.slots.first.timestampMs - startMs) / span * size.width).clamp(0.0, size.width);
      final lastX = ((row.slots.last.timestampMs - startMs) / span * size.width).clamp(0.0, size.width);
      canvas.drawLine(
        Offset(firstX, cy),
        Offset(lastX, cy),
        Paint()
          ..color = accent.withValues(alpha: 0.28)
          ..strokeWidth = 4.0
          ..strokeCap = StrokeCap.round,
      );
    }

    // 下一个即将到来的槽位（仅 3 天窗标注起始时刻，避免周窗拥挤）
    int? upcomingTs;
    if (granularity == '3day') {
      for (final s in row.slots) {
        if (s.timestampMs >= nowMs) { upcomingTs = s.timestampMs; break; }
      }
    }

    // 绘制每个槽位与执行胶囊
    for (final slot in row.slots) {
      final x = (slot.timestampMs - startMs) / span * size.width;
      if (x < -8 || x > size.width + 8) continue;

      // 已执行用时胶囊（位于触发线右侧）
      if (slot.run != null && (slot.state == 'completed' || slot.state == 'running')) {
        final durMs = slot.run!.durationMs ?? math.max(5000, nowMs - slot.run!.startedAtMs);
        final rawW = (durMs / span) * size.width;
        final pillW = rawW.clamp(8.0, 26.0);
        final pillColor = slot.state == 'running' ? palette.brand.withValues(alpha: 0.55) : accent.withValues(alpha: 0.42);
        canvas.drawRRect(
          RRect.fromRectAndRadius(Rect.fromLTWH(x, cy - 4.5, pillW, 9.0), const Radius.circular(4.5)),
          Paint()..color = pillColor,
        );
      }

      // 待执行胶囊：未来槽位尚无执行记录时在起始线右侧画虚线空胶囊（图例「待执行」）
      if (slot.run == null && job.enabled && slot.timestampMs >= nowMs && slot.state != 'missed') {
        _drawDashedRRect(
          canvas,
          Rect.fromLTWH(x + 2, cy - 4.5, 17, 9),
          const Radius.circular(4.5),
          Paint()
            ..color = accent.withValues(alpha: 0.6)
            ..style = PaintingStyle.stroke
            ..strokeWidth = 1.1,
        );
      }

      final tickColor = !job.enabled
          ? palette.muted.withValues(alpha: 0.4)
          : (slot.state == 'missed' || slot.state == 'failed' || slot.state == 'interrupted'
              ? palette.danger
              : accent);

      if (slot.isOnce) {
        // 一次性：粗竖条 + 顶端圆点（图例「一次性」），与周期细竖线区分
        canvas.drawLine(
          Offset(x, cy - 10),
          Offset(x, cy + 10),
          Paint()
            ..color = tickColor
            ..strokeWidth = 3.2
            ..strokeCap = StrokeCap.round,
        );
        canvas.drawCircle(Offset(x, cy - 12), 2.6, Paint()..color = tickColor);
      } else {
        // 周期触发竖线 |
        canvas.drawLine(
          Offset(x, cy - 9),
          Offset(x, cy + 9),
          Paint()
            ..color = tickColor
            ..strokeWidth = 2.4
            ..strokeCap = StrokeCap.round,
        );
        if (slot.state == 'missed' || slot.state == 'failed' || slot.state == 'interrupted') {
          canvas.drawCircle(Offset(x, cy - 12), 2.8, Paint()..color = palette.danger);
        }
      }

      // 起始时刻直标：3 天窗下给一次性槽位与下一次槽位在轨道上方标 HH:mm
      if (granularity == '3day' && (slot.isOnce || slot.timestampMs == upcomingTs)) {
        final tp = TextPainter(
          text: TextSpan(
            text: _fmtHhMm(slot.timestampMs),
            style: ZiTypography.mono(fontSize: 9.2, fontWeight: FontWeight.w600, color: tickColor.withValues(alpha: 0.9)),
          ),
          textDirection: TextDirection.ltr,
        )..layout();
        final lx = (x - tp.width / 2).clamp(1.0, math.max(1.0, size.width - tp.width - 1)).toDouble();
        tp.paint(canvas, Offset(lx, 2));
        tp.dispose();
      }
    }

    // 手动触发的额外运行胶囊
    for (final run in row.extraRuns) {
      final rx = (run.startedAtMs - startMs) / span * size.width;
      if (rx < -8 || rx > size.width + 8) continue;
      final pillW = (((run.durationMs ?? 5000) / span) * size.width).clamp(8.0, 24.0);
      canvas.drawRRect(
        RRect.fromRectAndRadius(Rect.fromLTWH(rx, cy - 4.5, pillW, 9.0), const Radius.circular(4.5)),
        Paint()..color = accent.withValues(alpha: 0.6),
      );
    }

    _paintScheduleNowLine(canvas, size, nowMs, startMs, span, palette);
  }

  @override
  bool shouldRepaint(covariant _TaskTrackPainter old) =>
      old.row != row || old.startMs != startMs || old.granularity != granularity || old.palette != palette || old.nowMs ~/ 60000 != nowMs ~/ 60000;
}

class _FilterTab extends StatelessWidget {
  const _FilterTab({required this.label, required this.count, required this.selected, required this.palette, required this.onTap});
  final String label;
  final int count;
  final bool selected;
  final ZiDesignPalette palette;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return ZiHoverTap(
      onTap: onTap, pressScale: 0.96,
      builder: (_, hovered, _) => AnimatedContainer(
        duration: const Duration(milliseconds: 145), curve: ZiMotion.out,
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
        decoration: BoxDecoration(color: selected ? p.surface : (hovered ? p.hover : p.hover.withValues(alpha: 0.0)), borderRadius: BorderRadius.circular(8), border: Border.all(color: selected ? p.line : p.line.withValues(alpha: 0.0))),
        child: Row(mainAxisSize: MainAxisSize.min, children: [
          Text(label, style: TextStyle(fontSize: 12.6, fontWeight: selected ? FontWeight.w700 : FontWeight.w500, color: selected ? p.ink : p.muted)),
          const SizedBox(width: 5),
          ZiHopNumber(text: '$count', style: ZiTypography.mono(fontSize: 11.4, fontWeight: FontWeight.w600, color: p.muted)),
        ]),
      ),
    );
  }
}

class _SmallNavBtn extends StatelessWidget {
  const _SmallNavBtn({required this.icon, required this.palette, required this.onTap});
  final String icon;
  final ZiDesignPalette palette;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) => ZiHoverTap(
        onTap: onTap, pressScale: 0.92,
        builder: (_, hovered, _) => AnimatedContainer(
          duration: const Duration(milliseconds: 120), curve: ZiMotion.out, width: 26, height: 26,
          decoration: BoxDecoration(color: hovered ? palette.hover : palette.shell, borderRadius: BorderRadius.circular(7), border: Border.all(color: palette.line)),
          child: Center(child: ZiIcon(icon, size: 12, color: palette.ink)),
        ),
      );
}

class _LegendItem extends StatelessWidget {
  const _LegendItem({required this.palette, required this.glyph, required this.label});
  final ZiDesignPalette palette;
  final Widget glyph;
  final String label;
  @override
  Widget build(BuildContext context) => Row(mainAxisSize: MainAxisSize.min, children: [glyph, const SizedBox(width: 4), Text(label, style: TextStyle(fontSize: 11.0, color: palette.muted))]);
}

class _ScheduleEditorModal extends StatefulWidget {
  const _ScheduleEditorModal({
    required this.palette, required this.en, this.existing, required this.defaultWorkspace, required this.bots,
    required this.groups, required this.catalog, required this.onSave, this.onDelete, this.onRunNow, this.onFetchRuns, this.onOpenRunSession,
  });
  final ZiDesignPalette palette;
  final bool en;
  final ScheduledJobView? existing;
  final String defaultWorkspace;
  final List<BotSummaryView> bots;
  final List<GroupSummaryView> groups;
  final List<ModelCatalogEntry> catalog;
  final Future<bool> Function(Map<String, Object?> req) onSave;
  final Future<void> Function()? onDelete, onRunNow;
  final Future<List<ScheduledRunView>> Function()? onFetchRuns;
  final Future<void> Function(ScheduledRunView run)? onOpenRunSession;
  @override
  State<_ScheduleEditorModal> createState() => _ScheduleEditorModalState();
}

class _ScheduleEditorModalState extends State<_ScheduleEditorModal> {
  late final TextEditingController _nameCtrl = TextEditingController(text: widget.existing?.name ?? '');
  late final TextEditingController _projCtrl = TextEditingController(
    text: widget.existing?.project ?? ziPathLeaf(widget.defaultWorkspace),
  );
  late final TextEditingController _wsCtrl = TextEditingController(
    text: widget.existing?.workspace ?? widget.defaultWorkspace,
  );
  late final TextEditingController _promptCtrl = TextEditingController(text: widget.existing?.prompt ?? '');
  late final TextEditingController _hourCtrl = TextEditingController(
    text: (widget.existing?.trigger.hour ?? 9).toString().padLeft(2, '0'),
  );
  late final TextEditingController _minCtrl = TextEditingController(
    text: (widget.existing?.trigger.minute ?? 0).toString().padLeft(2, '0'),
  );
  late final TextEditingController _intervalCtrl = TextEditingController(
    text: (widget.existing?.trigger.everyMinutes ?? 720).toString(),
  );
  late final TextEditingController _cronCtrl = TextEditingController(
    text: widget.existing?.trigger.expr ?? '0 9 * * *',
  );
  late final TextEditingController _onceDateCtrl = TextEditingController(
    text: _defaultOnceDate(widget.existing?.trigger),
  );

  final _fName = FocusNode(), _fProj = FocusNode(), _fWs = FocusNode(), _fPrompt = FocusNode();
  final _fHour = FocusNode(), _fMin = FocusNode(), _fInt = FocusNode(), _fCron = FocusNode(), _fOnceDate = FocusNode();

  late String _trigKind = widget.existing?.trigger.kind ?? 'daily';
  late final Set<int> _weekdays = (widget.existing?.trigger.weekdays ?? const [0]).toSet();
  late String _targetKind = widget.existing?.target.kind ?? 'isolated_session';
  late String _selectedBotKey = widget.existing?.target.kind == 'persistent_bot'
      ? '${widget.existing!.target.scope}:${widget.existing!.target.name}'
      : (widget.bots.isNotEmpty ? widget.bots.first.key : '');
  late String _selectedGroupId = widget.existing?.target.kind == 'group_chat'
      ? widget.existing!.target.groupId
      : (widget.groups.isNotEmpty ? widget.groups.first.group.id : '');
  late String _color = widget.existing?.color ?? 'blue';
  late bool _enabled = widget.existing?.enabled ?? true;
  late String _misfirePolicy = widget.existing?.misfirePolicy ?? 'catch_up_once';
  late String? _model = widget.existing?.model;
  bool _saving = false;
  String? _err;
  List<ScheduledRunView> _runs = const [];

  static String _defaultOnceDate(ScheduleTriggerSpec? t) {
    final dt = (t != null && t.kind == 'once' && t.atMs > 0)
        ? DateTime.fromMillisecondsSinceEpoch(t.atMs)
        : DateTime.now();
    return '${dt.year}-${dt.month.toString().padLeft(2, '0')}-${dt.day.toString().padLeft(2, '0')}';
  }

  @override
  void initState() {
    super.initState();
    // 时间输入变化时实时刷新下方「执行预览」文案
    for (final c in [_hourCtrl, _minCtrl, _onceDateCtrl, _intervalCtrl, _cronCtrl]) {
      c.addListener(_onTimeInputChanged);
    }
    if (widget.onFetchRuns != null) {
      widget.onFetchRuns!().then((list) {
        if (mounted) setState(() => _runs = list);
      });
    }
  }

  @override
  void dispose() {
    for (final c in [_nameCtrl, _projCtrl, _wsCtrl, _promptCtrl, _hourCtrl, _minCtrl, _intervalCtrl, _cronCtrl, _onceDateCtrl]) {
      c.dispose();
    }
    for (final f in [_fName, _fProj, _fWs, _fPrompt, _fHour, _fMin, _fInt, _fCron, _fOnceDate]) {
      f.dispose();
    }
    super.dispose();
  }

  void _onTimeInputChanged() {
    if (mounted) setState(() {});
  }

  void _bumpHour(int d) {
    final v = ((int.tryParse(_hourCtrl.text.trim()) ?? 0) + d) % 24;
    setState(() => _hourCtrl.text = v.toString().padLeft(2, '0'));
  }

  void _bumpMinute(int d) {
    final v = (((int.tryParse(_minCtrl.text.trim()) ?? 0) + d) % 60 + 60) % 60;
    setState(() => _minCtrl.text = v.toString().padLeft(2, '0'));
  }

  void _bumpOnceDate(int d) {
    final dt = _parseOnceDate() ?? DateTime.now();
    final nd = dt.add(Duration(days: d));
    setState(() => _onceDateCtrl.text = '${nd.year}-${nd.month.toString().padLeft(2, '0')}-${nd.day.toString().padLeft(2, '0')}');
  }

  DateTime? _parseOnceDate() {
    final parts = _onceDateCtrl.text.trim().split('-');
    if (parts.length != 3) return null;
    final y = int.tryParse(parts[0]), mo = int.tryParse(parts[1]), d = int.tryParse(parts[2]);
    if (y == null || mo == null || d == null || mo < 1 || mo > 12 || d < 1 || d > 31) return null;
    final dt = DateTime(y, mo, d);
    // 拦截 2月30日之类被静默进位的无效日期
    if (dt.year != y || dt.month != mo || dt.day != d) return null;
    return dt;
  }

  void _setTimeParts(int h, int m) {
    setState(() {
      _hourCtrl.text = h.toString().padLeft(2, '0');
      _minCtrl.text = m.toString().padLeft(2, '0');
    });
  }

  ({String text, bool valid}) _triggerPreview(bool en) {
    final h = int.tryParse(_hourCtrl.text.trim()) ?? -1;
    final m = int.tryParse(_minCtrl.text.trim()) ?? -1;
    final hmOk = h >= 0 && h <= 23 && m >= 0 && m <= 59;
    final hm = '${h.toString().padLeft(2, '0')}:${m.toString().padLeft(2, '0')}';
    final invalid = en ? 'Enter a valid time (hour 0-23, minute 0-59)' : '请填写有效时间（时 0-23，分 0-59）';
    switch (_trigKind) {
      case 'weekly':
        if (!hmOk) return (text: invalid, valid: false);
        if (_weekdays.isEmpty) return (text: en ? 'Select at least one weekday' : '请至少选择一个星期', valid: false);
        const wdZh = ['周一', '周二', '周三', '周四', '周五', '周六', '周日'];
        const wdEn = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
        final days = ([..._weekdays]..sort()).map((i) => en ? wdEn[i] : wdZh[i]).join('、');
        return en ? (text: 'Runs weekly ($days) at $hm', valid: true) : (text: '每周 $days $hm 执行', valid: true);
      case 'interval':
        final mins = int.tryParse(_intervalCtrl.text.trim()) ?? 0;
        if (mins <= 0) return (text: en ? 'Interval minutes must be > 0' : '间隔分钟数须大于 0', valid: false);
        final human = mins % 1440 == 0 ? (en ? 'every ${mins ~/ 1440} day(s)' : '每隔 ${mins ~/ 1440} 天') : mins % 60 == 0 ? (en ? 'every ${mins ~/ 60} hour(s)' : '每隔 ${mins ~/ 60} 小时') : (en ? 'every $mins minutes' : '每隔 $mins 分钟');
        return en ? (text: 'Runs $human', valid: true) : (text: '$human执行一次', valid: true);
      case 'cron':
        final expr = _cronCtrl.text.trim();
        if (expr.isEmpty) return (text: en ? 'Enter a Cron expression' : '请填写 Cron 表达式', valid: false);
        return (text: 'Cron: $expr', valid: true);
      case 'once':
        if (!hmOk) return (text: invalid, valid: false);
        final d = _parseOnceDate();
        if (d == null) return (text: en ? 'Enter a valid date (YYYY-MM-DD)' : '请填写有效日期（YYYY-MM-DD）', valid: false);
        final at = DateTime(d.year, d.month, d.day, h, m);
        final rel = _relDayWord(at.millisecondsSinceEpoch, en, DateTime.now().millisecondsSinceEpoch);
        final relTxt = rel.isEmpty ? '' : ' · $rel';
        return en ? (text: 'Runs once at ${_fmtMdHm(at.millisecondsSinceEpoch)}$relTxt', valid: true) : (text: '一次性：${_fmtMdHm(at.millisecondsSinceEpoch)}$relTxt 执行', valid: true);
      default:
        if (!hmOk) return (text: invalid, valid: false);
        return en ? (text: 'Runs daily at $hm', valid: true) : (text: '每天 $hm 执行', valid: true);
    }
  }

  Widget _miniStepBtn(ZiDesignPalette p, String glyph, VoidCallback onTap) => ZiHoverTap(
        onTap: onTap, pressScale: 0.9,
        builder: (_, hovered, _) => Container(
          width: 20, height: 13,
          alignment: Alignment.center,
          decoration: BoxDecoration(color: hovered ? p.hover : p.surface.withValues(alpha: 0.72), borderRadius: BorderRadius.circular(4), border: Border.all(color: p.line)),
          child: Text(glyph, style: TextStyle(fontSize: 8, height: 1, color: p.muted)),
        ),
      );

  Future<void> _submit() async {
    final name = _nameCtrl.text.trim();
    final prompt = _promptCtrl.text.trim();
    if (name.isEmpty || prompt.isEmpty) {
      setState(() => _err = widget.en ? 'Name and prompt are required.' : '任务名称与执行指令不能为空');
      return;
    }
    final h = int.tryParse(_hourCtrl.text.trim()) ?? -1;
    final m = int.tryParse(_minCtrl.text.trim()) ?? -1;
    if ((_trigKind == 'daily' || _trigKind == 'weekly' || _trigKind == 'once') && (h < 0 || h > 23 || m < 0 || m > 59)) {
      setState(() => _err = widget.en ? 'Hour (0-23) and minute (0-59) invalid.' : '请输入有效时间（时 0-23，分 0-59）');
      return;
    }
    Map<String, Object?> trigger;
    if (_trigKind == 'weekly') {
      if (_weekdays.isEmpty) {
        setState(() => _err = widget.en ? 'Select at least one weekday.' : '请至少选择一个星期');
        return;
      }
      trigger = {'kind': 'weekly', 'weekdays': _weekdays.toList()..sort(), 'hour': h, 'minute': m};
    } else if (_trigKind == 'interval') {
      final mins = int.tryParse(_intervalCtrl.text.trim()) ?? 0;
      if (mins <= 0) {
        setState(() => _err = widget.en ? 'Interval minutes must be > 0.' : '间隔分钟数须大于 0');
        return;
      }
      trigger = {'kind': 'interval', 'every_minutes': mins};
    } else if (_trigKind == 'cron') {
      trigger = {'kind': 'cron', 'expr': _cronCtrl.text.trim()};
    } else if (_trigKind == 'once') {
      final d = _parseOnceDate();
      if (d == null) {
        setState(() => _err = _onceDateCtrl.text.trim().split('-').length != 3 ? (widget.en ? 'Use YYYY-MM-DD date format.' : '一次性日期请按 YYYY-MM-DD 格式填写') : (widget.en ? 'Invalid date.' : '无效日期'));
        return;
      }
      final atMs = DateTime(d.year, d.month, d.day, h, m).millisecondsSinceEpoch;
      trigger = {'kind': 'once', 'at_ms': atMs};
    } else {
      trigger = {'kind': 'daily', 'hour': h, 'minute': m};
    }

    Map<String, Object?> target;
    if (_targetKind == 'persistent_bot') {
      final idx = _selectedBotKey.indexOf(':');
      if (idx <= 0) {
        setState(() => _err = widget.en ? 'Choose a target Bot.' : '请选择目标 Bot');
        return;
      }
      target = {
        'kind': 'persistent_bot',
        'scope': _selectedBotKey.substring(0, idx),
        'name': _selectedBotKey.substring(idx + 1),
        'new_topic': false,
      };
    } else if (_targetKind == 'group_chat') {
      if (_selectedGroupId.isEmpty) {
        setState(() => _err = widget.en ? 'Choose a target group.' : '请选择目标群聊');
        return;
      }
      target = {'kind': 'group_chat', 'group_id': _selectedGroupId};
    } else {
      target = {'kind': 'isolated_session'};
    }

    setState(() {
      _saving = true;
      _err = null;
    });
    final ok = await widget.onSave({
      if (widget.existing != null) 'id': widget.existing!.id,
      'name': name,
      'project': _projCtrl.text.trim(),
      'workspace': _wsCtrl.text.trim(),
      'enabled': _enabled,
      'color': _color,
      'trigger': trigger,
      'target': target,
      'prompt': prompt,
      if (_model != null && _model!.isNotEmpty) 'model': _model,
      'misfire_policy': _misfirePolicy,
    });
    if (mounted) {
      setState(() => _saving = false);
      if (ok) Navigator.of(context).pop();
    }
  }

  Widget _chipWrap<T>(ZiDesignPalette p, Iterable<(T, String)> items, bool Function(T) isSelected, ValueChanged<T> onTap, {Widget? leading}) => Wrap(
        spacing: 6,
        runSpacing: 6,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: [
          ?leading,
          for (final (k, lbl) in items) ZiButton(label: lbl, variant: ZiButtonVariant.chip, selected: isSelected(k), palette: p, onTap: () => onTap(k)),
        ],
      );

  @override
  Widget build(BuildContext context) {
    final p = widget.palette, en = widget.en;
    const wdZh = ['一', '二', '三', '四', '五', '六', '日'], wdEn = ['Mo', 'Tu', 'We', 'Th', 'Fr', 'Sa', 'Su'];
    final digits = [FilteringTextInputFormatter.digitsOnly];

    return ZiGlassCard(
      palette: p,
      useGradient: true,
      padding: const EdgeInsets.all(18),
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 560, maxHeight: 680),
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Row(children: [
                Expanded(child: Text(widget.existing == null ? (en ? 'New Scheduled Task' : '新建定时任务') : (en ? 'Edit Scheduled Task' : '编辑定时任务'), style: TextStyle(fontSize: 15.5, fontWeight: FontWeight.w700, color: p.ink))),
                if (widget.onRunNow != null) ...[
                  ZiButton(label: en ? 'Run Now' : '立即执行', icon: 'play', palette: p, onTap: () async { await widget.onRunNow!(); if (context.mounted) Navigator.of(context).pop(); }),
                  const SizedBox(width: 6),
                ],
                ZiIconButton(icon: 'close', palette: p, onTap: () => Navigator.of(context).pop()),
              ]),
              const SizedBox(height: 12),
              Row(children: [
                Expanded(flex: 2, child: ZiTextFieldBox(controller: _nameCtrl, focusNode: _fName, palette: p, placeholder: en ? 'Task name (e.g. Daily Standup)' : '任务名称（如：每日站会）')),
                const SizedBox(width: 8),
                Expanded(child: ZiTextFieldBox(controller: _projCtrl, focusNode: _fProj, palette: p, placeholder: en ? 'Project group' : '所属项目分组')),
              ]),
              const SizedBox(height: 8),
              Row(children: [
                Expanded(child: ZiTextFieldBox(controller: _wsCtrl, focusNode: _fWs, palette: p, placeholder: en ? 'Workspace path' : '执行工作区路径')),
                const SizedBox(width: 8),
                Consumer(
                  builder: (ctx, ref, _) => ZiButton(
                    label: en ? 'Browse' : '选择目录',
                    palette: p,
                    onTap: () async {
                      final dir = await ziPickBackendDirectory(
                        ctx,
                        ref,
                        initialDirectory: _wsCtrl.text.trim(),
                        palette: p,
                        prefs: ref.read(themePrefsProvider),
                      );
                      if (dir != null && dir.isNotEmpty) setState(() => _wsCtrl.text = dir);
                    },
                  ),
                ),
              ]),
              const SizedBox(height: 10),
              Row(children: [
                Text(en ? 'Color:' : '分组颜色：', style: TextStyle(fontSize: 11.5, color: p.muted)),
                const SizedBox(width: 6),
                for (final c in const ['blue', 'emerald', 'amber', 'orange', 'violet'])
                  Padding(
                    padding: const EdgeInsets.only(right: 6),
                    child: ZiHoverTap(
                      onTap: () => setState(() => _color = c),
                      builder: (_, _, _) => Container(width: 18, height: 18, decoration: BoxDecoration(color: _scheduleColor(c, p), shape: BoxShape.circle, border: Border.all(color: _color == c ? p.ink : const Color(0x00000000), width: 2))),
                    ),
                  ),
                const Spacer(),
                Text(en ? 'Enabled' : '启用', style: TextStyle(fontSize: 11.8, color: p.ink)),
                const SizedBox(width: 8),
                ZiToggleSwitch(value: _enabled, palette: p, onChanged: (v) => setState(() => _enabled = v)),
              ]),
              const SizedBox(height: 10),
              _chipWrap<String>(p, [('daily', en ? 'Daily' : '每天'), ('weekly', en ? 'Weekly' : '每周'), ('interval', en ? 'Interval' : '固定间隔'), ('cron', 'Cron'), ('once', en ? 'Once' : '一次性')], (k) => _trigKind == k, (k) => setState(() => _trigKind = k)),
              const SizedBox(height: 8),
              if (_trigKind == 'weekly') ...[
                Wrap(spacing: 6, runSpacing: 6, children: [
                  ZiButton(label: en ? 'Weekdays' : '仅工作日', variant: ZiButtonVariant.chip, selected: _weekdays.length == 5 && _weekdays.containsAll(const [0, 1, 2, 3, 4]), palette: p, onTap: () => setState(() { _weekdays..clear()..addAll(const [0, 1, 2, 3, 4]); })),
                  ZiButton(label: en ? 'Every day' : '每天都选', variant: ZiButtonVariant.chip, selected: _weekdays.length == 7, palette: p, onTap: () => setState(() { _weekdays..clear()..addAll(const [0, 1, 2, 3, 4, 5, 6]); })),
                ]),
                const SizedBox(height: 6),
                _chipWrap<int>(p, [for (var i = 0; i < 7; i++) (i, en ? wdEn[i] : '周${wdZh[i]}')], _weekdays.contains, (i) => setState(() { if (_weekdays.contains(i) && _weekdays.length > 1) { _weekdays.remove(i); } else { _weekdays.add(i); } })),
                const SizedBox(height: 8),
              ],
              if (_trigKind == 'daily' || _trigKind == 'weekly' || _trigKind == 'once')
                Row(children: [
                  if (_trigKind == 'once') ...[
                    _miniStepBtn(p, '‹', () => _bumpOnceDate(-1)),
                    const SizedBox(width: 4),
                    Expanded(child: ZiTextFieldBox(controller: _onceDateCtrl, focusNode: _fOnceDate, palette: p, placeholder: 'YYYY-MM-DD')),
                    const SizedBox(width: 4),
                    _miniStepBtn(p, '›', () => _bumpOnceDate(1)),
                    const SizedBox(width: 8),
                  ],
                  SizedBox(width: 62, child: ZiTextFieldBox(controller: _hourCtrl, focusNode: _fHour, palette: p, inputFormatters: digits, placeholder: '09')),
                  const SizedBox(width: 3),
                  Column(mainAxisSize: MainAxisSize.min, children: [_miniStepBtn(p, '▲', () => _bumpHour(1)), const SizedBox(height: 2), _miniStepBtn(p, '▼', () => _bumpHour(-1))]),
                  Padding(padding: const EdgeInsets.symmetric(horizontal: 6), child: Text(':', style: ZiTypography.mono(fontSize: 14, fontWeight: FontWeight.w700, color: p.ink))),
                  SizedBox(width: 62, child: ZiTextFieldBox(controller: _minCtrl, focusNode: _fMin, palette: p, inputFormatters: digits, placeholder: '00')),
                  const SizedBox(width: 3),
                  Column(mainAxisSize: MainAxisSize.min, children: [_miniStepBtn(p, '▲', () => _bumpMinute(5)), const SizedBox(height: 2), _miniStepBtn(p, '▼', () => _bumpMinute(-5))]),
                ])
              else if (_trigKind == 'interval')
                Row(children: [
                  SizedBox(width: 110, child: ZiTextFieldBox(controller: _intervalCtrl, focusNode: _fInt, palette: p, inputFormatters: digits, placeholder: '720')),
                  const SizedBox(width: 8),
                  Text(en ? 'minutes' : '分钟', style: TextStyle(fontSize: 12, color: p.muted)),
                  const SizedBox(width: 10),
                  for (final (m, lbl) in const [(30, '30m'), (60, '1h'), (360, '6h'), (720, '12h'), (1440, '24h')])
                    Padding(padding: const EdgeInsets.only(right: 5), child: ZiButton(label: lbl, variant: ZiButtonVariant.chip, selected: _intervalCtrl.text.trim() == '$m', palette: p, onTap: () => setState(() => _intervalCtrl.text = '$m'))),
                ])
              else
                Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                  ZiTextFieldBox(controller: _cronCtrl, focusNode: _fCron, palette: p, placeholder: '0 9 * * 1-5'),
                  const SizedBox(height: 6),
                  Wrap(spacing: 6, runSpacing: 6, children: [
                    for (final (lbl, expr) in [(en ? 'Daily 09:00' : '每天 09:00', '0 9 * * *'), (en ? 'Weekdays 09:00' : '工作日 09:00', '0 9 * * 1-5'), (en ? 'Hourly' : '每小时', '0 * * * *')])
                      ZiButton(label: lbl, variant: ZiButtonVariant.chip, selected: _cronCtrl.text.trim() == expr, palette: p, onTap: () => setState(() => _cronCtrl.text = expr)),
                  ]),
                ]),
              const SizedBox(height: 8),
              // 执行预览 + 快捷时间（daily/weekly/once）
              Builder(builder: (_) {
                final preview = _triggerPreview(en);
                return Text(preview.text, style: TextStyle(fontSize: 11.5, fontWeight: FontWeight.w500, color: preview.valid ? p.muted : p.warn));
              }),
              if (_trigKind == 'daily' || _trigKind == 'weekly') ...[
                const SizedBox(height: 6),
                _chipWrap<String>(p, const [('09:00', '09:00'), ('12:00', '12:00'), ('18:00', '18:00'), ('20:00', '20:00'), ('23:59', '23:59')], (k) => '${_hourCtrl.text.trim().padLeft(2, '0')}:${_minCtrl.text.trim().padLeft(2, '0')}' == k, (k) { final parts = k.split(':'); _setTimeParts(int.parse(parts[0]), int.parse(parts[1])); }),
              ],
              if (_trigKind == 'once') ...[
                const SizedBox(height: 6),
                _chipWrap<String>(p, [('today9', en ? 'Today 09:00' : '今天 09:00'), ('tonight', en ? 'Tonight 20:00' : '今晚 20:00'), ('tomorrow9', en ? 'Tomorrow 09:00' : '明天 09:00'), ('tomorrowNight', en ? 'Tomorrow 20:00' : '明晚 20:00')], (k) => false, (k) {
                  final now = DateTime.now();
                  final (days, hh) = switch (k) { 'tonight' => (0, 20), 'tomorrow9' => (1, 9), 'tomorrowNight' => (1, 20), _ => (0, 9) };
                  final d = now.add(Duration(days: days));
                  setState(() {
                    _onceDateCtrl.text = '${d.year}-${d.month.toString().padLeft(2, '0')}-${d.day.toString().padLeft(2, '0')}';
                    _hourCtrl.text = hh.toString().padLeft(2, '0');
                    _minCtrl.text = '00';
                  });
                }),
              ],
              const SizedBox(height: 10),
              _chipWrap<String>(p, [('isolated_session', en ? 'Isolated Session' : '独立后台会话'), if (widget.bots.isNotEmpty) ('persistent_bot', en ? 'Persistent Bot' : '指定持久 Bot'), if (widget.groups.isNotEmpty) ('group_chat', en ? 'Group Chat' : '指定群聊')], (k) => _targetKind == k, (k) => setState(() => _targetKind = k)),
              if (_targetKind == 'persistent_bot' && widget.bots.isNotEmpty) ...[
                const SizedBox(height: 6),
                _chipWrap<String>(p, [for (final b in widget.bots) (b.key, b.label)], (k) => _selectedBotKey == k, (k) => setState(() => _selectedBotKey = k)),
              ],
              if (_targetKind == 'group_chat' && widget.groups.isNotEmpty) ...[
                const SizedBox(height: 6),
                _chipWrap<String>(p, [for (final g in widget.groups) (g.group.id, g.group.name)], (k) => _selectedGroupId == k, (k) => setState(() => _selectedGroupId = k)),
              ],
              const SizedBox(height: 10),
              ZiTextFieldBox(controller: _promptCtrl, focusNode: _fPrompt, palette: p, maxLines: 4, placeholder: en ? 'Prompt instructions to execute on trigger...' : '触发时发送给 Agent 的执行指令（Prompt）...'),
              const SizedBox(height: 10),
              Row(children: [
                Expanded(child: Text(en ? 'Auto catch-up once if missed while offline' : '若后台关闭错过时间且未执行完成，重启后自动补跑一次', style: TextStyle(fontSize: 11.4, color: p.muted))),
                ZiToggleSwitch(value: _misfirePolicy == 'catch_up_once', palette: p, onChanged: (v) => setState(() => _misfirePolicy = v ? 'catch_up_once' : 'skip')),
              ]),
              if (widget.catalog.isNotEmpty) ...[
                const SizedBox(height: 8),
                _chipWrap<String?>(
                  p,
                  [(null, en ? 'Default' : '跟随全局'), for (final c in widget.catalog.take(6)) (ziShortModelId(c.id), ziShortModelId(c.id))],
                  (m) => m == null ? (_model == null || _model!.isEmpty) : (_model == m || _model == 'configured/$m'),
                  (m) => setState(() => _model = m),
                  leading: Text(en ? 'Model:' : '模型：', style: TextStyle(fontSize: 11.2, color: p.muted)),
                ),
              ],
              if (_runs.isNotEmpty) ...[
                const SizedBox(height: 12),
                ziHairlineSep(p),
                const SizedBox(height: 8),
                Text(en ? 'Recent Executions' : '最近执行记录', style: TextStyle(fontSize: 11.8, fontWeight: FontWeight.w600, color: p.ink)),
                const SizedBox(height: 6),
                for (final r in _runs.take(5))
                  Padding(
                    padding: const EdgeInsets.only(bottom: 5),
                    child: Row(children: [
                      ziDot(r.status == 'succeeded' ? p.success : (r.status == 'running' ? p.brand : p.danger), size: 6),
                      const SizedBox(width: 6),
                      Text(_fmtHhMm(r.startedAtMs), style: ZiTypography.mono(fontSize: 11, color: p.ink)),
                      const SizedBox(width: 8),
                      Text(_fmtDurationMs(r.durationMs, en), style: ZiTypography.mono(fontSize: 10.6, color: p.muted)),
                      if (r.catchUp) ...[const SizedBox(width: 6), ZiBadge(label: en ? 'catch-up' : '补跑', color: p.warn, backgroundColor: p.warn.withValues(alpha: 0.14), fontSize: 9.2)],
                      const SizedBox(width: 8),
                      Expanded(child: Text(r.summary ?? r.error ?? r.status, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11, color: p.muted))),
                      if ((r.sessionDir ?? '').isNotEmpty || (r.sessionId ?? '').isNotEmpty)
                        ZiButton(label: en ? 'Open' : '查看会话', variant: ZiButtonVariant.link, palette: p, onTap: () => widget.onOpenRunSession?.call(r)),
                    ]),
                  ),
              ],
              if (_err != null) ...[const SizedBox(height: 8), Text(_err!, style: TextStyle(fontSize: 11.5, color: p.danger))],
              const SizedBox(height: 14),
              Row(children: [
                if (widget.onDelete != null)
                  ZiButton(label: en ? 'Delete' : '删除任务', variant: ZiButtonVariant.danger, palette: p, onTap: () async { await widget.onDelete!(); if (context.mounted) Navigator.of(context).pop(); }),
                const Spacer(),
                ZiButton(label: en ? 'Cancel' : '取消', palette: p, onTap: () => Navigator.of(context).pop()),
                const SizedBox(width: 8),
                ZiButton(label: _saving ? (en ? 'Saving...' : '保存中...') : (en ? 'Save' : '保存任务'), variant: ZiButtonVariant.primary, enabled: !_saving, palette: p, onTap: _submit),
              ]),
            ],
          ),
        ),
      ),
    );
  }
}
