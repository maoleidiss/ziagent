import 'dart:async';
import 'dart:io' show Platform;
import 'dart:math' as math;

import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart' as ui show ZiDeliverableListCard;
import 'package:ziagent_ui_core/ziagent_ui_core.dart' show ZiSteppedAnimation;

import '../protocol/models.dart';
import '../platform/window_bridge.dart';
import '../state/workbench_state.dart' show SplitSlot;
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'selectable_area.dart';
import 'zi_motion_widgets.dart';

export 'package:ziagent_ui_core/ziagent_ui_core.dart'
    show ZiScrollFollowGuard, ziJumpScrollToBottom, ziScheduleJumpToBottom;
export 'zi_motion_widgets.dart'
    show ziFourPointStarPath, ZiThinkingOrb, ZiThinkingDots, ZiRadialSpinner, ZiHopNumber, ZiLiveElapsedTimer;
export '../protocol/models.dart'
    show
        ziPathLeaf,
        ziFmtTokens,
        ziCombinableSlashRe,
        ziShortModelId,
        ziStripCombinableSlashes,
        ZiTraceRound,
        ZiGroupedTurn,
        ziGroupDisplayTurns;

part 'zi_surface_controls.dart';

/// 通用悬停 + 点击容器，消除重复的 `MouseRegion` + `GestureDetector` (+ 可选 `AnimatedScale`) 样板代码。
class ZiHoverTap extends StatefulWidget {
  const ZiHoverTap({
    super.key,
    required this.onTap,
    required this.builder,
    this.onSecondaryTapUp,
    this.onHoverChanged,
    this.enabled = true,
    this.trackDown = false,
    this.pressScale,
    this.hoverScale,
    this.scaleDuration = const Duration(milliseconds: 95),
    this.scaleCurve = ZiMotion.springUi,
  });

  final VoidCallback? onTap;
  final GestureTapUpCallback? onSecondaryTapUp;
  final ValueChanged<bool>? onHoverChanged;
  final Widget Function(BuildContext context, bool hovered, bool down) builder;
  final bool enabled, trackDown;
  final double? pressScale, hoverScale;
  final Duration scaleDuration;
  final Curve scaleCurve;

  @override
  State<ZiHoverTap> createState() => _ZiHoverTapState();
}

class _ZiHoverTapState extends State<ZiHoverTap> {
  bool _hovered = false, _down = false;

  void _setHovered(bool h) {
    setState(() {
      _hovered = h;
      if (!h) _down = false;
    });
    widget.onHoverChanged?.call(h);
  }

  @override
  Widget build(BuildContext context) {
    final active = widget.enabled && (widget.onTap != null || widget.onSecondaryTapUp != null);
    final track = widget.trackDown || widget.pressScale != null;
    Widget content = widget.builder(context, _hovered, _down);
    if (widget.pressScale != null || widget.hoverScale != null) {
      final scale = _down && active && widget.pressScale != null
          ? widget.pressScale!
          : (_hovered && active && widget.hoverScale != null ? widget.hoverScale! : 1.0);
      content = AnimatedScale(duration: _down ? Duration.zero : const Duration(milliseconds: 90), curve: widget.scaleCurve, scale: scale, child: content);
    }
    final canTap = widget.enabled && widget.onTap != null;
    return MouseRegion(
      cursor: active ? SystemMouseCursors.click : SystemMouseCursors.basic,
      onEnter: (_) => _setHovered(true),
      onExit: (_) => _setHovered(false),
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: canTap ? widget.onTap : null,
        onTapDown: track && canTap ? (_) => setState(() => _down = true) : null,
        onTapUp: track && canTap ? (_) => setState(() => _down = false) : null,
        onTapCancel: track ? () => setState(() => _down = false) : null,
        onSecondaryTapUp: widget.enabled ? widget.onSecondaryTapUp : null,
        child: content,
      ),
    );
  }
}

/// 统一半透明毛玻璃微胶囊背景样式（侧栏左下功能栏与顶栏右上收纳钮共用）。
BoxDecoration ziPillCapsuleDecoration(ZiDesignPalette p) => BoxDecoration(
      color: p.ink.withValues(alpha: p.isDark ? 0.055 : 0.036),
      borderRadius: BorderRadius.circular(999),
      border: Border.all(color: p.ink.withValues(alpha: p.isDark ? 0.08 : 0.055), width: 0.75),
    );

/// 统一无边框图标按钮（侧栏 / 顶栏 / 预览栏 / 弹层返回）。
class ZiIconButton extends StatelessWidget {
  const ZiIconButton({
    super.key,
    required this.icon,
    required this.palette,
    required this.onTap,
    this.iconBuilder,
    this.active = false,
    this.enabled = true,
    this.tooltip,
    this.tooltipBelow = false,
    this.tooltipAlignEnd = false,
    this.size = 28,
    this.iconSize = 14.5,
    this.radius = 8,
    this.circle = false,
    this.pressScale = 0.92,
    this.animateSwitch = false,
    this.idleBackground,
    this.idleIconColor,
    this.activeBackground,
    this.activeIconColor,
  });

