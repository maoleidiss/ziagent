import 'dart:math' as math;

import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../protocol/models.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'zi_controls.dart';

const List<Color> _kChartPaletteDark = [
  Color(0xFF60A5FA), // Blue
  Color(0xFFA78BFA), // Purple
  Color(0xFF34D399), // Emerald
  Color(0xFFFBBF24), // Amber
  Color(0xFFFB7185), // Rose
  Color(0xFF22D3EE), // Cyan
  Color(0xFF94A3B8), // Other
];

const List<Color> _kChartPalettePureBlack = [
  Color(0xFFE5E5E5), // Silver
  Color(0xFFA78BFA), // Purple
  Color(0xFF34D399), // Emerald
  Color(0xFFFBBF24), // Amber
  Color(0xFFFB7185), // Rose
  Color(0xFFD4D4D4), // Light Gray
  Color(0xFF8A8A8A), // Other
];

const List<Color> _kChartPaletteLight = [
  Color(0xFF3B82F6),
  Color(0xFF8B5CF6),
  Color(0xFF10B981),
  Color(0xFFF59E0B),
  Color(0xFFF43F5E),
  Color(0xFF06B6D4),
  Color(0xFF64748B),
];

List<Color> _chartPalette(ZiDesignPalette p) {
  if (p.presetId == 'pureBlack') return _kChartPalettePureBlack;
  return p.isDark ? _kChartPaletteDark : _kChartPaletteLight;
}

Color _colorForModel(String name, List<String> orderedModels, ZiDesignPalette p) {
  final pal = _chartPalette(p);
  final idx = orderedModels.indexOf(name);
  if (idx >= 0 && idx < pal.length - 1) return pal[idx];
  if (idx >= pal.length - 1) return pal.last;
  final hash = name.codeUnits.fold(0, (a, b) => (a * 31 + b) & 0x7FFFFFFF);
  return pal[hash % (pal.length - 1)];
}

String _fmtMd(String ymd, bool en) {
  final parts = ymd.split('-');
  if (parts.length != 3) return ymd;
  final m = int.tryParse(parts[1]) ?? 1;
  final d = int.tryParse(parts[2]) ?? 1;
  return en ? '$m/$d' : '$m月$d日';
}

String _fmtMdFromMs(int ms, bool en) {
  if (ms <= 0) return '--';
  final dt = DateTime.fromMillisecondsSinceEpoch(ms);
  return en ? '${dt.month}/${dt.day}' : '${dt.month}月${dt.day}日';
}

/// 1:1 模型供应、用量热力图、堆叠趋势、按会话明细与可选单价配置视图
class ZiUsageSettingsView extends ConsumerStatefulWidget {
  const ZiUsageSettingsView({super.key, required this.palette, required this.lang});

  final ZiDesignPalette palette;
  final String lang;

  @override
  ConsumerState<ZiUsageSettingsView> createState() => _ZiUsageSettingsViewState();
}

class _ZiUsageSettingsViewState extends ConsumerState<ZiUsageSettingsView> {
  String _heatmapMetric = 'tokens'; // tokens | calls
  String _heatmapRange = '1y'; // 1m | 6m | 1y
  int _trendDays = 30; // 7 | 30
  int _trendPageOffset = 0; // 0 = latest window
  int _sessionPage = 0;
  int? _hoverHeatIndex;
  int? _hoverBarIndex;

