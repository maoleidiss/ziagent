import 'dart:ui' as ui;

import 'package:flutter/rendering.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter/widgets.dart';

import '../net/zi_net_ffi.dart';
import '../theme/liquid_glass_params.dart';
import '../theme/mobile_theme.dart';
import 'mobile_icon.dart';

export '../theme/liquid_glass_params.dart' show GlassScope, LiquidGlassParams, liquidGlassFor;

export '../theme/mobile_theme.dart' show ZiHaptics;

/// 液态玻璃光学材质原语（参数对齐来源包 LumeStudioSettings 默认值与分组件作用域；
/// 折射以画笔光学近似实现：菲涅尔亮边 + 方向暗边 + 眩光 + 色散边缘，视觉与真折射大差不差）。
class ZiLiquidGlass extends StatelessWidget {
  const ZiLiquidGlass({
    super.key,
    required this.palette,
    required this.child,
    this.borderRadius = const BorderRadius.all(Radius.circular(22)),
    this.isSheet = false,
    this.hover = false,
    this.suspendBlur = false,
    this.blurSigma,
    this.padding,
    this.backgroundOverride,
    this.rimColorsOverride,
    this.edgeColorOverride,
    this.clipBehavior = Clip.antiAlias,
    this.scope = GlassScope.panel,
    this.flat = false,
    this.params,
  });

  final ZiMobilePalette palette;
  final Widget child;
  final BorderRadius borderRadius;
  final bool isSheet, hover, suspendBlur;
  final double? blurSigma;
  final EdgeInsetsGeometry? padding;
  final Color? backgroundOverride, edgeColorOverride;
  final List<Color>? rimColorsOverride;
  final Clip clipBehavior;
  final GlassScope scope;

  /// 平面玻璃：单层近透填充 + 单道边框，不做实时背景模糊。
  /// 列表卡片等重复表面专用（背景由其下玻璃面统一模糊一次）。
  final bool flat;
  final LiquidGlassParams? params;