  final String icon;
  final Widget Function(Color color)? iconBuilder;
  final ZiDesignPalette palette;
  final VoidCallback? onTap;
  final bool active, enabled, circle, animateSwitch, tooltipBelow, tooltipAlignEnd;
  final String? tooltip;
  final double size, iconSize, radius;
  final double? pressScale;
  final Color? idleBackground, idleIconColor, activeBackground, activeIconColor;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final btn = ZiHoverTap(
      enabled: enabled && onTap != null,
      onTap: onTap,
      pressScale: pressScale,
      builder: (context, hovered, _) {
        final baseIdle = idleIconColor ?? p.muted;
        final activeFg = activeIconColor ?? p.brand;
        final activeBg = activeBackground ?? p.brandSoft;
        final color = !enabled
            ? baseIdle.withValues(alpha: 0.36)
            : (active ? activeFg : (hovered ? p.ink : baseIdle));
        Widget glyph = iconBuilder != null
            ? iconBuilder!(color)
            : ZiIcon(
                icon,
                key: animateSwitch ? ValueKey(icon) : null,
                size: iconSize,
                color: color,
              );
        if (animateSwitch) {
          glyph = AnimatedSwitcher(
            duration: const Duration(milliseconds: 180),
            switchInCurve: ZiMotion.enter,
            switchOutCurve: ZiMotion.out,
            transitionBuilder: (child, anim) => FadeTransition(
              opacity: anim,
              child: ScaleTransition(scale: Tween(begin: 0.68, end: 1.0).animate(anim), child: child),
            ),
            child: glyph,
          );
        }
        return AnimatedContainer(
          duration: const Duration(milliseconds: 55),
          curve: ZiMotion.out,
          width: size,
          height: size,
          decoration: BoxDecoration(
            shape: circle ? BoxShape.circle : BoxShape.rectangle,
            borderRadius: circle ? null : BorderRadius.circular(radius),
            color: (enabled && hovered && activeBackground != null)
                ? p.hover
                : (active
                    ? activeBg
                    : ((enabled && hovered) ? p.hover : (idleBackground ?? p.hover.withValues(alpha: 0.0)))),
          ),
          child: Center(child: glyph),
        );
      },
    );
    if (tooltip == null || tooltip!.isEmpty) return btn;
    return ZiHoverTooltip(
      tooltip: tooltip!,
      palette: p,
      wrapChrome: false,
      preferBelow: tooltipBelow,
      alignEnd: tooltipAlignEnd,
      child: btn,
    );
  }
}

/// 统一弹层/菜单/列表选项行（支持普通选中、毛玻璃渐变选中、危险动作、右侧勾或扩展组件）。
class ZiMenuRow extends StatelessWidget {
  const ZiMenuRow({
    super.key,
    required this.label,
    required this.palette,
    required this.onTap,
    this.icon,
    this.iconBuilder,
    this.iconSize = 13.5,
    this.selected = false,
    this.danger = false,
    this.showCheck = false,
    this.glassSelected = false,
    this.selectedBg,
    this.trailing,
    this.padding = const EdgeInsets.symmetric(horizontal: 9, vertical: 7),
    this.margin,
    this.radius = 8,
    this.fontSize = 12.2,
    this.fontWeight = FontWeight.w500,
    this.selectedFontWeight = FontWeight.w600,
    this.inactiveMutedText = false,
  });

  final String label;
  final ZiDesignPalette palette;
  final VoidCallback onTap;
  final String? icon;
  final Widget Function(Color color)? iconBuilder;
  final double iconSize, radius, fontSize;
  final bool selected, danger, showCheck, glassSelected, inactiveMutedText;
  final Color? selectedBg;
  final Widget? trailing;
  final EdgeInsetsGeometry padding;
  final EdgeInsetsGeometry? margin;
  final FontWeight fontWeight, selectedFontWeight;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return ZiHoverTap(
      onTap: onTap,
      pressScale: 0.985,
      scaleDuration: const Duration(milliseconds: 95),
      builder: (context, hovered, _) {
        final hoverColor = danger ? const Color(0x14DC2626) : p.hover;
        final baseHover = hoverColor.withValues(alpha: 0.0);
        final bg = glassSelected
            ? (!selected && hovered ? p.hover : p.hover.withValues(alpha: 0.0))
            : (selected ? (selectedBg ?? p.brandSoft) : (hovered ? hoverColor : baseHover));
        final iconColor = danger ? p.danger : (selected ? p.brand : p.muted);
        final textColor = danger ? p.danger : (inactiveMutedText ? (hovered ? p.ink : p.muted) : p.ink);

        return AnimatedContainer(
          duration: const Duration(milliseconds: 55),
          curve: ZiMotion.out,
          margin: margin,
          padding: padding,
          decoration: BoxDecoration(
            color: bg,
            borderRadius: BorderRadius.circular(radius),
            gradient: glassSelected && selected
                ? LinearGradient(
                    begin: Alignment.topCenter,
                    end: Alignment.bottomCenter,
                    colors: p.isDark ? const [Color(0x28FFFFFF), Color(0x0FFFFFFF)] : const [Color(0xBDFFFFFF), Color(0x6BFFFFFF)],
                  )
                : null,
            border: glassSelected
                ? Border.all(
                    color: selected
                        ? (p.isDark ? const Color(0x38FFFFFF) : const Color(0xD2FFFFFF))
                        : (p.isDark ? const Color(0x00FFFFFF) : const Color(0x00FFFFFF)),
                  )
                : null,
            boxShadow: glassSelected && selected
                ? [BoxShadow(color: p.isDark ? const Color(0x2E000000) : const Color(0x0D30160A), blurRadius: 4, offset: const Offset(0, 1))]
                : null,
          ),
          child: Row(
            children: [
              if (iconBuilder != null) ...[iconBuilder!(iconColor), const SizedBox(width: 8)]
              else if (icon != null) ...[ZiIcon(icon!, size: iconSize, color: iconColor), const SizedBox(width: 8)],
              Expanded(
                child: Text(
                  label,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(fontSize: fontSize, fontWeight: selected ? selectedFontWeight : fontWeight, color: textColor),
                ),
              ),
              if (trailing != null) ...[const SizedBox(width: 6), trailing!],
              if (showCheck && selected) ...[const SizedBox(width: 6), ZiIcon('check', size: iconSize, color: glassSelected ? p.ink : p.brand)],
            ],
          ),
        );
      },
    );
  }
}

enum ZiButtonVariant { primary, secondary, danger, dangerFill, soft, chip, link }

/// 统一轻量按钮 / 芯片 / 链接。
class ZiButton extends StatelessWidget {
  const ZiButton({
    super.key,
    required this.label,
    required this.palette,
    this.onTap,
    this.icon,
    this.variant = ZiButtonVariant.secondary,
    this.selected = false,
    this.enabled = true,
    this.padding,
    this.radius = 7,
    this.fontSize,
    this.center = false,
  });

