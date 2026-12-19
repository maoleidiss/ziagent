import 'dart:async';

import 'package:flutter/widgets.dart';

import '../theme/design_tokens.g.dart';

class _HoverPaintTick extends ChangeNotifier {
  void touch() => notifyListeners();
}

class _ZiHoverScopeInherited extends InheritedWidget {
  const _ZiHoverScopeInherited({required this.state, required super.child});
  final ZiSlidingHoverScopeState state;

  @override
  bool updateShouldNotify(covariant _ZiHoverScopeInherited oldWidget) => oldWidget.state != state;
}

/// 共享指针跟踪磁吸滑轨高亮作用域：单一底层玻璃胶囊随指针在行间顺滑滑动，
/// 彻底消灭逐行 `AnimatedContainer` 滞后拖尾与黑白透明插值发灰闪烁。
class ZiSlidingHoverScope extends StatefulWidget {
  const ZiSlidingHoverScope({
    super.key,
    required this.palette,
    required this.child,
    this.radius = 8.0,
    this.lightFill = const Color(0x68FFFFFF),
    this.darkFill = const Color(0x16FFFFFF),
    this.showBorder = true,
  });

  final ZiDesignPalette palette;
  final Widget child;
  final double radius;
  final Color lightFill, darkFill;
  final bool showBorder;

  static ZiSlidingHoverScopeState? maybeOf(BuildContext context) =>
      context.getInheritedWidgetOfExactType<_ZiHoverScopeInherited>()?.state;

  @override
  State<ZiSlidingHoverScope> createState() => ZiSlidingHoverScopeState();
}

class ZiSlidingHoverScopeState extends State<ZiSlidingHoverScope> with TickerProviderStateMixin {
  late final AnimationController _moveCtrl;
  late final AnimationController _fadeCtrl;
  final _HoverPaintTick _tick = _HoverPaintTick();
  Object? _hoveredKey;
  bool _hoveredSelected = false;
  BuildContext? _hoveredRowCtx;
  EdgeInsets _hoveredInset = EdgeInsets.zero;
  Rect? _fromRect, _targetRect;
  bool _exitScheduled = false;
  bool _resyncScheduled = false;

  @override
  void initState() {
    super.initState();
    _moveCtrl = AnimationController(vsync: this, duration: const Duration(milliseconds: 85), value: 1.0)
      ..addListener(_tick.touch);
    _fadeCtrl = AnimationController(
      vsync: this,
      duration: const Duration(milliseconds: 55),
      reverseDuration: const Duration(milliseconds: 65),
    )
      ..addListener(_tick.touch)
      ..addStatusListener((st) {
        if (st == AnimationStatus.dismissed && _hoveredKey == null) {
          _hoveredRowCtx = null;
          _fromRect = null;
          _targetRect = null;
          _tick.touch();
        }
      });
  }

  @override
  void dispose() {
    _moveCtrl.dispose();
    _fadeCtrl.dispose();
    _tick.dispose();
    super.dispose();
  }

  Rect? get currentRect {
    if (_targetRect == null) return null;
    if (_fromRect == null || _moveCtrl.isCompleted) return _targetRect;
    return Rect.lerp(_fromRect, _targetRect, Curves.easeOutCubic.transform(_moveCtrl.value));
  }

  Rect? _measureRowRect(BuildContext rowCtx, EdgeInsets inset) {
    if (!mounted || !rowCtx.mounted) return null;
    final scopeRo = context.findRenderObject();
    final rowRo = rowCtx.findRenderObject();
    if (scopeRo is! RenderBox ||
        rowRo is! RenderBox ||
        !scopeRo.attached ||
        !rowRo.attached ||
        !scopeRo.hasSize ||
        !rowRo.hasSize) {
      return null;
    }
    var rect = rowRo.localToGlobal(Offset.zero, ancestor: scopeRo) & rowRo.size;
    if (inset != EdgeInsets.zero) rect = inset.deflateRect(rect);
    return rect.isEmpty ? null : rect;
  }

  /// 在绘制阶段同步当前悬停行布局完成后的真实几何位置，消除滚动夹紧/折叠展开/列表变更引起的飘移。
  void _syncLiveRect() {
    final rowCtx = _hoveredRowCtx;
    if (_hoveredKey == null || rowCtx == null) return;
    final live = _measureRowRect(rowCtx, _hoveredInset);
    if (live == null) return;
    if (_targetRect == null) {
      _fromRect = live;
      _targetRect = live;
      return;
    }
    if (_rectChanged(_targetRect!, live)) {
      if (!_moveCtrl.isAnimating) {
        _fromRect = live;
        _targetRect = live;
      } else {
        final dx = live.left - _targetRect!.left;
        final dy = live.top - _targetRect!.top;
        if (_fromRect != null) {
          _fromRect = _fromRect!.translate(dx, dy);
        }
        _targetRect = live;
      }
    }
  }

