import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/widgets.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';

import 'motion_widgets.dart';
import 'ui_palette.dart';

typedef ZiOrbitArcPoint = ({double len, double x, double y, double nx, double ny});

double _arcHypot(double dx, double dy) => math.sqrt(dx * dx + dy * dy);

List<double> ziComputeOrbitNodeLengths(double totalLen, int total) {
  if (total <= 1) return [totalLen * 0.5];
  final margin = switch (total) {
    2 => 0.22,
    3 => 0.145,
    4 => 0.105,
    <= 8 => 0.068,
    <= 12 => 0.048,
    _ => 0.038,
  };
  return [
    for (var i = 0; i < total; i++)
      totalLen * (margin + (1.0 - 2.0 * margin) * (i / (total - 1))),
  ];
}

({String label, Color color}) ziTodoStatusSpec(TodoStatus status, ZiUiPalette p) =>
    switch (status) {
      TodoStatus.completed => (
          label: '已完成',
          color: p.accentGreen,
        ),
      TodoStatus.inProgress => (label: '进行中', color: p.brand),
      TodoStatus.blocked => (
          label: '受阻',
          color: p.dangerRed,
        ),
      TodoStatus.cancelled => (label: '已取消', color: p.fgMuted),
      TodoStatus.pending => (label: '待执行', color: p.fgMuted),
    };

/// 星轨专用星色（黑灰深邃星空）：完成为银白实星、进行中为明亮白星、待办为暗灰星；
/// 阻塞保留语义红。与全局语义状态色 [ziTodoStatusSpec] 解耦——后者仍供其它表面使用。
Color ziTodoStarColor(TodoStatus status, ZiUiPalette p) => switch (status) {
      TodoStatus.completed => p.isDark ? const Color(0xFFDDE3EC) : p.fg.withValues(alpha: 0.78),
      TodoStatus.inProgress => p.isDark ? const Color(0xFFFFFFFF) : p.fg,
      TodoStatus.blocked => p.dangerRed,
      _ => p.fgMuted.withValues(alpha: p.isDark ? 0.52 : 0.42),
    };

class ZiOrbitArcGeometry {
  const ZiOrbitArcGeometry({
    required this.p0,
    required this.p1,
    required this.p2,
    required this.totalLen,
    required this.samples,
  });

  final Offset p0, p1, p2;
  final double totalLen;
  final List<ZiOrbitArcPoint> samples;

  factory ZiOrbitArcGeometry.build(
    double w,
    double h, {
    double endYOffset = 7.5,
    double ctrlY = -10.0,
  }) {
    final padX = (w * 0.02).clamp(6.0, 12.0);
    final endY = h - endYOffset;
    final p0 = Offset(padX, endY);
    final p1 = Offset(w * 0.5, ctrlY);
    final p2 = Offset(w - padX, endY);
    const steps = 160;
    final list = <ZiOrbitArcPoint>[];
    var totalLen = 0.0;
    var prev = p0;
    for (var i = 0; i <= steps; i++) {
      final u = i / steps;
      final mt = 1.0 - u;
      final x = mt * mt * p0.dx + 2 * mt * u * p1.dx + u * u * p2.dx;
      final y = mt * mt * p0.dy + 2 * mt * u * p1.dy + u * u * p2.dy;
      final dx = 2 * mt * (p1.dx - p0.dx) + 2 * u * (p2.dx - p1.dx);
      final dy = 2 * mt * (p1.dy - p0.dy) + 2 * u * (p2.dy - p1.dy);
      if (i > 0) totalLen += _arcHypot(x - prev.dx, y - prev.dy);
      final mag = _arcHypot(dx, dy);
      final inv = mag > 0.0001 ? 1.0 / mag : 1.0;
      list.add((len: totalLen, x: x, y: y, nx: -dy * inv, ny: dx * inv));
      prev = Offset(x, y);
    }
    return ZiOrbitArcGeometry(
      p0: p0,
      p1: p1,
      p2: p2,
      totalLen: totalLen,
      samples: list,
    );
  }

  static final Expando<Path> _fullTrackRibbonCache = Expando<Path>('zi_orbit_track_ribbon');

  Path get cachedFullTrackRibbon {
    final hit = _fullTrackRibbonCache[this];
    if (hit != null) return hit;
    final built = buildTaperedRibbon(
      startLen: 0.0,
      endLen: totalLen,
      maxHalfWidth: 0.44,
      taperStart: true,
      taperEnd: true,
    );
    _fullTrackRibbonCache[this] = built;
    return built;
  }