  final String label;
  final ZiDesignPalette palette;
  final VoidCallback? onTap;
  final String? icon;
  final ZiButtonVariant variant;
  final bool selected;
  final bool enabled;
  final EdgeInsetsGeometry? padding;
  final double radius;
  final double? fontSize;
  final bool center;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final active = enabled && onTap != null;
    final (bg, fg, borderCol, defaultPad, defaultFs) = switch (variant) {
      ZiButtonVariant.primary => (p.brand, p.brandOn, null, const EdgeInsets.symmetric(horizontal: 12, vertical: 6), 12.0),
      ZiButtonVariant.secondary => (p.surface, p.ink, p.line, const EdgeInsets.symmetric(horizontal: 12, vertical: 6), 12.0),
      ZiButtonVariant.danger => (null, p.danger, p.danger.withValues(alpha: 0.28), const EdgeInsets.symmetric(horizontal: 11, vertical: 6), 12.0),
      ZiButtonVariant.dangerFill => (p.danger, p.brandOn, null, const EdgeInsets.symmetric(horizontal: 12, vertical: 6), 12.0),
      ZiButtonVariant.soft => (p.brandSoft, p.isDark ? p.brand : p.wordmarkColor, null, const EdgeInsets.symmetric(horizontal: 12, vertical: 6), 12.0),
      ZiButtonVariant.chip => (selected ? p.brand : p.surface, selected ? p.brandOn : p.ink, selected ? p.brand : p.line, const EdgeInsets.symmetric(horizontal: 9, vertical: 5), 11.5),
      ZiButtonVariant.link => (null, p.brand, null, const EdgeInsets.symmetric(horizontal: 7, vertical: 3), 11.5),
    };
    final fs = fontSize ?? defaultFs;
    final border = borderCol != null ? Border.all(color: borderCol) : null;

    final Widget body = AnimatedContainer(
      duration: const Duration(milliseconds: 140),
      curve: ZiMotion.out,
      padding: padding ?? defaultPad,
      decoration: (bg != null || border != null) ? BoxDecoration(color: bg, borderRadius: BorderRadius.circular(radius), border: border) : null,
      child: Row(
        mainAxisSize: center ? MainAxisSize.max : MainAxisSize.min,
        mainAxisAlignment: center ? MainAxisAlignment.center : MainAxisAlignment.start,
        children: [
          if (icon != null) ...[ZiIcon(icon!, size: 13.5, color: fg), const SizedBox(width: 6)],
          Text(label, style: TextStyle(fontSize: fs, fontWeight: FontWeight.w600, color: fg)),
        ],
      ),
    );

    return ZiHoverTap(
      enabled: active,
      pressScale: 0.96,
      hoverScale: 1.015,
      onTap: onTap,
      builder: (_, _, _) => (!active && (variant == ZiButtonVariant.secondary || variant == ZiButtonVariant.link))
          ? Opacity(opacity: variant == ZiButtonVariant.link ? 0.42 : 0.45, child: body)
          : body,
    );
  }
}

/// 悬停高亮小图标标签胶囊（用于 Trace 产物跳转等）。
class ZiIconLabelChip extends StatelessWidget {
  const ZiIconLabelChip({
    super.key,
    required this.icon,
    required this.label,
    required this.palette,
    required this.onTap,
  });

  final String icon;
  final String label;
  final ZiDesignPalette palette;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return ZiHoverTap(
      pressScale: 0.95,
      hoverScale: 1.02,
      onTap: onTap,
      builder: (_, hovered, _) => AnimatedContainer(
        duration: const Duration(milliseconds: 55),
        curve: ZiMotion.out,
        padding: const EdgeInsets.symmetric(horizontal: 7.5, vertical: 3.5),
        decoration: ziMutedCardDeco(p, radius: 6, color: hovered ? p.hover : p.surface, borderColor: hovered ? p.brandRing : p.line),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            ZiIcon(icon, size: 11.5, color: hovered ? p.brand : p.muted),
            const SizedBox(width: 4),
            Text(label, style: TextStyle(fontSize: 11, fontWeight: FontWeight.w500, color: hovered ? p.ink : p.muted)),
          ],
        ),
      ),
    );
  }
}

/// 统一卡片容器（设置列表卡片 / 对话汇总卡片 / 预览空白占位卡片）。
class ZiGlassCard extends StatelessWidget {
  const ZiGlassCard({
    super.key,
    required this.palette,
    required this.child,
    this.padding,
    this.margin,
    this.radius = 12,
    this.useGradient = false,
  });

  final ZiDesignPalette palette;
  final Widget child;
  final EdgeInsetsGeometry? padding, margin;
  final double radius;
  final bool useGradient;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return Container(
      margin: margin,
      padding: padding,
      decoration: BoxDecoration(
        color: useGradient ? null : p.surface.withValues(alpha: p.isDark ? 0.36 : 0.90),
        borderRadius: BorderRadius.circular(radius),
        border: Border.all(color: p.paneBorder),
        gradient: useGradient
            ? LinearGradient(
                begin: Alignment.topLeft,
                end: Alignment.bottomRight,
                colors: p.isDark
                    ? const [Color(0x1CFFFFFF), Color(0x0CFFFFFF)]
                    : (p.presetId == 'pureWhite'
                        ? const [Color(0xFFFFFFFF), Color(0xFFFBFBFC)]
                        : (p.presetId == 'ice'
                            ? const [Color(0xF5FFFFFF), Color(0xEBF4F8FF)]
                            : const [Color(0xF5FFFFFF), Color(0xEBFCF9F6)])),
              )
            : null,
        boxShadow: [
          BoxShadow(
            color: p.isDark ? const Color(0x2B000000) : (p.presetId == 'pureWhite' ? const Color(0x08111214) : const Color(0x0A30160A)),
            blurRadius: useGradient ? 8 : 6,
            spreadRadius: -2,
            offset: Offset(0, useGradient ? 3 : 2),
          ),
        ],
      ),
      child: ClipRRect(borderRadius: BorderRadius.circular(radius > 1 ? radius - 1 : radius), child: child),
    );
  }
}

