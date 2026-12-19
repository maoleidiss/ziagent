import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/scheduler.dart';
import 'package:flutter/widgets.dart';

import 'motion_widgets.dart';
import 'ui_palette.dart';

class _EffortMote {
  _EffortMote({
    required this.x,
    required this.y,
    required this.vx,
    required this.vy,
    required this.size,
    required this.alpha,
    required this.phase,
    required this.star,
    required this.ambient,
    required this.color,
    this.maxLife = 1,
  });

  double x, y, vx, vy, size, alpha, phase, maxLife;
  double life = 0;
  bool star, ambient;
  Color color;
}

class _EffortAnimState extends ChangeNotifier {
  final List<_EffortMote> motes = [];
  final List<_EffortMote> bursts = [];
  double flowPhase = 0.0;
  double thumbSpinRad = 0.0;

  void notify() => notifyListeners();
}

/// 跨端共享 6 档思考深度星芒粒子滑块（Low / Medium / High / XHigh / Max / Ultra）：
/// 统一 Canvas 粒子引擎、辐射迸发、双层弹性文字切换、流动高光轨道与 compact 0% CPU 停帧。
class ZiEffortSparkleSlider extends StatefulWidget {
  const ZiEffortSparkleSlider({
    super.key,
    required this.palette,
    required this.value,
    required this.onChanged,
    this.iceTheme = false,
    this.compact = false,
    this.onStepHaptic,
    this.tier4GradColors,
    this.tier5GradColors,
    this.tierGradients,
    this.glowColorForTier,
    this.labelColorForTier,
    this.maxTextGradient,
    this.ultraTextGradient,
    this.subtitle,
    this.onHeaderTap,
    this.trackHeight,
    this.starThumb = true,
    this.defaultLabel,
    this.headerTrailing,
  });

  static const List<String> canonicalLevels = [
    'low',
    'medium',
    'high',
    'xhigh',
    'max',
    'ultra',
  ];

  final ZiUiPalette palette;
  final String? value;
  final ValueChanged<String?> onChanged;
  final bool iceTheme;
  final bool compact;
  final ValueChanged<int>? onStepHaptic;
  final List<Color>? tier4GradColors;
  final List<Color>? tier5GradColors;
  final List<List<Color>>? tierGradients;
  final Color Function(int tier)? glowColorForTier;
  final Color Function(int tier)? labelColorForTier;
  final List<Color>? maxTextGradient;
  final List<Color>? ultraTextGradient;
  final Widget? subtitle;
  final VoidCallback? onHeaderTap;
  final double? trackHeight;
  final bool starThumb;
  final String? defaultLabel;
  final Widget? headerTrailing;

  static String normalizeLevel(String? raw) {
    final v = (raw ?? '').trim().toLowerCase();
    return switch (v) {
      'super-high' || 'super_high' || 'very-high' => 'xhigh',
      '关闭推理' || 'off' => 'none',
      _ => v,
    };
  }

  static int tierFor(String? level) => switch (normalizeLevel(level)) {
        'low' || 'minimal' || 'none' || '' || 'default' => 0,
        'medium' => 1,
        'high' => 2,
        'xhigh' => 3,
        'max' => 4,
        'ultra' => 5,
        _ => 1,
      };

  static String effortLabel(String? level, {String language = 'zh-CN'}) =>
      switch (normalizeLevel(level)) {
        '' || 'default' => 'Default',
        'none' => 'Off',
        'minimal' => 'Minimal',
        'low' => 'Low',
        'medium' => 'Medium',
        'high' => 'High',
        'xhigh' => 'XHigh',
        'max' => 'Max',
        'ultra' => 'Ultra',
        _ => level ?? '',
      };

  @override
  State<ZiEffortSparkleSlider> createState() => _ZiEffortSparkleSliderState();
}