  @override
  Widget build(BuildContext context) {
    final effScope = isSheet ? GlassScope.sheet : scope;
    final gp = params ?? ZiFanStageScope.glassParamsOf(context, effScope);
    final effSuspend = suspendBlur || !ZiFanStageScope.glassBoostOf(context) || ZiFanStageScope.blurSuspendedOf(context);
    // 模糊半径封顶 16：参考包是单次场景捕获后采样，Flutter 逐面 BackdropFilter 只能靠降半径+亮填充近似，超 16 边际收益骤减而 GPU 代价陡增。
    final sigma = (effSuspend || flat) ? 0.0 : (blurSigma ?? gp.blurRadius).clamp(0.0, 18.0);
    final bgColors = isSheet ? palette.glassSheetColors : palette.glassBgColors;
    // 亮面渐变填充（参考包「边缘光学 + 眩光」的 Flutter 适配）：左上受光、右下收暗；
    // 模糊关停（扇形/横滑）或平面小件时自动再提亮，避免表面塌成灰黑——此前仅 25% 白平铺是发黑主因。
    final baseA = (hover ? bgColors.first.a + 0.06 : bgColors.first.a).clamp(0.0, 1.0);
    final lift = (effSuspend || flat) ? 0.08 : 0.015;
    // 不透明度下限：尾部 alpha 低至 4% 时下层文字会透出叠成灰黑影（发黑主因之一），
    // 浅色主题下限抬高使玻璃只透环境色而不透文字；深色主题下限收窄避免面板过亮。
    final aTop = (baseA + 0.10 + gp.tintAlpha * 1.2 + lift).clamp(palette.isDark ? 0.36 : 0.62, 0.78);
    final aMid = (baseA + 0.01 + gp.tintAlpha * 0.5 + lift * 0.5).clamp(palette.isDark ? 0.30 : 0.54, 0.68);
    final aBot = (baseA - 0.12).clamp(palette.isDark ? 0.24 : 0.46, 0.60);
    final fillGradient = LinearGradient(
      begin: Alignment.topLeft,
      end: Alignment.bottomRight,
      stops: const [0.0, 0.52, 1.0],
      colors: [
        bgColors.first.withValues(alpha: aTop),
        bgColors.first.withValues(alpha: aMid),
        bgColors.first.withValues(alpha: aBot),
      ],
    );
    // 眩光对角亮带（参考包 glare 的角向高光近似）：只占左上 38%，强度由 glareFactor 驱动，平面小件不加。
    final glareAlpha = flat ? 0.0 : (gp.glareFactor / 100 * 0.36).clamp(0.0, 0.40);
    // 单道边框：默认白色细边且顶边更亮（顶部高光线与边框同一道完成）；
    // edgeColorOverride 给定则单色边；全透明 = 无边（嵌在另一块玻璃里的按钮专用，避免双重框）。
    final Border? border;
    if (edgeColorOverride == null) {
      border = Border(
        top: BorderSide(color: const Color(0xFFFFFFFF).withValues(alpha: palette.isDark ? 0.35 : (0.50 + gp.fresnelFactor / 100 * 0.35).clamp(0.50, 0.85)), width: 1),
        left: const BorderSide(color: Color(0x59DFF3FF), width: 1),
        right: const BorderSide(color: Color(0x40FFF0DC), width: 1),
        bottom: BorderSide(color: const Color(0xFF111215).withValues(alpha: palette.isDark ? 0.10 : (0.02 + gp.darkEdgeFactor / 100 * 0.16).clamp(0.03, 0.08)), width: 1),
      );
    } else if (edgeColorOverride!.a <= 0.004) {
      border = null;
    } else {
      border = Border.all(color: edgeColorOverride!, width: 1.1);
    }
    // 阴影全量移除：玻璃面投影落在下层玻璃面上会叠成黑灰污渍（发黑发脏的根因），层级只靠边框、高光边与填充区分。

    final surface = Container(
      padding: padding,
      decoration: BoxDecoration(
        borderRadius: borderRadius,
        gradient: backgroundOverride == null ? fillGradient : null,
        color: backgroundOverride,
        border: border,
      ),
      child: Stack(
        children: [
          child,
          if (glareAlpha > 0.01)
            Positioned.fill(
              child: IgnorePointer(
                child: DecoratedBox(
                  decoration: BoxDecoration(
                    borderRadius: borderRadius,
                    gradient: LinearGradient(
                      begin: Alignment.topLeft,
                      end: Alignment.bottomRight,
                      stops: const [0.0, 0.38],
                      colors: [
                        const Color(0xFFFFFFFF).withValues(alpha: glareAlpha),
                        const Color(0xFFFFFFFF).withValues(alpha: 0),
                      ],
                    ),
                  ),
                ),
              ),
            ),
          // 内圈折射亮边：贴边一圈白描边近似参考包的边缘透镜亮带。
          Positioned.fill(
            child: IgnorePointer(
              child: Padding(
                padding: const EdgeInsets.all(1),
                child: DecoratedBox(
                  decoration: BoxDecoration(
                    borderRadius: borderRadius,
                    border: Border.all(color: const Color(0xFFFFFFFF).withValues(alpha: 0.22), width: 1),
                  ),
                ),
              ),
            ),
          ),
        ],
      ),
    );

    // BackdropFilter 作为独立背景兄弟层铺设在 surface 之下，禁止以条件祖先包裹 child，保住 EditableText 与 IME 连接。
    // 背板只做一次高斯模糊：本 SDK 无背景采样扭曲通道，边缘折射不可达；光影全由单道边框与顶部亮边承担。
    final backdropFilter = sigma > 0.1 ? ui.ImageFilter.blur(sigmaX: sigma, sigmaY: sigma) : null;
    return DecoratedBox(
      decoration: BoxDecoration(borderRadius: borderRadius),
      child: ClipRRect(
        borderRadius: borderRadius,
        clipBehavior: clipBehavior,
        child: Stack(
          fit: StackFit.passthrough,
          children: [
            if (backdropFilter != null)
              Positioned.fill(
                child: IgnorePointer(
                  child: BackdropFilter(filter: backdropFilter, child: const SizedBox.expand()),
                ),
              ),
            surface,
          ],
        ),
      ),
    );
  }
}

/// 触控阻尼回弹微动（隐式 AnimatedScale，无常驻 AnimationController 分配）。
class ZiSpringTap extends StatefulWidget {
  const ZiSpringTap({
    super.key,
    required this.onTap,
    required this.child,
    this.auraIntensity = 1.0,
    this.pressDelta = 0.11,
    this.enabled = true,
    this.behavior = HitTestBehavior.opaque,
  });

  final VoidCallback? onTap;
  final Widget child;
  final double auraIntensity, pressDelta;
  final bool enabled;
  final HitTestBehavior behavior;

  @override
  State<ZiSpringTap> createState() => _ZiSpringTapState();
}

class _ZiSpringTapState extends State<ZiSpringTap> {
  bool _pressed = false;
  void _setPressed(bool next) { if (_pressed != next && mounted) setState(() => _pressed = next); }

  @override
  Widget build(BuildContext context) {
    final minScale = (1.0 - widget.pressDelta * widget.auraIntensity.clamp(0.25, 1.4)).clamp(0.82, 0.99);
    return GestureDetector(
      behavior: widget.behavior,
      onTapDown: widget.enabled && widget.onTap != null ? (_) => _setPressed(true) : null,
      onTapUp: widget.enabled ? (_) => _setPressed(false) : null,
      onTapCancel: widget.enabled ? () => _setPressed(false) : null,
      onTap: widget.enabled ? widget.onTap : null,
      child: AnimatedScale(
        scale: _pressed ? minScale : 1.0,
        duration: Duration(milliseconds: _pressed ? 85 : 220),
        curve: _pressed ? Curves.easeOut : ZiMobileMotion.pop,
        child: widget.child,
      ),
    );
  }
}