/// 统一轻量单行输入框（侧栏搜索 / 归档搜索 / 提问自定义回答 / 终端 stdin / 计划反馈）。
class ZiTextFieldBox extends StatelessWidget {
  const ZiTextFieldBox({
    super.key,
    required this.controller,
    required this.focusNode,
    required this.palette,
    this.placeholder,
    this.leadingIcon,
    this.trailing,
    this.onChanged,
    this.onSubmitted,
    this.style,
    this.padding = const EdgeInsets.symmetric(horizontal: 10, vertical: 7),
    this.height,
    this.radius = 9,
    this.backgroundColor,
    this.borderColor,
    this.focusedBorderColor,
    this.obscureText = false,
    this.maxLines = 1,
    this.locale,
    this.keyboardType,
    this.inputFormatters,
  });

  final TextEditingController controller;
  final FocusNode focusNode;
  final ZiDesignPalette palette;
  final String? placeholder, leadingIcon;
  final Widget? trailing;
  final ValueChanged<String>? onChanged, onSubmitted;
  final TextStyle? style;
  final EdgeInsetsGeometry padding;
  final double? height;
  final double radius;
  final Color? backgroundColor, borderColor, focusedBorderColor;
  final bool obscureText;
  final int? maxLines;
  final Locale? locale;
  final TextInputType? keyboardType;
  final List<TextInputFormatter>? inputFormatters;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final multi = maxLines == null || maxLines! > 1;
    return ListenableBuilder(
      listenable: Listenable.merge([controller, focusNode]),
      builder: (context, _) {
        final mergedStyle = DefaultTextStyle.of(context).style.merge(style ?? TextStyle(fontSize: 12.2, height: 1.3, color: p.ink));
        final textStyle = mergedStyle.leadingDistribution == null
            ? mergedStyle.copyWith(leadingDistribution: TextLeadingDistribution.even)
            : mergedStyle;
        final textStrut = StrutStyle.fromTextStyle(textStyle, forceStrutHeight: true);
        final field = ZiInteractiveEditableText(
          controller: controller,
          focusNode: focusNode,
          obscureText: obscureText,
          maxLines: maxLines,
          keyboardType: keyboardType,
          inputFormatters: inputFormatters,
          style: textStyle,
          locale: locale ?? textStyle.locale,
          strutStyle: textStrut,
          cursorColor: p.brand,
          backgroundCursorColor: p.brandSoft,
          onChanged: onChanged,
          onSubmitted: onSubmitted,
          containerBuilder: (_, editable) => Stack(
            alignment: multi ? Alignment.topLeft : Alignment.centerLeft,
            children: [
              if (placeholder != null && controller.text.isEmpty)
                IgnorePointer(
                  child: Text(
                    placeholder!,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    strutStyle: textStrut,
                    style: textStyle.copyWith(color: p.muted.withValues(alpha: 0.72)),
                  ),
                ),
              editable,
            ],
          ),
        );

        return AnimatedContainer(
          duration: const Duration(milliseconds: 140),
          height: height,
          padding: padding,
          alignment: height != null && !multi ? Alignment.centerLeft : null,
          decoration: BoxDecoration(
            color: backgroundColor ?? p.surface.withValues(alpha: 0.72),
            borderRadius: BorderRadius.circular(radius),
            border: Border.all(
              color: focusNode.hasFocus ? (focusedBorderColor ?? borderColor ?? p.line) : (borderColor ?? p.line),
            ),
          ),
          child: leadingIcon == null && trailing == null
              ? field
              : Row(
                  children: [
                    if (leadingIcon != null) ...[ZiIcon(leadingIcon!, size: 13.5, color: p.muted), const SizedBox(width: 7)],
                    Expanded(child: field),
                    ?trailing,
                  ],
                ),
        );
      },
    );
  }
}

/// 统一旋转状态指示图标（自动管理动画周期，或复用父级 `turns`）。
class ZiSpinIcon extends StatefulWidget {
  const ZiSpinIcon({super.key, this.icon = 'loader', this.size = 13.5, required this.color, this.strokeWidth, this.turns, this.morph = false});

  final String icon;
  final double size;
  final Color color;
  final double? strokeWidth;
  final Animation<double>? turns;
  /// true 时渲染经纬形变球（[ZiMorphSpherePainter]）而非旋转 loader 图标。
  final bool morph;

  @override
  State<ZiSpinIcon> createState() => _ZiSpinIconState();
}

/// 低功耗步进旋转动画（复用 `ZiSteppedClock` 全局单一 ~12.5 FPS 时钟，窗口隐藏/最小化自动停帧，大幅降低 SwiftShader 软件光栅 CPU 占用）。
class ZiSteppedSpinAnimation extends ZiSteppedAnimation {
  ZiSteppedSpinAnimation({super.periodMs = 1100, int stepMs = 80});
}

class _ZiSpinIconState extends State<ZiSpinIcon> {
  ZiSteppedSpinAnimation? _ctrl;

  void _syncCtrl() {
    if (widget.turns == null && _ctrl == null) {
      _ctrl = ZiSteppedSpinAnimation(periodMs: widget.morph ? 7000 : 1100)..start();
    } else if (widget.turns != null && _ctrl != null) {
      _ctrl!.dispose();
      _ctrl = null;
    }
  }

  @override
  void initState() {
    super.initState();
    _syncCtrl();
  }

  @override
  void didUpdateWidget(covariant ZiSpinIcon oldWidget) {
    super.didUpdateWidget(oldWidget);
    _syncCtrl();
  }

  @override
  void dispose() {
    _ctrl?.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final anim = widget.turns ?? _ctrl!;
    if (widget.morph) {
      return RepaintBoundary(
        child: AnimatedBuilder(
          animation: anim,
          builder: (_, _) => CustomPaint(
            size: Size.square(widget.size),
            painter: ZiMorphSpherePainter(phase: anim.value * 6.28318530718 * (widget.turns != null ? 0.157 : 1.0), color: widget.color),
          ),
        ),
      );
    }
    return RepaintBoundary(
      child: RotationTransition(
        turns: anim,
        child: ZiIcon(widget.icon, size: widget.size, color: widget.color, strokeWidth: widget.strokeWidth ?? 1.85),
      ),
    );
  }
}

