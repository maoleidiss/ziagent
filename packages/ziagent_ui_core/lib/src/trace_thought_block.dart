part of 'trace_timeline.dart';

typedef ZiTraceIconBuilder = Widget Function(String name, double size, Color color);
typedef ZiTraceChevronBuilder = Widget Function(bool open, double size, Color color);
typedef ZiTraceHoverBuilder = Widget Function({
  required bool enabled,
  required double pressScale,
  required VoidCallback? onTap,
  required Widget Function(bool hovered) builder,
});
typedef ZiTraceMonoStyleBuilder = TextStyle Function({
  required double fontSize,
  FontWeight? fontWeight,
  required Color color,
  double? height,
});

class _ThoughtDragScrollBehavior extends ScrollBehavior {
  const _ThoughtDragScrollBehavior();

  @override
  Set<PointerDeviceKind> get dragDevices => const {
        PointerDeviceKind.touch,
        PointerDeviceKind.mouse,
        PointerDeviceKind.stylus,
        PointerDeviceKind.trackpad,
      };

  @override
  Widget buildScrollbar(
    BuildContext context,
    Widget child,
    ScrollableDetails details,
  ) =>
      child;
}

class _TraceThoughtBlock extends StatefulWidget {
  const _TraceThoughtBlock({
    super.key,
    required this.palette,
    required this.fontScale,
    required this.spinAnimation,
    required this.thought,
    required this.isRunning,
    required this.isOpen,
    this.elapsedMs,
    required this.activeColor,
    required this.settledColor,
    required this.metaColor,
    required this.railColor,
    required this.hoverWash,
    required this.onToggle,
    this.iconBuilder,
    this.chevronBuilder,
    this.hoverBuilder,
    this.monoStyleBuilder,
    this.selectionWrapper,
    this.showScrollbar = false,
  });

  final ZiUiPalette palette;
  final double fontScale;
  final Animation<double> spinAnimation;
  final String thought;
  final bool isRunning;
  final bool isOpen;
  final int? elapsedMs;
  final Color activeColor, settledColor, metaColor, railColor, hoverWash;
  final VoidCallback onToggle;
  final ZiTraceIconBuilder? iconBuilder;
  final ZiTraceChevronBuilder? chevronBuilder;
  final ZiTraceHoverBuilder? hoverBuilder;
  final ZiTraceMonoStyleBuilder? monoStyleBuilder;
  final Widget Function(Widget child)? selectionWrapper;
  final bool showScrollbar;

  @override
  State<_TraceThoughtBlock> createState() => _TraceThoughtBlockState();
}

class _TraceThoughtBlockState extends State<_TraceThoughtBlock> {
  final ScrollController _scrollCtrl = ScrollController();
  bool _followBottom = true;
  bool _programmaticScroll = false;
  bool _canScroll = false;
  bool _showTopFade = false;
  bool _showBottomFade = false;
  bool _dragging = false;
  bool _bodyHovered = false;
  bool _scrollScheduled = false;

  @override
  void initState() {
    super.initState();
    _followBottom = widget.isRunning;
    if (widget.isOpen) _scheduleSyncMetrics(scrollToBottom: widget.isRunning);
  }

