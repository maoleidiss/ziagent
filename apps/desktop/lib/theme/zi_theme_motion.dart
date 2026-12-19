part of 'zi_theme.dart';

/// 1:1 复刻 `core.js` `slideStageView`：双向水平位移 + 微倾角 + 弹性高度同步过渡。
class ZiStageSlideSwitcher extends StatefulWidget {
  const ZiStageSlideSwitcher({
    super.key,
    required this.viewKey,
    required this.direction,
    required this.child,
  });

  final Object viewKey;
  final int direction; // +1 forward, -1 back
  final Widget child;

  @override
  State<ZiStageSlideSwitcher> createState() => _ZiStageSlideSwitcherState();
}

class _ZiStageSlideSwitcherState extends State<ZiStageSlideSwitcher>
    with SingleTickerProviderStateMixin {
  late final AnimationController _ctrl;
  Widget? _outgoing;
  Object? _currentKey;
  late Widget _currentChild;
  int _dir = 1;

  @override
  void initState() {
    super.initState();
    _currentKey = widget.viewKey;
    _currentChild = widget.child;
    _ctrl = AnimationController(
      vsync: this,
      duration: const Duration(milliseconds: 220),
      value: 1.0,
    )..addStatusListener((st) {
        if (st == AnimationStatus.completed && mounted && _outgoing != null) {
          setState(() => _outgoing = null);
        }
      });
  }

  @override
  void didUpdateWidget(covariant ZiStageSlideSwitcher oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.viewKey != _currentKey) {
      _outgoing = _currentChild;
      _currentKey = widget.viewKey;
      _currentChild = widget.child;
      _dir = widget.direction >= 0 ? 1 : -1;
      _ctrl.forward(from: 0.0);
    } else {
      _currentChild = widget.child;
    }
  }

  @override
  void dispose() {
    _ctrl.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return AnimatedSize(
      duration: const Duration(milliseconds: 200),
      curve: ZiMotion.out,
      alignment: Alignment.bottomCenter,
      child: AnimatedBuilder(
        animation: _ctrl,
        builder: (context, _) {
          final t = _ctrl.value;
          final inCurve = ZiMotion.springUi.transform(t);
          final outT = (t / 0.72).clamp(0.0, 1.0);
          final outCurve = ZiMotion.out.transform(outT);
          Widget slideLayer(Widget child, double opacity, double dx, double angle, double scale) {
            final mat = (dx == 0.0 && angle == 0.0 && scale == 1.0)
                ? Matrix4.identity()
                : (Matrix4.identity()
                  ..translateByDouble(dx, 0.0, 0.0, 1.0)
                  ..rotateZ(angle)
                  ..scaleByDouble(scale, scale, 1.0, 1.0));
            return FadeTransition(
              opacity: AlwaysStoppedAnimation<double>(opacity.clamp(0.0, 1.0)),
              child: Transform(transform: mat, alignment: Alignment.center, child: child),
            );
          }

          return Stack(
            clipBehavior: Clip.none,
            alignment: Alignment.bottomCenter,
            children: [
              if (_outgoing != null)
                Positioned(
                  left: 0,
                  right: 0,
                  bottom: 0,
                  child: IgnorePointer(
                    child: slideLayer(_outgoing!, 1.0 - outCurve, -_dir * 22.0 * outCurve, -_dir * 0.024 * outCurve, 1.0 - 0.05 * outCurve),
                  ),
                ),
              slideLayer(_currentChild, t, _dir * 22.0 * (1.0 - inCurve), _dir * 0.024 * (1.0 - inCurve), 0.95 + 0.05 * inCurve),
            ],
          );
        },
      ),
    );
  }
}

/// 1:1 复刻 `.model-popover` / `.compose-flyout` / `.context-popover` 弹簧弹出与收起动画。
class ZiPopoverSpringEntrance extends StatefulWidget {
  const ZiPopoverSpringEntrance({
    super.key,
    required this.isOpen,
    this.alignment = Alignment.bottomRight,
    this.initialOffset = const Offset(6, 8),
    this.onClosed,
    required this.child,
  });

  final bool isOpen;
  final Alignment alignment;
  final Offset initialOffset;
  final VoidCallback? onClosed;
  final Widget child;

  @override
  State<ZiPopoverSpringEntrance> createState() => _ZiPopoverSpringEntranceState();
}