/// 经纬形变球（C03 原版 1:1 移植）：6 经线 + 4 纬线、半径比 29/32、双色钢蓝线条，
/// 逐段透明度=(基线+深度系数*fz)*亮带，波形/亮带频率与原版一致（t 为真实秒域，
/// 相位周期 7s 时 t = phase*7/2π）；深蓝 disc + 左上高光椭圆，无外圈描边、无中心标记。
class ZiMorphSpherePainter extends CustomPainter {
  const ZiMorphSpherePainter({required this.phase, required this.color, this.fillColor});

  final double phase;
  final Color color;
  /// disc 填充色：非空时以该色填充（发送键整键成球用）；为空用 C03 深蓝底。
  final Color? fillColor;

  @override
  void paint(Canvas canvas, Size size) {
    final s = size.width;
    if (s <= 0) return;
    final c = size.center(Offset.zero);
    final discR = s / 2 - 0.5;
    if (discR <= 0) return;
    final r = discR * 29 / 32;
    final seg = s >= 20 ? 26 : (s >= 15 ? 20 : 14);
    final meridianCount = s >= 15 ? 6 : 4;
    final lats = s >= 15 ? const [-0.85, -0.30, 0.30, 0.85] : const [-0.60, 0.0, 0.60];
    final t = phase * 1.114;
    final rot = t * 0.12;
    const tilt = 0.38;
    final cosT = math.cos(tilt), sinT = math.sin(tilt);
    final meridianW = s >= 20 ? 0.85 : 0.65;
    final parallelW = meridianW * 0.909;
    final alphaBoost = s >= 20 ? 1.0 : (s >= 15 ? 1.18 : 1.32);
    final meridianColor = Color.lerp(color, const Color(0xFF8FB4D9), 0.62) ?? color;
    final parallelColor = Color.lerp(color, const Color(0xFF5B7D9E), 0.62) ?? color;
    final discColor = fillColor ?? (Color.lerp(color, const Color(0xFF141A26), 0.7) ?? color).withValues(alpha: 0.92);

    // 小尺寸（标签/侧栏）不画实心深底：纯线条球面，避免看成黑点。
    if (fillColor != null || s >= 20) {
      canvas.drawCircle(c, discR, Paint()..color = discColor);
    } else if (s >= 15) {
      canvas.drawCircle(c, discR, Paint()..color = discColor.withValues(alpha: 0.30));
    }

    (double, double, double) project(double x, double y, double z) {
      final y1 = y * cosT - z * sinT;
      final z1 = y * sinT + z * cosT;
      return (c.dx + x * r, c.dy - y1 * r, z1);
    }

    final paint = Paint()
      ..style = PaintingStyle.stroke
      ..strokeCap = StrokeCap.round;

    void strokeSeg((double, double, double) a, (double, double, double) b, Color base, double alpha, double w) {
      paint
        ..color = base.withValues(alpha: alpha.clamp(0.0, 1.0))
        ..strokeWidth = w;
      canvas.drawLine(Offset(a.$1, a.$2), Offset(b.$1, b.$2), paint);
    }

    for (var j = 0; j < meridianCount; j++) {
      final phi = rot + j * math.pi / meridianCount;
      final sinPhi = math.sin(phi), cosPhi = math.cos(phi);
      final pts = <(double, double, double)>[];
      for (var i = 0; i <= seg; i++) {
        final th = i / seg * 2 * math.pi;
        final sinTh = math.sin(th);
        final off = math.sin(th * 3 - t * 2.4 + j * 1.3) * sinTh * 0.17;
        final x = sinPhi * sinTh + cosPhi * off;
        final y = math.cos(th);
        final z = cosPhi * sinTh - sinPhi * off;
        final len = math.sqrt(x * x + y * y + z * z);
        pts.add(project(x / len, y / len, z / len));
      }
      for (var k = 0; k < seg; k++) {
        final thm = (k + 0.5) / seg * 2 * math.pi;
        final fb = 0.55 + 0.45 * math.sin(thm * 2 - t * 3.4 + j * 0.9);
        final fz = (((pts[k].$3 + pts[k + 1].$3) / 2) / r * 0.5 + 0.5).clamp(0.0, 1.0);
        strokeSeg(pts[k], pts[k + 1], meridianColor, (0.10 + 0.60 * fz) * fb * alphaBoost, meridianW);
      }
    }

    for (var li = 0; li < lats.length; li++) {
      final lat0 = lats[li];
      final pts = <(double, double, double)>[];
      for (var i = 0; i <= seg; i++) {
        final rawLon = i / seg * 2 * math.pi;
        final lon = rawLon + rot * 0.6;
        final lat = lat0 + 0.11 * math.sin(rawLon * 3 - t * 2.1 + lat0 * 3);
        final cl = math.cos(lat);
        pts.add(project(cl * math.cos(lon), math.sin(lat), cl * math.sin(lon)));
      }
      for (var k = 0; k < seg; k++) {
        final lonm = (k + 0.5) / seg * 2 * math.pi;
        final fb2 = 0.55 + 0.45 * math.sin(lonm * 2 - t * 3.0 + li * 1.4);
        final fz = (((pts[k].$3 + pts[k + 1].$3) / 2) / r * 0.5 + 0.5).clamp(0.0, 1.0);
        strokeSeg(pts[k], pts[k + 1], parallelColor, (0.08 + 0.50 * fz) * fb2 * alphaBoost, parallelW);
      }
    }

    // C03 高光：左上白色椭圆（opacity .07，旋转 -24°），裁在 disc 内。
    canvas.save();
    canvas.clipPath(Path()..addOval(Rect.fromCircle(center: c, radius: discR)));
    canvas.translate(c.dx - discR * 0.375, c.dy - discR * 0.53);
    canvas.rotate(-0.419);
    canvas.drawOval(Rect.fromLTWH(-discR * 0.42, -discR * 0.25, discR * 0.84, discR * 0.5), Paint()..color = const Color(0xFFFFFFFF).withValues(alpha: 0.07));
    canvas.restore();
  }

