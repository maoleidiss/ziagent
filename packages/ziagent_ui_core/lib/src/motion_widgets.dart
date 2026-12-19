import 'dart:async';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/widgets.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart' show ziFormatDuration;

const int _kHopTrackLength = 30;
const Curve _kHopOdometerCurve = Cubic(0.22, 1.0, 0.36, 1.0);
final _kScaledTokenRe = RegExp(r'^(-?\d+(?:,\d{3})*(?:\.\d+)?)\s*([KkMmBbGg]?)$');
final _kDurHopRe = RegExp(r'^(?:(\d+)h)?(?:(\d+)m)?(\d+(?:\.\d+)?)s$');
final _kColonHopRe = RegExp(r'^(\d+):(\d{2})$');
final _kNumMatchHopRe = RegExp(r'-?\d+(?:,\d{3})*(?:\.\d+)?\s*[KkMmBbGg]?');

/// 跨端共享低功耗步进时钟（~12.5 FPS，所有运行中旋转/脉冲指示器共用单个 80ms Timer，
/// 窗口隐藏或最小化时通过 `ZiSteppedClock.setActive(false)` 零帧休眠，彻底消除 60 FPS 软件光栅空转）。
class ZiSteppedClock {
  ZiSteppedClock._();

  static const int defaultStepMs = 80;
  static bool _active = true;
  static Timer? _timer;
  static final Set<void Function(int stepMs)> _subscribers = <void Function(int)>{};

  static bool get isActive => _active;

  static void setActive(bool active) {
    if (_active == active) return;
    _active = active;
    _syncTimer();
  }

  static void subscribe(void Function(int stepMs) listener) {
    _subscribers.add(listener);
    _syncTimer();
  }

  static void unsubscribe(void Function(int stepMs) listener) {
    _subscribers.remove(listener);
    _syncTimer();
  }

  static void _syncTimer() {
    if (!_active || _subscribers.isEmpty) {
      _timer?.cancel();
      _timer = null;
      return;
    }
    _timer ??= Timer.periodic(const Duration(milliseconds: defaultStepMs), (_) {
      if (!_active || _subscribers.isEmpty) {
        _timer?.cancel();
        _timer = null;
        return;
      }
      final snapshot = List<void Function(int)>.of(_subscribers);
      for (final fn in snapshot) {
        try {
          fn(defaultStepMs);
        } catch (_) {}
      }
    });
  }
}

/// 绑定 `ZiSteppedClock` 的 0..1 周期步进 `Animation<double>`（可直接替代 `AnimationController.repeat()`）。
class ZiSteppedAnimation extends Animation<double>
    with
        AnimationEagerListenerMixin,
        AnimationLocalListenersMixin,
        AnimationLocalStatusListenersMixin {
  ZiSteppedAnimation({this.periodMs = 1400});

  final int periodMs;
  double _value = 0.0;
  bool _running = false;
  bool _disposed = false;

  @override
  bool get isAnimating => _running;

  @override
  double get value => _value;

  @override
  AnimationStatus get status =>
      _running ? AnimationStatus.forward : AnimationStatus.dismissed;

  void _onTick(int stepMs) {
    if (_disposed || !_running) return;
    _value = (_value + stepMs / periodMs) % 1.0;
    notifyListeners();
  }

  void start() {
    if (_disposed || _running) return;
    _running = true;
    ZiSteppedClock.subscribe(_onTick);
  }

  void stop({bool reset = false}) {
    if (_running) {
      _running = false;
      ZiSteppedClock.unsubscribe(_onTick);
    }
    if (reset && _value != 0.0) {
      _value = 0.0;
      if (!_disposed) notifyListeners();
    }
  }

  @override
  void dispose() {
    if (_disposed) return;
    _disposed = true;
    if (_running) {
      _running = false;
      ZiSteppedClock.unsubscribe(_onTick);
    }
    clearListeners();
    clearStatusListeners();
    super.dispose();
  }
}

/// 共享四角凹星路径（用于星轨节点、思考粒子与闪烁星芒）。
Path ziFourPointStarPath(Offset c, double r, double controlFactor) {
  final d = r * controlFactor;
  return Path()
    ..moveTo(c.dx, c.dy - r)
    ..quadraticBezierTo(c.dx + d, c.dy - d, c.dx + r, c.dy)
    ..quadraticBezierTo(c.dx + d, c.dy + d, c.dx, c.dy + r)
    ..quadraticBezierTo(c.dx - d, c.dy + d, c.dx - r, c.dy)
    ..quadraticBezierTo(c.dx - d, c.dy - d, c.dx, c.dy - r)
    ..close();
}

/// 精致「正在思考」Skia 轨道星芒指示器（渐变彗星弧 + 脉冲外晕 + 呼吸四角星）。
class ZiThinkingOrb extends StatelessWidget {
  const ZiThinkingOrb({
    super.key,
    required this.animation,
    required this.color,
    this.size = 16.5,
  });

  final Animation<double> animation;
  final Color color;
  final double size;