/// 4 关键帧阻尼过冲液态弹窗。
class ZiLiquidPopover extends StatefulWidget {
  const ZiLiquidPopover({
    super.key,
    required this.open,
    required this.palette,
    required this.child,
    this.auraIntensity = 1.0,
    this.fromBottom = false,
    this.alignment = Alignment.topRight,
    this.borderRadius = const BorderRadius.all(Radius.circular(16)),
    this.padding = const EdgeInsets.all(5),
    this.width,
    this.onClosed,
  });

  final bool open, fromBottom;
  final ZiMobilePalette palette;
  final Widget child;
  final double auraIntensity;
  final Alignment alignment;
  final BorderRadius borderRadius;
  final EdgeInsetsGeometry padding;
  final double? width;
  final VoidCallback? onClosed;

  @override
  State<ZiLiquidPopover> createState() => _ZiLiquidPopoverState();
}

class _ZiLiquidPopoverState extends State<ZiLiquidPopover> with SingleTickerProviderStateMixin {
  late final AnimationController _ctrl = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 280),
    reverseDuration: const Duration(milliseconds: 185),
    value: widget.open ? 1.0 : 0.0,
  )..addStatusListener((s) { if (s == AnimationStatus.dismissed && !widget.open) widget.onClosed?.call(); });

  @override
  void didUpdateWidget(covariant ZiLiquidPopover oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.open != oldWidget.open) widget.open ? _ctrl.forward() : _ctrl.reverse();
  }

  @override
  void dispose() {
    _ctrl.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    if (!widget.open && _ctrl.value <= 0.002 && !_ctrl.isAnimating) return const SizedBox.shrink();
    final amp = widget.auraIntensity.clamp(0.4, 1.4);
    final dyBase = (widget.fromBottom ? 10.0 : -8.0) * amp;
    return AnimatedBuilder(
      animation: _ctrl,
      builder: (_, child) {
        final t = _ctrl.value;
        if (t <= 0.002 && !widget.open) return const SizedBox.shrink();
        final double opacity, sx, sy, dy;
        if (_ctrl.status == AnimationStatus.reverse) {
          final c = Curves.easeInOut.transform(1.0 - t);
          opacity = (1.0 - c).clamp(0.0, 1.0);
          sx = 1.0 - 0.62 * c;
          sy = 1.0 - 0.72 * c;
          dy = dyBase * c;
        } else if (t < 0.60) {
          final u = ZiMobileMotion.spring.transform((t / 0.60).clamp(0.0, 1.0));
          opacity = (t / 0.35).clamp(0.0, 1.0);
          sx = 0.80 + (0.20 + 0.018 * amp) * u;
          sy = 0.74 + (0.26 + 0.022 * amp) * u;
          dy = dyBase * (1.0 - u);
        } else {
          final u = Curves.easeOut.transform(((t - 0.60) / 0.40).clamp(0.0, 1.0));
          opacity = 1.0;
          sx = 1.0 + 0.018 * amp * (1.0 - u);
          sy = 1.0 + 0.022 * amp * (1.0 - u);
          dy = 0.0;
        }
        return IgnorePointer(
          ignoring: !widget.open,
          child: Opacity(
            opacity: opacity,
            child: Transform.translate(
              offset: Offset(0, dy),
              child: Transform(alignment: widget.alignment, transform: Matrix4.diagonal3Values(sx, sy, 1.0), child: child),
            ),
          ),
        );
      },
      child: SizedBox(
        width: widget.width,
        child: ZiLiquidGlass(palette: widget.palette, scope: GlassScope.popover, borderRadius: widget.borderRadius, padding: widget.padding, child: widget.child),
      ),
    );
  }
}

/// 38x22 胶囊弹性开关（按下圆球拉伸，松手回弹）。
class ZiSpringSwitch extends StatefulWidget {
  const ZiSpringSwitch({super.key, required this.value, required this.palette, this.onChanged});
  final bool value;
  final ZiMobilePalette palette;
  final ValueChanged<bool>? onChanged;

  @override
  State<ZiSpringSwitch> createState() => _ZiSpringSwitchState();
}

class _ZiSpringSwitchState extends State<ZiSpringSwitch> {
  bool _pressed = false;

  @override
  Widget build(BuildContext context) {
    final p = widget.palette, on = widget.value, knobW = _pressed ? 22.0 : 18.0;
    return GestureDetector(
      behavior: HitTestBehavior.opaque,
      onTapDown: (_) => setState(() => _pressed = true),
      onTapCancel: () => setState(() => _pressed = false),
      onTapUp: (_) => setState(() => _pressed = false),
      onTap: widget.onChanged == null ? null : () { ZiHaptics.tick(); widget.onChanged!(!on); },
      child: AnimatedContainer(
        duration: const Duration(milliseconds: 220),
        curve: Curves.ease,
        width: 38,
        height: 22,
        decoration: BoxDecoration(borderRadius: BorderRadius.circular(999), color: on ? p.brand : p.borderStrong),
        child: Stack(children: [
          AnimatedPositioned(
            duration: const Duration(milliseconds: 300),
            curve: ZiMobileMotion.pop,
            top: 2,
            left: on ? (36.0 - knobW) : 2.0,
            width: knobW,
            height: 18,
            child: Container(
              decoration: BoxDecoration(
                color: on ? p.onBrand : const Color(0xFFFFFFFF),
                borderRadius: BorderRadius.circular(999),
                
              ),
            ),
          ),
        ]),
      ),
    );
  }
}