  @override
  bool shouldRepaint(covariant ZiMorphSpherePainter old) =>
      old.phase != phase || old.color != color || old.fillColor != fillColor;
}


/// 轻量悬停工具提示（用于遥测栏等紧凑控件）。
class ZiHoverTooltip extends StatefulWidget {
  const ZiHoverTooltip({
    super.key,
    required this.tooltip,
    required this.palette,
    this.onTap,
    this.wrapChrome = true,
    this.preferBelow = false,
    this.alignEnd = false,
    this.maxWidth,
    required this.child,
  });

  final String tooltip;
  final ZiDesignPalette palette;
  final VoidCallback? onTap;
  final bool wrapChrome, preferBelow, alignEnd;
  final double? maxWidth;
  final Widget child;

  @override
  State<ZiHoverTooltip> createState() => _ZiHoverTooltipState();
}

class _ZiHoverTooltipState extends State<ZiHoverTooltip> {
  final LayerLink _link = LayerLink();
  final OverlayPortalController _portal = OverlayPortalController();
  bool _hovered = false;

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final inner = widget.wrapChrome
        ? GestureDetector(
            onTap: widget.onTap,
            child: AnimatedContainer(
              duration: const Duration(milliseconds: 55),
              curve: ZiMotion.out,
              padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 1),
              decoration: BoxDecoration(
                color: _hovered ? p.ink.withValues(alpha: p.isDark ? 0.08 : 0.055) : p.ink.withValues(alpha: 0.0),
                borderRadius: BorderRadius.circular(5),
              ),
              child: widget.child,
            ),
          )
        : widget.child;
    final box = MouseRegion(
      cursor: widget.onTap != null
          ? SystemMouseCursors.click
          : (widget.wrapChrome ? SystemMouseCursors.basic : MouseCursor.defer),
      opaque: widget.wrapChrome,
      onEnter: (_) {
        if (widget.wrapChrome) setState(() => _hovered = true);
        if (Overlay.maybeOf(context) != null && !_portal.isShowing) _portal.show();
      },
      onExit: (_) {
        if (widget.wrapChrome) setState(() => _hovered = false);
        if (_portal.isShowing) _portal.hide();
      },
      child: inner,
    );
    if (Overlay.maybeOf(context) == null) return box;
    final tipBox = Container(
      padding: widget.maxWidth != null
          ? const EdgeInsets.symmetric(horizontal: 10, vertical: 6)
          : const EdgeInsets.symmetric(horizontal: 7, vertical: 3),
      decoration: BoxDecoration(
        color: p.ink,
        borderRadius: BorderRadius.circular(widget.maxWidth != null ? 8 : 6),
        boxShadow: widget.maxWidth != null
            ? const [BoxShadow(color: Color(0x28000000), blurRadius: 10, offset: Offset(0, 4))]
            : null,
      ),
      child: Text(
        widget.tooltip,
        softWrap: true,
        style: TextStyle(
          fontSize: widget.maxWidth != null ? 11.0 : 10.5,
          height: widget.maxWidth != null ? 1.4 : null,
          fontWeight: FontWeight.w500,
          color: p.paper,
        ),
      ),
    );
    final below = widget.preferBelow;
    final end = widget.alignEnd;
    final targetAnchor = below ? (end ? Alignment.bottomRight : Alignment.bottomCenter) : (end ? Alignment.topRight : Alignment.topCenter);
    final followerAnchor = below ? (end ? Alignment.topRight : Alignment.topCenter) : (end ? Alignment.bottomRight : Alignment.bottomCenter);
    return OverlayPortal(
      controller: _portal,
      overlayChildBuilder: (_) => Positioned(
        left: 0,
        top: 0,
        child: CompositedTransformFollower(
          link: _link,
          showWhenUnlinked: false,
          targetAnchor: targetAnchor,
          followerAnchor: followerAnchor,
          offset: Offset(0, below ? 6 : -6),
          child: IgnorePointer(
            child: ZiCrossfadeEntrance(
              offsetY: below ? -3 : 3,
              duration: const Duration(milliseconds: 140),
              child: widget.maxWidth != null
                  ? ConstrainedBox(constraints: BoxConstraints(maxWidth: widget.maxWidth!), child: tipBox)
                  : tipBox,
            ),
          ),
        ),
      ),
      child: CompositedTransformTarget(link: _link, child: box),
    );
  }
}

/// 统一轻量徽章胶囊（状态、标签、计数器）。
class ZiBadge extends StatelessWidget {
  const ZiBadge({
    super.key,
    required this.label,
    required this.color,
    required this.backgroundColor,
    this.labelWidget,
    this.borderColor,
    this.icon,
    this.iconSize = 11.5,
    this.fontSize = 10.5,
    this.fontWeight = FontWeight.w600,
    this.padding = const EdgeInsets.symmetric(horizontal: 6.5, vertical: 1.5),
    this.radius = 999,
    this.mono = false,
    this.lang,
  });

  final String label;
  final Widget? labelWidget;
  final Color color, backgroundColor;
  final Color? borderColor;
  final String? icon, lang;
  final double iconSize, fontSize, radius;
  final FontWeight fontWeight;
  final EdgeInsetsGeometry padding;
  final bool mono;

  @override
  Widget build(BuildContext context) {
    final style = mono ? ZiTypography.mono(fontSize: fontSize, fontWeight: fontWeight, color: color, lang: lang) : TextStyle(fontSize: fontSize, fontWeight: fontWeight, color: color);
    final body = labelWidget != null
        ? DefaultTextStyle(style: style, child: labelWidget!)
        : Text(label, style: style);
    return Container(
      padding: padding,
      decoration: BoxDecoration(color: backgroundColor, borderRadius: BorderRadius.circular(radius), border: borderColor != null ? Border.all(color: borderColor!) : null),
      child: icon == null
          ? body
          : Row(mainAxisSize: MainAxisSize.min, children: [ZiIcon(icon!, size: iconSize, color: color), const SizedBox(width: 4), body]),
    );
  }
}