  @override
  Widget build(BuildContext context) => SizedBox.square(
        dimension: size,
        child: RepaintBoundary(
          child: AnimatedBuilder(
            animation: animation,
            builder: (_, _) =>
                CustomPaint(painter: _ThinkingOrbPainter(t: animation.value, color: color)),
          ),
        ),
      );
}

class _ThinkingOrbPainter extends CustomPainter {
  const _ThinkingOrbPainter({required this.t, required this.color});
  final double t;
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final c = Offset(size.width * 0.5, size.height * 0.5);
    final r = math.min(size.width, size.height) * 0.5;
    final theta = t * math.pi * 2;
    final pulse = 0.5 + 0.5 * math.sin(theta);
    canvas.drawCircle(
      c,
      r * (0.76 + 0.18 * pulse),
      Paint()..color = color.withValues(alpha: 0.08 + 0.08 * pulse),
    );

    canvas.save();
    canvas.translate(c.dx, c.dy);
    canvas.rotate(theta);
    final arcR = r * 0.78;
    const sweep = math.pi * 1.25;
    final rect = Rect.fromCircle(center: Offset.zero, radius: arcR);
    canvas.drawArc(
      rect,
      0.0,
      sweep,
      false,
      Paint()
        ..style = PaintingStyle.stroke
        ..strokeWidth = (r * 0.21).clamp(1.25, 2.0)
        ..strokeCap = StrokeCap.round
        ..shader = SweepGradient(
          startAngle: 0.0,
          endAngle: sweep,
          colors: [color.withValues(alpha: 0.0), color.withValues(alpha: 0.36), color],
          stops: const [0.0, 0.55, 1.0],
        ).createShader(rect),
    );
    final head = Offset(math.cos(sweep) * arcR, math.sin(sweep) * arcR);
    canvas.drawCircle(head, r * 0.19, Paint()..color = color.withValues(alpha: 0.28));
    canvas.drawCircle(head, r * 0.11, Paint()..color = color);
    canvas.restore();

    canvas.save();
    canvas.translate(c.dx, c.dy);
    canvas.rotate(math.sin(theta) * 0.12);
    canvas.drawPath(
      ziFourPointStarPath(Offset.zero, r * (0.42 + 0.09 * pulse), 0.16),
      Paint()..color = color.withValues(alpha: 0.84 + 0.16 * pulse),
    );
    canvas.restore();
  }

  @override
  bool shouldRepaint(covariant _ThinkingOrbPainter old) =>
      (old.t - t).abs() > 1e-4 || old.color != color;
}

/// 3 点波浪律动指示器（零文本重排）。
class ZiThinkingDots extends StatelessWidget {
  const ZiThinkingDots({super.key, required this.animation, required this.color});
  final Animation<double> animation;
  final Color color;

  @override
  Widget build(BuildContext context) => SizedBox(
        width: 15,
        height: 10,
        child: AnimatedBuilder(
          animation: animation,
          builder: (_, _) =>
              CustomPaint(painter: _ThinkingDotsPainter(t: animation.value, color: color)),
        ),
      );
}

class _ThinkingDotsPainter extends CustomPainter {
  const _ThinkingDotsPainter({required this.t, required this.color});
  final double t;
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final cy = size.height * 0.64;
    for (var i = 0; i < 3; i++) {
      final wave = 0.5 + 0.5 * math.sin((t * math.pi * 2) - i * 0.85);
      canvas.drawCircle(
        Offset(2.5 + i * 4.6, cy - wave * 2.1),
        1.05 + 0.35 * wave,
        Paint()..color = color.withValues(alpha: 0.34 + 0.64 * wave),
      );
    }
  }

  @override
  bool shouldRepaint(covariant _ThinkingDotsPainter old) =>
      (old.t - t).abs() > 1e-4 || old.color != color;
}

/// 极简放射状旋转脉冲指示器（8 辐条单色依次明暗轮转，仅运行态驱动、空闲 0 FPS）。
class ZiRadialSpinner extends StatelessWidget {
  const ZiRadialSpinner({
    super.key,
    required this.animation,
    required this.color,
    this.size = 14.0,
    this.spokes = 8,
  });

  final Animation<double> animation;
  final Color color;
  final double size;
  final int spokes;

  @override
  Widget build(BuildContext context) => SizedBox.square(
        dimension: size,
        child: RepaintBoundary(
          child: AnimatedBuilder(
            animation: animation,
            builder: (_, _) => CustomPaint(
              painter: _RadialSpinnerPainter(
                t: animation.value,
                color: color,
                spokes: spokes,
              ),
            ),
          ),
        ),
      );
}

class _RadialSpinnerPainter extends CustomPainter {
  const _RadialSpinnerPainter({
    required this.t,
    required this.color,
    required this.spokes,
  });
  final double t;
  final Color color;
  final int spokes;

