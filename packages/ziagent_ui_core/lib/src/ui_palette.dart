import 'package:flutter/widgets.dart';

/// 桌面端与手机端共享的最小语义色板（解耦具体主题实现，支持纯白/深邃/冰蓝/暖橙全部主题）。
class ZiUiPalette {
  const ZiUiPalette({
    required this.isDark,
    required this.bg,
    required this.surface,
    required this.surfaceElevated,
    required this.surfaceSubtle,
    required this.borderSubtle,
    required this.borderSoft,
    required this.fg,
    required this.fgSecondary,
    required this.fgMuted,
    required this.fgSubtle,
    required this.brand,
    required this.brandSoft,
    required this.accentBlue,
    required this.accentGreen,
    required this.warnAmber,
    required this.dangerRed,
    required this.pillShell,
    required this.dotInactive,
    this.brandRing,
    this.line,
    this.paper,
    this.brandOn,
    this.hover,
    this.glassSpecular,
    this.presetId,
  });

  final bool isDark;
  final Color bg, surface, surfaceElevated, surfaceSubtle, borderSubtle, borderSoft;
  final Color fg, fgSecondary, fgMuted, fgSubtle;
  final Color brand, brandSoft, accentBlue, accentGreen, warnAmber, dangerRed, pillShell, dotInactive;
  final Color? brandRing, line, paper, brandOn, hover, glassSpecular;
  final String? presetId;

  Color get resolvedBrandRing => brandRing ?? brand.withValues(alpha: 0.45);
  Color get resolvedLine => line ?? borderSubtle;
  Color get resolvedPaper => paper ?? bg;
  Color get resolvedBrandOn => brandOn ?? const Color(0xFFFFFFFF);
  Color get resolvedHover =>
      hover ?? fg.withValues(alpha: isDark ? 0.08 : 0.05);
  Color get resolvedGlassSpecular =>
      glassSpecular ?? const Color(0xFFFFFFFF);
}