  ZiOrbitArcPoint pointAtLen(double targetLen) {
    final s = targetLen.clamp(0.0, totalLen);
    var lo = 0;
    var hi = samples.length - 1;
    while (lo < hi - 1) {
      final mid = (lo + hi) >> 1;
      if (samples[mid].len <= s) {
        lo = mid;
      } else {
        hi = mid;
      }
    }
    final a = samples[lo];
    final b = samples[hi];
    final k = ((s - a.len) / math.max(0.0001, b.len - a.len)).clamp(0.0, 1.0);
    final nx = a.nx + (b.nx - a.nx) * k;
    final ny = a.ny + (b.ny - a.ny) * k;
    final inv = 1.0 / math.max(0.0001, _arcHypot(nx, ny));
    return (
      len: s,
      x: a.x + (b.x - a.x) * k,
      y: a.y + (b.y - a.y) * k,
      nx: nx * inv,
      ny: ny * inv,
    );
  }

  Path buildTaperedRibbon({
    required double startLen,
    required double endLen,
    required double maxHalfWidth,
    required bool taperStart,
    required bool taperEnd,
    double taperRatio = 0.18,
  }) {
    final lo = startLen.clamp(0.0, totalLen);
    final hi = endLen.clamp(lo, totalLen);
    if (hi - lo <= 0.4) return Path();
    final pts = <ZiOrbitArcPoint>[pointAtLen(lo)];
    for (final s in samples) {
      if (s.len > lo + 0.05 && s.len < hi - 0.05) pts.add(s);
    }
    pts.add(pointAtLen(hi));
    final taperSpan = math.max(1.0, totalLen * taperRatio);
    double halfW(double len) {
      var scale = 1.0;
      if (taperStart) {
        final t = ((len - lo) / taperSpan).clamp(0.0, 1.0);
        scale = math.min(scale, math.pow(t, 1.25).toDouble());
      }
      if (taperEnd) {
        final t = ((totalLen - len) / taperSpan).clamp(0.0, 1.0);
        scale = math.min(scale, math.pow(t, 1.25).toDouble());
      }
      return maxHalfWidth * scale;
    }

    final path = Path();
    final firstW = halfW(pts.first.len);
    path.moveTo(pts.first.x + pts.first.nx * firstW, pts.first.y + pts.first.ny * firstW);
    for (var i = 1; i < pts.length; i++) {
      final p = pts[i];
      final hw = halfW(p.len);
      path.lineTo(p.x + p.nx * hw, p.y + p.ny * hw);
    }
    for (var i = pts.length - 1; i >= 0; i--) {
      final p = pts[i];
      final hw = halfW(p.len);
      path.lineTo(p.x - p.nx * hw, p.y - p.ny * hw);
    }
    path.close();
    return path;
  }
}

class ZiStarOrbitPainter extends CustomPainter {
  const ZiStarOrbitPainter({
    required this.palette,
    required this.geom,
    required this.progressLen,
    required this.sweepT,
    required this.burstT,
    required this.active,
    required this.nodeLengths,
    required this.runningLengths,
  });

  final ZiUiPalette palette;
  final ZiOrbitArcGeometry geom;
  final double progressLen, sweepT, burstT;
  final bool active;
  final List<double> nodeLengths, runningLengths;

  static const _sparkleSpecs = <(double sx, double sy, double delay, double durRatio, bool glint)>[
    (-6.5, -5.8, 0.00, 1.00, true),
    (7.0, -4.5, 0.34, 1.12, false),
    (2.5, 6.2, 0.68, 0.96, false),
  ];