  @override
  void paint(Canvas canvas, Size size) {
    final c = Offset(size.width * 0.5, size.height * 0.5);
    final r = math.min(size.width, size.height) * 0.5;
    final innerR = r * 0.44;
    final outerR = r * 0.90;
    final strokeW = (size.shortestSide * 0.105).clamp(1.25, 1.85);
    final head = t * spokes;
    final paint = Paint()
      ..style = PaintingStyle.stroke
      ..strokeWidth = strokeW
      ..strokeCap = StrokeCap.round;

    for (var i = 0; i < spokes; i++) {
      final angle = (i / spokes) * math.pi * 2 - math.pi * 0.5;
      var dist = (head - i) % spokes;
      if (dist < 0) dist += spokes;
      final decay = (1.0 - (dist / (spokes * 0.78))).clamp(0.0, 1.0);
      final pulse = decay * decay;
      paint.color = color.withValues(alpha: 0.16 + 0.76 * pulse);
      final cosA = math.cos(angle);
      final sinA = math.sin(angle);
      canvas.drawLine(
        Offset(c.dx + cosA * innerR, c.dy + sinA * innerR),
        Offset(c.dx + cosA * outerR, c.dy + sinA * outerR),
        paint,
      );
    }
  }

  @override
  bool shouldRepaint(covariant _RadialSpinnerPainter old) =>
      (old.t - t).abs() > 1e-4 ||
      old.color != color ||
      old.spokes != spokes;
}

/// 1:1 复刻 OpenCode `animated-number` 的 30 格竖向滚动数字组件：
/// - 每位采用 `0-9` × 3 共 30 格轨道，静息停靠中段 `digit + 10`，纯文本态零遮罩、0 FPS；
/// - 方向取整循环步进 `600ms`（`Cubic(0.22, 1.0, 0.36, 1.0)`）+ 滚轮期上下 18% 渐隐遮罩；
/// - 进位/退位时预挂载前导 `0` 配合 `560ms` 宽度平滑伸缩，未变化位保持绝对静止且收口零像素跳变。
class ZiHopNumber extends StatefulWidget {
  const ZiHopNumber({
    super.key,
    required this.text,
    this.style,
    this.prefix = '',
    this.suffix = '',
    this.duration = const Duration(milliseconds: 600),
    this.widthDuration = const Duration(milliseconds: 560),
    this.fastDuration = const Duration(milliseconds: 90),
    this.hopOffset = 4.0,
  });

  final String text, prefix, suffix;
  final TextStyle? style;
  final Duration duration;
  final Duration widthDuration;
  final Duration fastDuration;
  final double hopOffset;

  @override
  State<ZiHopNumber> createState() => _ZiHopNumberState();
}

typedef _ParsedHopSeg = ({String raw, bool isDigits, bool isIntLead});

int _spinHopDigit(int from, int to, int direction) {
  if (from == to) return 0;
  if (direction > 0) return (to - from + 10) % 10;
  return -((from - to + 10) % 10);
}

class _DigitRollerSlot {
  _DigitRollerSlot(this.digit)
      : step = digit + 10,
        startStep = (digit + 10).toDouble();

  int digit;
  int step;
  double startStep;
  bool rolling = false;
  bool disposed = false;
  AnimationController? ctrl;

  double get visualStep {
    if (!rolling || ctrl == null) return step.toDouble();
    final t = _kHopOdometerCurve.transform(ctrl!.value);
    return startStep + (step - startStep) * t;
  }

  void updateDigit({
    required int nextDigit,
    required int direction,
    required bool canAnimate,
    required TickerProvider vsync,
    required Duration duration,
    required VoidCallback onTick,
    required VoidCallback onSettled,
  }) {
    if (disposed) return;
    final delta = _spinHopDigit(digit, nextDigit, direction);
    if (delta == 0) return;
    final target = step + delta;
    if (!canAnimate || target < 0 || target >= _kHopTrackLength) {
      rolling = false;
      digit = nextDigit;
      step = nextDigit + 10;
      startStep = step.toDouble();
      ctrl?.stop();
      _scheduleDisposeIdleCtrl();
      return;
    }

    startStep = visualStep;
    digit = nextDigit;
    step = target;
    rolling = true;

    var c = ctrl;
    if (c == null) {
      c = AnimationController(vsync: vsync, duration: duration)
        ..addListener(onTick)
        ..addStatusListener((st) {
          if (st == AnimationStatus.completed && !disposed) {
            rolling = false;
            step = digit + 10;
            startStep = step.toDouble();
            onSettled();
            _scheduleDisposeIdleCtrl();
          }
        });
      ctrl = c;
    } else if (c.duration != duration) {
      c.duration = duration;
    }
    c.forward(from: 0.0);
  }

  void settleImmediately(int nextDigit) {
    rolling = false;
    digit = nextDigit;
    step = nextDigit + 10;
    startStep = step.toDouble();
    ctrl?.stop();
    _scheduleDisposeIdleCtrl();
  }

  void _scheduleDisposeIdleCtrl() {
    if (ctrl == null) return;
    scheduleMicrotask(() {
      if (disposed || rolling) return;
      ctrl?.dispose();
      ctrl = null;
    });
  }

  void dispose() {
    disposed = true;
    ctrl?.dispose();
    ctrl = null;
  }
}

class _HopSegState {
  _HopSegState.literal(this.literalText)
      : isDigits = false,
        isIntLead = false,
        rawText = literalText,
        targetDigits = 0,
        startWidthFactor = 0.0,
        slots = const [];

