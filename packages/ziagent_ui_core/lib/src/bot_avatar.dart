import 'dart:math' as math;

import 'package:flutter/widgets.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';

import 'motion_widgets.dart';

/// ZiAgent 纯 Skia/Impeller 矢量拟人化 Bot 头像：
/// - 10 种有机几何轮廓 + 8 组液态渐变色 + 5 种神态眼睛；
/// - 统筹右下角附带星标角标；忙碌时显示柔和脉冲外圈，静止时 0 FPS。
class ZiBotAvatar extends StatefulWidget {
  const ZiBotAvatar({
    super.key,
    required this.spec,
    this.size = 32,
    this.isCoordinator = false,
    this.busy = false,
    this.haloColor,
  });

  final BotAvatarSpec spec;
  final double size;
  final bool isCoordinator;
  final bool busy;
  final Color? haloColor;

  static const Map<String, (Color, Color)> _gradients = {
    'amber': (Color(0xFFFFC145), Color(0xFFD97E07)),
    'coral': (Color(0xFFFF7F6B), Color(0xFFDB3E30)),
    'sky': (Color(0xFF4CA8FF), Color(0xFF1B6CE5)),
    'mint': (Color(0xFF3BD3AD), Color(0xFF0B9E7B)),
    'indigo': (Color(0xFF9382FF), Color(0xFF5D46DC)),
    'rose': (Color(0xFFFF68A6), Color(0xFFD42874)),
    'slate': (Color(0xFF707D94), Color(0xFF3B4557)),
  };

  static const Map<String, (String en, String zh)> _shapeLabels = {
    'pill': ('Pill', '胶囊'),
    'drop': ('Drop', '水滴'),
    'pebble': ('Pebble', '鹅卵石'),
    'flower': ('Flower', '四瓣花'),
    'cloud': ('Cloud', '云朵'),
    'cat': ('Cat', '猫耳'),
    'hex': ('Hex', '圆六边'),
    'bean': ('Bean', '豆豆'),
    'tri': ('Tri', '软三角'),
  };

  static const Map<String, (String en, String zh)> _eyeLabels = {
    'dot': ('Dots', '圆点'),
    'oval': ('Oval', '椭圆'),
    'pixel': ('Pixel', '像素'),
    'sleepy': ('Calm', '微眯'),
  };

  static (Color top, Color bottom) gradientFor(String colorKey) =>
      _gradients[colorKey] ?? (const Color(0xFFFF8E4A), const Color(0xFFE05216));

  static String shapeLabel(String shapeKey, {bool en = false}) {
    final p = _shapeLabels[shapeKey];
    return p == null ? (en ? 'Blob' : '圆团') : (en ? p.$1 : p.$2);
  }

  static String eyesLabel(String eyeKey, {bool en = false}) {
    final p = _eyeLabels[eyeKey];
    return p == null ? (en ? 'Marks' : '灵动') : (en ? p.$1 : p.$2);
  }

  @override
  State<ZiBotAvatar> createState() => _ZiBotAvatarState();
}

class _ZiBotAvatarState extends State<ZiBotAvatar> {
  late final ZiSteppedAnimation _pulse;

  @override
  void initState() {
    super.initState();
    _pulse = ZiSteppedAnimation(periodMs: 1600);
    if (widget.busy) _pulse.start();
  }

