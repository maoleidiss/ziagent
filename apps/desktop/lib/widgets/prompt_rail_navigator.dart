import 'dart:math' as math;

import 'package:flutter/widgets.dart';
import 'package:super_sliver_list/super_sliver_list.dart';

import '../theme/design_tokens.g.dart';
import '../theme/zi_theme.dart';

typedef ZiPromptRailEntry = ({int itemIndex, int ord, String preview});

/// 右侧中部提示词跳转导航轨（全分屏窗格通用：常规显示半透明刻度线，悬停或滚动时高亮并弹出 Q1/Q2 多行自适应预览气泡）。
class ZiPromptRailNavigator extends StatefulWidget {
  const ZiPromptRailNavigator({
    super.key,
    required this.entries,
    required this.listController,
    required this.palette,
    required this.prefs,
    required this.awake,
    required this.onHoverChanged,
    required this.onSelectItem,
  });

  final List<ZiPromptRailEntry> entries;
  final ListController listController;
  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final bool awake;
  final ValueChanged<bool> onHoverChanged;
  final ValueChanged<int> onSelectItem;

  static String formatPreview(String text, {String? fallbackTitle}) {
    final cleanedLines = <String>[];
    for (final raw in text.split('\n')) {
      final line = raw.trim();
      if (line.isNotEmpty) cleanedLines.add(line);
      if (cleanedLines.length >= 6) break;
    }
    var joined = cleanedLines.join('\n');
    if (joined.length > 240) joined = '${joined.substring(0, 240).trimRight()}…';
    if (joined.isNotEmpty) return joined;
    final attTitle = fallbackTitle?.trim();
    return (attTitle != null && attTitle.isNotEmpty) ? attTitle : '[消息]';
  }

  @override
  State<ZiPromptRailNavigator> createState() => _ZiPromptRailNavigatorState();
}

class _ZiPromptRailNavigatorState extends State<ZiPromptRailNavigator> {
  double? _hoverY;
  bool _hovering = false;
  int? _activeItemIdx;
  bool _syncScheduled = false;

  @override
  void initState() {
    super.initState();
    widget.listController.addListener(_syncVisible);
    _syncVisible();
  }