  _HopSegState.digits(String raw, {required this.isIntLead, bool zeroInit = false})
      : isDigits = true,
        literalText = '',
        rawText = raw,
        targetDigits = raw.length,
        startWidthFactor = raw.length.toDouble(),
        slots = _buildInitialSlots(raw, isIntLead: isIntLead, zeroInit: zeroInit);

  static List<_DigitRollerSlot> _buildInitialSlots(
    String raw, {
    required bool isIntLead,
    required bool zeroInit,
  }) {
    if (isIntLead) {
      final places = raw.length + 1;
      return [
        for (var place = 0; place < places; place++)
          _DigitRollerSlot(
            (!zeroInit && place < raw.length)
                ? (raw.codeUnitAt(raw.length - 1 - place) - 48).clamp(0, 9)
                : 0,
          ),
      ];
    }
    return [
      for (var i = 0; i < raw.length; i++)
        _DigitRollerSlot(
          zeroInit ? 0 : (raw.codeUnitAt(i) - 48).clamp(0, 9),
        ),
    ];
  }

  final bool isDigits;
  final bool isIntLead;
  final String literalText;
  String rawText;
  int targetDigits;
  double startWidthFactor;
  bool resizing = false;
  bool disposed = false;
  AnimationController? widthCtrl;
  List<_DigitRollerSlot> slots;

  bool get isAnimating => resizing || slots.any((s) => s.rolling);

  double get visualDigitCount {
    if (!resizing || widthCtrl == null) return targetDigits.toDouble();
    final t = _kHopOdometerCurve.transform(widthCtrl!.value);
    return startWidthFactor + (targetDigits - startWidthFactor) * t;
  }

  void updateDigits({
    required String nextRaw,
    required int direction,
    required bool canAnimate,
    required TickerProvider vsync,
    required Duration rollDuration,
    required Duration widthDuration,
    required VoidCallback onTick,
    required VoidCallback onSettled,
  }) {
    if (!isDigits || disposed) return;
    rawText = nextRaw;
    final nextCount = nextRaw.length;

    if (!canAnimate) {
      resizing = false;
      targetDigits = nextCount;
      startWidthFactor = nextCount.toDouble();
      widthCtrl?.stop();
      _scheduleDisposeIdleWidthCtrl();
      final needed = isIntLead ? nextCount + 1 : nextCount;
      while (slots.length > needed) {
        slots.removeLast().dispose();
      }
      while (slots.length < needed) {
        slots.add(_DigitRollerSlot(0));
      }
      for (var i = 0; i < needed; i++) {
        final d = isIntLead
            ? (i < nextCount ? (nextRaw.codeUnitAt(nextCount - 1 - i) - 48).clamp(0, 9) : 0)
            : (nextRaw.codeUnitAt(i) - 48).clamp(0, 9);
        slots[i].settleImmediately(d);
      }
      return;
    }

    if (nextCount != targetDigits) {
      startWidthFactor = visualDigitCount;
      targetDigits = nextCount;
      resizing = true;
      var wc = widthCtrl;
      if (wc == null) {
        wc = AnimationController(vsync: vsync, duration: widthDuration)
          ..addListener(onTick)
          ..addStatusListener((st) {
            if (st == AnimationStatus.completed && !disposed) {
              resizing = false;
              startWidthFactor = targetDigits.toDouble();
              final keep = isIntLead ? targetDigits + 1 : targetDigits;
              while (slots.length > keep) {
                slots.removeLast().dispose();
              }
              onSettled();
              _scheduleDisposeIdleWidthCtrl();
            }
          });
        widthCtrl = wc;
      } else if (wc.duration != widthDuration) {
        wc.duration = widthDuration;
      }
      wc.forward(from: 0.0);
    }

    final needed = isIntLead ? math.max(slots.length, nextCount + 1) : math.max(slots.length, nextCount);
    while (slots.length < needed) {
      slots.add(_DigitRollerSlot(0));
    }
    for (var i = 0; i < slots.length; i++) {
      final d = isIntLead
          ? (i < nextCount ? (nextRaw.codeUnitAt(nextCount - 1 - i) - 48).clamp(0, 9) : 0)
          : (i < nextCount ? (nextRaw.codeUnitAt(i) - 48).clamp(0, 9) : 0);
      slots[i].updateDigit(
        nextDigit: d,
        direction: direction,
        canAnimate: canAnimate,
        vsync: vsync,
        duration: rollDuration,
        onTick: onTick,
        onSettled: onSettled,
      );
    }
  }

  void _scheduleDisposeIdleWidthCtrl() {
    if (widthCtrl == null) return;
    scheduleMicrotask(() {
      if (disposed || resizing) return;
      widthCtrl?.dispose();
      widthCtrl = null;
    });
  }

  void dispose() {
    disposed = true;
    widthCtrl?.dispose();
    widthCtrl = null;
    for (final s in slots) {
      s.dispose();
    }
  }
}

class _ZiHopNumberState extends State<ZiHopNumber> with TickerProviderStateMixin {
  late String _curText;
  late List<_HopSegState> _segs;
  bool _disableAnimations = false;
  String? _morphFromText;
  double? _morphStartWidthPx;
  double? _lastInnerWidthPx;
  AnimationController? _morphCtrl;