  @override
  void initState() {
    super.initState();
    Future.microtask(() {
      if (mounted && ref.read(workbenchProvider).usageReport == null) {
        ref.read(workbenchProvider.notifier).refreshUsage();
      }
    });
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final en = widget.lang == 'en';
    final notifier = ref.read(workbenchProvider.notifier);
    final report = ref.watch(workbenchProvider.select((s) => s.usageReport));
    final loading = ref.watch(workbenchProvider.select((s) => s.usageLoading));
    final sort = ref.watch(workbenchProvider.select((s) => s.usageSort));

    final summary = report?.summary ?? const UsageSummaryView();
    final providers = report?.providers ?? const <ProviderSupplyStatView>[];
    final models = report?.models ?? const <ModelUsageStatView>[];
    final heatmap = report?.heatmap ?? const <DailyUsagePointView>[];
    final series = report?.dailySeries ?? const <DailyModelUsagePointView>[];
    final sessions = report?.sessions ?? const <SessionUsageItemView>[];

    // 提取按总消耗排序的前 6 个不重复模型名做全局一致着色
    final topModels = <String>[];
    for (final m in models.where((x) => x.totalTokens > 0 || x.calls > 0)) {
      if (!topModels.contains(m.displayName)) {
        topModels.add(m.displayName);
        if (topModels.length >= 6) break;
      }
    }
    for (final s in sessions) {
      for (final sm in s.models) {
        if (!topModels.contains(sm.model) && topModels.length < 6) topModels.add(sm.model);
      }
    }

    // 会话分页（5 条/页）
    const pageSize = 5;
    final totalPages = math.max(1, (sessions.length / pageSize).ceil());
    final curPage = _sessionPage.clamp(0, totalPages - 1);
    final pageItems = sessions.skip(curPage * pageSize).take(pageSize).toList();
    final maxSessionTokens = sessions.fold<int>(0, (mx, it) => math.max(mx, it.totalTokens));

    final costBadgeText = summary.costs.isNotEmpty
        ? summary.costs.map((c) => ziFmtCost(c.currency, c.amount)).join(' + ')
        : null;

    return LayoutBuilder(
      builder: (context, box) {
        final narrow = box.maxWidth < 680;
        // 趋势图选项 B：保持柱条饱满宽度，窄屏自适应缩减同屏可见天数并保留 < > 分页
        const trendCardPadH = 32.0;
        const trendYAxisW = 40.0;
        final estPlotW = math.max(120.0, box.maxWidth - trendCardPadH - trendYAxisW);
        final minSlotW = _trendDays <= 7 ? 32.0 : 24.0;
        final maxVisibleDays = math.max(4, (estPlotW / minSlotW).floor());
        final visibleTrendDays = math.min(_trendDays, maxVisibleDays);
        final totalDays = series.length;
        final maxPageOffset = totalDays <= visibleTrendDays
            ? 0
            : ((totalDays - visibleTrendDays) / visibleTrendDays).ceil();
        final safeOffset = _trendPageOffset.clamp(0, maxPageOffset);
        final winEnd = (totalDays - safeOffset * visibleTrendDays).clamp(0, totalDays);
        final winStart = (winEnd - visibleTrendDays).clamp(0, winEnd);
        final trendSlice = series.sublist(winStart, winEnd);
        final canStepBack = winStart > 0;
        final canStepForward = safeOffset > 0;
        final rangeLabel = trendSlice.isEmpty
            ? '--'
            : '${_fmtMd(trendSlice.first.date, en)} – ${_fmtMd(trendSlice.last.date, en)}';
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            // ── 顶栏标题 + 刷新 ───────────────────────────────────────────
            Row(
              crossAxisAlignment: CrossAxisAlignment.center,
              children: [
                Expanded(
                  child: Wrap(
                    spacing: 10,
                    runSpacing: 6,
                    crossAxisAlignment: WrapCrossAlignment.center,
                    children: [
                      Text(
                        en ? 'Model Usage' : '模型用量',
                        style: TextStyle(fontSize: 21, fontWeight: FontWeight.w700, letterSpacing: -0.3, color: p.ink),
                      ),
                      if (report != null)
                        ZiBadge(
                          label: en
                              ? '${summary.totalSessions} sessions · ${providers.length} providers'
                              : '${summary.totalSessions} 个会话 · ${providers.length} 个供应商',
                          color: p.muted,
                          backgroundColor: p.ink.withValues(alpha: p.isDark ? 0.10 : 0.06),
                          fontSize: 11,
                          padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2.5),
                        ),
                      if (costBadgeText != null)
                        ZiBadge(
                          label: '${en ? 'Est.' : '估算'} $costBadgeText',
                          color: p.brand,
                          backgroundColor: p.brandSoft,
                          fontSize: 11,
                          mono: true,
                          padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2.5),
                        ),
                    ],
                  ),
                ),
                ZiButton(
                  label: loading ? (en ? 'Refreshing...' : '刷新中...') : (en ? 'Refresh' : '刷新'),
                  icon: 'refresh',
                  enabled: !loading,
                  palette: p,
                  onTap: () => notifier.refreshUsage(forceRefresh: true),
                ),
              ],
            ),
            const SizedBox(height: 16),

            // ── 4 张核心 KPI 卡片 ─────────────────────────────────────────
            _buildKpiGrid(p, en, narrow, summary, costBadgeText),
            const SizedBox(height: 22),

            // ── 使用热力图 · 近一年 ────────────────────────────────────────
            _buildHeatmapSection(p, en, heatmap),
            const SizedBox(height: 22),

            // ── 模型 Token 用量趋势（堆叠柱状图）─────────────────────────────
            _buildTrendSection(p, en, trendSlice, topModels, rangeLabel, canStepBack, canStepForward, safeOffset),
            const SizedBox(height: 22),

            // ── 按会话明细 ────────────────────────────────────────────────
            _buildSessionListSection(p, en, sessions.length, pageItems, maxSessionTokens, curPage, totalPages, sort, topModels, notifier),
          ],
        );
      },
    );
  }

  Widget _buildKpiGrid(
    ZiDesignPalette p,
    bool en,
    bool narrow,
    UsageSummaryView s,
    String? costBadgeText,
  ) {
    final subStyle = ZiTypography.mono(fontSize: 10.6, color: p.muted);
    final cards = [
      _KpiCard(
        palette: p,
        icon: 'spark',
        iconColor: p.brand,
        label: en ? 'Total Tokens' : '总 Token 消耗',
        value: ziFmtTokens(s.totalTokens),
        sub: Row(mainAxisSize: MainAxisSize.min, children: [
          ZiHopNumber(prefix: en ? 'In ' : '入 ', text: ziFmtTokens(s.inputTokens), style: subStyle),
          Text(' · ', style: subStyle),
          ZiHopNumber(prefix: en ? 'Out ' : '出 ', text: ziFmtTokens(s.outputTokens), style: subStyle),
        ]),
        badge: costBadgeText,
      ),
      _KpiCard(
        palette: p,
        icon: 'bolt',
        iconColor: p.success,
        label: en ? 'Cache Hit Rate' : '缓存命中率',
        value: '${s.cacheHitPercent.round()}%',
        valueColor: s.cacheHitPercent > 0 ? p.success : p.ink,
        sub: ZiHopNumber(prefix: en ? 'Cached ' : '已命中 ', text: ziFmtTokens(s.cachedTokens), style: subStyle),
      ),
      _KpiCard(
        palette: p,
        icon: 'activity',
        iconColor: const Color(0xFF8B5CF6),
        label: en ? 'Model Calls' : '模型调用次数',
        value: ziFormatGroupedInt(s.totalCalls),
        sub: ZiHopNumber(prefix: en ? 'Active ' : '活跃 ', text: '${s.activeDays}', suffix: en ? ' days' : ' 天', style: subStyle),
      ),
      _KpiCard(
        palette: p,
        icon: 'clock',
        iconColor: const Color(0xFFF59E0B),
        label: en ? 'Active Streak' : '连续活跃',
        value: en ? '${s.streakDays} d' : '${s.streakDays} 天',
        sub: ZiHopNumber(prefix: en ? 'Avg ' : '日均 ', text: ziFmtTokens(s.dailyAvgTokens), suffix: en ? '/d' : '', style: subStyle),
      ),
    ];

    if (narrow) {
      return Column(
        children: [
          Row(children: [Expanded(child: cards[0]), const SizedBox(width: 10), Expanded(child: cards[1])]),
          const SizedBox(height: 10),
          Row(children: [Expanded(child: cards[2]), const SizedBox(width: 10), Expanded(child: cards[3])]),
        ],
      );
    }
    return Row(
      children: [
        for (var i = 0; i < cards.length; i++) ...[
          if (i > 0) const SizedBox(width: 10),
          Expanded(child: cards[i]),
        ],
      ],
    );
  }

  Widget _buildHeatmapSection(
    ZiDesignPalette p,
    bool en,
    List<DailyUsagePointView> heatmap,
  ) {
    final targetWeeks = switch (_heatmapRange) { '1m' => 5, '6m' => 26, _ => 53 };
    final totalWeeks = (heatmap.length + 6) ~/ 7;
    final startWeek = heatmap.isEmpty ? 0 : math.max(0, totalWeeks - targetWeeks);
    final slice = heatmap.isEmpty ? const <DailyUsagePointView>[] : heatmap.sublist(startWeek * 7);
    final weeks = slice.isEmpty ? targetWeeks : math.max(1, (slice.length + 6) ~/ 7);
    final hovered = (_hoverHeatIndex != null && _hoverHeatIndex! >= 0 && _hoverHeatIndex! < slice.length)
        ? slice[_hoverHeatIndex!]
        : null;
    final rangeSubtitle = switch (_heatmapRange) {
      '1m' => en ? 'Past month' : '近一个月',
      '6m' => en ? 'Past 6 months' : '近半年',
      _ => en ? 'Past year' : '近一年',
    };

    return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
      Wrap(
        spacing: 8,
        runSpacing: 8,
        alignment: WrapAlignment.spaceBetween,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: [
          Row(mainAxisSize: MainAxisSize.min, children: [
            Text(en ? 'Activity Heatmap' : '使用热力图', style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w600, color: p.ink)),
            const SizedBox(width: 8),
            Text(rangeSubtitle, style: TextStyle(fontSize: 11.5, color: p.muted)),
          ]),
          Wrap(
            spacing: 8,
            runSpacing: 6,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              if (hovered != null)
                ZiBadge(
                  label: '${hovered.date} · ${ziFmtTokens(hovered.totalTokens)} tok · ${hovered.calls}${en ? ' calls' : ' 次'}',
                  labelWidget: Row(mainAxisSize: MainAxisSize.min, children: [
                    Text('${hovered.date} · '),
                    ZiHopNumber(text: ziFmtTokens(hovered.totalTokens), suffix: ' tok · '),
                    ZiHopNumber(text: '${hovered.calls}', suffix: en ? ' calls' : ' 次'),
                  ]),
                  color: p.ink, backgroundColor: p.shell, borderColor: p.line, mono: true, fontSize: 10.6,
                ),
              ZiSegmentControl<String>(
                value: _heatmapRange,
                palette: p,
                options: [
                  ('1m', en ? '1M' : '一个月'),
                  ('6m', en ? '6M' : '半年'),
                  ('1y', en ? '1Y' : '一年'),
                ],
                onChanged: (v) => setState(() {
                  _heatmapRange = v;
                  _hoverHeatIndex = null;
                }),
              ),
              ZiSegmentControl<String>(
                value: _heatmapMetric,
                palette: p,
                options: [('tokens', 'Tokens'), ('calls', en ? 'Calls' : '调用数')],
                onChanged: (v) => setState(() => _heatmapMetric = v),
              ),
            ],
          ),
        ],
      ),
      const SizedBox(height: 10),
      ZiGlassCard(
        palette: p,
        useGradient: true,
        padding: const EdgeInsets.fromLTRB(16, 14, 14, 12),
        child: LayoutBuilder(builder: (context, box) {
          const labelW = 22.0;
          const legendW = 24.0;
          const legendGap = 10.0;
          const topH = 18.0;
          final availW = math.max(150.0, box.maxWidth - labelW - legendW - legendGap);
          final maxPitch = switch (_heatmapRange) { '1m' => 24.0, '6m' => 22.0, _ => 20.0 };
          final minPitch = switch (_heatmapRange) { '1m' => 14.0, '6m' => 9.0, _ => 7.0 };
          final cellPitch = (availW / math.max(1, weeks)).clamp(minPitch, maxPitch);
          final gap = (cellPitch * 0.16).clamp(2.0, 3.6);
          final cellSize = (cellPitch - gap).clamp(5.5, 21.0);
          final gridH = cellPitch * 7.0;
          final paintW = math.min(availW + labelW, labelW + weeks * cellPitch);
          return Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Expanded(
                child: Align(
                  alignment: Alignment.centerLeft,
                  child: SizedBox(
                    width: paintW,
                    height: topH + gridH,
                    child: MouseRegion(
                      onExit: (_) {
                        if (_hoverHeatIndex != null) setState(() => _hoverHeatIndex = null);
                      },
                      onHover: (ev) {
                        final dx = ev.localPosition.dx - labelW, dy = ev.localPosition.dy - topH;
                        if (dx < 0 || dx >= weeks * cellPitch || dy < 0 || dy >= gridH) {
                          if (_hoverHeatIndex != null) setState(() => _hoverHeatIndex = null);
                          return;
                        }
                        final idx = (dx / cellPitch).floor() * 7 + (dy / cellPitch).floor();
                        final next = (idx >= 0 && idx < slice.length) ? idx : null;
                        if (next != _hoverHeatIndex) setState(() => _hoverHeatIndex = next);
                      },
                      child: CustomPaint(
                        painter: _HeatmapPainter(
                          points: slice,
                          palette: p,
                          useCalls: _heatmapMetric == 'calls',
                          hoverIndex: _hoverHeatIndex,
                          labelWidth: labelW,
                          cellSize: cellSize,
                          cellPitch: cellPitch,
                          en: en,
                        ),
                      ),
                    ),
                  ),
                ),
              ),
              const SizedBox(width: legendGap),
              SizedBox(
                width: legendW,
                height: topH + gridH,
                child: Padding(
                  padding: const EdgeInsets.only(top: topH - 2),
                  child: FittedBox(
                    fit: BoxFit.scaleDown,
                    alignment: Alignment.center,
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Text(en ? 'Less' : '少', style: TextStyle(fontSize: 10.0, height: 1.1, color: p.muted)),
                        const SizedBox(height: 4),
                        for (var lvl = 0; lvl <= 4; lvl++) ...[
                          if (lvl > 0) const SizedBox(height: 2.5),
                          Container(
                            width: 10,
                            height: 10,
                            decoration: BoxDecoration(
                              color: _heatmapColor(p, lvl),
                              borderRadius: BorderRadius.circular(2.5),
                            ),
                          ),
                        ],
                        const SizedBox(height: 4),
                        Text(en ? 'More' : '多', style: TextStyle(fontSize: 10.0, height: 1.1, color: p.muted)),
                      ],
                    ),
                  ),
                ),
              ),
            ],
          );
        }),
      ),
    ]);
  }

  Widget _buildTrendSection(
    ZiDesignPalette p,
    bool en,
    List<DailyModelUsagePointView> slice,
    List<String> topModels,
    String rangeLabel,
    bool canStepBack,
    bool canStepForward,
    int safeOffset,
  ) {
    final hovered = (_hoverBarIndex != null && _hoverBarIndex! >= 0 && _hoverBarIndex! < slice.length)
        ? slice[_hoverBarIndex!]
        : null;
    final legendNames = <String>[
      ...topModels,
      if (slice.any((d) => d.models.any((m) => !topModels.contains(m.model)))) (en ? 'Others' : '其他'),
    ];

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Wrap(spacing: 8, runSpacing: 8, alignment: WrapAlignment.spaceBetween, crossAxisAlignment: WrapCrossAlignment.center, children: [
          Text(en ? 'Model Token Usage Trend' : '模型 Token 用量趋势', style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w600, color: p.ink)),
          Row(mainAxisSize: MainAxisSize.min, children: [
            ZiSegmentControl<int>(
              value: _trendDays, palette: p, options: [(7, en ? '7D' : '7 天'), (30, en ? '30D' : '30 天')],
              onChanged: (d) => setState(() { _trendDays = d; _trendPageOffset = 0; _hoverBarIndex = null; }),
            ),
            const SizedBox(width: 8),
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 3),
              decoration: BoxDecoration(color: p.shell, borderRadius: BorderRadius.circular(8), border: Border.all(color: p.line)),
              child: Row(mainAxisSize: MainAxisSize.min, children: [
                ZiIconButton(icon: 'left', palette: p, size: 22, iconSize: 12, enabled: canStepBack, onTap: canStepBack ? () => setState(() { _trendPageOffset = safeOffset + 1; _hoverBarIndex = null; }) : null),
                Padding(padding: const EdgeInsets.symmetric(horizontal: 6), child: Text(rangeLabel, style: ZiTypography.mono(fontSize: 11.2, color: p.ink))),
                ZiIconButton(icon: 'right', palette: p, size: 22, iconSize: 12, enabled: canStepForward, onTap: canStepForward ? () => setState(() { _trendPageOffset = math.max(0, safeOffset - 1); _hoverBarIndex = null; }) : null),
              ]),
            ),
          ]),
        ]),
        const SizedBox(height: 10),
        ZiGlassCard(
          palette: p, useGradient: true, padding: const EdgeInsets.fromLTRB(16, 14, 16, 12),
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            Row(children: [
              Expanded(
                child: Wrap(spacing: 14, runSpacing: 6, children: [
                  for (final name in legendNames)
                    Row(mainAxisSize: MainAxisSize.min, children: [
                      Container(
                        width: 8, height: 8,
                        decoration: BoxDecoration(color: name == (en ? 'Others' : '其他') ? _chartPalette(p).last : _colorForModel(name, topModels, p), borderRadius: BorderRadius.circular(2)),
                      ),
                      const SizedBox(width: 5),
                      Text(name, style: TextStyle(fontSize: 11.2, color: p.muted)),
                    ]),
                ]),
              ),
              if (hovered != null)
                ZiBadge(
                  label: '${_fmtMd(hovered.date, en)} · ${ziFmtTokens(hovered.totalTokens)} · ${hovered.calls}${en ? ' calls' : ' 次'}',
                  labelWidget: Row(mainAxisSize: MainAxisSize.min, children: [
                    Text('${_fmtMd(hovered.date, en)} · '),
                    ZiHopNumber(text: ziFmtTokens(hovered.totalTokens), suffix: ' · '),
                    ZiHopNumber(text: '${hovered.calls}', suffix: en ? ' calls' : ' 次'),
                  ]),
                  color: p.ink, backgroundColor: p.shell, borderColor: p.line, mono: true, fontSize: 10.6,
                ),
            ]),
              const SizedBox(height: 12),
              SizedBox(
                height: 180,
                child: LayoutBuilder(
                  builder: (context, box) {
                    const yAxisW = 40.0;
                    final plotW = math.max(120.0, box.maxWidth - yAxisW);
                    final count = math.max(1, slice.length);
                    final colW = plotW / count;
                    return MouseRegion(
                      onExit: (_) {
                        if (_hoverBarIndex != null) setState(() => _hoverBarIndex = null);
                      },
                      onHover: (ev) {
                        final dx = ev.localPosition.dx - yAxisW;
                        if (dx < 0 || dx >= plotW) {
                          if (_hoverBarIndex != null) setState(() => _hoverBarIndex = null);
                          return;
                        }
                        final idx = (dx / colW).floor().clamp(0, count - 1);
                        if (idx != _hoverBarIndex) setState(() => _hoverBarIndex = idx);
                      },
                      child: CustomPaint(
                        painter: _StackedTrendPainter(
                          days: slice,
                          topModels: topModels,
                          palette: p,
                          hoverIndex: _hoverBarIndex,
                          yAxisW: yAxisW,
                        ),
                      ),
                    );
                  },
                ),
              ),
            ],
          ),
        ),
      ],
    );
  }

  Widget _buildSessionListSection(ZiDesignPalette p, bool en, int totalCount, List<SessionUsageItemView> items, int maxSessionTokens, int curPage, int totalPages, String sort, List<String> topModels, WorkbenchNotifier notifier) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Row(
          children: [
            Text(
              en ? 'By Session' : '按会话',
              style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w600, color: p.ink),
            ),
            const SizedBox(width: 8),
            ZiHopNumber(
              text: '$totalCount',
              suffix: en ? ' sessions' : ' 个会话',
              style: TextStyle(fontSize: 11.5, color: p.muted),
            ),
            const Spacer(),
            ZiSegmentControl<String>(
              value: sort,
              palette: p,
              options: [
                ('tokens_desc', en ? 'Highest Usage' : '用量从高到低'),
                ('recent_desc', en ? 'Most Recent' : '时间从新到旧'),
              ],
              onChanged: (next) {
                setState(() => _sessionPage = 0);
                notifier.refreshUsage(sort: next);
              },
            ),
          ],
        ),
        const SizedBox(height: 10),
        ZiGlassCard(
          palette: p,
          useGradient: true,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              if (items.isEmpty)
                Padding(
                  padding: const EdgeInsets.symmetric(vertical: 28, horizontal: 20),
                  child: Center(
                    child: Text(
                      en ? 'No model usage recorded yet.' : '暂无模型调用记录；发送一条对话后点击刷新即可统计。',
                      style: TextStyle(fontSize: 12.2, color: p.muted),
                    ),
                  ),
                )
              else
                ZiCrossfadeEntrance(
                  key: ValueKey('usage-sess-$sort-$curPage'),
                  offsetY: 3,
                  duration: const Duration(milliseconds: 145),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      for (var i = 0; i < items.length; i++) ...[
                        if (i > 0) ziDivider(p),
                        _SessionUsageRow(
                          item: items[i],
                          maxSessionTokens: maxSessionTokens,
                          topModels: topModels,
                          palette: p,
                          en: en,
                          onOpen: () => notifier.openExistingSession(
                            sessionId: items[i].sessionId,
                            workspace: items[i].workspace,
                            resumeName: items[i].name,
                            sessionDir: items[i].sessionDir,
                          ),
                        ),
                      ],
                    ],
                  ),
                ),
              if (totalPages > 1) ...[
                ziDivider(p),
                Padding(
                  padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
                  child: Row(
                    mainAxisAlignment: MainAxisAlignment.end,
                    children: [
                      ZiIconButton(
                        icon: 'left',
                        palette: p,
                        size: 24,
                        iconSize: 12,
                        onTap: curPage > 0 ? () => setState(() => _sessionPage = curPage - 1) : () {},
                      ),
                      Padding(
                        padding: const EdgeInsets.symmetric(horizontal: 8),
                        child: ZiHopNumber(
                          text: '${curPage + 1}',
                          suffix: ' / $totalPages',
                          style: ZiTypography.mono(fontSize: 11.5, color: p.muted),
                        ),
                      ),
                      ZiIconButton(
                        icon: 'right',
                        palette: p,
                        size: 24,
                        iconSize: 12,
                        onTap: curPage + 1 < totalPages ? () => setState(() => _sessionPage = curPage + 1) : () {},
                      ),
                    ],
                  ),
                ),
              ],
            ],
          ),
        ),
      ],
    );
  }
}