class _ZiPopoverSpringEntranceState extends State<ZiPopoverSpringEntrance>
    with SingleTickerProviderStateMixin {
  late final AnimationController _ctrl;

  @override
  void initState() {
    super.initState();
    _ctrl = AnimationController(
      vsync: this,
      duration: const Duration(milliseconds: 190),
      reverseDuration: const Duration(milliseconds: 120),
      value: widget.isOpen ? 1.0 : 0.0,
    )..addStatusListener((status) {
        if (!mounted) return;
        setState(() {});
        if (status == AnimationStatus.dismissed && !widget.isOpen) {
          widget.onClosed?.call();
        }
      });
  }

  @override
  void didUpdateWidget(covariant ZiPopoverSpringEntrance oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.isOpen != oldWidget.isOpen) {
      if (widget.isOpen) {
        _ctrl.forward();
      } else {
        _ctrl.reverse();
      }
    }
  }

  @override
  void dispose() {
    _ctrl.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    if (!widget.isOpen && _ctrl.isDismissed) {
      return const SizedBox.shrink();
    }
    return IgnorePointer(
      ignoring: !widget.isOpen,
      child: AnimatedBuilder(
        animation: _ctrl,
        builder: (context, child) {
          final isClosing = _ctrl.status == AnimationStatus.reverse;
          final curved = (isClosing ? ZiMotion.out : ZiMotion.springUi).transform(_ctrl.value);
          final opacity = (_ctrl.value * 1.35).clamp(0.0, 1.0);
          final scale = 0.92 + 0.08 * curved;
          final dx = widget.initialOffset.dx * (1.0 - curved);
          final dy = widget.initialOffset.dy * (1.0 - curved);
          final mat = _ctrl.isCompleted
              ? Matrix4.identity()
              : (Matrix4.identity()
                ..translateByDouble(dx, dy, 0.0, 1.0)
                ..scaleByDouble(scale, scale, 1.0, 1.0));
          return FadeTransition(
            opacity: AlwaysStoppedAnimation<double>(opacity),
            child: Transform(transform: mat, alignment: widget.alignment, child: child),
          );
        },
        child: widget.child,
      ),
    );
  }
}

/// 统一锚定悬浮弹层：集中封装 `OverlayPortal` + `CompositedTransformTarget/Follower` +
/// `TapRegion` + `ZiPopoverSpringEntrance`，自动在关闭动画完成后安全 `hide()`。
class ZiAnchoredPopover extends StatefulWidget {
  const ZiAnchoredPopover({
    super.key,
    required this.isOpen,
    required this.popoverBuilder,
    required this.child,
    this.controller,
    this.link,
    this.attachTarget = true,
    this.tapGroupId,
    this.wrapOuterTapRegion = true,
    this.targetAnchor = Alignment.topLeft,
    this.followerAnchor = Alignment.bottomLeft,
    this.offset = Offset.zero,
    this.entranceAlignment,
    this.initialOffset = const Offset(0, 6),
    this.onTapOutside,
    this.barrierDismissible = false,
    this.onBarrierTap,
    this.onClosed,
  });

  final bool isOpen;
  final WidgetBuilder popoverBuilder;
  final Widget child;
  final OverlayPortalController? controller;
  final LayerLink? link;
  final bool attachTarget;
  final Object? tapGroupId;
  final bool wrapOuterTapRegion;
  final Alignment targetAnchor;
  final Alignment followerAnchor;
  final Offset offset;
  final Alignment? entranceAlignment;
  final Offset initialOffset;
  final VoidCallback? onTapOutside;
  final bool barrierDismissible;
  final VoidCallback? onBarrierTap;
  final VoidCallback? onClosed;

  @override
  State<ZiAnchoredPopover> createState() => _ZiAnchoredPopoverState();
}

class _ZiAnchoredPopoverState extends State<ZiAnchoredPopover> {
  final OverlayPortalController _ownPortal = OverlayPortalController();
  final LayerLink _ownLink = LayerLink();
  final Object _ownTapGroup = Object();
  Widget? _lastContent;

  @override
  Widget build(BuildContext context) {
    final portalCtrl = widget.controller ?? _ownPortal;
    final effectiveLink = widget.link ?? _ownLink;
    final target = (widget.link == null || widget.attachTarget)
        ? CompositedTransformTarget(link: effectiveLink, child: widget.child)
        : widget.child;

    if (Overlay.maybeOf(context) == null) return target;

    if (widget.isOpen && !portalCtrl.isShowing) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && widget.isOpen && !portalCtrl.isShowing) {
          portalCtrl.show();
        }
      });
    }

    final tapGroup = widget.tapGroupId ?? _ownTapGroup;
    final portal = OverlayPortal(
      controller: portalCtrl,
      overlayChildBuilder: (ctx) {
        final content = widget.isOpen
            ? (_lastContent = widget.popoverBuilder(ctx))
            : (_lastContent ?? const SizedBox.shrink());
        final follower = Positioned(
          left: 0,
          top: 0,
          child: CompositedTransformFollower(
            link: effectiveLink,
            showWhenUnlinked: false,
            targetAnchor: widget.targetAnchor,
            followerAnchor: widget.followerAnchor,
            offset: widget.offset,
            child: TapRegion(
              groupId: tapGroup,
              child: ZiPopoverSpringEntrance(
                isOpen: widget.isOpen,
                alignment: widget.entranceAlignment ?? widget.followerAnchor,
                initialOffset: widget.initialOffset,
                onClosed: () {
                  _lastContent = null;
                  if (portalCtrl.isShowing && !widget.isOpen) {
                    portalCtrl.hide();
                    widget.onClosed?.call();
                  }
                },
                child: content,
              ),
            ),
          ),
        );
        if (!widget.barrierDismissible || !widget.isOpen) return follower;
        return Stack(
          children: [
            Positioned.fill(
              child: GestureDetector(
                behavior: HitTestBehavior.opaque,
                onTap: () => (widget.onBarrierTap ?? widget.onTapOutside)?.call(),
                onSecondaryTap: () => (widget.onBarrierTap ?? widget.onTapOutside)?.call(),
                child: const SizedBox.expand(),
              ),
            ),
            follower,
          ],
        );
      },
      child: target,
    );

    if (!widget.wrapOuterTapRegion) return portal;
    return TapRegion(
      groupId: tapGroup,
      onTapOutside: (_) {
        if (widget.isOpen) widget.onTapOutside?.call();
      },
      child: portal,
    );
  }
}