  void _scheduleResync() {
    if (_resyncScheduled || _hoveredKey == null || _hoveredRowCtx == null) return;
    _resyncScheduled = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _resyncScheduled = false;
      final rowCtx = _hoveredRowCtx;
      if (!mounted || _hoveredKey == null || rowCtx == null) return;
      final live = _measureRowRect(rowCtx, _hoveredInset);
      if (live == null) {
        clear();
        return;
      }
      if (_targetRect == null || _rectChanged(_targetRect!, live)) {
        _syncLiveRect();
        _tick.touch();
      }
    });
  }

  void updateRow(Object key, BuildContext rowCtx, {bool selected = false, EdgeInsets inset = EdgeInsets.zero}) {
    final rect = _measureRowRect(rowCtx, inset);
    if (rect == null) return;

    final hidden = _targetRect == null || _fadeCtrl.isDismissed || _fadeCtrl.value <= 0.04;
    if (hidden) {
      _fromRect = rect;
      _targetRect = rect;
      _moveCtrl.value = 1.0;
      _fadeCtrl.forward();
    } else if (_hoveredKey != key || _rectChanged(_targetRect!, rect)) {
      final cur = currentRect ?? rect;
      _fromRect = cur;
      _targetRect = rect;
      _moveCtrl.duration = Duration(milliseconds: (cur.top - rect.top).abs() > 140 ? 60 : 85);
      _moveCtrl.forward(from: 0.0);
      if (_fadeCtrl.status != AnimationStatus.forward && _fadeCtrl.value < 1.0) _fadeCtrl.forward();
    }
    _hoveredKey = key;
    _hoveredSelected = selected;
    _hoveredRowCtx = rowCtx;
    _hoveredInset = inset;
    _tick.touch();
  }

  void syncIfHovered(Object key, BuildContext rowCtx, {bool selected = false, EdgeInsets inset = EdgeInsets.zero}) {
    if (_hoveredKey != key || _hoveredSelected != selected) {
      updateRow(key, rowCtx, selected: selected, inset: inset);
      return;
    }
    _hoveredRowCtx = rowCtx;
    _hoveredInset = inset;
    final live = _measureRowRect(rowCtx, inset);
    if (live == null) return;
    if (_targetRect == null || _rectChanged(_targetRect!, live)) {
      _syncLiveRect();
      _tick.touch();
    }
  }

  static bool _rectChanged(Rect a, Rect b) =>
      (a.left - b.left).abs() > 0.5 ||
      (a.top - b.top).abs() > 0.5 ||
      (a.width - b.width).abs() > 0.5 ||
      (a.height - b.height).abs() > 0.5;

  void exitRow(Object key) {
    if (_hoveredKey != key) return;
    _hoveredKey = null;
    _hoveredRowCtx = null;
    if (_exitScheduled) return;
    _exitScheduled = true;
    scheduleMicrotask(() {
      _exitScheduled = false;
      if (mounted && _hoveredKey == null) {
        _fadeCtrl.animateBack(0.0, duration: const Duration(milliseconds: 48), curve: Curves.easeOut);
      }
    });
  }

  void clear() {
    _hoveredKey = null;
    _hoveredRowCtx = null;
    if (mounted) _fadeCtrl.animateBack(0.0, duration: const Duration(milliseconds: 50), curve: Curves.easeOut);
  }

  bool _onScroll(ScrollNotification n) {
    if (n.depth == 0 && _hoveredKey != null) {
      if (n is ScrollUpdateNotification && n.scrollDelta != null) {
        final delta = -n.scrollDelta!;
        if (delta.abs() > 0.01 && (_fromRect != null || _targetRect != null)) {
          _fromRect = _fromRect?.translate(0, delta);
          _targetRect = _targetRect?.translate(0, delta);
          _tick.touch();
          _scheduleResync();
        }
      } else if (n is ScrollMetricsNotification || n is ScrollEndNotification) {
        _scheduleResync();
      }
    }
    return false;
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final fill = p.isDark ? widget.darkFill : widget.lightFill;
    if (_hoveredKey != null && _hoveredRowCtx != null) {
      _scheduleResync();
    }
    return _ZiHoverScopeInherited(
      state: this,
      child: MouseRegion(
        onExit: (_) => clear(),
        child: ClipRect(
          child: Stack(
            fit: StackFit.passthrough,
            children: [
              Positioned.fill(
                child: IgnorePointer(
                  child: RepaintBoundary(
                    child: CustomPaint(
                      painter: _SlidingHoverPainter(
                        scope: this,
                        fadeAnim: _fadeCtrl,
                        tick: _tick,
                        isDark: p.isDark,
                        fillColor: fill,
                        radius: widget.radius,
                        showBorder: widget.showBorder,
                      ),
                    ),
                  ),
                ),
              ),
              NotificationListener<ScrollNotification>(onNotification: _onScroll, child: widget.child),
            ],
          ),
        ),
      ),
    );
  }
}

class _SlidingHoverPainter extends CustomPainter {
  _SlidingHoverPainter({
    required this.scope,
    required this.fadeAnim,
    required this.tick,
    required this.isDark,
    required this.fillColor,
    required this.radius,
    required this.showBorder,
  }) : super(repaint: tick);