Color _heatmapColor(ZiDesignPalette p, int level) {
  if (p.presetId == 'pureBlack') {
    return switch (level) {
      1 => const Color(0xFF323232),
      2 => const Color(0xFF5C5C5C),
      3 => const Color(0xFF9E9E9E),
      4 => const Color(0xFFE8E8E8),
      _ => const Color(0xFF151515),
    };
  }
  if (p.isDark) {
    return switch (level) {
      1 => const Color(0xFF122C44),
      2 => const Color(0xFF075985),
      3 => const Color(0xFF0284C7),
      4 => const Color(0xFF38BDF8),
      _ => const Color(0xFF141923),
    };
  }
  if (p.presetId == 'pureWhite') {
    return switch (level) {
      1 => const Color(0xFFD4D4D8),
      2 => const Color(0xFFA1A1AA),
      3 => const Color(0xFF52525B),
      4 => const Color(0xFF18191D),
      _ => const Color(0xFFF1F1F4),
    };
  }
  if (p.presetId == 'ice') {
    return switch (level) {
      1 => const Color(0xFFDBEAFE),
      2 => const Color(0xFF93C5FD),
      3 => const Color(0xFF60A5FA),
      4 => const Color(0xFF2563EB),
      _ => const Color(0xFFF1F5F9),
    };
  }
  return switch (level) {
    1 => const Color(0xFFFED7AA),
    2 => const Color(0xFFFDBA74),
    3 => const Color(0xFFFB923C),
    4 => const Color(0xFFEA580C),
    _ => const Color(0xFFF6EFE8),
  };
}

