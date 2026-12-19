part of 'composer_bar.dart';

Widget _attachmentHoverSlide(double hoverOffsetY, Widget Function(bool hovered) builder) => ZiHoverTap(
      onTap: null,
      builder: (_, hovered, _) => AnimatedSlide(
        duration: const Duration(milliseconds: 185),
        curve: ZiMotion.springUi,
        offset: hovered ? Offset(0, hoverOffsetY) : Offset.zero,
        child: builder(hovered),
      ),
    );

BoxDecoration _attachmentBoxDeco(ZiDesignPalette p, bool hovered, double radius, {double idleAlpha = 0.88, double darkAlpha = 0.68}) =>
    ziMutedCardDeco(
      p,
      radius: radius,
      darkAlpha: darkAlpha,
      lightAlpha: idleAlpha,
      borderColor: p.glassBorder,
      boxShadow: [
        BoxShadow(
          color: p.ink.withValues(alpha: p.isDark ? 0.42 : (hovered ? 0.16 : 0.10)),
          blurRadius: hovered ? 24 : 18,
          spreadRadius: -4,
          offset: Offset(0, hovered ? 10 : 6),
        ),
      ],
    );

class _ImageAttachmentThumb extends StatelessWidget {
  const _ImageAttachmentThumb({
    required this.att,
    required this.palette,
    required this.lang,
    required this.orderIndex,
    required this.totalImages,
    required this.onRemove,
  });
  final PendingLocalAttachment att;
  final ZiDesignPalette palette;
  final String lang;
  final int orderIndex, totalImages;
  final VoidCallback onRemove;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return _attachmentHoverSlide(
      -0.045,
      (hovered) => AnimatedScale(
        duration: const Duration(milliseconds: 190),
        curve: ZiMotion.springUi,
        alignment: Alignment.bottomCenter,
        scale: hovered ? 1.035 : 1.0,
        child: Stack(
          clipBehavior: Clip.none,
          children: [
            AnimatedContainer(
              duration: const Duration(milliseconds: 190),
              curve: ZiMotion.out,
              width: 88, height: 88, padding: const EdgeInsets.all(3),
              decoration: _attachmentBoxDeco(p, hovered, 16, idleAlpha: 0.78, darkAlpha: 0.72),
              child: ClipRRect(
                borderRadius: BorderRadius.circular(13),
                child: Stack(
                  fit: StackFit.expand,
                  children: [
                    Image.memory(
                      att.imageBytes!,
                      fit: BoxFit.cover,
                      cacheWidth: 176,
                      errorBuilder: (_, _, _) => Center(child: ZiIcon('image', size: 24, color: p.muted)),
                    ),
                    if (totalImages >= 2)
                      Positioned(
                        left: 3.5, top: 3.5,
                        child: Container(
                          padding: const EdgeInsets.symmetric(horizontal: 4.5, vertical: 1),
                          decoration: BoxDecoration(color: const Color(0xCC141210), borderRadius: BorderRadius.circular(5)),
                          child: Text(
                            lang == 'en' ? '#$orderIndex' : '图$orderIndex',
                            style: const TextStyle(fontSize: 9.0, color: Color(0xFFFFFFFF), fontWeight: FontWeight.w700, height: 1.15),
                          ),
                        ),
                      ),
                    Positioned(
                      left: 3, right: 3, bottom: 3,
                      child: AnimatedOpacity(
                        duration: const Duration(milliseconds: 150),
                        opacity: hovered ? 1.0 : 0.0,
                        child: Container(
                          padding: const EdgeInsets.symmetric(horizontal: 4.5, vertical: 1.5),
                          decoration: BoxDecoration(color: const Color(0xB8141210), borderRadius: BorderRadius.circular(5)),
                          child: Text(att.title, maxLines: 1, overflow: TextOverflow.ellipsis, style: const TextStyle(fontSize: 9.2, color: Color(0xFFFFFFFF), fontWeight: FontWeight.w500)),
                        ),
                      ),
                    ),
                  ],
                ),
              ),
            ),
            Positioned(
              right: -4, top: -4,
              child: ZiHoverTap(
                onTap: onRemove,
                builder: (_, _, _) => Container(
                  width: 18, height: 18,
                  decoration: BoxDecoration(shape: BoxShape.circle, color: hovered ? p.danger : const Color(0xE6221E1A), border: Border.all(color: p.surface, width: 1.3)),
                  child: const Center(child: ZiIcon('close', size: 9.5, color: Color(0xFFFFFFFF), strokeWidth: 2.3)),
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _FileAttachmentChip extends StatelessWidget {
  const _FileAttachmentChip({required this.att, required this.palette, required this.lang, required this.onRemove});
  final PendingLocalAttachment att;
  final ZiDesignPalette palette;
  final String lang;
  final VoidCallback onRemove;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final spec = ziClassifyAttachmentSpec(
      kind: att.wireKind ?? att.kind,
      title: att.title,
      mediaType: att.mediaType,
      sizeBytes: att.sizeBytes,
      isPureBlack: p.presetId == 'pureBlack',
      lang: lang,
    );
    return _attachmentHoverSlide(
      -0.05,
      (hovered) => AnimatedContainer(
        duration: const Duration(milliseconds: 180),
        curve: ZiMotion.out,
        constraints: const BoxConstraints(minHeight: 38, maxWidth: 230),
        padding: const EdgeInsets.fromLTRB(5, 4, 6, 4),
        decoration: _attachmentBoxDeco(p, hovered, 11.5),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            Container(
              width: 28, height: 28,
              decoration: BoxDecoration(
                borderRadius: BorderRadius.circular(8),
                gradient: LinearGradient(begin: Alignment.topLeft, end: Alignment.bottomRight, colors: spec.colors),
                boxShadow: const [BoxShadow(color: Color(0x20000000), blurRadius: 5, offset: Offset(0, 1.5))],
              ),
              child: Center(
                child: spec.icon != null
                    ? ZiIcon(spec.icon!, size: 13.5, color: const Color(0xFFFFFFFF), strokeWidth: 2.0)
                    : Text(spec.tag, style: ZiTypography.mono(fontSize: 9.4, fontWeight: FontWeight.w700, color: const Color(0xFFFFFFFF))),
              ),
            ),
            const SizedBox(width: 7.5),
            Flexible(
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(att.title, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.5, fontWeight: FontWeight.w600, color: p.ink)),
                  Text(
                    att.textContent != null && att.textContent!.isNotEmpty ? (lang == 'en' ? 'Pasted text' : '粘贴的文本') : spec.sub,
                    maxLines: 1, overflow: TextOverflow.ellipsis, style: ZiTypography.mono(fontSize: 10.0, color: p.muted, lang: lang),
                  ),
                ],
              ),
            ),
            const SizedBox(width: 6),
            ZiHoverTap(
              onTap: onRemove,
              builder: (_, rmHovered, _) => AnimatedContainer(
                duration: const Duration(milliseconds: 55),
                curve: ZiMotion.out,
                width: 20, height: 20,
                decoration: BoxDecoration(shape: BoxShape.circle, color: rmHovered ? p.danger.withValues(alpha: 0.14) : p.danger.withValues(alpha: 0.0)),
                child: Center(child: ZiIcon('close', size: 12, color: rmHovered ? p.danger : p.muted)),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _ContextRingButton extends StatelessWidget {
  const _ContextRingButton({
    required this.session,
    required this.palette,
    required this.active,
    required this.onTap,
    this.onHoverEnter,
    this.onHoverExit,
  });

  final SessionStateView? session;
  final ZiDesignPalette palette;
  final bool active;
  final VoidCallback onTap;
  final VoidCallback? onHoverEnter;
  final VoidCallback? onHoverExit;

  @override
  Widget build(BuildContext context) {
    final used = session?.contextTokens ?? 0;
    final limit = session?.contextLimit ?? 0;
    final frac = limit > 0 ? (used / limit).clamp(0.0, 1.0) : 0.0;
    final ringCol = frac > 0.8 ? palette.danger : (frac > 0.55 ? palette.warn : (frac > 0.25 ? palette.brand : palette.ink.withValues(alpha: 0.62)));

    return ZiHoverTap(
      pressScale: 0.90,
      hoverScale: 1.07,
      onTap: onTap,
      onHoverChanged: (h) => h ? onHoverEnter?.call() : onHoverExit?.call(),
      builder: (_, _, _) => AnimatedContainer(
        duration: const Duration(milliseconds: 55),
        curve: ZiMotion.out,
        width: 24,
        height: 24,
        decoration: BoxDecoration(shape: BoxShape.circle, color: active ? palette.hover : palette.hover.withValues(alpha: 0.0), border: active ? Border.all(color: palette.brandRing) : null),
        child: Center(
          child: SizedBox(
            width: 14.5,
            height: 14.5,
            child: CustomPaint(
              painter: ZiContextRingPainter(pct: frac * 100.0, trackColor: palette.ink.withValues(alpha: palette.isDark ? 0.18 : 0.14), ringColor: ringCol, strokeWidth: 2.0),
            ),
          ),
        ),
      ),
    );
  }
}


class _ModelTriggerButton extends StatelessWidget {
  const _ModelTriggerButton({
    required this.modelName,
    required this.palette,
    required this.active,
    this.maxLabelWidth = 220.0,
    required this.onTap,
  });

  final String modelName;
  final ZiDesignPalette palette;
  final bool active;
  final double maxLabelWidth;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return ZiHoverTap(
      pressScale: 0.96,
      onTap: onTap,
      builder: (_, hovered, _) => Container(
        height: 26,
        padding: const EdgeInsets.symmetric(horizontal: 6),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            ConstrainedBox(
              constraints: BoxConstraints(maxWidth: maxLabelWidth),
              child: Text(
                modelName,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                strutStyle: const StrutStyle(fontSize: 11.8, height: 1.15, forceStrutHeight: true),
                style: ZiTypography.ui(
                  fontSize: 11.8,
                  height: 1.15,
                  fontWeight: FontWeight.w500,
                  color: hovered && !active ? p.brand : p.ink,
                  tabularFigures: true,
                ),
              ),
            ),
            const SizedBox(width: 3),
            ziAnimatedChevron(active, icon: 'down', size: 12, openTurns: 0.5, color: active ? p.brand : p.muted),
          ],
        ),
      ),
    );
  }
}

class _SendOrStopButton extends StatefulWidget {
  const _SendOrStopButton({
    required this.stopMode,
    this.isGoal = false,
    required this.enabled,
    required this.sendAnimSeq,
    required this.palette,
    required this.onTap,
  });

  final bool stopMode;
  final bool isGoal;
  final bool enabled;
  final int sendAnimSeq;
  final ZiDesignPalette palette;
  final VoidCallback onTap;

  @override
  State<_SendOrStopButton> createState() => _SendOrStopButtonState();
}

class _SendOrStopButtonState extends State<_SendOrStopButton> with SingleTickerProviderStateMixin {
  /// 整键球面周期与全局步进时钟 `ZiSteppedClock`（80ms/帧）的换算关系；
  /// 相位按步进时钟逐帧量化（见 build 处），周期 7s 与 C03 慢速观感一致。
  static const int _globePeriodMs = 7000;
  static const int _globeTickMs = 80;

  late final AnimationController _flyCtrl;
  final ZiSteppedAnimation _globeSpin = ZiSteppedAnimation(periodMs: _globePeriodMs);

  @override
  void initState() {
    super.initState();
    _flyCtrl = AnimationController(vsync: this, duration: const Duration(milliseconds: 320), value: 1.0);
    if (widget.stopMode) _globeSpin.start();
  }

  @override
  void didUpdateWidget(covariant _SendOrStopButton oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.sendAnimSeq != oldWidget.sendAnimSeq) _flyCtrl.forward(from: 0.0);
    // 球面只在运行（停止态）呈现：进入停止态启动、回到发送态停转并切回普通箭头钮。
    if (widget.stopMode != oldWidget.stopMode) {
      if (widget.stopMode) {
        _globeSpin.start();
      } else {
        _globeSpin.stop();
      }
    }
  }

  @override
  void dispose() {
    _flyCtrl.dispose();
    _globeSpin.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    return ZiHoverTap(
      enabled: widget.enabled,
      pressScale: 0.92,
      hoverScale: 1.05,
      scaleDuration: const Duration(milliseconds: 190),
      onTap: widget.onTap,
      builder: (_, hovered, _) {
        final fill = widget.stopMode
            ? p.surface.withValues(alpha: p.isDark ? 0.14 : 0.72)
            : (widget.enabled ? (hovered ? p.sendHover : p.sendBg) : p.ink.withValues(alpha: p.isDark ? 0.12 : 0.08));
        final lineColor = widget.stopMode ? p.ink : (widget.enabled ? p.sendFg : p.muted);
        return AnimatedContainer(
          duration: const Duration(milliseconds: 160),
          width: 26,
          height: 26,
          clipBehavior: Clip.antiAlias,
          decoration: BoxDecoration(
            shape: BoxShape.circle,
            // 发送态用纯色圆底；停止态透明底由球面 disc 填充，避免双层色块。
            color: widget.stopMode ? const Color(0x00000000) : fill,
            boxShadow: widget.enabled
                ? (hovered
                    ? [BoxShadow(color: p.isDark ? const Color(0x30000000) : const Color(0x1A292622), blurRadius: 14, offset: const Offset(0, 2))]
                    : (widget.isGoal ? [BoxShadow(color: p.brandRing, blurRadius: 10, spreadRadius: -1, offset: const Offset(0, 2))] : null))
                : null,
          ),
          child: AnimatedSwitcher(
            duration: const Duration(milliseconds: 160),
            switchInCurve: ZiMotion.springUi,
            switchOutCurve: ZiMotion.out,
            transitionBuilder: (child, anim) => FadeTransition(
              opacity: anim,
              child: ScaleTransition(scale: Tween<double>(begin: 0.8, end: 1.0).animate(anim), child: child),
            ),
            child: widget.stopMode
                ? KeyedSubtree(
                    key: const ValueKey('stop-sphere'),
                    child: AnimatedBuilder(
                      animation: _globeSpin,
                      builder: (_, _) {
                        // 相位按步进时钟逐帧量化（80ms 一格），慢速观感与 C03 一致。
                        final ticks = (_globeSpin.value * _globePeriodMs / _globeTickMs + 1e-9).floor();
                        final quantized = (ticks * _globeTickMs / _globePeriodMs) % 1.0;
                        return CustomPaint(
                          size: const Size.square(26),
                          painter: ZiMorphSpherePainter(phase: quantized * 6.28318530718, color: lineColor, fillColor: fill),
                        );
                      },
                    ),
                  )
                : KeyedSubtree(
                    key: const ValueKey('send-arrow'),
                    child: AnimatedBuilder(
                      animation: _flyCtrl,
                      builder: (context, child) {
                        final t = _flyCtrl.value;
                        double dy = 0, opacity = 1.0, scale = 1.0;
                        if (t < 0.45) {
                          final u = t / 0.45;
                          dy = -13.0 * u;
                          opacity = 1.0 - u;
                          scale = 1.0 - 0.16 * u;
                        } else if (t < 0.48) {
                          dy = 11.0;
                          opacity = 0.0;
                          scale = 0.84;
                        } else if (t < 1.0) {
                          final u = ZiMotion.springUi.transform(((t - 0.48) / 0.52).clamp(0.0, 1.0));
                          dy = 11.0 * (1.0 - u);
                          opacity = ((t - 0.48) / 0.35).clamp(0.0, 1.0);
                          scale = 0.84 + 0.16 * u;
                        } else if (hovered && widget.enabled) {
                          dy = -1.5;
                        }
                        return AnimatedSlide(
                          duration: const Duration(milliseconds: 220),
                          curve: ZiMotion.springUi,
                          offset: (hovered && widget.enabled && _flyCtrl.isCompleted) ? const Offset(0, -0.09) : Offset.zero,
                          child: Opacity(
                            opacity: opacity.clamp(0.0, 1.0),
                            child: Transform.translate(offset: Offset(0, dy), child: Transform.scale(scale: scale, child: child)),
                          ),
                        );
                      },
                      child: ZiIcon('arrow-up', size: 12.5, color: lineColor, strokeWidth: 2.1),
                    ),
                  ),
          ),
        );
      },
    );
  }
}

/// 停止按钮的粒子地球：灰点球面随步进时钟倾斜自转，中央小方块（带衬底）保留「停止」语义（仅忙碌时转）。
class _ComposerAddButton extends StatelessWidget {
  const _ComposerAddButton({required this.open, required this.palette, required this.onTap});

  final bool open;
  final ZiDesignPalette palette;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return ZiHoverTap(
      pressScale: 0.94,
      scaleDuration: const Duration(milliseconds: 160),
      onTap: onTap,
      builder: (_, hovered, _) => SizedBox(
        width: 26,
        height: 26,
        child: Center(
          child: AnimatedRotation(
            turns: open ? 0.375 : (hovered ? 0.25 : 0.0),
            duration: const Duration(milliseconds: 250),
            curve: ZiMotion.springUi,
            child: AnimatedScale(
              scale: open || hovered ? 1.06 : 1.0,
              duration: const Duration(milliseconds: 220),
              curve: ZiMotion.springUi,
              child: ZiIcon('plus', size: 14, color: open ? p.brand : (hovered ? p.ink : p.muted)),
            ),
          ),
        ),
      ),
    );
  }
}

/// 真实阻尼弹簧物理驱动的输入栏高度容器：
/// - 测量子级在不同状态（单行、多行、顶部模式行、附件架、展开/收起）下的精确自然高度；
/// - 基于 `SpringSimulation` 与 `AnimationController.unbounded` 保留当前位置与速度（连续动量），
///   确保快速连续换行、撤回或打断时无卡顿、无跳变；
/// - 以 `Alignment.bottomCenter` 锚定底部操作行，使顶边与上方星轨/Dock 同步平滑升降。
class _ComposerSpringSurface extends StatefulWidget {
  const _ComposerSpringSurface({
    required this.child,
  });

  final Widget child;

  @override
  State<_ComposerSpringSurface> createState() => _ComposerSpringSurfaceState();
}

class _ComposerSpringSurfaceState extends State<_ComposerSpringSurface>
    with SingleTickerProviderStateMixin {
  static final SpringDescription _kSpring = SpringDescription.withDampingRatio(
    mass: 1.0,
    stiffness: 430.0,
    ratio: 0.87,
  );

  late final AnimationController _ctrl;
  double? _targetH;

  @override
  void initState() {
    super.initState();
    _ctrl = AnimationController.unbounded(vsync: this);
  }

  @override
  void dispose() {
    _ctrl.dispose();
    super.dispose();
  }

  void _onChildHeightMeasured(double nextH) {
    if (_targetH == null) {
      _targetH = nextH;
      _ctrl.value = nextH;
      return;
    }
    if ((nextH - _targetH!).abs() <= 0.25) {
      return;
    }
    final current = _ctrl.value;
    final velocity = _ctrl.isAnimating ? _ctrl.velocity : 0.0;
    _targetH = nextH;
    if ((nextH - current).abs() <= 0.25 && velocity.abs() <= 1.0) {
      _ctrl.value = nextH;
      return;
    }
    final sim = SpringSimulation(
      _kSpring,
      current,
      nextH,
      velocity,
      tolerance: const Tolerance(distance: 0.25, velocity: 1.0),
    );
    _ctrl.animateWith(sim);
  }

  @override
  Widget build(BuildContext context) => _ComposerSpringRenderWidget(
        heightAnimation: _ctrl,
        alignment: Alignment.bottomCenter,
        onTargetHeightMeasured: _onChildHeightMeasured,
        child: widget.child,
      );
}

class _ComposerSpringRenderWidget extends SingleChildRenderObjectWidget {
  const _ComposerSpringRenderWidget({
    required this.heightAnimation,
    required this.alignment,
    required this.onTargetHeightMeasured,
    super.child,
  });

  final Animation<double> heightAnimation;
  final Alignment alignment;
  final ValueChanged<double> onTargetHeightMeasured;

  @override
  RenderObject createRenderObject(BuildContext context) => _RenderComposerSpringBox(
        heightAnimation,
        alignment,
        onTargetHeightMeasured,
      );

  @override
  void updateRenderObject(BuildContext context, covariant _RenderComposerSpringBox renderObject) {
    renderObject
      ..heightAnimation = heightAnimation
      ..alignment = alignment
      ..onTargetHeightMeasured = onTargetHeightMeasured;
  }
}

class _RenderComposerSpringBox extends RenderShiftedBox {
  _RenderComposerSpringBox(
    this._heightAnimation,
    this._alignment,
    this._onTargetHeightMeasured,
  ) : super(null);

  Animation<double> _heightAnimation;
  set heightAnimation(Animation<double> value) {
    if (identical(_heightAnimation, value)) return;
    if (attached) _heightAnimation.removeListener(_onHeightTick);
    _heightAnimation = value;
    if (attached) _heightAnimation.addListener(_onHeightTick);
    markNeedsLayout();
  }

  Alignment _alignment;
  set alignment(Alignment value) {
    if (_alignment == value) return;
    _alignment = value;
    markNeedsLayout();
  }

  ValueChanged<double> _onTargetHeightMeasured;
  set onTargetHeightMeasured(ValueChanged<double> value) {
    _onTargetHeightMeasured = value;
  }

  bool _inPerformLayout = false;

  void _onHeightTick() {
    if (!_inPerformLayout) markNeedsLayout();
  }

  @override
  void attach(PipelineOwner owner) {
    super.attach(owner);
    _heightAnimation.addListener(_onHeightTick);
  }

  @override
  void detach() {
    _heightAnimation.removeListener(_onHeightTick);
    super.detach();
  }

  @override
  double computeMinIntrinsicWidth(double height) => child?.getMinIntrinsicWidth(height) ?? 0.0;

  @override
  double computeMaxIntrinsicWidth(double height) => child?.getMaxIntrinsicWidth(height) ?? 0.0;

  @override
  double computeMinIntrinsicHeight(double width) => child?.getMinIntrinsicHeight(width) ?? 0.0;

  @override
  double computeMaxIntrinsicHeight(double width) => child?.getMaxIntrinsicHeight(width) ?? 0.0;

  @override
  void performLayout() {
    final c = child;
    if (c == null) {
      size = constraints.smallest;
      return;
    }
    final childConstraints = constraints.copyWith(minHeight: 0.0, maxHeight: double.infinity);
    c.layout(childConstraints, parentUsesSize: true);
    final targetH = c.size.height;
    _inPerformLayout = true;
    try {
      _onTargetHeightMeasured(targetH);
    } finally {
      _inPerformLayout = false;
    }
    final animH = _heightAnimation.value.isFinite ? math.max(0.0, _heightAnimation.value) : targetH;
    size = Size(constraints.constrainWidth(c.size.width), constraints.constrainHeight(animH));
    final childData = c.parentData! as BoxParentData;
    childData.offset = _alignment.alongOffset(Offset(size.width - c.size.width, size.height - c.size.height));
  }

  @override
  bool hitTestChildren(BoxHitTestResult result, {required Offset position}) {
    if (!size.contains(position)) return false;
    return super.hitTestChildren(result, position: position);
  }

  @override
  void paint(PaintingContext context, Offset offset) {
    final c = child;
    if (c == null) return;
    if (size.height < c.size.height - 0.1 || size.width < c.size.width - 0.1) {
      context.pushClipRect(needsCompositing, offset, Offset.zero & size, super.paint);
    } else {
      super.paint(context, offset);
    }
  }
}

/// 模式标签在「单行内联前置」与「多行顶部独行」之间切换时的弹簧轨迹滑移过渡。
class _ModeTagPhysicsGlide extends StatefulWidget {
  const _ModeTagPhysicsGlide({
    required this.glideSeq,
    required this.fromOffset,
    required this.child,
  });

  final int glideSeq;
  final Offset fromOffset;
  final Widget child;

  @override
  State<_ModeTagPhysicsGlide> createState() => _ModeTagPhysicsGlideState();
}

class _ModeTagPhysicsGlideState extends State<_ModeTagPhysicsGlide>
    with SingleTickerProviderStateMixin {
  static final SpringDescription _kGlideSpring = SpringDescription.withDampingRatio(
    mass: 1.0,
    stiffness: 480.0,
    ratio: 0.85,
  );

  late final AnimationController _ctrl;

  @override
  void initState() {
    super.initState();
    _ctrl = AnimationController.unbounded(vsync: this, value: 1.0);
    if (widget.glideSeq > 0) _runGlide();
  }

  @override
  void didUpdateWidget(covariant _ModeTagPhysicsGlide oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.glideSeq != oldWidget.glideSeq && widget.glideSeq > 0) _runGlide();
  }

  void _runGlide() {
    final v = _ctrl.isAnimating ? _ctrl.velocity : 0.0;
    _ctrl.value = 0.0;
    _ctrl.animateWith(
      SpringSimulation(
        _kGlideSpring,
        0.0,
        1.0,
        v.clamp(-2.0, 2.0),
        tolerance: const Tolerance(distance: 0.002, velocity: 0.01),
      ),
    );
  }

  @override
  void dispose() {
    _ctrl.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return AnimatedBuilder(
      animation: _ctrl,
      builder: (context, child) {
        final t = _ctrl.value;
        if (!_ctrl.isAnimating && (t - 1.0).abs() <= 0.001) return child!;
        final rem = 1.0 - t;
        final scale = (0.94 + 0.06 * t).clamp(0.90, 1.03);
        final opacity = (t / 0.40).clamp(0.0, 1.0);
        return Opacity(
          opacity: opacity,
          child: Transform.translate(
            offset: Offset(widget.fromOffset.dx * rem, widget.fromOffset.dy * rem),
            child: Transform.scale(scale: scale, alignment: Alignment.centerLeft, child: child),
          ),
        );
      },
      child: widget.child,
    );
  }
}