  @override
  void paint(Canvas canvas, Size size) {
    final trackColor = palette.isDark
        ? const Color(0x22FFFFFF)
        : palette.fg.withValues(alpha: 0.11);
    final trackRibbon = geom.cachedFullTrackRibbon;
    canvas.drawPath(
      trackRibbon,
      Paint()
        ..shader = ui.Gradient.linear(
          geom.p0,
          geom.p2,
          [trackColor.withValues(alpha: 0.0), trackColor, trackColor, trackColor.withValues(alpha: 0.0)],
          const [0.0, 0.08, 0.92, 1.0],
        )
        ..style = PaintingStyle.fill,
    );

    if (progressLen > 1.0) {
      final drawnLen = progressLen.clamp(0.0, geom.totalLen);
      final complete = drawnLen >= geom.totalLen - 2.0;
      final progCol = (palette.isDark
              ? const Color(0xD8FFFFFF)
              : palette.fg.withValues(alpha: 0.70))
          .withValues(alpha: palette.isDark ? 0.72 : 0.64);
      final progRibbon = geom.buildTaperedRibbon(
        startLen: 0.0,
        endLen: drawnLen,
        maxHalfWidth: 0.42,
        taperStart: true,
        taperEnd: complete,
      );
      final endPt = geom.pointAtLen(drawnLen);
      canvas.drawPath(
        progRibbon,
        Paint()
          ..shader = ui.Gradient.linear(
            geom.p0,
            Offset(endPt.x, endPt.y),
            [
              progCol.withValues(alpha: 0.0),
              progCol,
              if (complete) ...[progCol, progCol.withValues(alpha: 0.0)] else progCol,
            ],
            complete ? const [0.0, 0.10, 0.90, 1.0] : const [0.0, 0.10, 1.0],
          )
          ..style = PaintingStyle.fill,
      );
      if (drawnLen > 4.0 && drawnLen < geom.totalLen - 4.0) {
        final a = Offset(endPt.x - endPt.nx * 2.6, endPt.y - endPt.ny * 2.6);
        final b = Offset(endPt.x + endPt.nx * 0.9, endPt.y + endPt.ny * 0.9);
        if (!palette.isDark) {
          canvas.drawLine(
            a,
            b,
            Paint()
              ..color = palette.fg.withValues(alpha: 0.14)
              ..strokeWidth = 1.7
              ..strokeCap = StrokeCap.round,
          );
        }
        canvas.drawLine(
          a,
          b,
          Paint()
            ..color = palette.isDark ? const Color(0xFFFFFFFF) : palette.resolvedPaper
            ..strokeWidth = 1.0
            ..strokeCap = StrokeCap.round,
        );
      }
      if (active) {
        final segLen = math.min(18.0, math.max(6.0, drawnLen * 0.30));
        final head = (sweepT * (drawnLen + segLen)).clamp(0.0, drawnLen);
        final tail = (head - segLen).clamp(0.0, head);
        if (head - tail > 1.5) {
          final tailPt = geom.pointAtLen(tail);
          final headPt = geom.pointAtLen(head);
          final hiBase = palette.isDark ? const Color(0xFFFFFFFF) : palette.fg;
          final sweepPath = Path()..moveTo(tailPt.x, tailPt.y);
          for (final s in geom.samples) {
            if (s.len > tail && s.len < head) sweepPath.lineTo(s.x, s.y);
          }
          sweepPath.lineTo(headPt.x, headPt.y);
          canvas.drawPath(
            sweepPath,
            Paint()
              ..shader = ui.Gradient.linear(
                Offset(tailPt.x, tailPt.y),
                Offset(headPt.x, headPt.y),
                [hiBase.withValues(alpha: 0.0), hiBase.withValues(alpha: 0.44), hiBase.withValues(alpha: 0.26)],
                const [0.0, 0.72, 1.0],
              )
              ..style = PaintingStyle.stroke
              ..strokeWidth = 1.0
              ..strokeCap = StrokeCap.round,
          );
        }
      }
    }

    if (burstT > 0.001 && burstT < 0.999) {
      final burstAlpha = math.sin(burstT * math.pi).clamp(0.0, 1.0) * 0.36;
      final burstCol = palette.isDark ? const Color(0xFFE5E7EB) : palette.fg.withValues(alpha: 0.65);
      for (var i = 0; i < nodeLengths.length; i++) {
        final pt = geom.pointAtLen(nodeLengths[i]);
        final ang = i * 1.9 + burstT * 2.1;
        final dist = 2.0 + 3.8 * burstT;
        final pos = Offset(pt.x + math.cos(ang) * dist, pt.y + math.sin(ang) * dist * 0.7);
        final pPaint = Paint()..color = burstCol.withValues(alpha: burstAlpha);
        canvas.drawCircle(pos, 0.68 * (1.0 - burstT * 0.3), pPaint);
      }
    }

    if (!active) return;
    final centers = runningLengths.isNotEmpty
        ? [for (final l in runningLengths) geom.pointAtLen(l)]
        : [geom.pointAtLen(progressLen)];
    final sparkCol = palette.isDark ? const Color(0xD6FFFFFF) : palette.fg.withValues(alpha: 0.56);
    for (final center in centers) {
      final (sx, sy, delay, durRatio, _) = _sparkleSpecs.first;
      final phase = ((sweepT * 2.0 / durRatio) + delay) % 1.0;
      final (alpha, dist, scale) = switch (phase) {
        < 0.45 => (0.04 + 0.34 * (phase / 0.45), phase / 0.45, 0.4 + 0.45 * (phase / 0.45)),
        < 0.75 => (0.38 - 0.20 * ((phase - 0.45) / 0.30), 1.0 + 0.08 * ((phase - 0.45) / 0.30), 0.85 - 0.22 * ((phase - 0.45) / 0.30)),
        _ => (0.18 * (1.0 - (phase - 0.75) / 0.25), 1.08 * (1.0 - (phase - 0.75) / 0.25), 0.63 - 0.28 * ((phase - 0.75) / 0.25)),
      };
      final pos = Offset(center.x + sx * dist, center.y + sy * dist);
      canvas.drawCircle(pos, 0.72 * scale, Paint()..color = sparkCol.withValues(alpha: alpha.clamp(0.0, 1.0)));
    }
  }

