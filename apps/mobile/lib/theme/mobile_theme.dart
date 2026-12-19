import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart';

import 'mobile_design_tokens.g.dart';

export 'mobile_design_tokens.g.dart';

/// 移动端统一全局触感反馈开关与原语（关闭后全应用静音）。
abstract final class ZiHaptics {
  static bool enabled = true;
  static int _lastTickUs = 0;

  static bool _ready(int cooldownUs) {
    if (!enabled) return false;
    final now = DateTime.now().microsecondsSinceEpoch;
    if (now - _lastTickUs < cooldownUs) return false;
    _lastTickUs = now;
    return true;
  }

  static void tick() {
    if (_ready(45000)) HapticFeedback.selectionClick();
  }

  static void light() {
    if (_ready(45000)) HapticFeedback.lightImpact();
  }

  static void medium() {
    if (enabled) HapticFeedback.mediumImpact();
  }

  static void heavy() {
    if (enabled) HapticFeedback.heavyImpact();
  }
}

final Map<ZiMobileThemeId, ZiUiPalette> _mobileUiPaletteCache = <ZiMobileThemeId, ZiUiPalette>{};

extension ZiMobilePaletteX on ZiMobilePalette {
  ZiUiPalette toUiPalette() => _mobileUiPaletteCache.putIfAbsent(
        id,
        () => ZiUiPalette(
          isDark: isDark,
          bg: bg,
          surface: surface,
          surfaceElevated: surfaceElevated,
          surfaceSubtle: surfaceSubtle,
          borderSubtle: borderSubtle,
          borderSoft: borderSoft,
          fg: fg,
          fgSecondary: fgSecondary,
          fgMuted: fgMuted,
          fgSubtle: fgSubtle,
          brand: brand,
          brandSoft: brandSoft,
          brandRing: brandRing,
          line: borderSubtle,
          paper: bg,
          accentBlue: accentBlue,
          accentGreen: accentGreen,
          warnAmber: warnAmber,
          dangerRed: const Color(0xFFEF4444),
          pillShell: pillShell,
          dotInactive: dotInactive,
          presetId: id.name,
        ),
      );
}

/// 连续流体自适应布局度量（手机竖屏 / 小屏紧凑 / 横屏分栏 / 平板 / 自由小窗无缝连续插值）。
class ZiMobileResponsive {
  const ZiMobileResponsive({
    required this.width,
    required this.height,
    required this.isSplit,
    required this.isCompact,
    required this.isLandscapeCompact,
    required this.contentMaxWidth,
    required this.pagePaddingH,
    required this.drawerWidth,
    required this.sidePaneWidth,
    required this.portraitSize,
    required this.avatarScale,
    required this.composerMaxWidth,
    required this.composerPaddingH,
    required this.momentsPaddingH,
  });

  final double width;
  final double height;
  final bool isSplit;
  final bool isCompact;
  final bool isLandscapeCompact;
  final double contentMaxWidth;
  final double pagePaddingH;
  final double drawerWidth;
  final double sidePaneWidth;
  final double portraitSize;
  final double avatarScale;
  final double composerMaxWidth;
  final double composerPaddingH;
  final double momentsPaddingH;

  factory ZiMobileResponsive.fromSize(Size size, {double baseAvatarSize = 70.0}) {
    final w = size.width;
    final h = size.height;
    final isLandscapeCompact = h < 520 && w > h;
    final isSplit = !isLandscapeCompact &&
        ((w >= 680 && h >= 440) || (w >= 580 && w > h * 1.15));
    final isCompact = !isSplit && (w < 375 || h < 560);
    final tWide = ((w - 360.0) / 540.0).clamp(0.0, 1.0);
    final padH = isSplit
        ? 32.0
        : (isCompact ? 14.0 : (w >= 414 ? 20.0 : 14.0 + tWide * 14.0));
    final maxW = isSplit ? 680.0 : (w - padH * 2).clamp(240.0, 640.0);
    final drawerW = isSplit
        ? 324.0
        : (isLandscapeCompact
            ? (w * 0.48).clamp(248.0, 320.0)
            : (w * 0.835).clamp(264.0, (w - 64.0).clamp(264.0, 372.0)));
    final sideW = (w * 0.34).clamp(288.0, 344.0);
    final avatarScale = isLandscapeCompact
        ? 0.78
        : (isCompact ? 0.90 : (isSplit ? 1.06 : 1.0));
    final portrait = (baseAvatarSize * avatarScale).clamp(44.0, 120.0);
    final composerPadH = isSplit ? 28.0 : (isCompact ? 10.0 : (w >= 414 ? 16.0 : 12.0));
    final momentsPadH = isSplit ? 32.0 : (isCompact ? 16.0 : 20.0);
    return ZiMobileResponsive(
      width: w,
      height: h,
      isSplit: isSplit,
      isCompact: isCompact,
      isLandscapeCompact: isLandscapeCompact,
      contentMaxWidth: maxW,
      pagePaddingH: padH,
      drawerWidth: drawerW,
      sidePaneWidth: sideW,
      portraitSize: portrait,
      avatarScale: avatarScale,
      composerMaxWidth: isSplit ? 680.0 : w,
      composerPaddingH: composerPadH,
      momentsPaddingH: momentsPadH,
    );
  }

  @override
  bool operator ==(Object other) =>
      identical(this, other) ||
      other is ZiMobileResponsive &&
          width == other.width &&
          height == other.height &&
          isSplit == other.isSplit &&
          isCompact == other.isCompact &&
          isLandscapeCompact == other.isLandscapeCompact &&
          contentMaxWidth == other.contentMaxWidth &&
          pagePaddingH == other.pagePaddingH &&
          drawerWidth == other.drawerWidth &&
          sidePaneWidth == other.sidePaneWidth &&
          portraitSize == other.portraitSize &&
          avatarScale == other.avatarScale &&
          composerMaxWidth == other.composerMaxWidth &&
          composerPaddingH == other.composerPaddingH &&
          momentsPaddingH == other.momentsPaddingH;

  @override
  int get hashCode => Object.hash(
        width,
        height,
        isSplit,
        isCompact,
        isLandscapeCompact,
        contentMaxWidth,
        pagePaddingH,
        drawerWidth,
        sidePaneWidth,
        portraitSize,
        avatarScale,
        composerMaxWidth,
        composerPaddingH,
        momentsPaddingH,
      );
}

/// 与 Open Design 原型 1:1 对应的运动曲线与时序原语。
abstract final class ZiMobileMotion {
  static const Curve out = Cubic(0.20, 0.96, 0.30, 1.0);
  static const Curve tactile = Cubic(0.24, 1.05, 0.38, 1.0);
  static const Curve spring = Cubic(0.22, 1.11, 0.36, 1.0);
  static const Curve pop = Cubic(0.28, 1.22, 0.48, 1.0);
  static const Curve drawer = Cubic(0.22, 1.07, 0.36, 1.0);
  static const Curve fanDepart = Cubic(0.37, 0.0, 0.22, 1.0);
  static const Curve fanArrive = Cubic(0.22, 1.08, 0.36, 1.0);
  static const Duration fast = Duration(milliseconds: 160);
  static const Duration base = Duration(milliseconds: 280);
}