  @override
  void didUpdateWidget(covariant _TraceThoughtBlock oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.isRunning && !oldWidget.isRunning) {
      _followBottom = true;
    }
    if (widget.isOpen && !oldWidget.isOpen) {
      _followBottom = widget.isRunning;
      _scheduleSyncMetrics(scrollToBottom: widget.isRunning);
    } else if (widget.isOpen &&
        (widget.thought != oldWidget.thought ||
            widget.isRunning != oldWidget.isRunning)) {
      _scheduleSyncMetrics(scrollToBottom: widget.isRunning && _followBottom);
    } else if (!widget.isOpen && oldWidget.isOpen) {
      _canScroll = false;
      _showTopFade = false;
      _showBottomFade = false;
    }
  }

  @override
  void dispose() {
    _scrollCtrl.dispose();
    super.dispose();
  }

  void _scheduleSyncMetrics({required bool scrollToBottom}) {
    if (_scrollScheduled) return;
    _scrollScheduled = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _scrollScheduled = false;
      if (!mounted || !widget.isOpen || !_scrollCtrl.hasClients) return;
      final pos = _scrollCtrl.position;
      if (scrollToBottom && pos.maxScrollExtent > 0) {
        final target = pos.maxScrollExtent;
        if ((target - pos.pixels).abs() > 1.0) {
          _programmaticScroll = true;
          _scrollCtrl.jumpTo(target);
          _programmaticScroll = false;
        }
      }
      _refreshFadeState(pos);
    });
  }

  void _refreshFadeState(ScrollMetrics metrics) {
    final nextCan = metrics.maxScrollExtent > 2.0;
    final nextTop = nextCan && metrics.pixels > 3.0;
    final nextBot = nextCan && metrics.pixels < metrics.maxScrollExtent - 3.0;
    if (nextCan != _canScroll ||
        nextTop != _showTopFade ||
        nextBot != _showBottomFade) {
      setState(() {
        _canScroll = nextCan;
        _showTopFade = nextTop;
        _showBottomFade = nextBot;
      });
    }
  }

  bool _onScrollNotification(ScrollNotification n) {
    if (_programmaticScroll) return false;
    _refreshFadeState(n.metrics);
    if (n is ScrollUpdateNotification) {
      final dist = n.metrics.maxScrollExtent - n.metrics.pixels;
      final delta = n.scrollDelta ?? 0.0;
      if (delta < -0.5 || (n.dragDetails != null && dist > 16.0)) {
        if (_followBottom) setState(() => _followBottom = false);
      } else if (dist <= 6.0 && !_followBottom) {
        setState(() => _followBottom = true);
      }
    } else if (n is UserScrollNotification) {
      final dist = n.metrics.maxScrollExtent - n.metrics.pixels;
      if (n.direction == ScrollDirection.forward && dist > 8.0) {
        if (_followBottom) setState(() => _followBottom = false);
      } else if (n.direction == ScrollDirection.reverse &&
          dist <= 8.0 &&
          !_followBottom) {
        setState(() => _followBottom = true);
      }
    }
    return false;
  }

  void _jumpLatest() {
    if (!_scrollCtrl.hasClients) return;
    _followBottom = true;
    _programmaticScroll = true;
    _scrollCtrl
        .animateTo(
          _scrollCtrl.position.maxScrollExtent,
          duration: const Duration(milliseconds: 140),
          curve: const Cubic(0.20, 0.96, 0.30, 1.0),
        )
        .whenComplete(() {
      _programmaticScroll = false;
      if (mounted && _scrollCtrl.hasClients) {
        _refreshFadeState(_scrollCtrl.position);
      }
    });
  }

  TextStyle _mono(double size, Color color) => widget.monoStyleBuilder != null
      ? widget.monoStyleBuilder!(fontSize: size, color: color)
      : TextStyle(fontFamily: 'monospace', fontSize: size, color: color);

  Widget _icon(String name, double size, Color color) => widget.iconBuilder != null
      ? widget.iconBuilder!(name, size, color)
      : _TraceGlyph(name, size: size, color: color);

  Widget _chevron(bool open, double size, Color color) =>
      widget.chevronBuilder != null
          ? widget.chevronBuilder!(open, size, color)
          : _TraceAnimatedChevron(open: open, size: size, color: color);

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final bodyText = widget.thought.trim();
    final headline = _cleanThoughtHeadline(bodyText);
    final branchLabel = widget.isRunning ? '正在思考' : '思考完成';
    final hasBody = bodyText.isNotEmpty;
    final maxH = (164.0 * widget.fontScale.clamp(0.9, 1.25)).roundToDouble();
    final fadeBase = p.resolvedPaper.withValues(alpha: p.isDark ? 0.92 : 0.94);

    Widget buildHeader(bool hovered) {
      final rowColor = (widget.isRunning || hovered || widget.isOpen)
          ? widget.activeColor
          : widget.settledColor;
      final metaCol = hovered ? widget.settledColor : widget.metaColor;
      final titleStyle = TextStyle(
        fontSize: 11.9 * widget.fontScale,
        fontWeight: FontWeight.w500,
        color: rowColor,
        height: 1.35,
      );
      final topicStyle =
          titleStyle.copyWith(fontWeight: FontWeight.w400, color: metaCol);
      final row = Row(
        children: [
          widget.isRunning
              ? ZiRadialSpinner(
                  animation: widget.spinAnimation,
                  color: widget.activeColor,
                  size: 12.5,
                )
              : _icon('brain', 12.5, hovered ? widget.activeColor : metaCol),
          const SizedBox(width: 7),
          if (widget.isRunning)
            _MistShimmer(
              animation: widget.spinAnimation,
              baseColor: widget.settledColor,
              highlightColor: widget.activeColor,
              text: branchLabel,
              style: titleStyle,
            )
          else
            Text(branchLabel, style: titleStyle),
          if (widget.isRunning && hasBody) ...[
            Text(' · ', style: topicStyle),
            Expanded(child: _LiveThoughtTicker(text: bodyText, style: topicStyle)),
          ] else if (!widget.isRunning && headline.isNotEmpty) ...[
            Text(' · ', style: topicStyle),
            Expanded(
              child: Text(
                headline,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: topicStyle,
              ),
            ),
          ] else
            const Spacer(),
          if (widget.elapsedMs != null && widget.elapsedMs! > 0) ...[
            const SizedBox(width: 6),
            ZiHopNumber(
              text: ziFormatDuration(widget.elapsedMs!, tenthsBelowMinute: true),
              style: _mono(10.4, metaCol),
            ),
          ],
          if (hasBody) ...[
            const SizedBox(width: 5),
            _chevron(widget.isOpen, 11.5, metaCol),
          ],
        ],
      );
      if (widget.hoverBuilder == null) {
        return Padding(
          padding: const EdgeInsets.symmetric(vertical: 3.5),
          child: row,
        );
      }
      return AnimatedContainer(
        duration: const Duration(milliseconds: 55),
        curve: const Cubic(0.23, 1.0, 0.32, 1.0),
        padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 3.5),
        transform: Matrix4.translationValues(-6, 0, 0),
        decoration: BoxDecoration(
          color: hovered && hasBody
              ? widget.hoverWash
              : widget.hoverWash.withValues(alpha: 0.0),
          borderRadius: BorderRadius.circular(6),
        ),
        child: row,
      );
    }

    final headerWidget = widget.hoverBuilder != null
        ? widget.hoverBuilder!(
            enabled: hasBody,
            pressScale: hasBody ? 0.992 : 1.0,
            onTap: hasBody ? widget.onToggle : null,
            builder: buildHeader,
          )
        : GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTap: hasBody ? widget.onToggle : null,
            child: buildHeader(false),
          );

    final thoughtBody = Text(
      widget.isRunning ? '$bodyText ▍' : bodyText,
      style: TextStyle(
        fontSize: 11.5 * widget.fontScale,
        height: 1.56,
        color: widget.settledColor,
      ),
    );
    Widget scrollChild = SingleChildScrollView(
      controller: _scrollCtrl,
      physics: const ClampingScrollPhysics(),
      padding: EdgeInsets.only(
        right: _canScroll ? (widget.showScrollbar ? 10 : 8) : 2,
        top: 1,
        bottom: 2,
      ),
      child: widget.selectionWrapper?.call(thoughtBody) ?? thoughtBody,
    );
    if (widget.showScrollbar) {
      scrollChild = RawScrollbar(
        controller: _scrollCtrl,
        thumbVisibility: _canScroll && (_bodyHovered || _dragging),
        thickness: 3.0,
        radius: const Radius.circular(999),
        thumbColor: widget.metaColor.withValues(alpha: 0.45),
        padding: const EdgeInsets.symmetric(vertical: 2),
        child: scrollChild,
      );
    }

    final fadeRight = widget.showScrollbar ? 8.0 : 6.0;
    Widget buildJumpChip(bool hovered) => Container(
          padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
          decoration: BoxDecoration(
            color: p.surface.withValues(alpha: p.isDark ? 0.88 : 0.94),
            borderRadius: BorderRadius.circular(999),
            border: Border.all(
              color: hovered ? p.fg.withValues(alpha: 0.34) : (widget.showScrollbar ? p.resolvedLine : p.borderSoft),
            ),
          ),
          child: Text(
            '↓ 最新',
            style: TextStyle(
              fontSize: 10.0 * widget.fontScale,
              fontWeight: FontWeight.w600,
              color: hovered ? p.fg : widget.settledColor,
            ),
          ),
        );

    Widget stackArea = Stack(
      children: [
        scrollChild,
        if (_showTopFade)
          Positioned(
            left: 0,
            right: fadeRight,
            top: 0,
            height: 14,
            child: IgnorePointer(
              child: DecoratedBox(
                decoration: BoxDecoration(
                  gradient: LinearGradient(
                    begin: Alignment.topCenter,
                    end: Alignment.bottomCenter,
                    colors: [fadeBase, fadeBase.withValues(alpha: 0.0)],
                  ),
                ),
              ),
            ),
          ),
        if (_showBottomFade)
          Positioned(
            left: 0,
            right: fadeRight,
            bottom: 0,
            height: 16,
            child: IgnorePointer(
              child: DecoratedBox(
                decoration: BoxDecoration(
                  gradient: LinearGradient(
                    begin: Alignment.bottomCenter,
                    end: Alignment.topCenter,
                    colors: [fadeBase, fadeBase.withValues(alpha: 0.0)],
                  ),
                ),
              ),
            ),
          ),
        if (widget.isRunning && _canScroll && !_followBottom)
          Positioned(
            right: widget.showScrollbar ? 10 : 8,
            bottom: 4,
            child: widget.hoverBuilder != null
                ? widget.hoverBuilder!(
                    enabled: true,
                    pressScale: 0.95,
                    onTap: _jumpLatest,
                    builder: buildJumpChip,
                  )
                : GestureDetector(onTap: _jumpLatest, child: buildJumpChip(false)),
          ),
      ],
    );

    if (widget.showScrollbar) {
      stackArea = MouseRegion(
        onEnter: (_) => setState(() => _bodyHovered = true),
        onExit: (_) => setState(() => _bodyHovered = false),
        cursor: _canScroll
            ? (_dragging ? SystemMouseCursors.grabbing : SystemMouseCursors.grab)
            : MouseCursor.defer,
        child: Listener(
          onPointerDown: (_) {
            if (_canScroll && !_dragging) setState(() => _dragging = true);
          },
          onPointerUp: (_) {
            if (_dragging) setState(() => _dragging = false);
          },
          onPointerCancel: (_) {
            if (_dragging) setState(() => _dragging = false);
          },
          child: stackArea,
        ),
      );
    }

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        headerWidget,
        AnimatedSize(
          duration: const Duration(milliseconds: 185),
          curve: const Cubic(0.20, 0.96, 0.30, 1.0),
          alignment: Alignment.topCenter,
          child: widget.isOpen && hasBody
              ? Container(
                  margin: const EdgeInsets.fromLTRB(5.75, 2, 0, 5),
                  padding: const EdgeInsets.fromLTRB(12.75, 1, 0, 2),
                  decoration: BoxDecoration(
                    border: Border(
                      left: BorderSide(color: widget.railColor, width: 1.0),
                    ),
                  ),
                  child: ConstrainedBox(
                    constraints: BoxConstraints(maxHeight: maxH),
                    child: ScrollConfiguration(
                      behavior: const _ThoughtDragScrollBehavior(),
                      child: NotificationListener<ScrollNotification>(
                        onNotification: _onScrollNotification,
                        child: stackArea,
                      ),
                    ),
                  ),
                )
              : const SizedBox.shrink(),
        ),
      ],
    );
  }
}