class _HeatmapPainter extends CustomPainter {
  const _HeatmapPainter({
    required this.points,
    required this.palette,
    required this.useCalls,
    required this.hoverIndex,
    required this.labelWidth,
    required this.cellSize,
    required this.cellPitch,
    required this.en,
  });

  final List<DailyUsagePointView> points;
  final ZiDesignPalette palette;
  final bool useCalls;
  final int? hoverIndex;
  final double labelWidth, cellSize, cellPitch;
  final bool en;

  @override
  void paint(Canvas canvas, Size size) {
    const topH = 18.0;
    final labelStyle = TextStyle(fontSize: 10.2, color: palette.muted);
    for (final (row, txt) in [(0, en ? 'M' : '一'), (2, en ? 'W' : '三'), (4, en ? 'F' : '五'), (6, en ? 'S' : '七')]) {
      final tp = TextPainter(text: TextSpan(text: txt, style: labelStyle), textDirection: TextDirection.ltr)..layout();
      tp.paint(canvas, Offset(2, topH + row * cellPitch + (cellSize - tp.height) * 0.5));
      tp.dispose();
    }

    String lastMonth = '';
    var lastMonthLabelRight = -100.0;
    for (var i = 0; i < points.length; i++) {
      final pt = points[i];
      final col = i ~/ 7;
      final row = i % 7;
      if (row == 0 && pt.date.length >= 7) {
        final ym = pt.date.substring(0, 7);
        if (ym != lastMonth) {
          lastMonth = ym;
          final mNum = int.tryParse(pt.date.substring(5, 7)) ?? 1;
          final mLabel = en ? '$mNum' : '$mNum月';
          final tp = TextPainter(text: TextSpan(text: mLabel, style: labelStyle), textDirection: TextDirection.ltr)..layout();
          final lx = labelWidth + col * cellPitch;
          if (lx >= lastMonthLabelRight) {
            tp.paint(canvas, Offset(lx, 1));
            lastMonthLabelRight = lx + tp.width + 6;
          }
          tp.dispose();
        }
      }
      final x = labelWidth + col * cellPitch;
      final y = topH + row * cellPitch;
      final lvl = useCalls ? pt.callLevel : pt.tokenLevel;
      final rect = RRect.fromRectAndRadius(
        Rect.fromLTWH(x, y, cellSize, cellSize),
        Radius.circular((cellSize * 0.22).clamp(2.0, 4.0)),
      );
      canvas.drawRRect(rect, Paint()..color = _heatmapColor(palette, lvl));
      if (hoverIndex == i) {
        canvas.drawRRect(
          rect,
          Paint()
            ..color = palette.ink
            ..style = PaintingStyle.stroke
            ..strokeWidth = 1.2,
        );
      }
    }
  }