/// 推入式子页容器：主列表左移 -22% 微缩淡出，详情页从右滑入并支持左边缘右滑返回。
class ZiSubviewPushHost extends StatefulWidget {
  const ZiSubviewPushHost({super.key, required this.showDetail, required this.mainChild, required this.detailChild, this.onPopDetail});
  final bool showDetail;
  final Widget mainChild, detailChild;
  final VoidCallback? onPopDetail;

  @override
  State<ZiSubviewPushHost> createState() => _ZiSubviewPushHostState();
}

class _ZiSubviewPushHostState extends State<ZiSubviewPushHost> with SingleTickerProviderStateMixin {
  late final AnimationController _ctrl = AnimationController(vsync: this, duration: const Duration(milliseconds: 305), value: widget.showDetail ? 1.0 : 0.0);
  bool _dragging = false;

  @override
  void didUpdateWidget(covariant ZiSubviewPushHost oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.showDetail != oldWidget.showDetail && !_dragging) {
      if (widget.showDetail) {
        _ctrl.animateTo(1.0, curve: ZiMobileMotion.out);
      } else {
        FocusManager.instance.primaryFocus?.unfocus();
        _ctrl.animateBack(0.0, curve: ZiMobileMotion.out);
      }
    }
  }

  @override
  void dispose() {
    _ctrl.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => LayoutBuilder(
        builder: (context, constraints) {
          final w = constraints.maxWidth > 0 ? constraints.maxWidth : 390.0;
          return GestureDetector(
            behavior: HitTestBehavior.translucent,
            onHorizontalDragStart: (widget.showDetail && widget.onPopDetail != null)
                ? (d) {
                    if (d.localPosition.dx <= 26) _dragging = true;
                  }
                : null,
            onHorizontalDragUpdate: (d) {
              if (!_dragging) return;
              _ctrl.value = (_ctrl.value - d.delta.dx / w).clamp(0.0, 1.0);
            },
            onHorizontalDragEnd: (d) {
              if (!_dragging) return;
              _dragging = false;
              if (d.velocity.pixelsPerSecond.dx > 320 || _ctrl.value < 0.72) {
                ZiHaptics.light();
                _ctrl.animateBack(0.0, curve: ZiMobileMotion.out);
                widget.onPopDetail?.call();
              } else {
                _ctrl.animateTo(1.0, curve: ZiMobileMotion.out);
              }
            },
            child: AnimatedBuilder(
              animation: _ctrl,
              builder: (_, _) {
                final t = _ctrl.value;
                final showMain = t < 0.995;
                final showDet = t > 0.005 || widget.showDetail;
                final parentTicker = TickerMode.valuesOf(context).enabled;
                return Stack(children: [
                  if (showMain)
                    TickerMode(
                      enabled: parentTicker && showMain,
                      child: Offstage(
                        offstage: !showMain,
                        child: ExcludeFocus(
                          excluding: !showMain || widget.showDetail,
                          child: IgnorePointer(
                            ignoring: t > 0.05,
                            child: Opacity(
                              opacity: (1.0 - 0.32 * t).clamp(0.0, 1.0),
                              child: Transform.translate(offset: Offset(-w * 0.22 * t, 0), child: Transform.scale(scale: 1.0 - 0.025 * t, child: widget.mainChild)),
                            ),
                          ),
                        ),
                      ),
                    ),
                  if (showDet)
                    TickerMode(
                      enabled: parentTicker && showDet,
                      child: Offstage(
                        offstage: !showDet,
                        child: ExcludeFocus(
                          excluding: !showDet,
                          child: IgnorePointer(
                            ignoring: t < 0.95 && !widget.showDetail,
                            child: Transform.translate(
                              offset: Offset(w * (1.0 - t), 0),
                              child: DecoratedBox(
                                decoration: const BoxDecoration(),
                                child: widget.detailChild,
                              ),
                            ),
                          ),
                        ),
                      ),
                    ),
                ]);
              },
            ),
          );
        },
      );
}

/// 消息 330ms 上浮 + 轻弹入场过渡。
class ZiMsgEnterTransition extends StatefulWidget {
  const ZiMsgEnterTransition({super.key, required this.child, this.auraIntensity = 1.0, this.animate = true});
  final Widget child;
  final double auraIntensity;
  final bool animate;

  @override
  State<ZiMsgEnterTransition> createState() => _ZiMsgEnterTransitionState();
}

class _ZiMsgEnterTransitionState extends State<ZiMsgEnterTransition> with SingleTickerProviderStateMixin {
  late final AnimationController _ctrl = AnimationController(vsync: this, duration: const Duration(milliseconds: 330), value: widget.animate ? 0.0 : 1.0);