class _LiveThoughtTicker extends StatefulWidget {
  const _LiveThoughtTicker({required this.text, required this.style});

  final String text;
  final TextStyle style;

  @override
  State<_LiveThoughtTicker> createState() => _LiveThoughtTickerState();
}

class _LiveThoughtTickerState extends State<_LiveThoughtTicker>
    with SingleTickerProviderStateMixin {
  late final AnimationController _flipCtrl;
  String _currentLine = '';
  String? _outgoingLine;
  int _lastParagraphCount = 0;
  int _lastTailLineCount = 0;
  double _lastMeasuredWidth = -1;
  String _lastNormalizedText = '';

  @override
  void initState() {
    super.initState();
    _flipCtrl = AnimationController(
      vsync: this,
      duration: const Duration(milliseconds: 190),
    )..addStatusListener((st) {
        if (st == AnimationStatus.completed &&
            mounted &&
            _outgoingLine != null) {
          setState(() => _outgoingLine = null);
        }
      });
  }

  @override
  void dispose() {
    _flipCtrl.dispose();
    super.dispose();
  }

  static final _wsRunRe = RegExp(r'\s+');
  static String _cleanLineForTicker(String raw) =>
      _stripThoughtMd(raw).replaceAll(_wsRunRe, ' ').trim();

  /// O(N) 反向扫描末段非空思考文本并顺便统计非空行数量，避免对全量历史逐行编译/执行正则。
  static ({int count, String last}) _extractLastParagraph(String raw) {
    if (raw.isEmpty) return (count: 0, last: '');
    var count = 0;
    String? lastLine;
    var end = raw.length;
    for (var i = raw.length - 1; i >= -1; i--) {
      if (i == -1 || raw.codeUnitAt(i) == 10) {
        final start = i + 1;
        if (end > start) {
          var s = start;
          var e = end;
          while (s < e && raw.codeUnitAt(s) <= 32) {
            s++;
          }
          while (e > s && raw.codeUnitAt(e - 1) <= 32) {
            e--;
          }
          if (e > s) {
            if (lastLine == null) {
              final cleaned = _cleanLineForTicker(raw.substring(s, e));
              if (cleaned.isNotEmpty) {
                lastLine = cleaned;
                count++;
              }
            } else {
              count++;
            }
          }
        }
        end = i;
      }
    }
    return (count: count, last: lastLine ?? '');
  }

  static List<String> _measureVisualLines(
    String text,
    TextStyle style,
    double maxWidth,
  ) {
    if (text.isEmpty || maxWidth <= 24) return text.isEmpty ? const [] : [text];
    final tp = TextPainter(
      text: TextSpan(text: text, style: style),
      textDirection: TextDirection.ltr,
      textScaler: TextScaler.noScaling,
    )..layout(maxWidth: maxWidth);
    final out = <String>[];
    var offset = 0;
    while (offset < text.length) {
      final range = tp.getLineBoundary(TextPosition(offset: offset));
      if (range.end <= offset) {
        offset++;
        continue;
      }
      final seg = text.substring(range.start, range.end).trimRight();
      if (seg.isNotEmpty) out.add(seg);
      offset = range.end;
      while (offset < text.length &&
          (text.codeUnitAt(offset) == 10 || text.codeUnitAt(offset) == 13)) {
        offset++;
      }
    }
    tp.dispose();
    return out;
  }

  void _syncLines(double maxWidth) {
    final widthChanged = (_lastMeasuredWidth - maxWidth).abs() > 6.0;
    final textChanged = widget.text != _lastNormalizedText;
    if (!widthChanged && !textChanged) return;

    final extracted = _extractLastParagraph(widget.text);
    final pCount = extracted.count;
    final tailPara = extracted.last;
    final tailVisual = _measureVisualLines(tailPara, widget.style, maxWidth);
    final lCount = tailVisual.length;
    final nextLine = tailVisual.isEmpty ? '' : tailVisual.last;

    final advancedLine = !widthChanged &&
        _currentLine.isNotEmpty &&
        nextLine.isNotEmpty &&
        nextLine != _currentLine &&
        (pCount > _lastParagraphCount ||
            (pCount == _lastParagraphCount && lCount > _lastTailLineCount));

    _lastNormalizedText = widget.text;
    _lastMeasuredWidth = maxWidth;
    _lastParagraphCount = pCount;
    _lastTailLineCount = lCount;

    if (advancedLine) {
      _outgoingLine = _currentLine;
      _currentLine = nextLine;
      _flipCtrl.forward(from: 0.0);
    } else {
      _currentLine = nextLine;
      if (widthChanged) _outgoingLine = null;
    }
  }

  @override
  Widget build(BuildContext context) {
    final lineH = (widget.style.fontSize ?? 11.9) * (widget.style.height ?? 1.35);
    return LayoutBuilder(
      builder: (context, box) {
        final w = box.maxWidth.isFinite ? box.maxWidth : 240.0;
        _syncLines(w);
        if (_currentLine.isEmpty) return SizedBox(height: lineH);
        return SizedBox(
          height: lineH,
          child: ClipRect(
            child: AnimatedBuilder(
              animation: _flipCtrl,
              builder: (_, _) {
                final t = _flipCtrl.isAnimating
                    ? const Cubic(0.20, 0.96, 0.30, 1.0).transform(_flipCtrl.value)
                    : 1.0;
                return Stack(
                  alignment: Alignment.centerLeft,
                  children: [
                    if (_outgoingLine != null && _flipCtrl.isAnimating)
                      Transform.translate(
                        offset: Offset(0, -lineH * t),
                        child: Opacity(
                          opacity: (1.0 - t).clamp(0.0, 1.0),
                          child: Text(
                            _outgoingLine!,
                            maxLines: 1,
                            overflow: TextOverflow.clip,
                            softWrap: false,
                            style: widget.style,
                          ),
                        ),
                      ),
                    Transform.translate(
                      offset: Offset(
                          0, _flipCtrl.isAnimating ? lineH * (1.0 - t) : 0.0),
                      child: Opacity(
                        opacity: _flipCtrl.isAnimating ? t.clamp(0.0, 1.0) : 1.0,
                        child: Text(
                          _currentLine,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          softWrap: false,
                          style: widget.style,
                        ),
                      ),
                    ),
                  ],
                );
              },
            ),
          ),
        );
      },
    );
  }
}

