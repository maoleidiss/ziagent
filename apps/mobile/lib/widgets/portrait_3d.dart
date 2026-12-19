import 'dart:async';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart';

import '../theme/mobile_theme.dart';
import 'mobile_glass_motion.dart';

class _PortraitPose {
  const _PortraitPose({
    this.tiltX = 0,
    this.tiltY = 0,
    this.roll = 0,
    this.gazeX = 0,
    this.gazeY = 0,
    this.blinkL = 0,
    this.blinkR = 0,
    this.happy = 0,
    this.browL = 0,
    this.browR = 0,
    this.smile = 0.24,
    this.mouth = 0,
    this.confused = 0,
    this.bobY = 0,
    this.squash = 1,
    this.pulse = 0,
  });

  final double tiltX, tiltY, roll, gazeX, gazeY;
  final double blinkL, blinkR, happy, browL, browR;
  final double smile, mouth, confused, bobY, squash, pulse;
}

/// 1:1 复刻 Open Design 原型的 3D 个人智能动态肖像引擎：
/// - `assets/images/c2-cutout.png` 镂空立绘 + Impeller GLSL `shaders/zi_portrait.frag` 实时驱动深度视差、眨眼、挑眉、微笑与唇动；
/// - `avatarOrbColors` 玻璃球底色 + 内高光倒角环 + 头顶气泡情绪（`?` / `...` / `✦` / `!`）+ 重叠式玻璃状态药丸；
/// - 独立 `ValueNotifier` 驱动 `RepaintBoundary` 局部重绘，零主线程树重建开销。
class ZiPortrait3D extends StatefulWidget {
  const ZiPortrait3D({
    super.key,
    required this.palette,
    required this.state,
    required this.mood,
    this.statusLabel = 'ziagent',
    this.size = 70,
    this.nameScale = 1.0,
    this.auraIntensity = 1.0,
    this.interactive = true,
    this.showStatusPill = true,
    this.onTapMood,
  });

  final ZiMobilePalette palette;
  final String state;
  final String mood;
  final String statusLabel;
  final double size;
  final double nameScale;
  final double auraIntensity;
  final bool interactive;
  final bool showStatusPill;
  final VoidCallback? onTapMood;

  @override
  State<ZiPortrait3D> createState() => _ZiPortrait3DState();
}