  @override
  void didUpdateWidget(covariant ZiBotAvatar oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.busy && !_pulse.isAnimating) {
      _pulse.start();
    } else if (!widget.busy && _pulse.isAnimating) {
      _pulse.stop(reset: true);
    }
  }

  @override
  void dispose() {
    _pulse.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.size;
    final (topC, botC) = ZiBotAvatar.gradientFor(widget.spec.color);
    return SizedBox(
      width: s,
      height: s,
      child: Stack(
        clipBehavior: Clip.none,
        children: [
          if (widget.busy)
            Positioned.fill(
              child: AnimatedBuilder(
                animation: _pulse,
                builder: (_, _) {
                  final t = _pulse.value;
                  final scale = 1.0 + t * 0.24;
                  final alpha = (1.0 - t) * 0.42;
                  return Transform.scale(
                    scale: scale,
                    child: DecoratedBox(
                      decoration: BoxDecoration(
                        shape: BoxShape.circle,
                        border: Border.all(
                          color: topC.withValues(alpha: alpha),
                          width: math.max(1.2, s * 0.06),
                        ),
                      ),
                    ),
                  );
                },
              ),
            ),
          Positioned.fill(
            child: CustomPaint(
              painter: _BotAvatarPainter(
                spec: widget.spec,
                topColor: topC,
                bottomColor: botC,
                haloColor: widget.haloColor,
              ),
            ),
          ),
          if (widget.isCoordinator)
            Positioned(
              right: -s * 0.08,
              bottom: -s * 0.06,
              child: Container(
                width: math.max(11.0, s * 0.36),
                height: math.max(11.0, s * 0.36),
                decoration: BoxDecoration(
                  shape: BoxShape.circle,
                  color: botC,
                  border: Border.all(
                    color: widget.haloColor ?? const Color(0xFFFFFFFF),
                    width: math.max(1.1, s * 0.045),
                  ),
                ),
                child: const CustomPaint(
                  painter: _MiniStarPainter(Color(0xFFFFFFFF)),
                ),
              ),
            ),
        ],
      ),
    );
  }
}

/// 跨端共享群聊组合头像（叠放群内前 3–4 个 Bot 头像）。
class ZiGroupAvatarBase extends StatelessWidget {
  const ZiGroupAvatarBase({
    super.key,
    required this.avatars,
    required this.haloColor,
    this.size = 34,
    this.busy = false,
  });

  final List<BotAvatarSpec> avatars;
  final Color haloColor;
  final double size;
  final bool busy;

  @override
  Widget build(BuildContext context) {
    final list = avatars.isEmpty
        ? const [
            BotAvatarSpec(shape: 'blob', color: 'orange', eyes: 'marks'),
            BotAvatarSpec(shape: 'drop', color: 'sky', eyes: 'marks'),
          ]
        : avatars.take(4).toList();
    if (list.length == 1) {
      return ZiBotAvatar(
        spec: list.first,
        size: size,
        busy: busy,
        haloColor: haloColor,
      );
    }
    final (scale, coords) = switch (list.length) {
      2 => (0.64, const [(0.0, 0.0, null, null), (null, null, 0.0, 0.0)]),
      3 => (
          0.56,
          [
            (0.0, 0.0, null, null),
            (null, size * 0.04, 0.0, null),
            ((size - size * 0.56) * 0.5, null, null, 0.0),
          ]
        ),
      _ => (
          0.52,
          const [
            (0.0, 0.0, null, null),
            (null, 0.0, 0.0, null),
            (0.0, null, null, 0.0),
            (null, null, 0.0, 0.0),
          ]
        ),
    };
    final mini = size * scale;
    return SizedBox(
      width: size,
      height: size,
      child: Stack(
        clipBehavior: Clip.none,
        children: [
          for (var i = 0; i < list.length; i++)
            Positioned(
              left: coords[i].$1,
              top: coords[i].$2,
              right: coords[i].$3,
              bottom: coords[i].$4,
              child: ZiBotAvatar(
                spec: list[i],
                size: mini,
                busy: busy && i == list.length - 1,
                haloColor: haloColor,
              ),
            ),
        ],
      ),
    );
  }
}

class _BotAvatarPainter extends CustomPainter {
  const _BotAvatarPainter({
    required this.spec,
    required this.topColor,
    required this.bottomColor,
    this.haloColor,
  });

  final BotAvatarSpec spec;
  final Color topColor;
  final Color bottomColor;
  final Color? haloColor;

  @override
  void paint(Canvas canvas, Size size) {
    final s = size.width;
    final path = _shapePath(spec.shape, s);

    if (haloColor != null) {
      canvas.drawPath(
        path,
        Paint()
          ..color = haloColor!
          ..style = PaintingStyle.stroke
          ..strokeWidth = math.max(1.8, s * 0.11)
          ..strokeJoin = StrokeJoin.round,
      );
    }

    final rect = Offset.zero & size;
    final fillPaint = Paint()
      ..shader = LinearGradient(
        begin: Alignment.topLeft,
        end: Alignment.bottomRight,
        colors: [topColor, bottomColor],
      ).createShader(rect);
    canvas.drawPath(path, fillPaint);

    canvas.save();
    canvas.clipPath(path);
    canvas.drawOval(
      Rect.fromLTWH(s * 0.18, s * 0.06, s * 0.64, s * 0.28),
      Paint()..color = const Color(0x28FFFFFF),
    );
    canvas.restore();

    _paintEyes(canvas, s, spec.eyes);
  }

