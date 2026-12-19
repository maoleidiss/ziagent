import 'dart:math' as math;

import 'package:flutter/widgets.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';

import 'motion_widgets.dart';
import 'ui_palette.dart';

/// 跨端共享上下文环形占用徽标（支持任意尺寸与高水位配色）。
class ZiContextRingPainter extends CustomPainter {
  const ZiContextRingPainter({required this.pct, required this.trackColor, required this.ringColor, this.strokeWidth = 2.0});
  final double pct;
  final Color trackColor, ringColor;
  final double strokeWidth;

  @override
  void paint(Canvas canvas, Size size) {
    final c = Offset(size.width * 0.5, size.height * 0.5);
    final r = (math.min(size.width, size.height) - strokeWidth) * 0.5;
    canvas.drawCircle(c, r, Paint()..color = trackColor..style = PaintingStyle.stroke..strokeWidth = strokeWidth);
    if (pct > 0) {
      canvas.drawArc(
        Rect.fromCircle(center: c, radius: r),
        -math.pi * 0.5,
        (pct.clamp(0.0, 100.0) / 100.0) * math.pi * 2,
        false,
        Paint()..color = ringColor..style = PaintingStyle.stroke..strokeWidth = strokeWidth..strokeCap = StrokeCap.round,
      );
    }
  }

  @override
  bool shouldRepaint(covariant ZiContextRingPainter old) =>
      (old.pct - pct).abs() > 0.2 || old.ringColor != ringColor || old.trackColor != trackColor;
}

/// 跨端共享上下文构成详情面板（6 类分段条 + 自动压缩阈值线 + 手动 `/compact` 触发）。
class ZiContextBreakdownPanel extends StatefulWidget {
  const ZiContextBreakdownPanel({
    super.key,
    required this.session,
    required this.effectiveModel,
    required this.catalog,
    required this.palette,
    required this.onCompact,
    this.lang = 'zh-CN',
    this.showTelemetry = true,
    this.compactLeadingIcon,
    this.monoStyleBuilder,
  });

  final SessionStateView? session;
  final String effectiveModel;
  final List<ModelCatalogEntry> catalog;
  final ZiUiPalette palette;
  final VoidCallback onCompact;
  final String lang;
  /// 会话遥测盒（历史压缩/总消耗/缓存/速率）开关：桌面端已移至输入栏底部状态行故关闭，
  /// 移动端空间有限继续在上下文面板内呈现（见 docs/design/ZIAGENT-STATUSBAR-DECISIONS-2026.md）。
  final bool showTelemetry;
  final Widget? compactLeadingIcon;
  final TextStyle Function({required double fontSize, FontWeight? fontWeight, Color? color})? monoStyleBuilder;

  @override
  State<ZiContextBreakdownPanel> createState() => _ZiContextBreakdownPanelState();
}

class _ZiContextBreakdownPanelState extends State<ZiContextBreakdownPanel> {
  String? _hoveredCat;

  TextStyle _mono(double size, {FontWeight? weight, Color? color}) =>
      widget.monoStyleBuilder?.call(fontSize: size, fontWeight: weight, color: color) ??
      TextStyle(fontFamily: 'monospace', fontSize: size, fontWeight: weight, color: color);