class _ZiPortrait3DState extends State<ZiPortrait3D>
    with SingleTickerProviderStateMixin, ZiThrottledStageTickerMixin {
  static ui.FragmentProgram? _program;
  static ui.Image? _portraitImage;
  static Future<void>? _loadFuture;

  @override
  int get stageTickIntervalUs =>
      (widget.state == 'thinking' || widget.state == 'speaking' || _tapSquashTimer >= 0) ? 16000 : 33000;

  ui.FragmentShader? _shader;
  final math.Random _rng = math.Random();
  final ValueNotifier<_PortraitPose> _pose =
      ValueNotifier(const _PortraitPose());
  double _elapsedSec = 0;
  int _poseGen = 0;

  static const List<String?> _tapMoods = ['wink', 'happy', 'confused', 'surprise', null];
  int _tapIdx = 0;
  String? _overrideMood;
  double _tapSquashTimer = -1;

  double _blinkPhase = -1;
  double _nextBlinkSec = 2.4;
  bool _doubleBlink = false;
  double _saccadeX = 0;
  double _saccadeY = 0;
  double _nextSaccadeSec = 1.6;
  double _targetTiltX = 0;
  double _targetTiltY = 0;

  double _curTiltX = 0, _curTiltY = 0, _curRoll = 0;
  double _curGazeX = 0, _curGazeY = 0;
  double _curBlinkL = 0, _curBlinkR = 0;
  double _curHappy = 0, _curBrowL = 0, _curBrowR = 0;
  double _curSmile = 0.24, _curMouth = 0, _curConfused = 0;

  @override
  void initState() {
    super.initState();
    unawaited(_ensureResources());
    startStageTicker();
  }

  Future<void> _ensureResources() async {
    if (_program != null && _portraitImage != null) {
      _shader ??= _program?.fragmentShader();
      return;
    }
    _loadFuture ??= () async {
      try {
        _program ??= await ui.FragmentProgram.fromAsset('shaders/zi_portrait.frag');
        if (_portraitImage == null) {
          ByteData data;
          try {
            data = await rootBundle.load('assets/images/c2-cutout.png');
          } catch (_) {
            data = await rootBundle.load('assets/images/c2.webp');
          }
          final codec = await ui.instantiateImageCodec(data.buffer.asUint8List(), targetWidth: 360);
          final frame = await codec.getNextFrame();
          codec.dispose();
          _portraitImage = frame.image;
        }
      } catch (_) {
        // 无头测试或资源未就绪时优雅降级为静态头像渲染。
      }
    }();
    await _loadFuture;
    if (_program != null) {
      _shader ??= _program?.fragmentShader();
      if (mounted) setState(() {});
    } else {
      _loadFuture = null;
    }
  }

  void _cycleMood() {
    if (!widget.interactive) return;
    ZiHaptics.light();
    setState(() {
      // 手动点选常驻保持，不再设定时过期重置；循环末位 null = 回到跟随服务端状态。
      _overrideMood = _tapMoods[_tapIdx % _tapMoods.length];
      _tapIdx++;
      _tapSquashTimer = 0.0;
    });
    widget.onTapMood?.call();
  }

  @override
  void onStageFrame(double dt) {
    _elapsedSec += dt;

    final amp = widget.auraIntensity.clamp(0.25, 1.4);
    final breath = math.sin(_elapsedSec * 1.7);
    final sway = math.sin(_elapsedSec * 0.95);

    double autoBlink = 0;
    if (_blinkPhase < 0 && _elapsedSec >= _nextBlinkSec) {
      _blinkPhase = 0;
      _doubleBlink = _rng.nextDouble() < 0.25;
    }
    if (_blinkPhase >= 0) {
      _blinkPhase += dt * 7.2;
      if (_blinkPhase >= 1) {
        _blinkPhase = -1;
        _nextBlinkSec = _elapsedSec +
            (_doubleBlink ? 0.14 : (2.6 + _rng.nextDouble() * 2.1));
        _doubleBlink = false;
      } else {
        autoBlink = math.sin(_blinkPhase * math.pi);
      }
    }

    if (_elapsedSec >= _nextSaccadeSec) {
      _nextSaccadeSec = _elapsedSec + 1.8 + _rng.nextDouble() * 2.2;
      _saccadeX = (_rng.nextDouble() - 0.5) * 0.30;
      _saccadeY = (_rng.nextDouble() - 0.5) * 0.18;
    }

    var squash = 1.0;
    if (_tapSquashTimer >= 0) {
      _tapSquashTimer += dt * 3.8;
      if (_tapSquashTimer >= 1.0) {
        _tapSquashTimer = -1;
      } else {
        final t = _tapSquashTimer;
        squash = t < 0.28
            ? 1.0 - 0.12 * (t / 0.28)
            : (t < 0.65
                ? 0.88 + 0.19 * ((t - 0.28) / 0.37)
                : 1.07 - 0.07 * ((t - 0.65) / 0.35));
      }
    }

    final activeMood = _overrideMood ?? widget.mood;
    final isThinking = widget.state == 'thinking' ||
        widget.state == 'delegating' ||
        widget.state == 'reading_moment';
    final isSpeaking =
        widget.state == 'replying' || widget.state == 'speaking';

    var gTiltX = _targetTiltX + sway * 0.09 * amp;
    var gTiltY = _targetTiltY + breath * 0.06 * amp;
    var gRoll = 0.0;
    var gGazeX = _saccadeX * 0.5;
    var gGazeY = _saccadeY * 0.5;
    var gBlinkL = autoBlink, gBlinkR = autoBlink;
    var gHappy = 0.0, gBrowL = 0.0, gBrowR = 0.0;
    var gSmile = 0.24, gMouth = 0.0, gConfused = 0.0;

    if (isThinking) {
      gTiltX += 0.22 * amp;
      gTiltY -= 0.14 * amp;
      gRoll = 0.055 * amp;
      gGazeX = 0.45 + math.sin(_elapsedSec * 2.2) * 0.15;
      gGazeY = -0.35;
      gBrowL = -0.28;
      gBrowR = -0.18;
      gSmile = 0.06;
    } else if (isSpeaking) {
      gTiltX += math.sin(_elapsedSec * 3.8) * 0.09 * amp;
      gTiltY += math.sin(_elapsedSec * 5.2) * 0.08 * amp;
      gSmile = 0.46;
      gHappy = 0.26;
      gBrowL = 0.20 + math.sin(_elapsedSec * 4.0) * 0.1;
      gBrowR = gBrowL;
      final syll = math.max(
        0.0,
        math.sin(_elapsedSec * 17) * 0.6 + math.sin(_elapsedSec * 27) * 0.4,
      );
      gMouth = 0.12 + 0.65 * syll;
    } else if (activeMood == 'confused') {
      gTiltX -= 0.22 * amp;
      gTiltY -= 0.10 * amp;
      gRoll = 0.10 * amp;
      gGazeX = -0.42;
      gGazeY = -0.28;
      gBlinkL = math.max(autoBlink, 0.18);
      gBrowL = -0.50;
      gBrowR = 0.92;
      gSmile = -0.25;
      gConfused = 1.0;
    } else if (activeMood == 'wink') {
      gTiltX -= 0.26 * amp;
      gTiltY += 0.12 * amp;
      gRoll = -0.07 * amp;
      gBlinkR = 0.96;
      gBlinkL = math.min(0.25, autoBlink);
      gHappy = 0.72;
      gSmile = 0.85;
      gBrowL = 0.42;
      gBrowR = 0.25;
    } else if (activeMood == 'happy' || activeMood == 'caring') {
      gTiltY -= 0.12 * amp;
      gHappy = 0.85;
      gSmile = 0.92;
      gBrowL = 0.30;
      gBrowR = 0.30;
    } else if (activeMood == 'surprise') {
      gTiltY -= 0.18 * amp;
      gBrowL = 0.75;
      gBrowR = 0.75;
      gSmile = 0.50;
      gMouth = 0.28;
    }

    final kFast = 1 - math.exp(-dt * 14);
    final kSmooth = 1 - math.exp(-dt * 7.5);
    final kBlink = 1 - math.exp(-dt * 24);

    _curTiltX += (gTiltX - _curTiltX) * kSmooth;
    _curTiltY += (gTiltY - _curTiltY) * kSmooth;
    _curRoll += (gRoll - _curRoll) * kSmooth;
    _curGazeX += (gGazeX - _curGazeX) * kFast;
    _curGazeY += (gGazeY - _curGazeY) * kFast;
    _curBlinkL += (gBlinkL - _curBlinkL) * kBlink;
    _curBlinkR += (gBlinkR - _curBlinkR) * kBlink;
    _curHappy += (gHappy - _curHappy) * kSmooth;
    _curBrowL += (gBrowL - _curBrowL) * kSmooth;
    _curBrowR += (gBrowR - _curBrowR) * kSmooth;
    _curSmile += (gSmile - _curSmile) * kSmooth;
    _curMouth += (gMouth - _curMouth) * kFast;
    _curConfused += (gConfused - _curConfused) * kSmooth;

    _poseGen++;
    _pose.value = _PortraitPose(
      tiltX: _curTiltX,
      tiltY: _curTiltY,
      roll: _curRoll,
      gazeX: _curGazeX,
      gazeY: _curGazeY,
      blinkL: _curBlinkL,
      blinkR: _curBlinkR,
      happy: _curHappy,
      browL: _curBrowL,
      browR: _curBrowR,
      smile: _curSmile,
      mouth: _curMouth,
      confused: _curConfused,
      bobY: math.sin(_elapsedSec * 2.85) * 3.0,
      squash: squash,
      pulse: (_elapsedSec * 0.85) % 1.0,
    );
  }

  @override
  void dispose() {
    _shader?.dispose();
    _pose.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final s = widget.size;
    final ns = widget.nameScale.clamp(0.75, 1.35);
    final activeMood = _overrideMood ?? widget.mood;
    final isThinking = widget.state == 'thinking' ||
        widget.state == 'delegating' ||
        widget.state == 'reading_moment';
    final isSpeaking =
        widget.state == 'replying' || widget.state == 'speaking';

    final statusColor = isThinking || isSpeaking || activeMood == 'surprise'
        ? p.brand
        : (activeMood == 'confused'
            ? p.warnAmber
            : (activeMood == 'happy' || activeMood == 'wink' || activeMood == 'caring'
                ? const Color(0xFFF43F5E)
                : p.accentGreen));

    final showBubble = isThinking ||
        activeMood == 'confused' ||
        activeMood == 'happy' ||
        activeMood == 'wink' ||
        activeMood == 'caring' ||
        activeMood == 'surprise';

    final stageW = s + 44;
    final shader = _shader ??= _program?.fragmentShader();
    final dpr = MediaQuery.devicePixelRatioOf(context);
    final fallbackPx = (s * dpr).round().clamp(44, 384);
    final glassHighlight = IgnorePointer(
      child: DecoratedBox(
        decoration: BoxDecoration(
          shape: BoxShape.circle,
          gradient: LinearGradient(
            begin: Alignment.topCenter,
            end: Alignment.bottomCenter,
            stops: const [0.0, 0.16, 0.80, 1.0],
            colors: [
              const Color(0x66FFFFFF),
              const Color(0x00FFFFFF),
              const Color(0x00000000),
              p.fg.withValues(alpha: 0.08),
            ],
          ),
        ),
      ),
    );

    return Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        SizedBox(
          width: stageW,
          height: s + 8,
          child: Stack(
            clipBehavior: Clip.none,
            alignment: Alignment.center,
            children: [
              // 1. 中心玻璃球头像 + Impeller 着色器（光环移出每帧重建区）
              GestureDetector(
                onTap: widget.interactive ? _cycleMood : null,
                onPanUpdate: widget.interactive
                    ? (d) {
                        _targetTiltX =
                            (_targetTiltX + d.delta.dx * 0.015).clamp(-0.6, 0.6);
                        _targetTiltY =
                            (_targetTiltY + d.delta.dy * 0.015).clamp(-0.5, 0.5);
                      }
                    : null,
                onPanEnd: widget.interactive
                    ? (_) {
                        _targetTiltX = 0;
                        _targetTiltY = 0;
                      }
                    : null,
                child: SizedBox(
                  width: s,
                  height: s,
                  child: Stack(
                    alignment: Alignment.center,
                    children: [
                      // 背景呼吸光环（仅状态变更时平滑过渡）
                      AnimatedContainer(
                        duration: const Duration(milliseconds: 280),
                        width: s * (isThinking ? 1.12 : 1.04),
                        height: s * (isThinking ? 1.12 : 1.04),
                        decoration: BoxDecoration(
                          shape: BoxShape.circle,
                          
                        ),
                      ),
                      RepaintBoundary(
                        child: ValueListenableBuilder<_PortraitPose>(
                          valueListenable: _pose,
                          child: glassHighlight,
                          builder: (_, pose, highlightChild) {
                            final matrix = Matrix4.identity()
                              ..setEntry(3, 2, 0.0016)
                              ..rotateX(-pose.tiltY * 0.22)
                              ..rotateY(pose.tiltX * 0.26)
                              ..rotateZ(pose.roll);

                            return Transform.scale(
                              scale: pose.squash,
                              child: Container(
                                width: s,
                                height: s,
                                decoration: BoxDecoration(
                                  shape: BoxShape.circle,
                                  gradient: RadialGradient(
                                    center: const Alignment(-0.28, -0.44),
                                    radius: 1.08,
                                    colors: p.avatarOrbColors,
                                  ),
                                  border: Border.all(
                                      color: p.glassBorder, width: 0.75),
                                  
                                ),
                                child: ClipOval(
                                  child: Stack(
                                    fit: StackFit.expand,
                                    children: [
                                      Transform(
                                        alignment: Alignment.center,
                                        transform: matrix,
                                        child: Transform.translate(
                                          offset: const Offset(0, 2),
                                          child: Transform.scale(
                                            scale: 1.04,
                                            child: (shader != null &&
                                                    _portraitImage != null)
                                                ? CustomPaint(
                                                    painter:
                                                        _PortraitShaderPainter(
                                                      shader: shader,
                                                      image: _portraitImage!,
                                                      pose: pose,
                                                      poseGen: _poseGen,
                                                      rimColor: p.brand,
                                                      aura:
                                                          widget.auraIntensity,
                                                    ),
                                                  )
                                                : Image.asset(
                                                    'assets/images/c2-cutout.png',
                                                    fit: BoxFit.cover,
                                                    cacheWidth: fallbackPx,
                                                    filterQuality:
                                                        FilterQuality.high,
                                                    alignment: const Alignment(
                                                        0, -0.64),
                                                    errorBuilder: (_, _, _) =>
                                                        Image.asset(
                                                      'assets/images/c2.webp',
                                                      fit: BoxFit.cover,
                                                      cacheWidth: fallbackPx,
                                                      filterQuality:
                                                          FilterQuality.high,
                                                      errorBuilder: (_, _, _) =>
                                                          Center(
                                                        child: Text(
                                                          'Zi',
                                                          style: TextStyle(
                                                            fontSize: s * 0.34,
                                                            fontWeight:
                                                                FontWeight.w800,
                                                            color: p.brand,
                                                          ),
                                                        ),
                                                      ),
                                                    ),
                                                  ),
                                          ),
                                        ),
                                      ),
                                      // 玻璃球内高光环
                                      highlightChild!,
                                    ],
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
              ),
              // 2. 头顶气泡情绪图标（思考三点 / 疑惑? / 开心双星 / 惊讶!）
              if (showBubble)
                Positioned(
                  top: -2,
                  left: stageW * 0.5 + s * 0.34,
                  child: ValueListenableBuilder<_PortraitPose>(
                    valueListenable: _pose,
                    builder: (_, pose, _) {
                      final bubbleType = isThinking
                          ? 'thinking'
                          : (activeMood == 'confused'
                              ? 'confused'
                              : (activeMood == 'surprise'
                                  ? 'surprise'
                                  : 'happy'));
                      return Transform.translate(
                        offset: Offset(0, pose.bobY),
                        child: _MoodBubble(
                          type: bubbleType,
                          palette: p,
                          pulse: pose.pulse,
                        ),
                      );
                    },
                  ),
                ),
            ],
          ),
        ),
        // 3. 重叠式 Liquid Glass 状态药丸（marginTop: -6 * nameScale）
        if (widget.showStatusPill)
          Transform.translate(
            offset: Offset(0, -6 * ns),
            child: ConstrainedBox(
              constraints: BoxConstraints(maxWidth: (244 * ns).clamp(180.0, 320.0)),
              child: ZiLiquidGlass(
                palette: p,
                borderRadius: BorderRadius.circular(999),
                scope: GlassScope.panel,
                edgeColorOverride:
                    (isThinking || isSpeaking) ? p.brandRing : p.glassBorder,
                padding: EdgeInsets.fromLTRB(
                    11 * ns, 5.5 * ns, 11 * ns, 3.5 * ns),
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    SizedBox(
                      width: 8 * ns,
                      height: 8 * ns,
                      child: Stack(
                        alignment: Alignment.center,
                        children: [
                          if (isThinking || isSpeaking)
                            ValueListenableBuilder<_PortraitPose>(
                              valueListenable: _pose,
                              builder: (_, pose, _) => Transform.scale(
                                scale: 1.0 + pose.pulse * 1.15,
                                child: Container(
                                  width: 6.5 * ns,
                                  height: 6.5 * ns,
                                  decoration: BoxDecoration(
                                    shape: BoxShape.circle,
                                    color: p.brand.withValues(
                                        alpha: (1.0 - pose.pulse) * 0.5),
                                  ),
                                ),
                              ),
                            ),
                          Container(
                            width: 6.5 * ns,
                            height: 6.5 * ns,
                            decoration: BoxDecoration(
                              shape: BoxShape.circle,
                              color: statusColor,
                            ),
                          ),
                        ],
                      ),
                    ),
                    SizedBox(width: 5 * ns),
                    Flexible(
                      child: ZiTextCrossSwap(
                        text: widget.statusLabel,
                        style: TextStyle(
                          fontSize: 11.4 * ns,
                          fontWeight: FontWeight.w700,
                          color: p.fg,
                          letterSpacing: -0.15,
                        ),
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
      ],
    );
  }
}

class _MoodBubble extends StatelessWidget {
  const _MoodBubble({
    required this.type,
    required this.palette,
    required this.pulse,
  });

  final String type;
  final ZiMobilePalette palette;
  final double pulse;

  @override
  Widget build(BuildContext context) {
    if (type == 'happy') {
      return CustomPaint(
        size: const Size(22, 22),
        painter: _SparkPairPainter(color: palette.brand),
      );
    }

    return Stack(
      clipBehavior: Clip.none,
      children: [
        Positioned(
          left: -9,
          bottom: -8,
          child: Container(
            width: 3.5,
            height: 3.5,
            decoration: BoxDecoration(
              shape: BoxShape.circle,
              color: palette.surfaceElevated,
              border: Border.all(color: palette.glassBorder, width: 0.75),
            ),
          ),
        ),
        Positioned(
          left: -5,
          bottom: -4,
          child: Container(
            width: 5,
            height: 5,
            decoration: BoxDecoration(
              shape: BoxShape.circle,
              color: palette.surfaceElevated,
              border: Border.all(color: palette.glassBorder, width: 0.75),
            ),
          ),
        ),
        Container(
          decoration: BoxDecoration(
            color: palette.surfaceElevated.withValues(alpha: palette.isDark ? 0.90 : 0.94),
            borderRadius: const BorderRadius.only(
              topLeft: Radius.circular(11),
              topRight: Radius.circular(11),
              bottomRight: Radius.circular(11),
              bottomLeft: Radius.circular(4),
            ),
            border: Border.all(color: palette.glassBorder, width: 0.8),
            
          ),
          padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 4),
          child: switch (type) {
            'confused' => Text(
                '?',
                style: TextStyle(
                  fontSize: 11.5,
                  fontWeight: FontWeight.w800,
                  height: 1,
                  color: palette.warnAmber,
                ),
              ),
            'surprise' => Text(
                '!',
                style: TextStyle(
                  fontSize: 11.5,
                  fontWeight: FontWeight.w900,
                  height: 1,
                  color: palette.brand,
                ),
              ),
            _ => Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  for (var i = 0; i < 3; i++) ...[
                    if (i > 0) const SizedBox(width: 2.5),
                    Builder(builder: (_) {
                      final w = 0.5 +
                          0.5 * math.sin(pulse * math.pi * 2 - i * 0.9);
                      return Transform.translate(
                        offset: Offset(0, -1.6 * w),
                        child: Container(
                          width: 3.6,
                          height: 3.6,
                          decoration: BoxDecoration(
                            shape: BoxShape.circle,
                            color: palette.brand
                                .withValues(alpha: 0.35 + 0.65 * w),
                          ),
                        ),
                      );
                    }),
                  ],
                ],
              ),
          },
        ),
      ],
    );
  }
}

class _SparkPairPainter extends CustomPainter {
  const _SparkPairPainter({required this.color});
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final p1 = ziFourPointStarPath(const Offset(9.5, 9.5), 7.2, 0.22);
    final p2 = ziFourPointStarPath(const Offset(17.5, 16.5), 3.6, 0.22);
    canvas.drawPath(p1, Paint()..color = color);
    canvas.drawPath(p2, Paint()..color = color.withValues(alpha: 0.72));
  }

  @override
  bool shouldRepaint(covariant _SparkPairPainter old) => old.color != color;
}

class _PortraitShaderPainter extends CustomPainter {
  const _PortraitShaderPainter({
    required this.shader,
    required this.image,
    required this.pose,
    required this.poseGen,
    required this.rimColor,
    required this.aura,
  });

  final ui.FragmentShader shader;
  final ui.Image image;
  final _PortraitPose pose;
  final int poseGen;
  final Color rimColor;
  final double aura;

  @override
  void paint(Canvas canvas, Size size) {
    shader.setFloat(0, size.width);
    shader.setFloat(1, size.height);
    shader.setFloat(2, pose.tiltX);
    shader.setFloat(3, pose.tiltY);
    shader.setFloat(4, pose.gazeX);
    shader.setFloat(5, pose.gazeY);
    shader.setFloat(6, pose.blinkL);
    shader.setFloat(7, pose.blinkR);
    shader.setFloat(8, pose.happy);
    shader.setFloat(9, pose.browL);
    shader.setFloat(10, pose.browR);
    shader.setFloat(11, pose.mouth);
    shader.setFloat(12, pose.smile);
    shader.setFloat(13, pose.confused);
    shader.setFloat(14, rimColor.r);
    shader.setFloat(15, rimColor.g);
    shader.setFloat(16, rimColor.b);
    shader.setFloat(17, aura);
    shader.setImageSampler(0, image);
    canvas.drawRect(
      Offset.zero & size,
      Paint()
        ..shader = shader
        ..filterQuality = FilterQuality.high,
    );
  }

  @override
  bool shouldRepaint(covariant _PortraitShaderPainter old) =>
      old.poseGen != poseGen ||
      old.shader != shader ||
      old.image != image ||
      old.rimColor != rimColor ||
      old.aura != aura;
}