  @override
  bool shouldRepaint(covariant ZiStarOrbitPainter old) =>
      old.palette.bg != palette.bg ||
      old.palette.brand != palette.brand ||
      old.palette.isDark != palette.isDark ||
      (old.progressLen - progressLen).abs() > 0.4 ||
      (old.sweepT - sweepT).abs() > 0.008 ||
      (old.burstT - burstT).abs() > 0.008 ||
      (old.geom.totalLen - geom.totalLen).abs() > 0.5 ||
      old.active != active ||
      old.nodeLengths.length != nodeLengths.length ||
      old.runningLengths.length != runningLengths.length;
}

class ZiConcaveStarPainter extends CustomPainter {
  const ZiConcaveStarPainter({
    required this.color,
    required this.filled,
    required this.spinTurns,
    this.glowColor,
  });

  final Color color;
  final bool filled;
  final double spinTurns;
  final Color? glowColor;

  @override
  void paint(Canvas canvas, Size size) {
    final c = Offset(size.width / 2, size.height / 2);
    final path = ziFourPointStarPath(Offset.zero, size.width * 0.46, 0.048);
    canvas.save();
    canvas.translate(c.dx, c.dy);
    if (spinTurns != 0.0) canvas.rotate(spinTurns * math.pi * 2);
    if (glowColor != null) {
      final haloPath = ziFourPointStarPath(Offset.zero, size.width * 0.57, 0.09);
      canvas.drawPath(
        haloPath,
        Paint()
          ..color = glowColor!.withValues(alpha: (glowColor!.a * 0.30).clamp(0.0, 1.0))
          ..style = PaintingStyle.fill,
      );
    }
    canvas.drawPath(
      path,
      Paint()
        ..color = color
        ..style = filled ? PaintingStyle.fill : PaintingStyle.stroke
        ..strokeWidth = filled ? 0.85 : 1.05
        ..strokeJoin = StrokeJoin.round,
    );
    canvas.restore();
  }

  @override
  bool shouldRepaint(covariant ZiConcaveStarPainter old) =>
      old.color != color ||
      old.filled != filled ||
      old.glowColor != glowColor ||
      (old.spinTurns - spinTurns).abs() > 0.008;
}

/// 跨端共享星轨滑轨轨道组件（桌面端 44px 悬浮悬停星轨 + 移动端 25px 紧凑触控星轨）。
class ZiStarOrbitTrack extends StatefulWidget {
  const ZiStarOrbitTrack({
    super.key,
    required this.todo,
    required this.palette,
    this.arcHeight = 44.0,
    this.endYOffset = 7.5,
    this.ctrlY = -10.0,
    this.maxWidth = 560.0,
    this.busy = false,
    this.collapsed = false,
    this.compactStars = false,
    this.hoveredStepIdx,
    this.selectedStepIdx,
    this.onHoverStep,
    this.onTapTrack,
    this.onTapStep,
    this.overlayChild,
  });

  final TodoList todo;
  final ZiUiPalette palette;
  final double arcHeight, endYOffset, ctrlY, maxWidth;
  final bool busy, collapsed, compactStars;
  final int? hoveredStepIdx, selectedStepIdx;
  final ValueChanged<int?>? onHoverStep;
  final VoidCallback? onTapTrack;
  final ValueChanged<int>? onTapStep;
  final Widget? overlayChild;

  @override
  State<ZiStarOrbitTrack> createState() => _ZiStarOrbitTrackState();
}