Widget ziDot(Color color, {double size = 6.0}) =>
    Container(width: size, height: size, decoration: BoxDecoration(shape: BoxShape.circle, color: color));

Widget ziDivider(ZiDesignPalette p, {double height = 1.0, Color? color, EdgeInsetsGeometry? margin}) =>
    Container(height: height, margin: margin, color: color ?? p.line);

Widget ziHairlineSep(ZiDesignPalette p, {double hMargin = 0}) =>
    Container(height: 0.7, margin: hMargin > 0 ? EdgeInsets.symmetric(horizontal: hMargin) : null, color: p.seamSoft);

/// 统一弹层子视图返回顶栏（Skills / 模型目录等）。
class ZiPopoverBackHeader extends StatelessWidget {
  const ZiPopoverBackHeader({
    super.key,
    required this.title,
    required this.palette,
    required this.onBack,
    this.trailing,
    this.buttonSize = 22,
    this.circle = true,
  });

  final String title;
  final ZiDesignPalette palette;
  final VoidCallback onBack;
  final Widget? trailing;
  final double buttonSize;
  final bool circle;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return Container(
      padding: const EdgeInsets.fromLTRB(5, 2, 5, 7),
      margin: const EdgeInsets.only(bottom: 3),
      decoration: ziBottomLineDeco(p),
      child: Row(
        children: [
          ZiIconButton(icon: 'arrow-left', size: buttonSize, iconSize: buttonSize * 0.59, radius: 5, circle: circle, idleBackground: p.hover, palette: p, onTap: onBack),
          const SizedBox(width: 6),
          Expanded(child: Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 12.2, fontWeight: FontWeight.w600, color: p.ink.withValues(alpha: 0.90)))),
          if (trailing != null) ...[const SizedBox(width: 6), trailing!],
        ],
      ),
    );
  }
}

Color ziSubagentStatusColor(SubagentView sub, ZiDesignPalette p) => sub.busy
    ? p.brand
    : ((sub.error != null || sub.status == 'failed' || sub.status == 'error')
        ? p.danger
        : ((sub.status == 'completed' || sub.status == 'done') ? p.success : p.muted));

BoxDecoration ziUserBubbleDecoration(ZiDesignPalette p, {double radius = 18, double blur = 14}) => BoxDecoration(
      color: p.bubble,
      borderRadius: BorderRadius.only(topLeft: Radius.circular(radius), topRight: Radius.circular(radius), bottomLeft: Radius.circular(radius), bottomRight: const Radius.circular(4)),
      border: Border.all(color: p.isDark ? const Color(0x29FFFFFF) : const Color(0x13221812)),
      boxShadow: [BoxShadow(color: p.isDark ? const Color(0x22000000) : const Color(0x0D30160A), blurRadius: math.min(blur, 4.0), offset: const Offset(0, 1))],
    );

/// 统一子代理标题行（状态圆点 + 名称 + @handle + profile + 状态胶囊）。
class ZiSubagentHeaderRow extends StatelessWidget {
  const ZiSubagentHeaderRow({
    super.key,
    required this.sub,
    required this.palette,
    this.en = false,
    this.titleSize = 12.2,
    this.dotSize = 6.0,
  });

  final SubagentView sub;
  final ZiDesignPalette palette;
  final bool en;
  final double titleSize, dotSize;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final stCol = ziSubagentStatusColor(sub, p);
    return Row(
      children: [
        ziDot(stCol, size: dotSize),
        const SizedBox(width: 6),
        Expanded(child: Text(sub.name, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: titleSize, fontWeight: FontWeight.w600, color: p.ink))),
        if (sub.handle != null) ...[
          const SizedBox(width: 5),
          ZiBadge(label: sub.handle!, color: p.brand, backgroundColor: p.brandSoft, fontSize: 9.6, padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 1), radius: 5, mono: true),
        ],
        if (sub.profile.isNotEmpty) ...[
          const SizedBox(width: 5),
          ZiBadge(label: sub.profile, color: p.muted, backgroundColor: p.ink.withValues(alpha: p.isDark ? 0.08 : 0.05), fontSize: 9.8, fontWeight: FontWeight.w400, padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 1), radius: 5, mono: true),
        ],
        const SizedBox(width: 6),
        ZiBadge(label: sub.statusLabel(en: en), color: stCol, backgroundColor: stCol.withValues(alpha: 0.12), fontSize: 10.2),
      ],
    );
  }
}

/// 无框纯色滚动跳变 Diff 计数（`+N` / `-M` 垂直数字滚轮 + 轻弹动画，无底色/圆圈背景）。
class ZiDiffCounter extends StatefulWidget {
  const ZiDiffCounter({super.key, required this.added, required this.removed, required this.palette, this.compact = false});

  final int added, removed;
  final ZiDesignPalette palette;
  final bool compact;

  @override
  State<ZiDiffCounter> createState() => _ZiDiffCounterState();
}

class _ZiDiffCounterState extends State<ZiDiffCounter> with SingleTickerProviderStateMixin {
  late final AnimationController _leap = AnimationController(vsync: this, duration: const Duration(milliseconds: 420));

  @override
  void didUpdateWidget(covariant ZiDiffCounter oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.added != widget.added || oldWidget.removed != widget.removed) _leap.forward(from: 0);
  }

  @override
  void dispose() {
    _leap.dispose();
    super.dispose();
  }

  Widget _counter(String prefix, int value, Color textColor, double fs) => ZiHopNumber(
        prefix: prefix,
        text: '$value',
        style: ZiTypography.mono(fontSize: fs, fontWeight: FontWeight.w600, height: 1.25, color: textColor),
      );

  @override
  Widget build(BuildContext context) {
    if (widget.added <= 0 && widget.removed <= 0) return const SizedBox.shrink();
    final fs = widget.compact ? 10.8 : 11.4, p = widget.palette;
    return AnimatedBuilder(
      animation: _leap,
      builder: (context, child) => Transform.scale(scale: 1.0 + math.sin(_leap.value * math.pi) * 0.08, child: child),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          if (widget.added > 0) _counter('+', widget.added, p.isDark ? const Color(0xFF4ADE80) : const Color(0xFF15803D), fs),
          if (widget.added > 0 && widget.removed > 0) SizedBox(width: widget.compact ? 5.5 : 6.5),
          if (widget.removed > 0) _counter('-', widget.removed, p.isDark ? const Color(0xFFF87171) : const Color(0xFFB91C1C), fs),
        ],
      ),
    );
  }
}