  Path _shapePath(String shape, double s) {
    final p = s * 0.06;
    final w = s - p * 2;
    final r = Rect.fromLTWH(p, p, w, w);
    final cx = s * 0.5;
    final cy = s * 0.5;

    switch (shape) {
      case 'pill':
        return Path()
          ..addRRect(RRect.fromRectAndRadius(
            Rect.fromLTWH(p + w * 0.05, p + w * 0.08, w * 0.90, w * 0.84),
            Radius.circular(w * 0.42),
          ));
      case 'drop':
        return Path()
          ..moveTo(cx, p)
          ..cubicTo(p + w * 0.96, p + w * 0.30, p + w, p + w * 0.82, cx, p + w)
          ..cubicTo(p, p + w * 0.82, p + w * 0.04, p + w * 0.30, cx, p)
          ..close();
      case 'pebble':
        return Path()
          ..addRRect(RRect.fromRectAndRadius(
            Rect.fromLTWH(p, p + w * 0.08, w, w * 0.84),
            Radius.circular(w * 0.42),
          ));
      case 'flower':
        final out = Path();
        final pr = w * 0.28;
        final d = w * 0.20;
        for (final (dx, dy) in [(-d, 0.0), (d, 0.0), (0.0, -d), (0.0, d)]) {
          out.addOval(Rect.fromCircle(center: Offset(cx + dx, cy + dy), radius: pr));
        }
        out.addOval(Rect.fromCircle(center: Offset(cx, cy), radius: w * 0.30));
        return out;
      case 'cloud':
        final out = Path();
        out.addRRect(RRect.fromRectAndRadius(
          Rect.fromLTWH(p + w * 0.04, p + w * 0.26, w * 0.92, w * 0.64),
          Radius.circular(w * 0.30),
        ));
        out.addOval(Rect.fromCircle(
            center: Offset(cx - w * 0.16, cy - w * 0.12), radius: w * 0.25));
        out.addOval(Rect.fromCircle(
            center: Offset(cx + w * 0.14, cy - w * 0.16), radius: w * 0.29));
        return out;
      case 'cat':
        return Path()
          ..moveTo(p + w * 0.12, p + w * 0.36)
          ..lineTo(p + w * 0.18, p + w * 0.05)
          ..quadraticBezierTo(
              p + w * 0.24, p + w * 0.02, p + w * 0.38, p + w * 0.18)
          ..lineTo(p + w * 0.62, p + w * 0.18)
          ..quadraticBezierTo(
              p + w * 0.76, p + w * 0.02, p + w * 0.82, p + w * 0.05)
          ..lineTo(p + w * 0.88, p + w * 0.36)
          ..cubicTo(
              p + w * 0.98, p + w * 0.66, p + w * 0.86, p + w * 0.96, cx, p + w * 0.96)
          ..cubicTo(
              p + w * 0.14, p + w * 0.96, p + w * 0.02, p + w * 0.66, p + w * 0.12, p + w * 0.36)
          ..close();
      case 'hex':
        final out = Path();
        final rad = w * 0.48;
        for (var i = 0; i < 6; i++) {
          final a = math.pi / 6 + i * math.pi / 3;
          final pt = Offset(cx + rad * math.cos(a), cy + rad * math.sin(a));
          if (i == 0) {
            out.moveTo(pt.dx, pt.dy);
          } else {
            out.lineTo(pt.dx, pt.dy);
          }
        }
        out.close();
        return out;
      case 'bean':
        return Path()
          ..addRRect(RRect.fromRectAndCorners(
            r,
            topLeft: Radius.circular(w * 0.46),
            topRight: Radius.circular(w * 0.34),
            bottomLeft: Radius.circular(w * 0.36),
            bottomRight: Radius.circular(w * 0.48),
          ));
      case 'tri':
        return Path()
          ..moveTo(cx, p + w * 0.04)
          ..cubicTo(p + w * 0.84, p + w * 0.18, p + w * 0.98, p + w * 0.82,
              p + w * 0.78, p + w * 0.94)
          ..quadraticBezierTo(cx, p + w * 0.98, p + w * 0.22, p + w * 0.94)
          ..cubicTo(p + w * 0.02, p + w * 0.82, p + w * 0.16, p + w * 0.18, cx,
              p + w * 0.04)
          ..close();
      default:
        return Path()..addRRect(RRect.fromRectAndRadius(r, Radius.circular(w * 0.38)));
    }
  }