final _thoughtHeadingRe = RegExp(r'^#{1,6}\s*');
final _thoughtBulletRe = RegExp(r'^[\-\*•]\s+');
final _thoughtOrderedRe = RegExp(r'^\d+\.\s+');

String _stripThoughtMd(String raw) => raw
    .replaceAll(_thoughtHeadingRe, '')
    .replaceAll(_thoughtBulletRe, '')
    .replaceAll(_thoughtOrderedRe, '')
    .replaceAll('**', '')
    .replaceAll('__', '')
    .replaceAll('`', '');

String _cleanThoughtHeadline(String raw) {
  final trimmed = raw.trim();
  if (trimmed.isEmpty) return '';
  final lines = trimmed.split('\n').map((l) => l.trim()).where((l) => l.isNotEmpty);
  if (lines.isEmpty) return '';
  var first = _stripThoughtMd(lines.first).trim();
  return first.runes.length > 52 ? '${String.fromCharCodes(first.runes.take(51))}…' : first;
}

class _MistShimmer extends StatelessWidget {
  const _MistShimmer({required this.animation, required this.baseColor, required this.highlightColor, required this.text, required this.style, this.maxLines, this.overflow});

  final Animation<double> animation;
  final Color baseColor, highlightColor;
  final String text;
  final TextStyle style;
  final int? maxLines;
  final TextOverflow? overflow;