  String? _cachedStyleSig;
  double _cachedDigitW = 0.0;
  double _cachedCellH = 0.0;

  @override
  void initState() {
    super.initState();
    _curText = widget.text;
    _segs = _buildSegs(_tokenize(_curText));
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _disableAnimations = MediaQuery.maybeDisableAnimationsOf(context) ?? false;
  }

  @override
  void didUpdateWidget(covariant ZiHopNumber oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.text == _curText) return;
    final prevText = _curText;
    _curText = widget.text;

    final canAnimate = !_disableAnimations && widget.duration > Duration.zero;
    final dir = _compareDirection(prevText, _curText);
    final nextParsed = _tokenize(_curText);

    if (_sameSkeleton(_segs, nextParsed)) {
      for (var i = 0; i < _segs.length; i++) {
        if (_segs[i].isDigits) {
          _segs[i].updateDigits(
            nextRaw: nextParsed[i].raw,
            direction: dir,
            canAnimate: canAnimate,
            vsync: this,
            rollDuration: widget.duration,
            widthDuration: widget.widthDuration,
            onTick: _onAnimTick,
            onSettled: _onChildSettled,
          );
        }
      }
      return;
    }

    // 结构骨架变化（如 '--' -> '42.3'、'999' -> '1.0K'、'999' -> '1,000'）：平滑补间外框宽度并让新数字滚入
    for (final g in _segs) {
      g.dispose();
    }
    if (!canAnimate) {
      _morphFromText = null;
      _morphStartWidthPx = null;
      _morphCtrl?.stop();
      _disposeIdleMorphCtrl();
      _segs = _buildSegs(nextParsed);
      return;
    }

    _morphFromText = prevText;
    _morphStartWidthPx = _lastInnerWidthPx;
    _segs = _buildSegs(nextParsed, zeroInitDigits: true);
    for (var i = 0; i < _segs.length; i++) {
      if (_segs[i].isDigits) {
        _segs[i].updateDigits(
          nextRaw: nextParsed[i].raw,
          direction: dir,
          canAnimate: true,
          vsync: this,
          rollDuration: widget.duration,
          widthDuration: widget.widthDuration,
          onTick: _onAnimTick,
          onSettled: _onChildSettled,
        );
      }
    }