  @override
  void initState() {
    super.initState();
    if (widget.animate) _ctrl.forward();
  }

  @override
  void dispose() {
    _ctrl.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    if (!widget.animate) return widget.child;
    final amp = widget.auraIntensity.clamp(0.25, 1.4);
    return AnimatedBuilder(
      animation: _ctrl,
      builder: (_, child) {
        final t = _ctrl.value;
        final double opacity, dy, sc;
        if (t < 0.62) {
          final u = ZiMobileMotion.out.transform((t / 0.62).clamp(0.0, 1.0));
          opacity = u;
          dy = 12.0 * amp - 13.2 * amp * u;
          sc = 0.976 + (0.024 + 0.006 * amp) * u;
        } else {
          final u = Curves.easeOut.transform(((t - 0.62) / 0.38).clamp(0.0, 1.0));
          opacity = 1.0;
          dy = -1.2 * amp * (1.0 - u);
          sc = 1.0 + 0.006 * amp * (1.0 - u);
        }
        return Opacity(opacity: opacity.clamp(0.0, 1.0), child: Transform.translate(offset: Offset(0, dy), child: Transform.scale(scale: sc, child: child)));
      },
      child: widget.child,
    );
  }
}

/// 复制图标 ⇄ 绿色勾图标缩放交叉切换。
class ZiIconCrossSwap extends StatelessWidget {
  const ZiIconCrossSwap({super.key, required this.swapped, required this.primaryIcon, required this.secondaryIcon, required this.primaryColor, required this.secondaryColor, this.size = 13.5});
  final bool swapped;
  final String primaryIcon, secondaryIcon;
  final Color primaryColor, secondaryColor;
  final double size;

  Widget _layer(bool visible, String icon, Color color) => AnimatedOpacity(
        opacity: visible ? 1.0 : 0.0,
        duration: const Duration(milliseconds: 180),
        child: AnimatedScale(scale: visible ? 1.0 : 0.45, duration: const Duration(milliseconds: 220), curve: ZiMobileMotion.pop, child: ZiMobileIcon(icon, size: size, color: color)),
      );

  @override
  Widget build(BuildContext context) => SizedBox(
        width: size + 2,
        height: size + 2,
        child: Stack(alignment: Alignment.center, children: [_layer(!swapped, primaryIcon, primaryColor), _layer(swapped, secondaryIcon, secondaryColor)]),
      );
}

/// 上退淡出 + 下进滑入文字切换。
class ZiTextCrossSwap extends StatelessWidget {
  const ZiTextCrossSwap({super.key, required this.text, required this.style, this.textAlign, this.maxLines = 1, this.overflow = TextOverflow.ellipsis});
  final String text;
  final TextStyle style;
  final TextAlign? textAlign;
  final int maxLines;
  final TextOverflow overflow;

  @override
  Widget build(BuildContext context) => AnimatedSwitcher(
        duration: const Duration(milliseconds: 170),
        switchInCurve: ZiMobileMotion.tactile,
        switchOutCurve: Curves.easeInOut,
        transitionBuilder: (child, anim) => FadeTransition(
          opacity: anim,
          child: SlideTransition(position: Tween<Offset>(begin: Offset(0, child.key == ValueKey(text) ? 0.25 : -0.25), end: Offset.zero).animate(anim), child: child),
        ),
        child: Text(text, key: ValueKey(text), textAlign: textAlign, maxLines: maxLines, overflow: overflow, style: style),
      );
}

/// 顶部悬浮胶囊 Toast。
class ZiAnimatedToast extends StatelessWidget {
  const ZiAnimatedToast({super.key, required this.message, required this.palette});
  final String? message;
  final ZiMobilePalette palette;

  @override
  Widget build(BuildContext context) {
    final show = message != null && message!.isNotEmpty;
    return IgnorePointer(
      child: Center(
        child: AnimatedSlide(
          offset: show ? Offset.zero : const Offset(0, -0.55),
          duration: const Duration(milliseconds: 320),
          curve: ZiMobileMotion.spring,
          child: AnimatedScale(
            scale: show ? 1.0 : 0.92,
            duration: const Duration(milliseconds: 320),
            curve: ZiMobileMotion.spring,
            child: AnimatedOpacity(
              opacity: show ? 1.0 : 0.0,
              duration: const Duration(milliseconds: 210),
              curve: ZiMobileMotion.out,
              child: show
                  ? Container(
                      padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 7),
                      decoration: BoxDecoration(color: palette.fg, borderRadius: BorderRadius.circular(999), ),
                      child: Text(message!, maxLines: 2, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 12.2, fontWeight: FontWeight.w500, color: palette.bg)),
                    )
                  : const SizedBox.shrink(),
            ),
          ),
        ),
      ),
    );
  }
}