class _ZiStarOrbitTrackState extends State<ZiStarOrbitTrack>
    with SingleTickerProviderStateMixin {
  late final ZiSteppedAnimation _anim;
  late final AnimationController _burstAnim;
  late final Listenable _mergedAnim;
  ZiOrbitArcGeometry? _cachedGeom;
  (double, double, double, double)? _cachedGeomKey;

  @override
  void initState() {
    super.initState();
    _anim = ZiSteppedAnimation(periodMs: 2200);
    _burstAnim = AnimationController(vsync: this, duration: const Duration(milliseconds: 520));
    _mergedAnim = Listenable.merge([_anim, _burstAnim]);
    _syncAnim();
  }

  @override
  void didUpdateWidget(covariant ZiStarOrbitTrack oldWidget) {
    super.didUpdateWidget(oldWidget);
    _syncAnim();
    if (oldWidget.collapsed != widget.collapsed) _burstAnim.forward(from: 0.0);
  }

  void _syncAnim() {
    final running = widget.busy && widget.todo.stats.running > 0;
    if (running && !_anim.isAnimating) {
      _anim.start();
    } else if (!running && _anim.isAnimating) {
      _anim.stop();
    }
  }

  @override
  void dispose() {
    _anim.dispose();
    _burstAnim.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final steps = widget.todo.flatSteps;
    if (steps.isEmpty) return const SizedBox.shrink();
    final stats = widget.todo.stats;
    final p = widget.palette;
    return SizedBox(
      height: widget.arcHeight,
      child: LayoutBuilder(builder: (context, box) {
        final w = box.maxWidth.clamp(160.0, widget.maxWidth);
        final gKey = (w, widget.arcHeight, widget.endYOffset, widget.ctrlY);
        final geom = (_cachedGeomKey == gKey && _cachedGeom != null)
            ? _cachedGeom!
            : (_cachedGeom = ZiOrbitArcGeometry.build(
                w,
                widget.arcHeight,
                endYOffset: widget.endYOffset,
                ctrlY: widget.ctrlY,
              ));
        _cachedGeomKey = gKey;
        final nodeLengths = ziComputeOrbitNodeLengths(geom.totalLen, steps.length);
        var lastDoneIdx = -1;
        var firstRunningIdx = -1;
        final runningIndices = <int>[];
        for (var i = 0; i < steps.length; i++) {
          final st = steps[i].step.status;
          if (st == TodoStatus.completed) lastDoneIdx = i;
          if (st == TodoStatus.inProgress) {
            if (firstRunningIdx < 0) firstRunningIdx = i;
            runningIndices.add(i);
          }
        }
        var progressLen = 0.0;
        if (lastDoneIdx == steps.length - 1 && firstRunningIdx < 0) {
          progressLen = geom.totalLen;
        } else if (firstRunningIdx >= 0 || lastDoneIdx >= 0) {
          final baseIdx = firstRunningIdx >= 0 ? firstRunningIdx : lastDoneIdx;
          final baseLen = nodeLengths[baseIdx];
          final nextLen =
              baseIdx < steps.length - 1 ? nodeLengths[baseIdx + 1] : geom.totalLen;
          progressLen = (baseLen +
                  (nextLen - baseLen) * (firstRunningIdx >= 0 ? 0.36 : 0.28))
              .clamp(0.0, geom.totalLen);
        }
        final track = GestureDetector(
          onTap: widget.onTapTrack,
          behavior: HitTestBehavior.translucent,
          child: Stack(
            clipBehavior: Clip.none,
            alignment: Alignment.topCenter,
            children: [
              SizedBox(
                width: w,
                height: widget.arcHeight,
                child: RepaintBoundary(
                  child: AnimatedBuilder(
                    animation: _mergedAnim,
                    builder: (_, _) => CustomPaint(
                      painter: ZiStarOrbitPainter(
                        palette: p,
                        geom: geom,
                        progressLen: progressLen,
                        sweepT: _anim.value,
                        burstT: _burstAnim.isAnimating ? _burstAnim.value : 0.0,
                        active: stats.running > 0,
                        nodeLengths: nodeLengths,
                        runningLengths: [for (final idx in runningIndices) nodeLengths[idx]],
                      ),
                    ),
                  ),
                ),
              ),
              for (var i = 0; i < steps.length; i++)
                _buildArcNode(i, steps.length, steps[i], geom.pointAtLen(nodeLengths[i]), p),
              if (widget.overlayChild != null) widget.overlayChild!,
            ],
          ),
        );
        return widget.onHoverStep != null
            ? MouseRegion(cursor: SystemMouseCursors.click, child: track)
            : track;
      }),
    );
  }

  Widget _buildArcNode(
    int idx,
    int total,
    ({TodoPhase phase, TodoStep step}) entry,
    ZiOrbitArcPoint pt,
    ZiUiPalette p,
  ) {
    final status = entry.step.status;
    final isHovered = widget.hoveredStepIdx == idx || widget.selectedStepIdx == idx;
    final isCurrent = status == TodoStatus.inProgress;
    final isDense = total > 12;
    final baseSz = widget.compactStars
        ? (isCurrent ? (isDense ? 7.8 : 9.0) : (isDense ? 6.2 : 7.4))
        : (isCurrent ? (isDense ? 8.8 : 10.2) : (isDense ? 6.8 : 8.2));
    final hitSize = baseSz + (widget.compactStars ? 18.0 : 16.0);
    final starColor = ziTodoStarColor(status, p);
    final glowColor = isCurrent
        ? starColor.withValues(alpha: p.isDark ? 0.20 : 0.14)
        : (isHovered
            ? starColor.withValues(alpha: p.isDark ? 0.26 : 0.16)
            : null);
    Widget starPainter(double spin) => CustomPaint(
          size: Size.square(baseSz),
          painter: ZiConcaveStarPainter(
            color: starColor,
            filled: isCurrent || status != TodoStatus.pending,
            spinTurns: spin,
            glowColor: glowColor,
          ),
        );

    Widget node = GestureDetector(
      behavior: HitTestBehavior.opaque,
      onTap: widget.onTapStep != null ? () => widget.onTapStep!(idx) : null,
      child: Stack(
        alignment: Alignment.center,
        clipBehavior: Clip.none,
        children: [
          IgnorePointer(
            child: AnimatedOpacity(
              duration: const Duration(milliseconds: 160),
              curve: const Cubic(0.23, 1.0, 0.32, 1.0),
              opacity: isHovered ? 1.0 : 0.0,
              child: Container(
                width: baseSz + 10.0,
                height: baseSz + 10.0,
                decoration: BoxDecoration(
                  shape: BoxShape.circle,
                  gradient: RadialGradient(
                    colors: [
                      starColor.withValues(alpha: p.isDark ? 0.28 : 0.22),
                      starColor.withValues(alpha: 0.0),
                    ],
                  ),
                ),
              ),
            ),
          ),
          AnimatedScale(
            duration: const Duration(milliseconds: 170),
            curve: const Cubic(0.22, 1.24, 0.36, 1.0),
            alignment: Alignment.center,
            scale: isHovered ? 1.24 : 1.0,
            child: isCurrent
                ? AnimatedBuilder(
                    animation: _anim,
                    builder: (_, _) => starPainter(_anim.value),
                  )
                : starPainter(0.0),
          ),
        ],
      ),
    );
    if (widget.onHoverStep != null) {
      node = MouseRegion(
        cursor: SystemMouseCursors.click,
        onEnter: (_) => widget.onHoverStep!(idx),
        onExit: (_) {
          if (widget.hoveredStepIdx == idx) widget.onHoverStep!(null);
        },
        child: node,
      );
    }
    return Positioned(
      left: pt.x - hitSize / 2,
      top: pt.y - hitSize / 2,
      width: hitSize,
      height: hitSize,
      child: node,
    );
  }
}