    var mc = _morphCtrl;
    if (mc == null) {
      mc = AnimationController(vsync: this, duration: widget.widthDuration)
        ..addListener(_onAnimTick)
        ..addStatusListener((st) {
          if (st == AnimationStatus.completed && mounted) {
            setState(() {
              _morphFromText = null;
              _morphStartWidthPx = null;
            });
            _disposeIdleMorphCtrl();
          }
        });
      _morphCtrl = mc;
    } else if (mc.duration != widget.widthDuration) {
      mc.duration = widget.widthDuration;
    }
    mc.forward(from: 0.0);
  }

  void _disposeIdleMorphCtrl() {
    if (_morphCtrl == null) return;
    scheduleMicrotask(() {
      if (!mounted || (_morphCtrl?.isAnimating ?? false)) return;
      _morphCtrl?.dispose();
      _morphCtrl = null;
    });
  }

  void _onAnimTick() {
    if (mounted) setState(() {});
  }

  void _onChildSettled() {
    if (mounted) setState(() {});
  }

  @override
  void dispose() {
    for (final g in _segs) {
      g.dispose();
    }
    _morphCtrl?.dispose();
    _morphCtrl = null;
    super.dispose();
  }

  static List<_ParsedHopSeg> _tokenize(String s) {
    if (s.isEmpty) return const [];
    final out = <_ParsedHopSeg>[];
    var i = 0;
    while (i < s.length) {
      final ch = s.codeUnitAt(i);
      final isDig = ch >= 48 && ch <= 57;
      final start = i;
      i++;
      while (i < s.length) {
        final c = s.codeUnitAt(i);
        if ((c >= 48 && c <= 57) != isDig) break;
        i++;
      }
      final raw = s.substring(start, i);
      var isIntLead = isDig;
      if (isDig && start > 0) {
        final prev = s.codeUnitAt(start - 1);
        if (prev == 46 || prev == 44 || prev == 58) {
          isIntLead = false;
        }
      }
      out.add((raw: raw, isDigits: isDig, isIntLead: isIntLead));
    }
    return out;
  }

  static List<_HopSegState> _buildSegs(
    List<_ParsedHopSeg> parsed, {
    bool zeroInitDigits = false,
  }) =>
      [
        for (final p in parsed)
          p.isDigits
              ? _HopSegState.digits(p.raw, isIntLead: p.isIntLead, zeroInit: zeroInitDigits)
              : _HopSegState.literal(p.raw),
      ];

  static bool _sameSkeleton(List<_HopSegState> cur, List<_ParsedHopSeg> next) {
    if (cur.length != next.length) return false;
    for (var i = 0; i < cur.length; i++) {
      if (cur[i].isDigits != next[i].isDigits) return false;
      if (cur[i].isDigits && cur[i].isIntLead != next[i].isIntLead) return false;
      if (!cur[i].isDigits && cur[i].literalText != next[i].raw) return false;
    }
    return true;
  }

  static double? _parseScaledToken(String raw) {
    final m = _kScaledTokenRe.firstMatch(raw.trim());
    if (m == null) return null;
    final numVal = double.tryParse(m.group(1)!.replaceAll(',', ''));
    if (numVal == null) return null;
    final mult = switch (m.group(2)!.toUpperCase()) {
      'K' => 1e3,
      'M' => 1e6,
      'B' || 'G' => 1e9,
      _ => 1.0,
    };
    return numVal * mult;
  }

  static int _compareDirection(String prev, String cur) {
    final pd = _kDurHopRe.firstMatch(prev.trim());
    final cd = _kDurHopRe.firstMatch(cur.trim());
    if (pd != null && cd != null) {
      double toSecs(RegExpMatch m) =>
          (int.tryParse(m.group(1) ?? '0') ?? 0) * 3600.0 +
          (int.tryParse(m.group(2) ?? '0') ?? 0) * 60.0 +
          (double.tryParse(m.group(3) ?? '0') ?? 0.0);
      final pv = toSecs(pd);
      final cv = toSecs(cd);
      if ((cv - pv).abs() > 1e-9) return cv < pv ? -1 : 1;
    }
    final pm = _kColonHopRe.firstMatch(prev.trim());
    final cm = _kColonHopRe.firstMatch(cur.trim());
    if (pm != null && cm != null) {
      final pv = int.parse(pm.group(1)!) * 60 + int.parse(pm.group(2)!);
      final cv = int.parse(cm.group(1)!) * 60 + int.parse(cm.group(2)!);
      return cv < pv ? -1 : 1;
    }
    final pMatches = _kNumMatchHopRe.allMatches(prev).toList();
    final cMatches = _kNumMatchHopRe.allMatches(cur).toList();
    if (pMatches.length == cMatches.length && pMatches.isNotEmpty) {
      for (var i = 0; i < pMatches.length; i++) {
        final pv = _parseScaledToken(pMatches[i].group(0)!);
        final cv = _parseScaledToken(cMatches[i].group(0)!);
        if (pv != null && cv != null && (cv - pv).abs() > 1e-9) {
          return cv < pv ? -1 : 1;
        }
      }
    } else if (pMatches.isNotEmpty && cMatches.isNotEmpty) {
      final pv = _parseScaledToken(pMatches.first.group(0)!);
      final cv = _parseScaledToken(cMatches.first.group(0)!);
      if (pv != null && cv != null && (cv - pv).abs() > 1e-9) {
        return cv < pv ? -1 : 1;
      }
    }
    return 1;
  }

  ({double digitW, double cellH}) _resolveMetrics(
    TextStyle effStyle,
    StrutStyle strut,
    TextScaler scaler,
  ) {
    final sig =
        '${effStyle.fontFamily}|${effStyle.fontFamilyFallback?.join(',')}|${effStyle.fontSize}|${effStyle.height}|${effStyle.fontWeight?.value}|${effStyle.letterSpacing}|${scaler.scale(10)}';
    if (sig == _cachedStyleSig && _cachedCellH > 0) {
      return (digitW: _cachedDigitW, cellH: _cachedCellH);
    }
    final tpQuad = TextPainter(
      text: TextSpan(text: '0000', style: effStyle),
      strutStyle: strut,
      textDirection: TextDirection.ltr,
      textScaler: scaler,
    )..layout();
    var maxW = tpQuad.width / 4.0;
    final cellH = tpQuad.height;
    tpQuad.dispose();
    for (var d = 0; d < 10; d++) {
      final tp = TextPainter(
        text: TextSpan(text: '$d', style: effStyle),
        strutStyle: strut,
        textDirection: TextDirection.ltr,
        textScaler: scaler,
      )..layout();
      if (tp.width > maxW) maxW = tp.width;
      tp.dispose();
    }
    _cachedStyleSig = sig;
    _cachedDigitW = maxW;
    _cachedCellH = cellH;
    return (digitW: maxW, cellH: cellH);
  }

  double _measureTextWidth(
    String txt,
    TextStyle effStyle,
    StrutStyle strut,
    TextScaler scaler,
  ) {
    if (txt.isEmpty) return 0.0;
    final tp = TextPainter(
      text: TextSpan(text: txt, style: effStyle),
      strutStyle: strut,
      textDirection: TextDirection.ltr,
      textScaler: scaler,
    )..layout();
    final w = tp.width;
    tp.dispose();
    return w;
  }

  bool get _isAnyAnimating =>
      (_morphCtrl?.isAnimating ?? false) || _segs.any((s) => s.isAnimating);

  Widget _buildDigitWindow(
    _DigitRollerSlot slot,
    double digitW,
    double cellH,
    TextStyle effStyle,
    StrutStyle strut,
  ) {
    if (!slot.rolling) {
      return SizedBox(
        width: digitW,
        height: cellH,
        child: Center(
          child: Text(
            '${slot.digit}',
            style: effStyle,
            strutStyle: strut,
            softWrap: false,
            maxLines: 1,
          ),
        ),
      );
    }
    final v = slot.visualStep.clamp(0.0, (_kHopTrackLength - 1).toDouble());
    final lo = v.floor();
    final frac = v - lo;
    final loDigit = lo % 10;
    final hiDigit = (lo + 1) % 10;
    final baseCol = effStyle.color;
    final loStyle = baseCol == null ? effStyle : effStyle.copyWith(color: baseCol.withValues(alpha: (baseCol.a * (1.0 - frac * 0.85)).clamp(0.0, 1.0)));
    final hiStyle = baseCol == null ? effStyle : effStyle.copyWith(color: baseCol.withValues(alpha: (baseCol.a * (0.15 + frac * 0.85)).clamp(0.0, 1.0)));
    final strip = Stack(
      clipBehavior: Clip.none,
      children: [
        Positioned(
          left: 0,
          right: 0,
          top: -frac * cellH,
          height: cellH,
          child: Center(
            child: Text(
              '$loDigit',
              style: loStyle,
              strutStyle: strut,
              softWrap: false,
              maxLines: 1,
            ),
          ),
        ),
        if (frac > 0.0001)
          Positioned(
            left: 0,
            right: 0,
            top: (1.0 - frac) * cellH,
            height: cellH,
            child: Center(
              child: Text(
                '$hiDigit',
                style: hiStyle,
                strutStyle: strut,
                softWrap: false,
                maxLines: 1,
              ),
            ),
          ),
      ],
    );
    return RepaintBoundary(
      child: SizedBox(
        width: digitW,
        height: cellH,
        child: ClipRect(clipBehavior: Clip.hardEdge, child: strip),
      ),
    );
  }

  Widget _buildSegWidget(
    _HopSegState seg,
    double digitW,
    double cellH,
    TextStyle effStyle,
    StrutStyle strut,
  ) {
    if (!seg.isDigits) {
      return Text(
        seg.literalText,
        style: effStyle,
        strutStyle: strut,
        softWrap: false,
        maxLines: 1,
      );
    }
    final boxW = seg.visualDigitCount * digitW;
    if (seg.isIntLead) {
      return SizedBox(
        width: boxW,
        height: cellH,
        child: ClipRect(
          clipBehavior: Clip.hardEdge,
          child: OverflowBox(
            alignment: Alignment.centerRight,
            minWidth: 0,
            maxWidth: double.infinity,
            minHeight: cellH,
            maxHeight: cellH,
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                for (var place = seg.slots.length - 1; place >= 0; place--)
                  _buildDigitWindow(seg.slots[place], digitW, cellH, effStyle, strut),
              ],
            ),
          ),
        ),
      );
    }
    return SizedBox(
      width: boxW,
      height: cellH,
      child: ClipRect(
        clipBehavior: Clip.hardEdge,
        child: OverflowBox(
          alignment: Alignment.centerLeft,
          minWidth: 0,
          maxWidth: double.infinity,
          minHeight: cellH,
          maxHeight: cellH,
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              for (var i = 0; i < seg.slots.length; i++)
                _buildDigitWindow(seg.slots[i], digitW, cellH, effStyle, strut),
            ],
          ),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final effStyle = DefaultTextStyle.of(context)
        .style
        .merge(widget.style)
        .copyWith(fontFeatures: const [FontFeature.tabularFigures()]);
    final strut = StrutStyle(
      fontFamily: effStyle.fontFamily,
      fontFamilyFallback: effStyle.fontFamilyFallback,
      fontSize: effStyle.fontSize ?? 13.0,
      height: effStyle.height ?? 1.25,
      forceStrutHeight: true,
    );
    final scaler = MediaQuery.maybeTextScalerOf(context) ?? TextScaler.noScaling;

    if (!_isAnyAnimating) {
      return Text(
        '${widget.prefix}$_curText${widget.suffix}',
        style: effStyle,
        strutStyle: strut,
      );
    }

    final metrics = _resolveMetrics(effStyle, strut, scaler);
    final digitW = metrics.digitW;
    final cellH = metrics.cellH;

    var innerTargetW = 0.0;
    for (final s in _segs) {
      innerTargetW += s.isDigits
          ? s.visualDigitCount * digitW
          : _measureTextWidth(s.literalText, effStyle, strut, scaler);
    }

    Widget innerWidget = Row(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.center,
      children: [
        for (final seg in _segs)
          _buildSegWidget(seg, digitW, cellH, effStyle, strut),
      ],
    );

    var currentInnerW = innerTargetW;
    final morphing = _morphCtrl != null && _morphCtrl!.isAnimating && _morphFromText != null;
    if (morphing) {
      final rawMorph = _morphCtrl!.value;
      final eased = _kHopOdometerCurve.transform(rawMorph);
      final startW = _morphStartWidthPx ??
          _measureTextWidth(_morphFromText!, effStyle, strut, scaler);
      currentInnerW = ui.lerpDouble(startW, innerTargetW, eased)!;
      final oldOpacity = (1.0 - rawMorph / 0.30).clamp(0.0, 1.0);
      final newOpacity = _segs.any((s) => s.isDigits)
          ? 1.0
          : ((rawMorph - 0.12) / 0.36).clamp(0.0, 1.0);
      innerWidget = SizedBox(
        width: currentInnerW,
        height: cellH,
        child: ClipRect(
          clipBehavior: Clip.hardEdge,
          child: Stack(
            clipBehavior: Clip.hardEdge,
            alignment: Alignment.centerRight,
            children: [
              if (oldOpacity > 0.01)
                Opacity(
                  opacity: oldOpacity,
                  child: Text(
                    _morphFromText!,
                    style: effStyle,
                    strutStyle: strut,
                    softWrap: false,
                    maxLines: 1,
                  ),
                ),
              Opacity(
                opacity: newOpacity,
                child: OverflowBox(
                  alignment: Alignment.centerRight,
                  minWidth: 0,
                  maxWidth: double.infinity,
                  minHeight: cellH,
                  maxHeight: cellH,
                  child: innerWidget,
                ),
              ),
            ],
          ),
        ),
      );
    }
    _lastInnerWidthPx = currentInnerW;

    return Semantics(
      label: '${widget.prefix}$_curText${widget.suffix}',
      excludeSemantics: true,
      child: Row(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.center,
        children: [
          if (widget.prefix.isNotEmpty)
            Text(widget.prefix, style: effStyle, strutStyle: strut),
          innerWidget,
          if (widget.suffix.isNotEmpty)
            Text(widget.suffix, style: effStyle, strutStyle: strut),
        ],
      ),
    );
  }
}