/// Liquid Glass 胶囊触控滑杆。
class ZiRangeSlider extends StatefulWidget {
  const ZiRangeSlider({super.key, required this.value, required this.min, required this.max, required this.palette, required this.onChanged, this.step});
  final double value, min, max;
  final ZiMobilePalette palette;
  final ValueChanged<double> onChanged;
  final double? step;

  @override
  State<ZiRangeSlider> createState() => _ZiRangeSliderState();
}

class _ZiRangeSliderState extends State<ZiRangeSlider> {
  static const double _trackH = 34.0, _thumbD = 24.0;
  bool _dragging = false;

  void _update(double dx, double width) {
    final usable = (width - _trackH).clamp(1.0, width);
    var next = widget.min + (widget.max - widget.min) * ((dx - _trackH * 0.5) / usable).clamp(0.0, 1.0);
    if (widget.step != null && widget.step! > 0) next = (next / widget.step!).round() * widget.step!;
    final clamped = next.clamp(widget.min, widget.max).toDouble();
    final delta = (clamped - widget.value).abs();
    if ((widget.step != null && delta > 1e-6) || (widget.step == null && delta >= (widget.max - widget.min) * 0.04)) ZiHaptics.tick();
    widget.onChanged(clamped);
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final span = (widget.max - widget.min).abs() < 1e-9 ? 1.0 : (widget.max - widget.min);
    final ratio = ((widget.value - widget.min) / span).clamp(0.0, 1.0);
    return ZiBlockShellSwipe(
      child: LayoutBuilder(builder: (_, constraints) {
        final w = constraints.maxWidth.isFinite ? constraints.maxWidth : 240.0;
        final usable = (w - _trackH).clamp(1.0, w);
        final fillW = (_thumbD + 6.0 + usable * ratio).clamp(_thumbD + 6.0, (w - 8.0).clamp(_thumbD + 6.0, w)).toDouble();
        return GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTapDown: (d) => _update(d.localPosition.dx, w),
          onHorizontalDragDown: (d) { setState(() => _dragging = true); _update(d.localPosition.dx, w); },
          onHorizontalDragStart: (d) => _update(d.localPosition.dx, w),
          onHorizontalDragUpdate: (d) => _update(d.localPosition.dx, w),
          onHorizontalDragEnd: (_) => setState(() => _dragging = false),
          onHorizontalDragCancel: () => setState(() => _dragging = false),
          child: AnimatedContainer(
            duration: const Duration(milliseconds: 180),
            width: w,
            height: _trackH,
            decoration: BoxDecoration(
              color: p.pillShell,
              borderRadius: BorderRadius.circular(999),
              border: Border.all(color: _dragging ? p.brandRing : p.borderSoft, width: 1),
              
            ),
            child: Stack(alignment: Alignment.centerLeft, children: [
              AnimatedPositioned(
                duration: Duration(milliseconds: _dragging ? 55 : 180),
                curve: ZiMobileMotion.out,
                left: 4, top: 4, bottom: 4, width: fillW,
                child: DecoratedBox(
                  decoration: BoxDecoration(gradient: LinearGradient(colors: [p.brand.withValues(alpha: 0.72), p.brand]), borderRadius: BorderRadius.circular(999)),
                ),
              ),
              AnimatedPositioned(
                duration: Duration(milliseconds: _dragging ? 55 : 180),
                curve: ZiMobileMotion.out,
                left: 5.0 + usable * ratio, top: 4,
                child: Container(
                  width: _thumbD, height: _thumbD,
                  decoration: BoxDecoration(
                    shape: BoxShape.circle,
                    gradient: RadialGradient(
                      center: const Alignment(-0.35, -0.42),
                      radius: 1.0,
                      colors: _dragging ? const [Color(0xF5FFFFFF), Color(0x96FFFFFF), Color(0xDBFFFFFF)] : const [Color(0xFFFFFFFF), Color(0xEAFFFFFF), Color(0xFAFFFFFF)],
                    ),
                    border: Border.all(color: const Color(0xD9FFFFFF), width: 1.5),
                    
                  ),
                  child: Center(child: Container(width: 8, height: 8, decoration: BoxDecoration(shape: BoxShape.circle, color: p.brand))),
                ),
              ),
            ]),
          ),
        );
      }),
    );
  }
}

/// 标记内部交互控件不触发外层扇形切页 / 抽屉横滑。
class ZiBlockShellSwipe extends SingleChildRenderObjectWidget {
  const ZiBlockShellSwipe({super.key, this.enabled = true, super.child});
  final bool enabled;
  @override
  RenderObject createRenderObject(BuildContext context) => ZiShellSwipeBlockRenderObject(enabled: enabled);
  @override
  void updateRenderObject(BuildContext context, ZiShellSwipeBlockRenderObject renderObject) => renderObject.enabled = enabled;
}

class ZiShellSwipeBlockRenderObject extends RenderProxyBox {
  ZiShellSwipeBlockRenderObject({this.enabled = true});
  bool enabled;
}

Widget ziMobileHorizontalScrollIsolator(bool isHorizontalOverflowing, Widget child) =>
    ZiBlockShellSwipe(enabled: isHorizontalOverflowing, child: child);