  @override
  bool shouldRepaint(covariant _HeatmapPainter old) =>
      old.points != points ||
      old.useCalls != useCalls ||
      old.hoverIndex != hoverIndex ||
      old.palette != palette ||
      old.cellSize != cellSize ||
      old.cellPitch != cellPitch ||
      old.labelWidth != labelWidth ||
      old.en != en;
}

class _StackedTrendPainter extends CustomPainter {
  const _StackedTrendPainter({
    required this.days,
    required this.topModels,
    required this.palette,
    required this.hoverIndex,
    required this.yAxisW,
  });

  final List<DailyModelUsagePointView> days;
  final List<String> topModels;
  final ZiDesignPalette palette;
  final int? hoverIndex;
  final double yAxisW;

  @override
  void paint(Canvas canvas, Size size) {
    const bottomH = 22.0;
    const topPad = 8.0;
    final plotH = math.max(20.0, size.height - bottomH - topPad);
    final plotW = math.max(20.0, size.width - yAxisW);

    var rawMax = 0;
    for (final d in days) {
      if (d.totalTokens > rawMax) rawMax = d.totalTokens;
    }
    final niceMax = _niceScaleMax(rawMax);
    final labelStyle = ZiTypography.mono(fontSize: 10.0, color: palette.muted);

    // 虚线横向网格 + Y 轴刻度
    final gridPaint = Paint()
      ..color = palette.line.withValues(alpha: palette.isDark ? 0.65 : 0.7)
      ..strokeWidth = 0.8;
    for (var step = 0; step <= 3; step++) {
      final frac = step / 3.0;
      final y = topPad + plotH * (1.0 - frac);
      final val = (niceMax * frac).round();
      final lbl = val == 0 ? '0' : ziFmtTokens(val);
      final tp = TextPainter(text: TextSpan(text: lbl, style: labelStyle), textDirection: TextDirection.ltr)..layout();
      tp.paint(canvas, Offset(0, y - tp.height * 0.5));
      tp.dispose();
      for (var x = yAxisW; x < size.width; x += 5.0) {
        canvas.drawLine(Offset(x, y), Offset(math.min(size.width, x + 2.0), y), gridPaint);
      }
    }

    if (days.isEmpty) return;
    final colW = plotW / days.length;
    final maxBar = days.length <= 10 ? 52.0 : 34.0;
    final barW = (colW * 0.68).clamp(12.0, maxBar);
    final xLabelEvery = days.length <= 10 ? 1 : math.max(1, (42.0 / colW).ceil());
    var lastXLabelRight = -100.0;

    for (var i = 0; i < days.length; i++) {
      final day = days[i];
      final cx = yAxisW + (i + 0.5) * colW;
      if (hoverIndex == i) {
        canvas.drawRRect(
          RRect.fromRectAndRadius(Rect.fromLTWH(yAxisW + i * colW + 1, topPad, colW - 2, plotH), const Radius.circular(4)),
          Paint()..color = palette.ink.withValues(alpha: 0.05),
        );
      }

      if (day.totalTokens > 0 && niceMax > 0) {
        var baseTop = topPad + plotH;
        final ordered = <ModelDaySliceView>[...day.models];
        for (var j = 0; j < ordered.length; j++) {
          final slice = ordered[j];
          final h = (slice.totalTokens / niceMax) * plotH;
          if (h < 0.8) continue;
          final nextTop = (baseTop - h).clamp(topPad, topPad + plotH);
          final col = _colorForModel(slice.model, topModels, palette);
          final isTop = j == ordered.length - 1 || ordered.skip(j + 1).every((s) => (s.totalTokens / niceMax) * plotH < 0.8);
          final rect = Rect.fromLTRB(cx - barW * 0.5, nextTop, cx + barW * 0.5, baseTop);
          canvas.drawRRect(
            isTop
                ? RRect.fromRectAndCorners(rect, topLeft: const Radius.circular(3.5), topRight: const Radius.circular(3.5))
                : RRect.fromRectAndRadius(rect, Radius.zero),
            Paint()..color = col,
          );
          baseTop = nextTop;
        }
      }

      if (i % xLabelEvery == 0 || i == days.length - 1) {
        final parts = day.date.split('-');
        final md = parts.length == 3 ? '${int.tryParse(parts[1])}/${int.tryParse(parts[2])}' : day.date;
        final tp = TextPainter(text: TextSpan(text: md, style: labelStyle), textDirection: TextDirection.ltr)..layout();
        final lx = (cx - tp.width * 0.5).clamp(yAxisW, math.max(yAxisW, size.width - tp.width)).toDouble();
        if (lx >= lastXLabelRight) {
          tp.paint(canvas, Offset(lx, topPad + plotH + 5));
          lastXLabelRight = lx + tp.width + 6;
        }
        tp.dispose();
      }
    }
  }