class _ZiEffortSparkleSliderState extends State<ZiEffortSparkleSlider>
    with TickerProviderStateMixin {
  final math.Random _rng = math.Random();
  final _EffortAnimState _anim = _EffortAnimState();
  Ticker? _ticker;
  Timer? _pendingTimer;
  Duration _lastTick = Duration.zero;

  late final AnimationController _pulseCtrl;
  late final AnimationController _labelBounceCtrl;
  String? _outgoingLabel;
  int _bounceDir = 1;
  bool _dragging = false;
  String? _pendingLevel;
  String _displayedLabel = '';
  Size _cardSize = const Size(268, 100);
  Rect _sliderRect = const Rect.fromLTWH(0, 42, 268, 46);

  List<String> get _levels => ZiEffortSparkleSlider.canonicalLevels;
  String? get _effectiveValue => _pendingLevel ?? widget.value;

  int get _activeIdx {
    final v = ZiEffortSparkleSlider.normalizeLevel(_effectiveValue);
    if (v.isEmpty || v == 'default' || v == 'none') return -1;
    return _levels.indexOf(v);
  }

  int get _currentTier =>
      _activeIdx < 0 ? 0 : ZiEffortSparkleSlider.tierFor(_levels[_activeIdx]);

  double get _currentRatio =>
      _activeIdx < 0 ? 0.0 : _activeIdx / (_levels.length - 1);

  String _titleFor(int idx) {
    if (idx < 0) {
      final norm = ZiEffortSparkleSlider.normalizeLevel(_effectiveValue);
      if ((norm.isEmpty || norm == 'default') && widget.defaultLabel != null) {
        return widget.defaultLabel!;
      }
      return ZiEffortSparkleSlider.effortLabel(_effectiveValue);
    }
    return ZiEffortSparkleSlider.effortLabel(_levels[idx]);
  }

  @override
  void initState() {
    super.initState();
    _pulseCtrl = AnimationController(
      vsync: this,
      duration: const Duration(milliseconds: 1800),
    );
    _labelBounceCtrl = AnimationController(
      vsync: this,
      duration: const Duration(milliseconds: 265),
      value: 1.0,
    );
    _displayedLabel = _titleFor(_activeIdx);
    _syncAnimations();
  }

  @override
  void didUpdateWidget(covariant ZiEffortSparkleSlider oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (_pendingLevel != null &&
        ZiEffortSparkleSlider.normalizeLevel(widget.value) == _pendingLevel) {
      _pendingLevel = null;
      _pendingTimer?.cancel();
    }
    final nextTitle = _titleFor(_activeIdx);
    if (nextTitle != _displayedLabel) {
      final oldIdx =
          _levels.indexOf(ZiEffortSparkleSlider.normalizeLevel(oldWidget.value));
      _bounceDir = _activeIdx >= oldIdx ? 1 : -1;
      _outgoingLabel = _displayedLabel;
      _displayedLabel = nextTitle;
      _labelBounceCtrl.forward(from: 0.0);
      final tier = _currentTier;
      if (!widget.compact && tier >= 2 && (_bounceDir > 0 || tier >= 3)) {
        _spawnBurst(tier, _bounceDir);
      }
    }
    _syncAnimations();
  }

  void _syncAnimations() {
    final tier = _currentTier;
    final hasWork = (!widget.compact && tier >= 1) || _anim.bursts.isNotEmpty;
    if (!widget.compact && tier >= 4 && !_pulseCtrl.isAnimating) {
      _pulseCtrl.repeat(reverse: true);
    } else if ((widget.compact || tier < 4) && _pulseCtrl.isAnimating) {
      _pulseCtrl.stop();
      _pulseCtrl.value = 0.0;
    }
    if (hasWork) {
      _ticker ??= createTicker(_onTick);
      if (!_ticker!.isActive) {
        _lastTick = Duration.zero;
        _ticker!.start();
      }
    } else {
      _ticker?.stop();
      _anim.motes.clear();
      _anim.flowPhase = 0.0;
      _anim.thumbSpinRad = 0.0;
    }
  }

  List<Color> _moteColors({required bool track}) {
    final p = widget.palette;
    if (p.presetId == 'pureBlack') {
      return track
          ? const [Color(0xFFFFFFFF), Color(0xFFE5E5E5), Color(0xFFD4D4D4), Color(0xFFA3A3A3)]
          : const [Color(0xFFD4D4D4), Color(0xFFE5E5E5), Color(0xFFFFFFFF), Color(0xFFA3A3A3)];
    }
    if (p.presetId == 'pureWhite') {
      return track
          ? const [Color(0xFFFFFFFF), Color(0xFFF4F4F5), Color(0xFFD4D4D8), Color(0xFFA1A1AA)]
          : const [Color(0xFF18181B), Color(0xFF3F3F46), Color(0xFF71717A), Color(0xFFD4D4D8)];
    }
    if (widget.iceTheme || p.presetId == 'ice') {
      return track
          ? const [Color(0xFFFFFFFF), Color(0xFFE0F2FE), Color(0xFFBAE6FD), Color(0xFF93C5FD)]
          : const [Color(0xFF2563EB), Color(0xFF3B82F6), Color(0xFF60A5FA), Color(0xFFBAE6FD)];
    }
    if (track) {
      return p.isDark
          ? const [Color(0xFFFFFFFF), Color(0xFFE0F2FE), Color(0xFFBAE6FD), Color(0xFF7DD3FC)]
          : const [Color(0xFFFFF7ED), Color(0xFFFED7AA), Color(0xFFFBBF24), Color(0xFFFFFFFF)];
    }
    return p.isDark
        ? const [Color(0xFF38BDF8), Color(0xFF60A5FA), Color(0xFFBAE6FD), Color(0xFFFFFFFF)]
        : const [Color(0xFFEA580C), Color(0xFFF97316), Color(0xFFFB923C), Color(0xFFF59E0B), Color(0xFFFB7185)];
  }

  _EffortMote _createMote(int tier, Rect box, double fillW) {
    final ambientShare = const [0.0, 0.0, 0.25, 0.42, 0.50, 0.56][tier.clamp(0, 5)];
    final ambient = _rng.nextDouble() < ambientShare;
    if (!ambient) {
      final cols = _moteColors(track: true);
      return _EffortMote(
        x: box.left + 8 + _rng.nextDouble() * math.max(12, fillW - 16),
        y: box.top + 3.5 + _rng.nextDouble() * math.max(8, box.height - 7),
        vx: (18 + tier * 10.5) * (0.65 + _rng.nextDouble() * 0.7),
        vy: (_rng.nextDouble() - 0.5) * (4 + tier * 2.1),
        size: 1.05 + _rng.nextDouble() * (0.6 + tier * 0.28),
        alpha: 0.42 + _rng.nextDouble() * 0.34,
        phase: _rng.nextDouble() * math.pi * 2,
        star: tier >= 4 && _rng.nextDouble() < (tier >= 5 ? 0.35 : 0.18),
        ambient: false,
        color: cols[_rng.nextInt(cols.length)],
      );
    }
    final cols = _moteColors(track: false);
    final thumbX = box.left + box.height * 0.5 + (box.width - box.height) * _currentRatio;
    final originX = tier >= 4
        ? box.left + 10 + _rng.nextDouble() * math.max(24, fillW - 10)
        : thumbX + (_rng.nextDouble() - 0.5) * (24 + tier * 10);
    return _EffortMote(
      x: originX,
      y: box.top + box.height * 0.45 + (_rng.nextDouble() - 0.5) * 10,
      vx: (_rng.nextDouble() - 0.35) * (12 + tier * 4),
      vy: -(11 + _rng.nextDouble() * (8 + tier * 4.2)),
      size: 1.2 + _rng.nextDouble() * (tier >= 5 ? 1.85 : 1.35),
      alpha: 0.5 + _rng.nextDouble() * 0.4,
      phase: _rng.nextDouble() * math.pi * 2,
      star: _rng.nextDouble() < (tier >= 5 ? 0.45 : tier == 4 ? 0.24 : 0),
      ambient: true,
      color: cols[_rng.nextInt(cols.length)],
    );
  }

  void _spawnBurst(int tier, int dir) {
    final cols = _moteColors(track: false);
    final box = _sliderRect;
    final thumbX = box.left + box.height * 0.5 + (box.width - box.height) * _currentRatio;
    final thumbY = box.top + box.height * 0.5;
    final count = const [0, 0, 6, 11, 16, 22][tier.clamp(0, 5)];
    final starMod = tier >= 5 ? 2 : (tier == 4 ? 3 : (tier == 3 ? 5 : 99));
    for (var i = 0; i < count; i++) {
      final angle = (math.pi * 2 * i) / count + (_rng.nextDouble() - 0.5) * 0.42;
      final spd = (24.0 + tier * 7.0) * (0.55 + _rng.nextDouble() * 0.7);
      _anim.bursts.add(_EffortMote(
        x: thumbX,
        y: thumbY,
        vx: math.cos(angle) * spd + dir * 10,
        vy: math.sin(angle) * spd - (tier >= 5 ? 13 : 8),
        size: 1.55 + _rng.nextDouble() * 1.25,
        alpha: 0.95,
        phase: 0,
        star: i % starMod == 0,
        ambient: false,
        color: cols[_rng.nextInt(cols.length)],
        maxLife: 0.44 + _rng.nextDouble() * 0.26,
      ));
    }
    _syncAnimations();
  }

  void _onTick(Duration elapsed) {
    if (_lastTick != Duration.zero &&
        (elapsed - _lastTick).inMicroseconds < 33000) {
      return;
    }
    final dt = _lastTick == Duration.zero
        ? 0.033
        : ((elapsed - _lastTick).inMicroseconds / 1e6).clamp(0.012, 0.06);
    _lastTick = elapsed;
    if (!mounted) return;
    final tier = _currentTier;
    final target = widget.compact ? 0 : const [0, 6, 12, 18, 26, 36][tier.clamp(0, 5)];
    final box = _sliderRect;
    final fillW = box.height + (box.width - box.height) * _currentRatio;

    while (_anim.motes.length < target) {
      _anim.motes.add(_createMote(tier, box, fillW));
    }
    if (_anim.motes.length > target) _anim.motes.length = target;
    final ceiling = math.max(12.0, box.top - 2.0);
    for (var i = 0; i < _anim.motes.length; i++) {
      final m = _anim.motes[i];
      m.x += m.vx * dt;
      m.y += m.vy * dt;
      m.phase += dt * (3.0 + tier * 1.1);
      if (!m.ambient) {
        if (m.x > box.left + fillW - 4 || m.y < box.top + 2 || m.y > box.top + box.height - 2) {
          _anim.motes[i] = _createMote(tier, box, fillW);
          if (!_anim.motes[i].ambient) _anim.motes[i].x = box.left + 8;
        }
      } else if (m.y < box.top - ceiling || m.x < 4 || m.x > _cardSize.width - 4) {
        _anim.motes[i] = _createMote(tier, box, fillW);
      }
    }
    for (var i = _anim.bursts.length - 1; i >= 0; i--) {
      final b = _anim.bursts[i];
      b.life += dt;
      if (b.life >= b.maxLife) {
        _anim.bursts.removeAt(i);
      } else {
        b.x += b.vx * dt;
        b.y += b.vy * dt;
        b.vx *= 0.94;
        b.vy *= 0.94;
      }
    }
    if (!widget.compact) {
      _anim.flowPhase = (_anim.flowPhase + dt * (0.28 + tier * 0.14)) % 1.0;
      if (tier >= 3) {
        final period = tier >= 5 ? 1.4 : (tier == 4 ? 2.0 : 2.8);
        _anim.thumbSpinRad = (_anim.thumbSpinRad + dt * (math.pi * 2 / period)) % (math.pi * 2);
      }
    }
    _anim.notify();
    if ((widget.compact || tier == 0) && _anim.bursts.isEmpty) _ticker?.stop();
  }

  void _selectFromDx(double dx, double width, double trackH) {
    if (width <= 0 || _levels.isEmpty) return;
    final pad = trackH * 0.5;
    final usable = (width - pad * 2).clamp(1.0, width);
    final t = ((dx - pad) / usable).clamp(0.0, 1.0);
    final idx = (t * (_levels.length - 1)).round().clamp(0, _levels.length - 1);
    final next = _levels[idx];
    if (next != ZiEffortSparkleSlider.normalizeLevel(_effectiveValue)) {
      _pendingTimer?.cancel();
      setState(() => _pendingLevel = next);
      _pendingTimer = Timer(const Duration(milliseconds: 600), () {
        if (mounted && _pendingLevel != null) setState(() => _pendingLevel = null);
      });
      widget.onStepHaptic?.call(idx);
      widget.onChanged(next);
    }
  }

  @override
  void dispose() {
    _pendingTimer?.cancel();
    _ticker?.dispose();
    _pulseCtrl.dispose();
    _labelBounceCtrl.dispose();
    _anim.dispose();
    super.dispose();
  }

  List<Color> _gradColors(ZiUiPalette p, int tier) {
    final custom = widget.tierGradients;
    if (custom != null && custom.isNotEmpty) {
      return custom[tier.clamp(0, custom.length - 1)];
    }
    if (widget.iceTheme) return const [Color(0xFF2563EB), Color(0xFF38BDF8)];
    return switch (tier) {
      0 => [p.fgMuted, p.fgSecondary],
      1 => [p.brand.withValues(alpha: 0.72), p.brand],
      2 => [p.brand, const Color(0xFFF59E0B)],
      3 => [p.brand, const Color(0xFFF59E0B), p.brand],
      4 => widget.tier4GradColors ??
          const [Color(0xFFEA580C), Color(0xFFF59E0B), Color(0xFFFB7185)],
      _ => widget.tier5GradColors ??
          const [Color(0xFFEA580C), Color(0xFFF59E0B), Color(0xFFFB7185)],
    };
  }

  Widget _buildBounceTitle(ZiUiPalette p, int tier, int idx, Color glowColor) {
    final textColor = widget.labelColorForTier?.call(tier) ??
        (idx < 0 || tier == 0 ? p.fg.withValues(alpha: 0.88) : p.brand);

    Widget buildLabel(String text, {bool ghost = false}) {
      final hasShader = !ghost && tier >= 4 &&
          (tier >= 5 ? widget.ultraTextGradient : widget.maxTextGradient) != null;
      final label = Text(
        text,
        style: TextStyle(
          fontSize: 13.5,
          fontWeight: tier == 0 ? FontWeight.w600 : FontWeight.w700,
          color: hasShader ? const Color(0xFFFFFFFF) : textColor,
          shadows: tier >= 2 && !ghost
              ? [Shadow(color: glowColor, blurRadius: tier >= 4 ? 10 : 7)]
              : null,
        ),
      );
      if (!hasShader) return label;
      final grad = (tier >= 5 ? widget.ultraTextGradient : widget.maxTextGradient)!;
      return AnimatedBuilder(
        animation: _anim,
        child: label,
        builder: (_, child) => ShaderMask(
          shaderCallback: (bounds) => LinearGradient(
            begin: Alignment(-1.0 + _anim.flowPhase * 4.0, 0),
            end: Alignment(3.0 + _anim.flowPhase * 4.0, 0),
            colors: grad,
            tileMode: TileMode.repeated,
          ).createShader(bounds),
          child: child,
        ),
      );
    }

    return SizedBox(
      height: 22,
      child: AnimatedBuilder(
        animation: _labelBounceCtrl,
        builder: (_, _) {
          final v = _labelBounceCtrl.value;
          final outV = (v / 0.58).clamp(0.0, 1.0);
          final outCurve = Curves.easeOutCubic.transform(outV);
          final inCurve = Curves.easeOutCubic.transform(v);
          final dyIn = v < 0.62
              ? _bounceDir * 10.0 * (1.0 - v / 0.62) - _bounceDir * 2.5 * (v / 0.62)
              : -_bounceDir * 2.5 * (1.0 - (v - 0.62) / 0.38);
          final scIn = v < 0.62
              ? 0.91 + 0.15 * (v / 0.62)
              : 1.06 - 0.06 * ((v - 0.62) / 0.38);
          Widget layer(double op, double dy, double sc, Widget child) => Opacity(
                opacity: op.clamp(0.0, 1.0),
                child: Transform.translate(
                  offset: Offset(0, dy),
                  child: Transform.scale(scale: sc, child: child),
                ),
              );
          return Stack(
            alignment: Alignment.center,
            clipBehavior: Clip.none,
            children: [
              if (_outgoingLabel != null && outV < 1.0)
                layer(1.0 - outCurve, _bounceDir * -9.0 * outCurve, 1.0 - 0.1 * outCurve,
                    buildLabel(_outgoingLabel!, ghost: true)),
              layer(inCurve * 1.25, dyIn, scIn * (tier == 3 ? 1.03 : 1.0),
                  buildLabel(_displayedLabel)),
            ],
          );
        },
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final idx = _activeIdx;
    final tier = _currentTier;
    final ratio = _currentRatio;
    final trackH = widget.trackHeight ?? (widget.compact ? 36.0 : 46.0);
    final thumbD = trackH <= 38.0 ? 28.0 : trackH - 12.0;
    final gradColors = _gradColors(p, tier);
    final glowColor = widget.glowColorForTier?.call(tier) ??
        p.brand.withValues(alpha: 0.16 + tier * 0.04);

    return LayoutBuilder(
      builder: (context, constraints) {
        final w = constraints.maxWidth.isFinite ? constraints.maxWidth : 240.0;
        final showCompactHeader =
            widget.compact && (widget.defaultLabel != null || widget.headerTrailing != null);
        final headerH = widget.subtitle != null ? 50.0 : 26.0;
        final topGap = widget.subtitle != null ? 12.0 : 10.0;
        _cardSize = Size(
          w,
          widget.compact
              ? (showCompactHeader ? trackH + 40 : trackH + 18)
              : headerH + topGap + trackH,
        );
        _sliderRect = Rect.fromLTWH(
          0,
          widget.compact ? (showCompactHeader ? 32 : 9) : headerH + topGap,
          w,
          trackH,
        );
        final inset = trackH <= 38.0 ? 3.0 : 5.0;
        final travel = math.max(1.0, w - thumbD - inset * 2);
        final fillW = idx < 0
            ? 0.0
            : (thumbD + inset * 2 + travel * ratio).clamp(thumbD + inset * 2, w).toDouble();
        final thumbLeft = idx < 0
            ? inset + 1.0
            : (inset + travel * ratio).clamp(inset, math.max(inset, w - thumbD - inset)).toDouble();

        final slider = GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTapDown: (d) => _selectFromDx(d.localPosition.dx, w, trackH),
          onHorizontalDragDown: (d) {
            setState(() => _dragging = true);
            _selectFromDx(d.localPosition.dx, w, trackH);
          },
          onHorizontalDragStart: (d) => _selectFromDx(d.localPosition.dx, w, trackH),
          onHorizontalDragUpdate: (d) => _selectFromDx(d.localPosition.dx, w, trackH),
          onHorizontalDragEnd: (_) => setState(() => _dragging = false),
          onHorizontalDragCancel: () => setState(() => _dragging = false),
          child: MouseRegion(
            cursor: SystemMouseCursors.click,
            child: AnimatedBuilder(
              animation: _pulseCtrl,
              builder: (_, _) {
                final pulse = !widget.compact && tier >= 4 ? _pulseCtrl.value : 0.0;
                return Container(
                  width: w,
                  height: trackH,
                  decoration: BoxDecoration(
                    color: p.isDark
                        ? const Color(0x14FFFFFF)
                        : (trackH <= 38.0 ? p.fg.withValues(alpha: 0.08) : p.pillShell),
                    borderRadius: BorderRadius.circular(999),
                    border: Border.all(
                      color: tier >= 2
                          ? p.brand.withValues(alpha: 0.24 + (tier - 2) * 0.12)
                          : (p.isDark ? const Color(0x28FFFFFF) : p.borderSubtle),
                    ),
                    boxShadow: [
                      if (tier >= 2)
                        BoxShadow(
                          color: glowColor,
                          blurRadius: (widget.compact ? 8 : 11 + (tier - 2) * 3.0) + pulse * 7.0,
                          spreadRadius: pulse * 1.4,
                        ),
                    ],
                  ),
                  child: Stack(
                    alignment: Alignment.centerLeft,
                    clipBehavior: Clip.none,
                    children: [
                      if (idx >= 0)
                        RepaintBoundary(
                          child: AnimatedBuilder(
                            animation: _anim,
                            builder: (_, _) => Container(
                              width: fillW,
                              height: trackH,
                              decoration: BoxDecoration(
                                borderRadius: BorderRadius.circular(999),
                                gradient: LinearGradient(
                                  begin: Alignment(!widget.compact && tier >= 2 ? (-1.0 - _anim.flowPhase * 2.0) : -1.0, 0),
                                  end: Alignment(!widget.compact && tier >= 2 ? (3.0 - _anim.flowPhase * 2.0) : 1.0, 0),
                                  colors: gradColors,
                                  tileMode: widget.compact ? TileMode.clamp : TileMode.repeated,
                                ),
                              ),
                              child: !widget.compact && tier >= 2
                                  ? ClipRRect(
                                      borderRadius: BorderRadius.circular(999),
                                      child: FractionallySizedBox(
                                        alignment: Alignment((_anim.flowPhase * 2.4) - 1.2, 0),
                                        widthFactor: 0.42,
                                        child: Container(
                                          decoration: BoxDecoration(
                                            gradient: LinearGradient(colors: [
                                              const Color(0x00FFFFFF),
                                              Color.fromRGBO(255, 255, 255, 0.34 + tier * 0.09),
                                              const Color(0x00FFFFFF),
                                            ]),
                                          ),
                                        ),
                                      ),
                                    )
                                  : null,
                            ),
                          ),
                        ),
                      for (var i = 0; i < _levels.length; i++)
                        Positioned(
                          left: inset + thumbD * 0.5 + travel * (i / (_levels.length - 1)) - 2.6,
                          child: AnimatedOpacity(
                            duration: const Duration(milliseconds: 140),
                            opacity: i == idx ? 0.0 : 1.0,
                            child: Container(
                              width: 5.2,
                              height: 5.2,
                              decoration: BoxDecoration(
                                shape: BoxShape.circle,
                                color: i < idx ? const Color(0x98FFFFFF) : p.dotInactive,
                              ),
                            ),
                          ),
                        ),
                      AnimatedPositioned(
                        duration: Duration(milliseconds: _dragging ? 60 : 200),
                        curve: Curves.easeOutCubic,
                        left: thumbLeft,
                        child: AnimatedScale(
                          duration: const Duration(milliseconds: 150),
                          scale: _dragging ? 1.07 : 1.0,
                          child: Container(
                            width: thumbD,
                            height: thumbD,
                            decoration: BoxDecoration(
                              shape: BoxShape.circle,
                              color: const Color(0xFFFFFFFF),
                              border: Border.all(
                                color: Color.fromRGBO(255, 255, 255, tier >= 4 ? 0.72 : 0.48),
                                width: tier >= 4 ? 2.0 : 1.5,
                              ),
                              boxShadow: [
                                if (tier >= 2)
                                  BoxShadow(color: glowColor, blurRadius: 8 + (tier - 2) * 3.5),
                              ],
                            ),
                            child: Center(
                              child: AnimatedBuilder(
                                animation: _anim,
                                builder: (_, child) => Transform.rotate(
                                  angle: tier >= 3 ? _anim.thumbSpinRad : 0.0,
                                  child: child,
                                ),
                                child: widget.starThumb
                                    ? CustomPaint(
                                        size: Size.square(thumbD * 0.45),
                                        painter: _StarThumbPainter(tier == 0 ? p.fgMuted : p.brand),
                                      )
                                    : AnimatedContainer(
                                        duration: const Duration(milliseconds: 180),
                                        width: idx < 0 || tier == 0
                                            ? 0
                                            : (9.0 * const [0.0, 0.58, 0.72, 0.86, 0.96, 1.06][tier.clamp(0, 5)]),
                                        height: idx < 0 || tier == 0
                                            ? 0
                                            : (9.0 * const [0.0, 0.58, 0.72, 0.86, 0.96, 1.06][tier.clamp(0, 5)]),
                                        decoration: BoxDecoration(
                                          shape: BoxShape.circle,
                                          gradient: tier >= 3 ? LinearGradient(colors: gradColors) : null,
                                          color: tier < 3 ? p.brand.withValues(alpha: tier == 1 ? 0.28 : 0.52) : null,
                                        ),
                                      ),
                              ),
                            ),
                          ),
                        ),
                      ),
                    ],
                  ),
                );
              },
            ),
          ),
        );

        final body = Stack(
          clipBehavior: Clip.none,
          alignment: widget.compact ? Alignment.center : AlignmentDirectional.topStart,
          children: [
            if (!widget.compact)
              Positioned.fill(
                child: IgnorePointer(
                  child: RepaintBoundary(
                    child: CustomPaint(
                      painter: _EffortParticlePainter(_anim, _sliderRect.top),
                    ),
                  ),
                ),
              ),
            if (widget.compact && !showCompactHeader)
              slider
            else if (showCompactHeader)
              Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Row(
                    children: [
                      _buildBounceTitle(p, tier, idx, glowColor),
                      const Spacer(),
                      if (widget.headerTrailing != null) widget.headerTrailing!,
                    ],
                  ),
                  const SizedBox(height: 8),
                  slider,
                ],
              )
            else
              Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  GestureDetector(
                    behavior: HitTestBehavior.opaque,
                    onTap: widget.onHeaderTap,
                    child: SizedBox(
                      height: headerH,
                      child: Stack(
                        alignment: Alignment.center,
                        children: [
                          Center(
                            child: Column(
                              mainAxisAlignment: MainAxisAlignment.center,
                              children: [
                                _buildBounceTitle(p, tier, idx, glowColor),
                                if (widget.subtitle != null) ...[
                                  const SizedBox(height: 2),
                                  widget.subtitle!,
                                ],
                              ],
                            ),
                          ),
                          if (widget.headerTrailing != null)
                            Positioned(right: 0, child: widget.headerTrailing!),
                        ],
                      ),
                    ),
                  ),
                  SizedBox(height: topGap),
                  slider,
                ],
              ),
          ],
        );
        return (widget.compact && !showCompactHeader)
            ? SizedBox(height: trackH + 18, child: body)
            : body;
      },
    );
  }
}