  void _paintEyes(Canvas canvas, double s, String eyes) {
    final paint = Paint()
      ..color = const Color(0xFAFFFFFF)
      ..style = PaintingStyle.fill;
    final stroke = Paint()
      ..color = const Color(0xFAFFFFFF)
      ..style = PaintingStyle.stroke
      ..strokeWidth = math.max(1.4, s * 0.068)
      ..strokeCap = StrokeCap.round;

    final lx = s * 0.39;
    final rx = s * 0.61;
    final y = s * 0.47;

    switch (eyes) {
      case 'dot':
        final r = math.max(1.2, s * 0.065);
        canvas.drawCircle(Offset(lx, y), r, paint);
        canvas.drawCircle(Offset(rx, y), r, paint);
      case 'oval':
        final ew = math.max(1.8, s * 0.085);
        final eh = math.max(3.0, s * 0.17);
        canvas.drawRRect(
          RRect.fromRectAndRadius(
            Rect.fromCenter(center: Offset(lx, y), width: ew, height: eh),
            Radius.circular(ew * 0.5),
          ),
          paint,
        );
        canvas.drawRRect(
          RRect.fromRectAndRadius(
            Rect.fromCenter(center: Offset(rx, y), width: ew, height: eh),
            Radius.circular(ew * 0.5),
          ),
          paint,
        );
      case 'pixel':
        final pw = math.max(1.8, s * 0.09);
        final ph = math.max(2.6, s * 0.14);
        canvas.drawRect(
            Rect.fromCenter(center: Offset(lx, y), width: pw, height: ph), paint);
        canvas.drawRect(
            Rect.fromCenter(center: Offset(rx, y), width: pw, height: ph), paint);
      case 'sleepy':
        final hw = s * 0.065;
        canvas.drawArc(
          Rect.fromCenter(
              center: Offset(lx, y + s * 0.02), width: hw * 2, height: hw * 1.3),
          0.15,
          math.pi - 0.3,
          false,
          stroke,
        );
        canvas.drawArc(
          Rect.fromCenter(
              center: Offset(rx, y + s * 0.02), width: hw * 2, height: hw * 1.3),
          0.15,
          math.pi - 0.3,
          false,
          stroke,
        );
      default:
        final ew = math.max(1.6, s * 0.072);
        final eh = math.max(3.2, s * 0.185);
        for (final (cx, angle) in [(lx, -0.14), (rx, 0.14)]) {
          canvas.save();
          canvas.translate(cx, y);
          canvas.rotate(angle);
          canvas.drawRRect(
            RRect.fromRectAndRadius(
              Rect.fromCenter(center: Offset.zero, width: ew, height: eh),
              Radius.circular(ew * 0.5),
            ),
            paint,
          );
          canvas.restore();
        }
    }
  }

  @override
  bool shouldRepaint(covariant _BotAvatarPainter old) =>
      old.spec.shape != spec.shape ||
      old.spec.color != spec.color ||
      old.spec.eyes != spec.eyes ||
      old.topColor != topColor ||
      old.bottomColor != bottomColor ||
      old.haloColor != haloColor;
}

class _MiniStarPainter extends CustomPainter {
  const _MiniStarPainter(this.color);

  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final cx = size.width * 0.5;
    final cy = size.height * 0.5;
    final outer = size.width * 0.32;
    final inner = outer * 0.45;
    final path = Path();
    for (var i = 0; i < 10; i++) {
      final a = -math.pi / 2 + i * math.pi / 5;
      final r = i.isEven ? outer : inner;
      final pt = Offset(cx + r * math.cos(a), cy + r * math.sin(a));
      if (i == 0) {
        path.moveTo(pt.dx, pt.dy);
      } else {
        path.lineTo(pt.dx, pt.dy);
      }
    }
    path.close();
    canvas.drawPath(path, Paint()..color = color);
  }

  @override
  bool shouldRepaint(covariant _MiniStarPainter old) => old.color != color;
}