  static int _niceScaleMax(int raw) {
    if (raw <= 0) return 3000;
    final exp = (math.log(raw) / math.ln10).floor();
    final mag = math.pow(10, exp).toDouble();
    final norm = raw / mag;
    final niceNorm = norm <= 1.2 ? 1.2 : (norm <= 3.0 ? 3.0 : (norm <= 6.0 ? 6.0 : 12.0));
    return (niceNorm * mag).ceil();
  }

  @override
  bool shouldRepaint(covariant _StackedTrendPainter old) =>
      old.days != days || old.hoverIndex != hoverIndex || old.palette != palette || old.topModels != topModels;
}

class _KpiCard extends StatelessWidget {
  const _KpiCard({required this.palette, required this.icon, required this.iconColor, required this.label, required this.value, required this.sub, this.valueColor, this.badge});
  final ZiDesignPalette palette;
  final String icon, label, value;
  final Widget sub;
  final Color iconColor;
  final Color? valueColor;
  final String? badge;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return ZiGlassCard(
      palette: p,
      useGradient: true,
      padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 13),
      child: Column(crossAxisAlignment: CrossAxisAlignment.center, children: [
        Row(mainAxisAlignment: MainAxisAlignment.center, children: [
          ZiIcon(icon, size: 12.5, color: iconColor),
          const SizedBox(width: 5),
          Flexible(child: Text(label, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.4, fontWeight: FontWeight.w500, color: p.muted))),
        ]),
        const SizedBox(height: 6),
        ZiHopNumber(text: value, style: ZiTypography.ui(fontSize: 22, fontWeight: FontWeight.w700, color: valueColor ?? p.ink, tabularFigures: true)),
        const SizedBox(height: 3),
        FittedBox(fit: BoxFit.scaleDown, child: sub),
        if (badge != null) ...[
          const SizedBox(height: 5),
          ZiBadge(
            label: badge!,
            labelWidget: ZiHopNumber(text: badge!),
            color: p.brand,
            backgroundColor: p.brandSoft,
            mono: true,
            fontSize: 10.0,
          ),
        ],
      ]),
    );
  }
}