class _StarThumbPainter extends CustomPainter {
  const _StarThumbPainter(this.color);
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final c = Offset(size.width * 0.5, size.height * 0.5);
    canvas.drawPath(
      ziFourPointStarPath(c, size.shortestSide * 0.48, 0.2),
      Paint()..color = color,
    );
  }

  @override
  bool shouldRepaint(covariant _StarThumbPainter old) => old.color != color;
}

class _EffortParticlePainter extends CustomPainter {
  const _EffortParticlePainter(this.anim, this.sliderTop) : super(repaint: anim);
  final _EffortAnimState anim;
  final double sliderTop;

  void _draw(Canvas canvas, double x, double y, double sz, double a, Color color, bool star) {
    final paint = Paint()..color = color.withValues(alpha: a);
    if (star) {
      canvas.drawPath(ziFourPointStarPath(Offset(x, y), sz * 2.0, 0.15), paint);
    } else {
      canvas.drawCircle(Offset(x, y), sz, paint);
    }
  }

  @override
  void paint(Canvas canvas, Size size) {
    final ceiling = math.max(12.0, sliderTop - 2.0);
    for (final m in anim.motes) {
      final fade = m.ambient ? (1.0 - (sliderTop - m.y) / ceiling).clamp(0.0, 1.0) : 1.0;
      final a = (m.alpha * (0.55 + 0.45 * math.sin(m.phase)) * fade).clamp(0.0, 1.0);
      if (a > 0.01) _draw(canvas, m.x, m.y, m.size, a, m.color, m.star);
    }
    for (final b in anim.bursts) {
      final p = (b.life / b.maxLife).clamp(0.0, 1.0);
      _draw(canvas, b.x, b.y, b.size * (1.0 - p * 0.42), ((1.0 - p) * 0.95).clamp(0.0, 1.0), b.color, b.star);
    }
  }

  @override
  bool shouldRepaint(covariant _EffortParticlePainter old) =>
      old.anim != anim || old.sliderTop != sliderTop;
}