/// 多主机横向快速切换胶囊条（抽屉与 Bot 列表共享单一真源）。
class ZiMobileHostSwitcherBar extends StatelessWidget {
  const ZiMobileHostSwitcherBar({
    super.key,
    required this.hosts,
    required this.activeHostId,
    required this.palette,
    required this.onSelectHost,
    this.padding = const EdgeInsets.fromLTRB(16, 0, 16, 8),
    this.height = 36,
    this.fontSize = 11.8,
  });

  final List<ZiLinkCredentials> hosts;
  final String? activeHostId;
  final ZiMobilePalette palette;
  final ValueChanged<String> onSelectHost;
  final EdgeInsetsGeometry padding;
  final double height, fontSize;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return ZiBlockShellSwipe(
      child: SizedBox(
        height: height,
        child: ListView(
          scrollDirection: Axis.horizontal,
          padding: padding,
          children: [
            for (final h in hosts)
              GestureDetector(
                onTap: () => onSelectHost(h.peerEndpointId),
                child: Container(
                  margin: const EdgeInsets.only(right: 8),
                  padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 4),
                  decoration: BoxDecoration(
                    color: h.peerEndpointId == activeHostId ? p.brandSoft : p.surfaceElevated,
                    borderRadius: BorderRadius.circular(999),
                    border: Border.all(color: h.peerEndpointId == activeHostId ? p.brandRing : p.borderSubtle),
                  ),
                  child: Text(
                    h.displayName,
                    style: TextStyle(
                      fontSize: fontSize,
                      fontWeight: h.peerEndpointId == activeHostId ? FontWeight.w700 : FontWeight.w500,
                      color: h.peerEndpointId == activeHostId ? p.brand : p.fgSecondary,
                    ),
                  ),
                ),
              ),
          ],
        ),
      ),
    );
  }
}

/// 抽屉/Bot 列表共用的 90° 旋转「更多」按钮。
class ZiMobileMoreMenuButton extends StatelessWidget {
  const ZiMobileMoreMenuButton({super.key, required this.open, required this.palette, required this.onTap, this.size = 28, this.iconSize = 15});
  final bool open;
  final ZiMobilePalette palette;
  final VoidCallback onTap;
  final double size, iconSize;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return ZiSpringTap(
      onTap: onTap,
      pressDelta: 0.12,
      child: AnimatedScale(
        scale: open ? 1.08 : 1.0,
        duration: const Duration(milliseconds: 110),
        curve: ZiMobileMotion.spring,
        child: AnimatedContainer(
          duration: const Duration(milliseconds: 120),
          curve: ZiMobileMotion.out,
          width: size,
          height: size,
          decoration: BoxDecoration(
            color: open ? p.brandSoft : const Color(0x00000000),
            borderRadius: BorderRadius.circular(8),
            border: Border.all(color: open ? p.brandRing.withValues(alpha: 0.55) : const Color(0x00000000)),
          ),
          child: Center(
            child: AnimatedRotation(
              turns: open ? 0.25 : 0.0,
              duration: const Duration(milliseconds: 140),
              curve: ZiMobileMotion.spring,
              child: ZiMobileIcon('dots-v', size: iconSize, color: open ? p.brand : p.fgMuted),
            ),
          ),
        ),
      ),
    );
  }
}

/// 由 5 页 GPU 扇形舞台向下传递实时飞行状态、液态玻璃模糊开关与「动态 ⇄ 笔记」横滑进度。
class ZiFanStageScope extends InheritedWidget {
  const ZiFanStageScope({super.key, required this.isFanFlying, bool? suspendGlassBlur, required this.momentsSwipeFraction, this.glassBoost = true, this.glassParams = const {}, required super.child})
      : suspendGlassBlur = suspendGlassBlur ?? isFanFlying;
  final bool isFanFlying, suspendGlassBlur, glassBoost;
  final Map<GlassScope, LiquidGlassParams> glassParams;
  final ValueNotifier<double?> momentsSwipeFraction;

  static ZiFanStageScope? maybeOf(BuildContext context) => context.dependOnInheritedWidgetOfExactType<ZiFanStageScope>();
  static bool isFlyingOf(BuildContext context) => maybeOf(context)?.isFanFlying ?? false;
  static bool blurSuspendedOf(BuildContext context) => maybeOf(context)?.suspendGlassBlur ?? false;
  static bool glassBoostOf(BuildContext context) => maybeOf(context)?.glassBoost ?? true;
  static LiquidGlassParams glassParamsOf(BuildContext context, GlassScope scope) =>
      liquidGlassFor(maybeOf(context)?.glassParams ?? const {}, scope);

  @override
  bool updateShouldNotify(covariant ZiFanStageScope old) =>
      old.isFanFlying != isFanFlying || old.suspendGlassBlur != suspendGlassBlur || old.momentsSwipeFraction != momentsSwipeFraction || old.glassBoost != glassBoost || !identical(old.glassParams, glassParams);
}