  @override
  void didUpdateWidget(covariant ZiPromptRailNavigator oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.listController != widget.listController) {
      oldWidget.listController.removeListener(_syncVisible);
      widget.listController.addListener(_syncVisible);
    }
    if (oldWidget.entries.length != widget.entries.length) {
      _syncVisible();
    }
  }

  @override
  void dispose() {
    widget.listController.removeListener(_syncVisible);
    super.dispose();
  }

  void _syncVisible() {
    if (_syncScheduled || !mounted) return;
    _syncScheduled = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _syncScheduled = false;
      if (!mounted || !widget.listController.isAttached || widget.entries.isEmpty) return;
      final range = widget.listController.visibleRange;
      if (range == null) return;
      var best = _activeItemIdx;
      for (final e in widget.entries) {
        if (e.itemIndex >= range.$1 && e.itemIndex <= range.$2) {
          best = e.itemIndex;
          break;
        }
      }
      best ??= widget.entries.last.itemIndex;
      if (best != _activeItemIdx) setState(() => _activeItemIdx = best);
    });
  }

  @override
  Widget build(BuildContext context) {
    final prompts = widget.entries;
    if (prompts.isEmpty) return const SizedBox.shrink();
    final p = widget.palette;
    final highlighted = widget.awake || _hovering;

    return LayoutBuilder(builder: (_, box) {
      final h = box.maxHeight;
      if (h < 80) return const SizedBox.shrink();
      final railW = box.maxWidth.isFinite ? math.min(280.0, math.max(34.0, box.maxWidth)) : 280.0;
      final maxBubbleW = math.min(236.0, math.max(120.0, railW - 38.0));
      final count = prompts.length;
      final step = (h / (count + 1)).clamp(6.0, 14.0);
      final startY = (h - step * (count - 1)) * 0.5;
      int? hoveredIdx;
      if (_hoverY != null) {
        var bestD = double.infinity;
        for (var i = 0; i < count; i++) {
          final d = ((startY + i * step) - _hoverY!).abs();
          if (d < bestD) {
            bestD = d;
            hoveredIdx = i;
          }
        }
        if (bestD > 32) hoveredIdx = null;
      }

      final previewStyle = TextStyle(fontSize: 11.4, height: 1.40, fontWeight: FontWeight.w500, color: p.ink);
      double bubbleH = 30.0;
      if (_hovering && hoveredIdx != null) {
        final tp = TextPainter(
          text: TextSpan(text: prompts[hoveredIdx].preview, style: previewStyle),
          textDirection: TextDirection.ltr,
          maxLines: 6,
          ellipsis: '…',
        )..layout(maxWidth: math.max(72.0, maxBubbleW - 40.0));
        bubbleH = tp.height + 14.0;
        tp.dispose();
      }
      final pillY = hoveredIdx != null
          ? (startY + hoveredIdx * step - bubbleH * 0.5).clamp(4.0, math.max(4.0, h - bubbleH - 4.0)).toDouble()
          : 0.0;

      return SizedBox(
        width: railW,
        height: h,
        child: Stack(
          clipBehavior: Clip.none,
          children: [
            if (_hovering && hoveredIdx != null)
              Positioned(
                right: 30,
                top: pillY,
                child: IgnorePointer(
                  child: ZiGlassPanel.fromPrefs(
                    palette: p,
                    prefs: widget.prefs,
                    layer: ZiGlassLayer.popover,
                    radius: 10,
                    elevated: true,
                    padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 7),
                    child: ConstrainedBox(
                      constraints: BoxConstraints(maxWidth: maxBubbleW),
                      child: Row(
                        mainAxisSize: MainAxisSize.min,
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Padding(
                            padding: const EdgeInsets.only(top: 1.5),
                            child: Text(
                              'Q${prompts[hoveredIdx].ord}',
                              style: ZiTypography.mono(
                                fontSize: 10.4,
                                fontWeight: FontWeight.w700,
                                color: p.brand,
                                lang: widget.prefs.language,
                              ),
                            ),
                          ),
                          const SizedBox(width: 7),
                          Flexible(
                            child: Text(
                              prompts[hoveredIdx].preview,
                              maxLines: 6,
                              overflow: TextOverflow.ellipsis,
                              style: previewStyle,
                            ),
                          ),
                        ],
                      ),
                    ),
                  ),
                ),
              ),
            Positioned(
              right: 0,
              top: 0,
              bottom: 0,
              width: 28,
              child: MouseRegion(
                cursor: highlighted ? SystemMouseCursors.click : SystemMouseCursors.basic,
                onEnter: (e) {
                  _hovering = true;
                  widget.onHoverChanged(true);
                  setState(() => _hoverY = e.localPosition.dy);
                },
                onHover: (e) => setState(() => _hoverY = e.localPosition.dy),
                onExit: (_) {
                  _hovering = false;
                  widget.onHoverChanged(false);
                  setState(() => _hoverY = null);
                },
                child: GestureDetector(
                  behavior: HitTestBehavior.translucent,
                  onTapUp: (_) {
                    if (hoveredIdx != null) widget.onSelectItem(prompts[hoveredIdx].itemIndex);
                  },
                  child: AnimatedOpacity(
                    // 不使用时完全隐藏（休眠后透明、不可见）；靠右侧边缘悬停/滚动重新唤醒，不再半透明常驻。
                    opacity: highlighted ? 1.0 : 0.0,
                    duration: const Duration(milliseconds: 200),
                    child: Stack(
                      clipBehavior: Clip.none,
                      children: [
                        for (var i = 0; i < count; i++)
                          Builder(builder: (_) {
                            final y = startY + i * step;
                            final dist = _hoverY == null ? 999.0 : (y - _hoverY!).abs() / 42.0;
                            final w = dist < 1.0 ? 0.5 * (1.0 + math.cos(math.pi * dist)) : 0.0;
                            final isCurrent = prompts[i].itemIndex == _activeItemIdx;
                            final isNearest = i == hoveredIdx;
                            final barW = (isCurrent ? 9.5 : 5.5) + w * 10.5;
                            final barH = (isNearest ? 2.0 : 1.25) + w * 0.75;
                            final baseCol = isCurrent ? p.brand.withValues(alpha: 0.75) : p.muted.withValues(alpha: 0.42);
                            final col = Color.lerp(baseCol, p.brand, (isNearest ? 1.0 : w * 0.85).clamp(0.0, 1.0))!;
                            return Positioned(
                              right: 4,
                              top: y - barH * 0.5,
                              child: AnimatedContainer(
                                duration: const Duration(milliseconds: 65),
                                width: barW,
                                height: barH,
                                decoration: BoxDecoration(color: col, borderRadius: BorderRadius.circular(99)),
                              ),
                            );
                          }),
                      ],
                    ),
                  ),
                ),
              ),
            ),
          ],
        ),
      );
    });
  }
}
