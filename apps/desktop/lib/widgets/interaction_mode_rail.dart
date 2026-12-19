import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/zi_theme.dart';

/// 内容区最右常驻竖条顶部的双态模式胶囊（照原图右缘悬浮胶囊）：
/// 上圆钮为节点网图标切时间线主线，下圆钮为列表图标切回传统对话流；
/// 激活圆钮浅蓝底，偏好经统一入口持久化，默认传统模式。
class ZiInteractionModeRail extends ConsumerWidget {
  const ZiInteractionModeRail({
    super.key,
    required this.palette,
    required this.prefs,
  });

  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final p = palette;
    final timeline = prefs.chatViewMode == 'timeline';
    void setMode(String mode) => ref
        .read(themePrefsProvider.notifier)
        .update((x) => x.copyWith(chatViewMode: mode));
    return Align(
      alignment: Alignment.topRight,
      child: Padding(
        padding: const EdgeInsets.only(top: 12, right: 6),
        child: Container(
          decoration: BoxDecoration(
            color: p.surface.withValues(alpha: 0.94),
            borderRadius: BorderRadius.circular(999),
            boxShadow: [
              BoxShadow(color: p.ink.withValues(alpha: 0.07), blurRadius: 12, offset: const Offset(0, 3)),
            ],
          ),
          padding: const EdgeInsets.all(4),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              _ModeCapsuleButton(
                active: timeline,
                label: '时间线模式',
                activeBg: p.brand.withValues(alpha: 0.14),
                onTap: () => setMode('timeline'),
                icon: CustomPaint(
                  size: const Size(20, 20),
                  painter: _NodesGlyphPainter(timeline ? p.brand : p.muted),
                ),
              ),
              const SizedBox(height: 4),
              _ModeCapsuleButton(
                active: !timeline,
                label: '传统模式',
                activeBg: p.brand.withValues(alpha: 0.14),
                onTap: () => setMode('classic'),
                icon: CustomPaint(
                  size: const Size(20, 20),
                  painter: _ListGlyphPainter(!timeline ? p.brand : p.muted),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class _ModeCapsuleButton extends StatelessWidget {
  const _ModeCapsuleButton({
    required this.active,
    required this.label,
    required this.onTap,
    required this.icon,
    required this.activeBg,
  });

  final bool active;
  final String label;
  final VoidCallback onTap;
  final Widget icon;
  final Color activeBg;

  @override
  Widget build(BuildContext context) => Semantics(
        button: true,
        selected: active,
        label: label,
        onTap: onTap,
        child: ExcludeSemantics(
          child: GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTap: onTap,
            child: AnimatedContainer(
              duration: const Duration(milliseconds: 140),
              width: 36,
              height: 36,
              alignment: Alignment.center,
              decoration: BoxDecoration(
                shape: BoxShape.circle,
                color: active ? activeBg : const Color(0x00000000),
              ),
              child: icon,
            ),
          ),
        ),
      );
}

/// 节点网图标（原图上圆钮：三圆节点加两条连线）。
class _NodesGlyphPainter extends CustomPainter {
  const _NodesGlyphPainter(this.color);
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final s = size.width / 24;
    final stroke = Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.9 * s
      ..strokeCap = StrokeCap.round
      ..strokeJoin = StrokeJoin.round;
    Offset o(double x, double y) => Offset(x * s, y * s);
    canvas.drawLine(o(8.6, 10.7), o(15.4, 6.3), stroke);
    canvas.drawLine(o(8.6, 13.3), o(15.4, 17.7), stroke);
    for (final c in [(18.0, 5.0), (6.0, 12.0), (18.0, 19.0)]) {
      canvas.drawCircle(o(c.$1, c.$2), 3 * s, stroke);
    }
  }

  @override
  bool shouldRepaint(_NodesGlyphPainter old) => old.color != color;
}

/// 列表图标（原图下圆钮：圆点加横线三行）。
class _ListGlyphPainter extends CustomPainter {
  const _ListGlyphPainter(this.color);
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final s = size.width / 24;
    final stroke = Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = 2 * s
      ..strokeCap = StrokeCap.round;
    final fill = Paint()..color = color;
    Offset o(double x, double y) => Offset(x * s, y * s);
    for (final y in [6.0, 12.0, 18.0]) {
      canvas.drawCircle(o(5, y), 1.7 * s, fill);
      canvas.drawLine(o(9.5, y), o(19, y), stroke);
    }
  }

  @override
  bool shouldRepaint(_ListGlyphPainter old) => old.color != color;
}