Widget _ziTodoMiniBadge(String label, Color fg, Color bg, {bool mono = false, Widget? child}) => Container(
      padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 1),
      decoration: BoxDecoration(color: bg, borderRadius: BorderRadius.circular(5)),
      child: child ??
          Text(
            label,
            style: TextStyle(fontSize: 9.6, fontWeight: FontWeight.w600, color: fg, fontFamily: mono ? 'monospace' : null),
          ),
    );

/// 跨端共享单步 To-Do 悬浮提示正文。
class ZiTodoStepTooltipBody extends StatelessWidget {
  const ZiTodoStepTooltipBody({
    super.key,
    required this.entry,
    required this.index,
    required this.total,
    required this.palette,
    this.monoStyle,
  });

  final ({TodoPhase phase, TodoStep step}) entry;
  final int index, total;
  final ZiUiPalette palette;
  final TextStyle? monoStyle;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final spec = ziTodoStatusSpec(entry.step.status, p);
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(mainAxisSize: MainAxisSize.min, children: [
          ZiHopNumber(
            text: '${index + 1}/$total',
            style: monoStyle ??
                TextStyle(
                  fontSize: 10.4,
                  fontWeight: FontWeight.w700,
                  color: p.fg.withValues(alpha: 0.88),
                  fontFamily: 'monospace',
                ),
          ),
          if (entry.phase.label.isNotEmpty) ...[
            const SizedBox(width: 6),
            Flexible(child: Text(entry.phase.label, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 10.6, color: p.fgMuted))),
          ],
          const SizedBox(width: 8),
          Text(spec.label, style: TextStyle(fontSize: 10.4, fontWeight: FontWeight.w600, color: ziTodoStarColor(entry.step.status, p))),
        ]),
        const SizedBox(height: 4),
        Text(entry.step.title, maxLines: 2, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 12.2, fontWeight: FontWeight.w600, color: p.fg)),
        if (entry.step.detail.trim().isNotEmpty) ...[
          const SizedBox(height: 2),
          Text(entry.step.detail.trim(), maxLines: 2, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.0, height: 1.38, color: p.fgMuted)),
        ],
      ],
    );
  }
}