class _SessionUsageRow extends StatelessWidget {
  const _SessionUsageRow({required this.item, required this.maxSessionTokens, required this.topModels, required this.palette, required this.en, required this.onOpen});
  final SessionUsageItemView item;
  final int maxSessionTokens;
  final List<String> topModels;
  final ZiDesignPalette palette;
  final bool en;
  final VoidCallback onOpen;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final leadColor = item.models.isNotEmpty ? _colorForModel(item.models.first.model, topModels, p) : p.brand;
    final fillRatio = (maxSessionTokens > 0 && item.totalTokens > 0) ? (item.totalTokens / maxSessionTokens).clamp(0.015, 1.0) : 0.0;
    return ZiHoverTap(
      onTap: onOpen,
      builder: (_, hovered, _) => AnimatedContainer(
        duration: const Duration(milliseconds: 55),
        curve: ZiMotion.out,
        color: hovered ? p.hover.withValues(alpha: 0.45) : p.hover.withValues(alpha: 0.0),
        padding: const EdgeInsets.symmetric(horizontal: 15, vertical: 12),
        child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
          Row(children: [
            ziDot(leadColor, size: 7.5),
            const SizedBox(width: 8),
            Expanded(child: Text(item.title, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 13.0, fontWeight: FontWeight.w600, color: p.ink))),
            if (item.cost != null && item.currency != null) ...[
              ZiBadge(
                label: ziFmtCost(item.currency!, item.cost!),
                labelWidget: ZiHopNumber(text: ziFmtCost(item.currency!, item.cost!)),
                color: p.brand,
                backgroundColor: p.brandSoft,
                mono: true,
                fontSize: 10.2,
              ),
              const SizedBox(width: 8),
            ],
            ZiHopNumber(text: ziFmtTokens(item.totalTokens), suffix: ' Tokens', style: ZiTypography.mono(fontSize: 12.2, fontWeight: FontWeight.w600, color: p.ink)),
            const SizedBox(width: 8),
            SizedBox(
              width: 38,
              child: Align(
                alignment: Alignment.centerRight,
                child: ZiHopNumber(text: '${item.sharePercent.round()}', suffix: '%', style: ZiTypography.mono(fontSize: 11.2, color: p.muted)),
              ),
            ),
          ]),
          const SizedBox(height: 7),
          Container(
            height: 5.0,
            decoration: BoxDecoration(borderRadius: BorderRadius.circular(999), color: p.ink.withValues(alpha: p.isDark ? 0.08 : 0.06)),
            child: fillRatio <= 0
                ? const SizedBox.expand()
                : Align(
                    alignment: Alignment.centerLeft,
                    child: FractionallySizedBox(
                      widthFactor: fillRatio,
                      child: ClipRRect(
                        borderRadius: BorderRadius.circular(999),
                        child: Row(children: [
                          for (final m in item.models)
                            if (m.percent > 0) Flexible(flex: math.max(1, (m.percent * 10).round()), child: Container(color: _colorForModel(m.model, topModels, p))),
                        ]),
                      ),
                    ),
                  ),
          ),
          const SizedBox(height: 6),
          Wrap(spacing: 10, runSpacing: 4, crossAxisAlignment: WrapCrossAlignment.center, children: [
            ZiHopNumber(
              text: '${item.calls}',
              suffix: en ? ' calls · ${_fmtMdFromMs(item.lastActiveMs, true)}' : ' 次调用 · 最近 ${_fmtMdFromMs(item.lastActiveMs, false)}',
              style: TextStyle(fontSize: 11.0, color: p.muted),
            ),
            for (final m in item.models.take(4))
              Row(mainAxisSize: MainAxisSize.min, children: [ziDot(_colorForModel(m.model, topModels, p), size: 5.5), const SizedBox(width: 4), Text('${m.model} ${m.percent.round()}%', style: TextStyle(fontSize: 11.0, color: p.muted))]),
          ]),
        ]),
      ),
    );
  }
}