  @override
  Widget build(BuildContext context) {
    final s = widget.session;
    final p = widget.palette;
    final en = widget.lang == 'en';
    final used = s?.contextTokens ?? 0;
    final activeSpec = ziResolveCatalogEntry(widget.catalog, s?.modelReference ?? widget.effectiveModel);
    final limit = (s?.contextLimit ?? 0) > 0 ? s!.contextLimit! : (activeSpec?.contextWindow ?? 0);
    final pct = limit > 0 ? ((used / limit) * 100).clamp(0.0, 100.0) : 0.0;
    final summaryPct = (s?.compactionSummaryPercent ?? 90).clamp(60, 120);
    final bd = s?.contextBreakdown;
    final sysTok = bd?.system ?? 0;
    final memTok = bd?.memory ?? 0;
    final toolsTok = bd?.tools ?? 0;
    final skillsTok = bd?.skills ?? 0;
    final convTok = bd?.conversation ?? used;
    final remaining = limit > 0 ? math.max<int>(0, limit - used) : 0;
    final isCompacting = s?.compaction?.status == 'running';
    final compactCount = s?.compaction?.summaries ?? 0;
    final sessionTokens = s?.sessionTokens ?? 0;
    final cachePct = s?.cacheHitPercent;
    final tps = s?.tokensPerSecond;
    final keepPct = (s?.compactionKeepPercent ?? 5).clamp(1, 40).toInt();
    final canCompact = convTok > 900 || used > 4000;
    final keepTarget = limit > 0 ? (limit * keepPct / 100).round() : (convTok * keepPct / 100).round();
    final estFreed = canCompact ? math.max<int>(0, convTok - math.min<int>(convTok, keepTarget)) : 0;

    final categories = [
      ('system', en ? 'System prompt' : '系统提示', sysTok, const Color(0xFF3B82F6), false),
      ('memory', en ? 'Memory' : '持久记忆', memTok, const Color(0xFF10B981), false),
      ('tools', en ? 'Tools' : '工具定义', toolsTok, const Color(0xFF8B5CF6), false),
      ('skills', en ? 'Skills' : '技能注入', skillsTok, p.isDark ? const Color(0xFF22D3EE) : const Color(0xFFD97706), false),
      ('conversation', en ? 'Conversation' : '对话历史', convTok, p.brand, false),
      ('remaining', en ? 'Remaining' : '剩余可用', remaining, p.isDark ? const Color(0x29FFFFFF) : const Color(0x2E5C4436), true),
    ];
    final activeSegs = categories.where((c) => !c.$5 && c.$3 > 0).toList();
    final denom = limit > 0 ? limit.toDouble() : math.max(1.0, used.toDouble());

    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Row(
          crossAxisAlignment: CrossAxisAlignment.baseline,
          textBaseline: TextBaseline.alphabetic,
          children: [
            Text(en ? 'Context Window' : '上下文窗口', style: TextStyle(fontSize: 13.8, fontWeight: FontWeight.w700, color: p.fg)),
            const Spacer(),
            if (limit > 0)
              ZiHopNumber(
                text: '${pct.round()}',
                suffix: en ? '% used' : '% 已用',
                style: TextStyle(fontSize: 12.8, fontWeight: FontWeight.w600, color: pct > 80 ? p.dangerRed : (pct > 55 ? p.warnAmber : p.brand)),
              )
            else
              Text('--', style: TextStyle(fontSize: 12.8, fontWeight: FontWeight.w600, color: p.fgMuted)),
          ],
        ),
        const SizedBox(height: 10),
        LayoutBuilder(
          builder: (_, box) {
            final trackW = box.maxWidth;
            final maxSegW = math.max(0.0, trackW - 4);
            return Stack(
              clipBehavior: Clip.none,
              alignment: Alignment.centerLeft,
              children: [
                Container(
                  height: 9,
                  padding: const EdgeInsets.all(1),
                  decoration: BoxDecoration(
                    color: p.isDark ? const Color(0x14FFFFFF) : p.fg.withValues(alpha: 0.09),
                    borderRadius: BorderRadius.circular(999),
                    border: Border.all(color: p.isDark ? const Color(0x1AFFFFFF) : p.fg.withValues(alpha: 0.07)),
                  ),
                  child: ClipRRect(
                    borderRadius: BorderRadius.circular(999),
                    child: Row(
                      children: [
                        for (var i = 0; i < activeSegs.length; i++) ...[
                          if (i > 0) const SizedBox(width: 2),
                          AnimatedOpacity(
                            duration: const Duration(milliseconds: 140),
                            opacity: _hoveredCat == null || _hoveredCat == activeSegs[i].$1 ? 1.0 : 0.34,
                            child: Container(
                              width: ((activeSegs[i].$3 / denom) * maxSegW).clamp(math.min(4.0, maxSegW), maxSegW),
                              height: double.infinity,
                              decoration: BoxDecoration(color: activeSegs[i].$4, borderRadius: BorderRadius.circular(999)),
                            ),
                          ),
                        ],
                      ],
                    ),
                  ),
                ),
                Positioned(
                  left: (trackW * (summaryPct / 100.0) - 1).clamp(0.0, math.max(0.0, trackW - 2)),
                  top: -3,
                  bottom: -3,
                  child: Container(
                    width: 2,
                    decoration: BoxDecoration(
                      color: p.fg.withValues(alpha: 0.86),
                      borderRadius: BorderRadius.circular(2),
                    ),
                  ),
                ),
              ],
            );
          },
        ),
        const SizedBox(height: 6),
        Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            ZiHopNumber(text: ziFmtTokens(used), style: _mono(11.8, weight: FontWeight.w500, color: p.fgMuted)),
            if (limit > 0) ...[
              Text(' / ', style: _mono(11.8, weight: FontWeight.w500, color: p.fgMuted)),
              ZiHopNumber(text: ziFmtTokens(limit), style: _mono(11.8, weight: FontWeight.w500, color: p.fgMuted)),
            ],
            Text(' tokens', style: _mono(11.8, weight: FontWeight.w500, color: p.fgMuted)),
          ],
        ),
        const SizedBox(height: 8),
        for (final (key, label, tokens, color, isRem) in categories)
          MouseRegion(
            onEnter: (_) => setState(() => _hoveredCat = key),
            onExit: (_) { if (_hoveredCat == key) setState(() => _hoveredCat = null); },
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 3),
              child: Row(
                children: [
                  Container(width: 8, height: 8, decoration: BoxDecoration(shape: BoxShape.circle, color: color)),
                  const SizedBox(width: 8),
                  Expanded(child: Text(label, style: TextStyle(fontSize: 12.2, color: isRem ? p.fgMuted : p.fg))),
                  if (isRem && limit == 0)
                    Text('--', style: _mono(12.2, weight: FontWeight.w600, color: p.fgMuted))
                  else
                    ZiHopNumber(text: ziFmtTokens(tokens), style: _mono(12.2, weight: FontWeight.w600, color: isRem ? p.fgMuted : p.fg)),
                ],
              ),
            ),
          ),
        if (widget.showTelemetry) ...[
          const SizedBox(height: 8),
          Container(
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 7),
          decoration: BoxDecoration(color: p.surfaceSubtle, borderRadius: BorderRadius.circular(10), border: Border.all(color: p.borderSubtle)),
          child: Column(
            children: [
              Row(
                children: [
                  Expanded(child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                    Text(en ? 'Compactions' : '历史压缩', style: TextStyle(fontSize: 10.6, color: p.fgMuted)),
                    const SizedBox(height: 1),
                    ZiHopNumber(text: '$compactCount', suffix: en ? 'x' : ' 次', style: _mono(12.2, weight: FontWeight.w600, color: compactCount > 0 ? p.brand : p.fg)),
                  ])),
                  Container(width: 1, height: 24, color: p.borderSubtle),
                  const SizedBox(width: 10),
                  Expanded(child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                    Text(en ? 'Session total' : '会话总消耗', style: TextStyle(fontSize: 10.6, color: p.fgMuted)),
                    const SizedBox(height: 1),
                    ZiHopNumber(text: ziFmtTokens(sessionTokens), suffix: ' tok', style: _mono(12.2, weight: FontWeight.w600, color: p.fg)),
                  ])),
                ],
              ),
              const SizedBox(height: 8),
              Row(
                children: [
                  Expanded(child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                    Text(en ? 'Cache hit' : '缓存命中', style: TextStyle(fontSize: 10.6, color: p.fgMuted)),
                    const SizedBox(height: 1),
                    ZiHopNumber(text: cachePct != null ? cachePct.toStringAsFixed(2) : '--', suffix: cachePct != null ? '%' : '', style: _mono(12.2, weight: FontWeight.w600, color: p.fg)),
                  ])),
                  Container(width: 1, height: 24, color: p.borderSubtle),
                  const SizedBox(width: 10),
                  Expanded(child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                    Text(en ? 'Speed' : '生成速率', style: TextStyle(fontSize: 10.6, color: p.fgMuted)),
                    const SizedBox(height: 1),
                    ZiHopNumber(text: tps != null && tps > 0 ? tps.toStringAsFixed(1) : '--', suffix: ' t/s', style: _mono(12.2, weight: FontWeight.w600, color: p.fg)),
                  ])),
                ],
              ),
            ],
          ),
        ),
        ],
        const SizedBox(height: 8),
        Text(
          en ? 'Auto-compacts when usage reaches $summaryPct%.' : '达到 $summaryPct% 时自动摘要压缩历史上下文。',
          style: TextStyle(fontSize: 11.2, height: 1.4, color: p.fgMuted),
        ),
        const SizedBox(height: 10),
        GestureDetector(
          onTap: isCompacting ? null : widget.onCompact,
          behavior: HitTestBehavior.opaque,
          child: Container(
            padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 8),
            decoration: BoxDecoration(
              color: p.surfaceSubtle,
              borderRadius: BorderRadius.circular(10),
              border: Border.all(color: p.borderSubtle),
            ),
            child: Row(
              children: [
                if (widget.compactLeadingIcon != null) ...[widget.compactLeadingIcon!, const SizedBox(width: 8)],
                Expanded(
                  child: Text(
                    isCompacting
                        ? (en ? 'Compacting context…' : '正在压缩上下文…')
                        : (canCompact ? (en ? 'Compact context now' : '立即压缩上下文') : (en ? 'Context is compact' : '当前上下文已很精简')),
                    style: TextStyle(fontSize: 12.2, fontWeight: FontWeight.w600, color: p.fg),
                  ),
                ),
                if (!isCompacting && estFreed > 0)
                  ZiHopNumber(prefix: '-', text: ziFmtTokens(estFreed), style: _mono(11.2, color: p.brand)),
              ],
            ),
          ),
        ),
      ],
    );
  }
}
