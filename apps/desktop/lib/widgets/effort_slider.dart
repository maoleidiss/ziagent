import 'package:flutter/widgets.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart' as ui;

import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'zi_controls.dart';

/// 桌面端 6 档思考深度星芒滑块（薄桥接至 `ziagent_ui_core.ZiEffortSparkleSlider`，零重复粒子引擎）。
class ZiEffortSparkleSlider extends StatelessWidget {
  const ZiEffortSparkleSlider({
    super.key,
    required this.palette,
    required this.value,
    required this.onChanged,
    this.language = 'zh-CN',
    this.modelSwitchLabel,
    this.onSwitchModel,
    this.compact = false,
    this.defaultLabel,
    this.headerTrailing,
  });

  static const List<String> canonicalLevels = ui.ZiEffortSparkleSlider.canonicalLevels;
  static String normalizeLevel(String? raw) => ui.ZiEffortSparkleSlider.normalizeLevel(raw);
  static int tierFor(String? level) => ui.ZiEffortSparkleSlider.tierFor(level);
  static String effortLabel(String? level, {String language = 'zh-CN'}) =>
      ui.ZiEffortSparkleSlider.effortLabel(level, language: language);

  static Color glowForTier(ZiDesignPalette p, int tier) => switch (tier) {
        2 => p.effortGlowHigh,
        3 => p.effortGlowSuperHigh,
        4 => p.effortGlowMax,
        _ => p.effortGlowUltra,
      };

  final ZiDesignPalette palette;
  final String? value;
  final ValueChanged<String?> onChanged;
  final String language;
  final String? modelSwitchLabel;
  final VoidCallback? onSwitchModel;
  final bool compact;
  final String? defaultLabel;
  final Widget? headerTrailing;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return ui.ZiEffortSparkleSlider(
      palette: p.toUiPalette(),
      value: value,
      onChanged: onChanged,
      iceTheme: p.presetId == 'ice',
      compact: compact,
      trackHeight: 36,
      starThumb: false,
      defaultLabel: defaultLabel,
      headerTrailing: headerTrailing,
      tierGradients: p.effortGradients,
      glowColorForTier: (t) => glowForTier(p, t),
      labelColorForTier: (t) => t == 0
          ? p.ink.withValues(alpha: 0.88)
          : (t == 1 ? p.brand : (t == 2 ? p.effortTextHigh : p.effortTextSuperHigh)),
      maxTextGradient: p.effortTextMaxGradient,
      ultraTextGradient: p.effortTextUltraGradient,
      subtitle: (modelSwitchLabel != null && onSwitchModel != null)
          ? ZiHoverTap(
              onTap: onSwitchModel,
              builder: (_, hovered, _) => Padding(
                padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    ConstrainedBox(
                      constraints: const BoxConstraints(maxWidth: 200),
                      child: Text(
                        modelSwitchLabel!,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(
                          fontSize: 12.0,
                          fontWeight: hovered ? FontWeight.w600 : FontWeight.w500,
                          color: hovered ? p.brand : p.ink.withValues(alpha: 0.86),
                        ),
                      ),
                    ),
                    const SizedBox(width: 3),
                    AnimatedSlide(
                      duration: const Duration(milliseconds: 160),
                      curve: ZiMotion.enter,
                      offset: hovered ? const Offset(0.18, 0) : Offset.zero,
                      child: ZiIcon('chevron', size: 12, color: hovered ? p.brand : p.ink.withValues(alpha: 0.68)),
                    ),
                  ],
                ),
              ),
            )
          : null,
    );
  }
}