/// 1:1 复刻 `core.js` `animateCrossfade`：首次挂载温和滑入渐显。
class ZiCrossfadeEntrance extends StatelessWidget {
  const ZiCrossfadeEntrance({
    super.key,
    this.offsetY = 8.0,
    this.duration = const Duration(milliseconds: 190),
    required this.child,
  });

  final double offsetY;
  final Duration duration;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    return TweenAnimationBuilder<double>(
      tween: Tween(begin: 0.0, end: 1.0),
      duration: duration,
      curve: ZiMotion.enter,
      builder: (context, t, child) {
        final scale = 0.985 + 0.015 * t;
        final mat = t >= 1.0 ? Matrix4.identity() : (Matrix4.identity()..translateByDouble(0.0, offsetY * (1.0 - t), 0.0, 1.0)..scaleByDouble(scale, scale, 1.0, 1.0));
        return Opacity(opacity: t, child: Transform(transform: mat, alignment: Alignment.center, child: child));
      },
      child: child,
    );
  }
}

/// 平滑折叠展开容器（展开与收起均带高度滑缩与柔和淡入淡出，零静止 Ticker 开销）。
class ZiCollapsible extends StatefulWidget {
  const ZiCollapsible({
    super.key,
    required this.expanded,
    required this.child,
    this.duration = const Duration(milliseconds: 190),
    this.reverseDuration = const Duration(milliseconds: 160),
    this.curve = ZiMotion.out,
    this.initialValue,
    this.onSettled,
  });

  final bool expanded;
  final Widget child;
  final Duration duration;
  final Duration reverseDuration;
  final Curve curve;
  final double? initialValue;
  final VoidCallback? onSettled;

  @override
  State<ZiCollapsible> createState() => _ZiCollapsibleState();
}

class _ZiCollapsibleState extends State<ZiCollapsible>
    with SingleTickerProviderStateMixin {
  late final AnimationController _ctrl;
  late final CurvedAnimation _sizeAnim;
  late final CurvedAnimation _fadeAnim;

  @override
  void initState() {
    super.initState();
    final initVal = widget.initialValue ?? (widget.expanded ? 1.0 : 0.0);
    _ctrl = AnimationController(
      vsync: this,
      duration: widget.duration,
      reverseDuration: widget.reverseDuration,
      value: initVal,
    )..addStatusListener((status) {
        if (mounted && (status == AnimationStatus.dismissed || status == AnimationStatus.completed)) {
          setState(() {});
          widget.onSettled?.call();
        }
      });
    _sizeAnim = CurvedAnimation(parent: _ctrl, curve: widget.curve, reverseCurve: widget.curve);
    _fadeAnim = CurvedAnimation(parent: _ctrl, curve: Curves.easeOut, reverseCurve: Curves.easeIn);
    if (widget.initialValue != null) {
      if (widget.expanded && initVal < 1.0) {
        _ctrl.forward();
      } else if (!widget.expanded && initVal > 0.0) {
        _ctrl.reverse();
      }
    }
  }

  @override
  void didUpdateWidget(covariant ZiCollapsible oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.expanded != oldWidget.expanded) {
      if (widget.expanded) {
        _ctrl.forward();
      } else {
        _ctrl.reverse();
      }
    }
  }

  @override
  void dispose() {
    _fadeAnim.dispose();
    _sizeAnim.dispose();
    _ctrl.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    if (!widget.expanded && _ctrl.isDismissed) {
      return const SizedBox.shrink();
    }
    return ClipRect(
      child: IgnorePointer(
        ignoring: !widget.expanded,
        child: SizeTransition(
          sizeFactor: _sizeAnim,
          alignment: Alignment.topCenter,
          child: FadeTransition(
            opacity: _fadeAnim,
            child: widget.child,
          ),
        ),
      ),
    );
  }
}