/// 跨端共享 To-Do 计划面板正文（含目标、进度条、并行标识、`@owner`、依赖与实证徽标）。
class ZiTodoPlanInspectorBody extends StatelessWidget {
  const ZiTodoPlanInspectorBody({
    super.key,
    required this.todo,
    required this.palette,
    required this.interactive,
    this.selectedStepIdx,
    this.onTapStep,
    this.onClose,
    this.leadingIcon,
    this.closeButton,
    this.monoStyle,
    this.rowWrapper,
  });

  final TodoList todo;
  final ZiUiPalette palette;
  final bool interactive;
  final int? selectedStepIdx;
  final ValueChanged<int>? onTapStep;
  final VoidCallback? onClose;
  final Widget? leadingIcon, closeButton;
  final TextStyle? monoStyle;
  final Widget Function(VoidCallback onTap, Widget Function(bool hovered) builder)? rowWrapper;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final steps = todo.flatSteps;
    final stats = todo.stats;
    final pct = stats.total > 0 ? (stats.done / stats.total).clamp(0.0, 1.0) : 0.0;
    final readyIds = todo.parallelReadyIds;
    final showParReady = readyIds.length > 1 || stats.running > 0;
    final expandedIdx = interactive ? selectedStepIdx : null;
    final monoInk = p.fg.withValues(alpha: p.isDark ? 0.88 : 0.84);
    final monoWash = p.fg.withValues(alpha: p.isDark ? 0.08 : 0.055);
    final hopStyle = monoStyle ?? TextStyle(fontSize: 11.0, fontWeight: FontWeight.w700, color: monoInk, fontFamily: 'monospace');

    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Row(children: [
          if (leadingIcon != null) ...[leadingIcon!, const SizedBox(width: 6)],
          Expanded(
            child: Text(
              todo.title.isNotEmpty ? todo.title : 'To-Do List',
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: TextStyle(fontSize: 12.8, fontWeight: FontWeight.w700, color: p.fg),
            ),
          ),
          if (stats.running > 1) ...[
            const SizedBox(width: 6),
            _ziTodoMiniBadge(
              '⚡ ${stats.running} 并行',
              monoInk,
              monoWash,
              child: ZiHopNumber(prefix: '⚡ ', text: '${stats.running}', suffix: ' 并行', style: TextStyle(fontSize: 9.8, fontWeight: FontWeight.w600, color: monoInk)),
            ),
          ] else if (readyIds.length > 1) ...[
            const SizedBox(width: 6),
            _ziTodoMiniBadge(
              '${readyIds.length} 可并行',
              p.fgMuted,
              monoWash,
              child: ZiHopNumber(text: '${readyIds.length}', suffix: ' 可并行', style: TextStyle(fontSize: 9.8, fontWeight: FontWeight.w600, color: p.fgMuted)),
            ),
          ],
          const SizedBox(width: 6),
          ZiHopNumber(text: '${stats.done}/${stats.total}', style: hopStyle),
          if (interactive && closeButton != null) ...[const SizedBox(width: 7), closeButton!],
        ]),
        if (interactive && todo.goal.trim().isNotEmpty) ...[
          const SizedBox(height: 2),
          Text(todo.goal.trim(), maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 10.8, color: p.fgMuted)),
        ],
        const SizedBox(height: 6),
        ClipRRect(
          borderRadius: BorderRadius.circular(999),
          child: Container(
            height: 3.0,
            color: p.fg.withValues(alpha: p.isDark ? 0.14 : 0.08),
            alignment: Alignment.centerLeft,
            child: AnimatedFractionallySizedBox(
              duration: const Duration(milliseconds: 220),
              curve: const Cubic(0.22, 1.0, 0.36, 1.0),
              widthFactor: pct,
              child: Container(color: p.fg.withValues(alpha: p.isDark ? 0.88 : 0.80)),
            ),
          ),
        ),
        const SizedBox(height: 6),
        Flexible(
          child: SingleChildScrollView(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                for (var i = 0; i < steps.length; i++)
                  _buildStepRow(
                    index: i,
                    entry: steps[i],
                    expanded: expandedIdx == i,
                    parallelReady: showParReady && readyIds.contains(steps[i].step.id),
                    p: p,
                  ),
              ],
            ),
          ),
        ),
      ],
    );
  }

  Widget _buildStepRow({
    required int index,
    required ({TodoPhase phase, TodoStep step}) entry,
    required bool expanded,
    required bool parallelReady,
    required ZiUiPalette p,
  }) {
    final item = entry.step;
    final isRun = item.status == TodoStatus.inProgress;
    final isDone = item.status == TodoStatus.completed;
    final starCol = ziTodoStarColor(item.status, p);
    final detail = item.detail.trim().isNotEmpty ? item.detail.trim() : entry.phase.summary.trim();
    final hasMeta = detail.isNotEmpty || (item.owner != null && item.owner!.isNotEmpty) || item.dependsOn.isNotEmpty || item.evidence.isNotEmpty;
    final monoInk = p.fg.withValues(alpha: p.isDark ? 0.86 : 0.80);
    final monoWash = p.fg.withValues(alpha: p.isDark ? 0.08 : 0.055);
    final Widget? parChip = (item.parallelGroup != null && item.parallelGroup!.isNotEmpty)
        ? _ziTodoMiniBadge('⚡ ${item.parallelGroup}', monoInk, monoWash, mono: true)
        : (parallelReady
            ? _ziTodoMiniBadge('可并行', p.fgMuted, monoWash)
            : null);

    Widget body(bool hovered) => Container(
          margin: const EdgeInsets.only(bottom: 2),
          padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 5),
          decoration: BoxDecoration(
            color: expanded
                ? p.fg.withValues(alpha: p.isDark ? 0.09 : 0.06)
                : (hovered ? p.surfaceSubtle : (isRun ? p.fg.withValues(alpha: p.isDark ? 0.055 : 0.038) : const Color(0x00000000))),
            borderRadius: BorderRadius.circular(8),
          ),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Padding(
                padding: const EdgeInsets.only(top: 3.0),
                child: SizedBox(
                  width: 9.0,
                  height: 9.0,
                  child: CustomPaint(painter: ZiConcaveStarPainter(color: starCol, filled: item.status != TodoStatus.pending, spinTurns: 0.0)),
                ),
              ),
              const SizedBox(width: 7),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      '${index + 1}. ${item.title}',
                      style: TextStyle(fontSize: 12.0, fontWeight: expanded || isRun ? FontWeight.w600 : FontWeight.w500, color: isDone ? p.fgMuted : p.fg),
                    ),
                    if (expanded && hasMeta) ...[
                      if (detail.isNotEmpty) ...[
                        const SizedBox(height: 3),
                        Text(detail, style: TextStyle(fontSize: 11.0, height: 1.4, color: p.fgMuted)),
                      ],
                      if ((item.owner != null && item.owner!.isNotEmpty) || item.dependsOn.isNotEmpty || item.evidence.isNotEmpty) ...[
                        const SizedBox(height: 4),
                        Wrap(spacing: 4, runSpacing: 3, children: [
                          if (item.owner != null && item.owner!.isNotEmpty) _ziTodoMiniBadge('@${item.owner}', monoInk, monoWash, mono: true),
                          for (final dep in item.dependsOn) _ziTodoMiniBadge('依赖: $dep', p.fgMuted, monoWash, mono: true),
                          for (final ev in item.evidence) _ziTodoMiniBadge('实证: $ev', monoInk, monoWash, mono: true),
                        ]),
                      ],
                    ],
                  ],
                ),
              ),
              if (parChip != null) ...[const SizedBox(width: 5), parChip],
            ],
          ),
        );

    void tap() => onTapStep?.call(index);
    if (rowWrapper != null) return rowWrapper!(tap, body);
    return GestureDetector(onTap: onTapStep != null ? tap : null, behavior: HitTestBehavior.opaque, child: body(false));
  }
}