  @override
  Widget build(BuildContext context) => RepaintBoundary(
        child: AnimatedBuilder(
          animation: animation,
          builder: (_, _) {
            final wave = 0.5 - 0.5 * math.cos(animation.value * math.pi * 2);
            final weight = 0.16 + 0.44 * wave;
            return Text(text, maxLines: maxLines, overflow: overflow, style: style.copyWith(color: Color.lerp(baseColor, highlightColor, weight)));
          },
        ),
      );
}

class _TraceAnimatedChevron extends StatelessWidget {
  const _TraceAnimatedChevron({required this.open, required this.size, required this.color});

  final bool open;
  final double size;
  final Color color;

  @override
  Widget build(BuildContext context) => AnimatedRotation(
        turns: open ? 0.25 : 0.0,
        duration: const Duration(milliseconds: 160),
        curve: const Cubic(0.20, 0.96, 0.30, 1.0),
        child: CustomPaint(size: Size.square(size), painter: _ChevronPainter(color)),
      );
}

class _ChevronPainter extends CustomPainter {
  const _ChevronPainter(this.color);
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final w = size.width, h = size.height;
    final p = Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.55
      ..strokeCap = StrokeCap.round
      ..strokeJoin = StrokeJoin.round;
    canvas.drawPath(Path()..moveTo(w * 0.34, h * 0.22)..lineTo(w * 0.68, h * 0.5)..lineTo(w * 0.34, h * 0.78), p);
  }

  @override
  bool shouldRepaint(covariant _ChevronPainter old) => old.color != color;
}