/// 帧步进节流 + 扇形切页飞行期自动休眠 Ticker 复用混入。
mixin ZiThrottledStageTickerMixin<T extends StatefulWidget> on State<T>, SingleTickerProviderStateMixin<T> {
  Ticker? _stageTicker;
  Duration _lastStageTick = Duration.zero;
  int get stageTickIntervalUs => 16000;
  void onStageFrame(double dt);
  void startStageTicker() => _stageTicker = createTicker(_handleStageTick)..start();

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final flying = ZiFanStageScope.isFlyingOf(context), ticker = _stageTicker;
    if (ticker != null) {
      if (flying && ticker.isActive) {
        ticker.stop();
      } else if (!flying && !ticker.isActive) {
        _lastStageTick = Duration.zero;
        ticker.start();
      }
    }
  }

  void _handleStageTick(Duration elapsed) {
    final intervalUs = stageTickIntervalUs;
    if (_lastStageTick != Duration.zero && (elapsed - _lastStageTick).inMicroseconds < intervalUs) return;
    final dt = _lastStageTick == Duration.zero ? (intervalUs / 1e6).clamp(0.016, 0.16) : ((elapsed - _lastStageTick).inMicroseconds / 1e6).clamp(0.008, 0.20);
    _lastStageTick = elapsed;
    if (mounted) onStageFrame(dt);
  }

  @override
  void dispose() {
    _stageTicker?.dispose();
    super.dispose();
  }
}

/// 分层 Android 返回键调度注册表。
class ZiMobileBackRegistry {
  final List<({int priority, bool Function() handler})> _handlers = [];
  VoidCallback register(bool Function() handler, {int priority = 0}) {
    final entry = (priority: priority, handler: handler);
    _handlers.add(entry);
    return () => _handlers.remove(entry);
  }

  bool dispatchBack() {
    if (_handlers.isEmpty) return false;
    final ordered = List.of(_handlers)..sort((a, b) => b.priority.compareTo(a.priority));
    for (final h in ordered) {
      if (h.handler()) return true;
    }
    return false;
  }
}

class ZiBackScope extends InheritedWidget {
  const ZiBackScope({super.key, required this.registry, required super.child});
  final ZiMobileBackRegistry registry;
  static ZiMobileBackRegistry? maybeOf(BuildContext context) => context.dependOnInheritedWidgetOfExactType<ZiBackScope>()?.registry;
  @override
  bool updateShouldNotify(covariant ZiBackScope old) => old.registry != registry;
}

/// 移动端浮层菜单通用危险操作二次确认行。
Widget ziBuildConfirmDeleteRow(ZiMobilePalette p, {required VoidCallback onConfirm, required VoidCallback onCancel}) => Padding(
      padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 2),
      child: Row(children: [
        Expanded(
          child: ZiSpringTap(
            onTap: () { ZiHaptics.medium(); onConfirm(); },
            child: Container(
              padding: const EdgeInsets.symmetric(vertical: 7),
              decoration: BoxDecoration(color: const Color(0x1FEF4444), borderRadius: BorderRadius.circular(10), border: Border.all(color: const Color(0x55EF4444))),
              alignment: Alignment.center,
              child: const Text('确认删除', style: TextStyle(fontSize: 12.2, fontWeight: FontWeight.w700, color: Color(0xFFEF4444))),
            ),
          ),
        ),
        const SizedBox(width: 6),
        Expanded(
          child: ZiSpringTap(
            onTap: onCancel,
            child: Container(
              padding: const EdgeInsets.symmetric(vertical: 7),
              decoration: BoxDecoration(color: p.surfaceSubtle, borderRadius: BorderRadius.circular(10)),
              alignment: Alignment.center,
              child: Text('取消', style: TextStyle(fontSize: 12.2, fontWeight: FontWeight.w600, color: p.fgSecondary)),
            ),
          ),
        ),
      ]),
    );

/// 移动端 Liquid Glass 浮层菜单通用选项行。
Widget ziBuildPopoverOption(
  ZiMobilePalette p, {
  required String icon,
  required String label,
  bool selected = false,
  bool danger = false,
  required VoidCallback onTap,
}) =>
    ZiSpringTap(
      onTap: onTap,
      pressDelta: 0.03,
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
        decoration: BoxDecoration(
          color: selected ? p.filterSelBg : const Color(0x00000000),
          borderRadius: BorderRadius.circular(11),
          border: Border.all(color: selected ? p.glassBorder : const Color(0x00000000), width: 0.8),
        ),
        child: Row(children: [
          ZiMobileIcon(icon, size: 14.5, color: danger ? const Color(0xFFEF4444) : (selected ? p.brand : p.fgSecondary)),
          const SizedBox(width: 8),
          Expanded(child: Text(label, style: TextStyle(fontSize: 12.8, fontWeight: selected ? FontWeight.w600 : FontWeight.w500, color: danger ? const Color(0xFFEF4444) : p.fg))),
          if (selected) ZiMobileIcon('check', size: 14, color: p.brand),
        ]),
      ),
    );