/// 跨端共享 1Hz 对齐实时耗时计时器（顶部实时时间线与底部遥测栏共同复用）。
class ZiLiveElapsedTimer extends StatefulWidget {
  const ZiLiveElapsedTimer({
    super.key,
    required this.running,
    required this.style,
    this.elapsedMs,
    this.runStartedMs,
    this.prefix = '',
    this.suffix = '',
    this.tenthsBelowMinute = false,
  });

  final bool running;
  final int? elapsedMs;
  final int? runStartedMs;
  final TextStyle style;
  final String prefix;
  final String suffix;
  final bool tenthsBelowMinute;

  @override
  State<ZiLiveElapsedTimer> createState() => _ZiLiveElapsedTimerState();
}

class _ZiLiveElapsedTimerState extends State<ZiLiveElapsedTimer> {
  Timer? _timer;
  int _liveStartMs = 0, _timerElapsedMs = 0;
  String _shown = '0s';

  int _currentLiveMs() {
    final wallMs = (_liveStartMs > 0 && widget.runStartedMs != null && widget.runStartedMs! > 0)
        ? DateTime.now().millisecondsSinceEpoch - _liveStartMs
        : 0;
    return math.max(widget.elapsedMs ?? 0, math.max(_timerElapsedMs, wallMs));
  }