/// 统一交付产物列表卡片（主对话与子代理对话共用，委托共享 `ziagent_ui_core`）。
class ZiDesktopDeliverableListCard extends StatelessWidget {
  const ZiDesktopDeliverableListCard({
    super.key,
    required this.entries,
    required this.palette,
    required this.onTapEntry,
    this.radius = 11,
    this.compact = false,
  });

  final List<({ArtifactRef art, String label, int added, int removed})> entries;
  final ZiDesignPalette palette;
  final void Function(ArtifactRef art, String label) onTapEntry;
  final double radius;
  final bool compact;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return ui.ZiDeliverableListCard(
      entries: entries,
      palette: p.toUiPalette(),
      compact: compact,
      onTapEntry: onTapEntry,
      iconBuilder: (name, size, color) => ZiIcon(name, size: size, color: color),
      monoStyle: ZiTypography.mono(fontSize: compact ? 10.2 : 10.6, color: p.muted),
      cardWrapper: (child) => ZiGlassCard(palette: p, radius: radius, child: child),
      rowWrapper: (onTap, builder) => ZiHoverTap(onTap: onTap, builder: (_, hovered, _) => builder(hovered)),
      trailingBuilder: (hovered) => ZiIcon('up-right', size: compact ? 13 : 13.5, color: hovered ? p.brand : p.muted),
    );
  }
}

/// 居中 Dock 收纳 / 展开折叠微胶囊（复用在 To-Do 星轨与无 To-Do 的左右翼收纳手柄）。
class ZiDockChevronPill extends StatelessWidget {
  const ZiDockChevronPill({
    super.key,
    required this.collapsed,
    required this.palette,
    required this.onTap,
    this.opacity = 1.0,
    this.dots = const [],
  });

  final bool collapsed;
  final ZiDesignPalette palette;
  final VoidCallback? onTap;
  final double opacity;
  final List<Color> dots;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final hasDots = dots.isNotEmpty;
    return AnimatedOpacity(
      duration: const Duration(milliseconds: 70),
      curve: ZiMotion.out,
      opacity: opacity,
      child: ZiHoverTap(
        pressScale: onTap != null ? 0.92 : null,
        hoverScale: onTap != null ? 1.06 : null,
        scaleDuration: const Duration(milliseconds: 95),
        onTap: onTap,
        builder: (_, hovered, _) => AnimatedContainer(
          duration: const Duration(milliseconds: 55),
          curve: ZiMotion.out,
          width: hasDots ? null : 28,
          height: hasDots ? 18 : 17,
          padding: hasDots ? const EdgeInsets.symmetric(horizontal: 10) : EdgeInsets.zero,
          decoration: BoxDecoration(
            color: hovered
                ? (p.isDark
                    ? (p.presetId == 'pureBlack' ? const Color(0xFF242424) : const Color(0xFF282E3C))
                    : const Color(0xFFFFFFFF))
                : p.surface.withValues(alpha: p.isDark ? 0.65 : 0.84),
            borderRadius: BorderRadius.circular(999),
            border: Border.all(color: hovered ? p.brandRing : p.glassBorder),
            boxShadow: [BoxShadow(color: p.ink.withValues(alpha: p.isDark ? 0.30 : 0.08), blurRadius: 8, offset: const Offset(0, 2))],
          ),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            mainAxisAlignment: MainAxisAlignment.center,
            children: [
              for (var i = 0; i < dots.length; i++) ...[if (i > 0) const SizedBox(width: 3), ziDot(dots[i], size: 5)],
              if (hasDots) const SizedBox(width: 5),
              ziAnimatedChevron(collapsed, icon: 'down', size: 11, openTurns: 0.5, color: hovered ? p.ink : p.muted, duration: const Duration(milliseconds: 220), curve: ZiMotion.springUi),
            ],
          ),
        ),
      ),
    );
  }
}

/// 统一开关胶囊（设置页 / 连接通道共用）。
class ZiToggleSwitch extends StatelessWidget {
  const ZiToggleSwitch({super.key, required this.value, required this.palette, required this.onChanged, this.enabled = true});

  final bool value, enabled;
  final ZiDesignPalette palette;
  final ValueChanged<bool> onChanged;

  @override
  Widget build(BuildContext context) => Opacity(
        opacity: enabled ? 1.0 : 0.48,
        child: ZiHoverTap(
          enabled: enabled,
          pressScale: 0.93,
          onTap: () => onChanged(!value),
          builder: (_, _, _) => AnimatedContainer(
            duration: const Duration(milliseconds: 180),
            curve: ZiMotion.enter,
            width: 38,
            height: 22,
            padding: const EdgeInsets.all(2),
            decoration: BoxDecoration(borderRadius: BorderRadius.circular(999), color: value ? palette.brand : palette.ink.withValues(alpha: palette.isDark ? 0.18 : 0.16)),
            child: AnimatedAlign(
              duration: const Duration(milliseconds: 190),
              curve: ZiMotion.springUi,
              alignment: value ? Alignment.centerRight : Alignment.centerLeft,
              child: Container(
                width: 18,
                height: 18,
                decoration: BoxDecoration(
                  shape: BoxShape.circle,
                  color: palette.isDark
                      ? (palette.presetId == 'pureBlack' ? const Color(0xFFFFFFFF) : const Color(0xFFF8F7F5))
                      : const Color(0xFFFFFFFF),
                  boxShadow: const [BoxShadow(color: Color(0x38000000), blurRadius: 3, offset: Offset(0, 1))],
                ),
              ),
            ),
          ),
        ),
      );
}