class _TraceGlyph extends StatelessWidget {
  const _TraceGlyph(this.name, {required this.size, required this.color});

  final String name;
  final double size;
  final Color color;

  @override
  Widget build(BuildContext context) => SizedBox.square(dimension: size, child: CustomPaint(painter: _TraceGlyphPainter(name, color)));
}

class _TraceGlyphPainter extends CustomPainter {
  const _TraceGlyphPainter(this.name, this.color);
  final String name;
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final s = size.shortestSide;
    final p = Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = (s * 0.115).clamp(1.25, 1.7)
      ..strokeCap = StrokeCap.round
      ..strokeJoin = StrokeJoin.round;
    switch (name) {
      case 'brain':
        canvas.drawCircle(Offset(s * 0.5, s * 0.5), s * 0.35, p);
        canvas.drawLine(Offset(s * 0.5, s * 0.24), Offset(s * 0.5, s * 0.76), p);
        canvas.drawArc(Rect.fromCenter(center: Offset(s * 0.36, s * 0.48), width: s * 0.26, height: s * 0.28), math.pi * 0.3, math.pi * 1.1, false, p);
        canvas.drawArc(Rect.fromCenter(center: Offset(s * 0.64, s * 0.48), width: s * 0.26, height: s * 0.28), -math.pi * 0.4, math.pi * 1.1, false, p);
      case 'alert':
        canvas.drawPath(Path()..moveTo(s * 0.5, s * 0.14)..lineTo(s * 0.88, s * 0.82)..lineTo(s * 0.12, s * 0.82)..close(), p);
        canvas.drawLine(Offset(s * 0.5, s * 0.42), Offset(s * 0.5, s * 0.60), p);
        canvas.drawCircle(Offset(s * 0.5, s * 0.72), 0.7, p..style = PaintingStyle.fill);
      case 'terminal':
        canvas.drawRRect(RRect.fromRectAndRadius(Rect.fromLTWH(s * 0.12, s * 0.18, s * 0.76, s * 0.64), Radius.circular(s * 0.12)), p);
        canvas.drawPath(Path()..moveTo(s * 0.28, s * 0.38)..lineTo(s * 0.44, s * 0.50)..lineTo(s * 0.28, s * 0.62), p);
        canvas.drawLine(Offset(s * 0.52, s * 0.62), Offset(s * 0.70, s * 0.62), p);
      case 'file':
        canvas.drawPath(Path()..moveTo(s * 0.24, s * 0.14)..lineTo(s * 0.60, s * 0.14)..lineTo(s * 0.78, s * 0.32)..lineTo(s * 0.78, s * 0.86)..lineTo(s * 0.24, s * 0.86)..close(), p);
        canvas.drawLine(Offset(s * 0.36, s * 0.52), Offset(s * 0.66, s * 0.52), p);
        canvas.drawLine(Offset(s * 0.36, s * 0.68), Offset(s * 0.60, s * 0.68), p);
      case 'edit':
        canvas.drawPath(Path()..moveTo(s * 0.20, s * 0.80)..lineTo(s * 0.26, s * 0.58)..lineTo(s * 0.68, s * 0.16)..lineTo(s * 0.84, s * 0.32)..lineTo(s * 0.42, s * 0.74)..close(), p);
      case 'search':
        canvas.drawCircle(Offset(s * 0.44, s * 0.44), s * 0.24, p);
        canvas.drawLine(Offset(s * 0.62, s * 0.62), Offset(s * 0.84, s * 0.84), p);
      case 'code':
        canvas.drawPath(Path()..moveTo(s * 0.36, s * 0.30)..lineTo(s * 0.16, s * 0.50)..lineTo(s * 0.36, s * 0.70), p);
        canvas.drawPath(Path()..moveTo(s * 0.64, s * 0.30)..lineTo(s * 0.84, s * 0.50)..lineTo(s * 0.64, s * 0.70), p);
      case 'chat':
        canvas.drawRRect(RRect.fromRectAndRadius(Rect.fromLTWH(s * 0.14, s * 0.20, s * 0.72, s * 0.52), Radius.circular(s * 0.14)), p);
        canvas.drawLine(Offset(s * 0.30, s * 0.72), Offset(s * 0.22, s * 0.84), p);
      case 'check-circle':
        canvas.drawCircle(Offset(s * 0.5, s * 0.5), s * 0.36, p);
        canvas.drawPath(Path()..moveTo(s * 0.32, s * 0.51)..lineTo(s * 0.45, s * 0.64)..lineTo(s * 0.70, s * 0.38), p);
      case 'globe':
        canvas.drawCircle(Offset(s * 0.5, s * 0.5), s * 0.36, p);
        canvas.drawLine(Offset(s * 0.16, s * 0.5), Offset(s * 0.84, s * 0.5), p);
        canvas.drawOval(Rect.fromCenter(center: Offset(s * 0.5, s * 0.5), width: s * 0.34, height: s * 0.72), p);
      default:
        canvas.drawPath(ziFourPointStarPath(Offset(s * 0.5, s * 0.5), s * 0.36, 0.22), p);
    }
  }

  @override
  bool shouldRepaint(covariant _TraceGlyphPainter old) => old.name != name || old.color != color;
}