  String _formatElapsed(int liveMs) =>
      ziFormatDuration(liveMs, tenthsBelowMinute: widget.tenthsBelowMinute);

  void _scheduleNext(int liveMs) {
    _timer?.cancel();
    _timer = null;
    if (!mounted || !widget.running) return;
    final waitMs = (1000 - (liveMs % 1000)).clamp(50, 1000);
    _timer = Timer(Duration(milliseconds: waitMs), () {
      if (!mounted || !widget.running) return;
      _timerElapsedMs += waitMs;
      final nowMs = _currentLiveMs();
      final next = _formatElapsed(nowMs);
      if (next != _shown) setState(() => _shown = next);
      _scheduleNext(nowMs);
    });
  }

  void _sync({bool runningChanged = false}) {
    if (widget.running) {
      if (runningChanged || _liveStartMs == 0) {
        _timerElapsedMs = widget.elapsedMs ?? 0;
        _liveStartMs = (widget.runStartedMs != null && widget.runStartedMs! > 0)
            ? widget.runStartedMs!
            : 0;
      } else if (widget.runStartedMs != null && widget.runStartedMs! > 0) {
        _liveStartMs = widget.runStartedMs!;
      }
      final liveMs = _currentLiveMs();
      _shown = _formatElapsed(liveMs);
      _scheduleNext(liveMs);
    } else {
      _timer?.cancel();
      _timer = null;
      _shown = _formatElapsed(widget.elapsedMs ?? 0);
      if (runningChanged) {
        _liveStartMs = 0;
        _timerElapsedMs = 0;
      }
    }
  }

  @override
  void initState() {
    super.initState();
    _sync(runningChanged: true);
  }

  @override
  void didUpdateWidget(covariant ZiLiveElapsedTimer oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.running != oldWidget.running) {
      _sync(runningChanged: true);
    } else if (widget.running &&
        (widget.runStartedMs != oldWidget.runStartedMs ||
            widget.elapsedMs != oldWidget.elapsedMs)) {
      _sync();
    } else if (!widget.running && widget.elapsedMs != oldWidget.elapsedMs) {
      _shown = _formatElapsed(widget.elapsedMs ?? 0);
    }
  }

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => RepaintBoundary(
        child: ZiHopNumber(
          prefix: widget.prefix,
          text: _shown,
          suffix: widget.suffix,
          style: widget.style.copyWith(fontFeatures: const [FontFeature.tabularFigures()]),
        ),
      );
}