  final ZiSlidingHoverScopeState scope;
  final Animation<double> fadeAnim;
  final Listenable tick;
  final bool isDark, showBorder;
  final Color fillColor;
  final double radius;

  @override
  void paint(Canvas canvas, Size size) {
    scope._syncLiveRect();
    final rect = scope.currentRect;
    final fade = Curves.easeOut.transform(fadeAnim.value);
    if (rect == null || fade <= 0.001) return;
    final rrect = RRect.fromRectAndRadius(rect, Radius.circular(radius));
    final fillAlpha = scope._hoveredSelected ? fillColor.a * 0.35 : fillColor.a;
    canvas.drawRRect(rrect, Paint()..color = fillColor.withValues(alpha: fillAlpha * fade));
    if (showBorder && !scope._hoveredSelected) {
      canvas.drawRRect(
        rrect.deflate(0.45),
        Paint()
          ..style = PaintingStyle.stroke
          ..strokeWidth = 0.9
          ..color = Color.fromRGBO(255, 255, 255, (isDark ? 0.14 : 0.62) * fade),
      );
    }
  }

  @override
  bool shouldRepaint(covariant _SlidingHoverPainter old) =>
      old.isDark != isDark || old.fillColor != fillColor || old.radius != radius || old.showBorder != showBorder;
}

/// 接入 [ZiSlidingHoverScope] 的列表项：保留同步按压缩放与右键菜单，无需逐行 `AnimatedContainer`。
class ZiSlidingHoverItem extends StatefulWidget {
  const ZiSlidingHoverItem({
    super.key,
    required this.hoverKey,
    required this.onTap,
    required this.builder,
    this.selected = false,
    this.onSecondaryTapUp,
    this.pressScale = 0.985,
    this.visualInset = EdgeInsets.zero,
  });

  final Object hoverKey;
  final bool selected;
  final VoidCallback? onTap;
  final GestureTapUpCallback? onSecondaryTapUp;
  final double? pressScale;
  final EdgeInsets visualInset;
  final Widget Function(BuildContext context, bool hovered, bool down) builder;

  @override
  State<ZiSlidingHoverItem> createState() => _ZiSlidingHoverItemState();
}

class _ZiSlidingHoverItemState extends State<ZiSlidingHoverItem> {
  bool _hovered = false;
  bool _down = false;
  ZiSlidingHoverScopeState? _scope;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _scope = ZiSlidingHoverScope.maybeOf(context);
  }

  void _syncEnter() {
    if (!_hovered) setState(() => _hovered = true);
    (_scope ?? ZiSlidingHoverScope.maybeOf(context))
        ?.updateRow(widget.hoverKey, context, selected: widget.selected, inset: widget.visualInset);
  }

  void _syncHover() {
    if (!_hovered) {
      _syncEnter();
      return;
    }
    (_scope ?? ZiSlidingHoverScope.maybeOf(context))
        ?.syncIfHovered(widget.hoverKey, context, selected: widget.selected, inset: widget.visualInset);
  }

  void _syncExit() {
    if (_hovered || _down) setState(() { _hovered = false; _down = false; });
    _scope?.exitRow(widget.hoverKey);
  }

  @override
  void didUpdateWidget(covariant ZiSlidingHoverItem oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (_hovered) {
      if (widget.hoverKey != oldWidget.hoverKey) _scope?.exitRow(oldWidget.hoverKey);
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && _hovered) {
          (_scope ?? ZiSlidingHoverScope.maybeOf(context))
              ?.syncIfHovered(widget.hoverKey, context, selected: widget.selected, inset: widget.visualInset);
        }
      });
    }
  }

  @override
  void dispose() {
    if (_hovered) _scope?.exitRow(widget.hoverKey);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final canTap = widget.onTap != null;
    final track = widget.pressScale != null;
    Widget content = widget.builder(context, _hovered, _down);
    if (track) {
      content = AnimatedScale(
        duration: _down ? Duration.zero : const Duration(milliseconds: 95),
        curve: Curves.easeOutCubic,
        scale: _down && canTap ? widget.pressScale! : 1.0,
        child: content,
      );
    }
    if (widget.visualInset != EdgeInsets.zero) {
      content = Padding(padding: widget.visualInset, child: content);
    }
    return MouseRegion(
      cursor: (canTap || widget.onSecondaryTapUp != null) ? SystemMouseCursors.click : SystemMouseCursors.basic,
      onEnter: (_) => _syncEnter(),
      onHover: (_) => _syncHover(),
      onExit: (_) => _syncExit(),
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: canTap ? widget.onTap : null,
        onTapDown: track && canTap ? (_) => setState(() => _down = true) : null,
        onTapUp: track && canTap ? (_) => setState(() => _down = false) : null,
        onTapCancel: track ? () => setState(() => _down = false) : null,
        onSecondaryTapUp: widget.onSecondaryTapUp,
        child: content,
      ),
    );
  }
}
