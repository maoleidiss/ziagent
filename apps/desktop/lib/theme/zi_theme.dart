import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:flutter/widgets.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart';

import '../platform/window_bridge.dart';
import '../services/desktop_logger.dart';
import 'design_tokens.g.dart';

part 'zi_theme_motion.dart';

enum ZiThemePreset {
  orange,
  ice,
  pureWhite,
  deepBlue,
  pureBlack;

  static const ZiThemePreset dark = deepBlue;
}

/// 统一字体与区域字形设置：
/// - Windows 优先 `Segoe UI Variable Text` / `Segoe UI` 呈现清晰西文与数字，回落至可变 `Noto Sans SC` 与大陆简体 `Microsoft YaHei UI`；
/// - 保持原生 `fontWeight` 与字体自身字重轴映射（不注入会覆盖子级加粗的 `fontVariations`）。
abstract final class ZiTypography {
  static String? get uiFontFamily => Platform.isWindows
      ? 'Segoe UI Variable Text'
      : (Platform.isMacOS ? 'PingFang SC' : null);

  static const List<String> uiFontFallback = [
    'Segoe UI Variable',
    'Segoe UI',
    'Noto Sans SC',
    'Microsoft YaHei UI',
    'PingFang SC',
    'Noto Sans CJK SC',
    'sans-serif',
  ];

  static const List<String> monoFontFallback = [
    'Consolas',
    'Segoe UI Variable Text',
    'Segoe UI',
    'Noto Sans SC',
    'Microsoft YaHei UI',
    'PingFang SC',
    'monospace',
  ];

  static Locale appLocale(String lang) =>
      lang == 'en' ? const Locale('en', 'US') : const Locale('zh', 'CN');

  static TextStyle _baseStyle({
    String? fontFamily,
    required List<String> fallback,
    required double fontSize,
    double? height,
    FontWeight? fontWeight,
    Color? color,
    String? lang,
    double? letterSpacing,
    bool tabularFigures = false,
  }) =>
      TextStyle(
        fontFamily: fontFamily,
        fontFamilyFallback: fallback,
        locale: appLocale(lang ?? 'zh-CN'),
        fontSize: fontSize,
        height: height,
        fontWeight: fontWeight,
        fontFeatures: tabularFigures ? const [FontFeature.tabularFigures()] : null,
        letterSpacing: letterSpacing,
        color: color,
      );

  static TextStyle ui({
    double fontSize = 14,
    double? height,
    FontWeight? fontWeight,
    Color? color,
    String? lang,
    double? letterSpacing,
    bool tabularFigures = false,
  }) =>
      _baseStyle(
        fontFamily: uiFontFamily,
        fallback: uiFontFallback,
        fontSize: fontSize,
        height: height,
        fontWeight: fontWeight,
        color: color,
        lang: lang,
        letterSpacing: letterSpacing,
        tabularFigures: tabularFigures,
      );

  static TextStyle mono({
    double fontSize = 11.5,
    double? height,
    FontWeight? fontWeight,
    Color? color,
    String? lang,
    double? letterSpacing,
    bool tabularFigures = true,
  }) =>
      _baseStyle(
        fontFamily: 'Cascadia Mono',
        fallback: monoFontFallback,
        fontSize: fontSize,
        height: height,
        fontWeight: fontWeight,
        color: color,
        lang: lang,
        letterSpacing: letterSpacing,
        tabularFigures: tabularFigures,
      );
}

/// 1:1 Open Design `workbench.css` 物理与缓动曲线常量。
abstract final class ZiMotion {
  static const Curve out = Cubic(0.23, 1.0, 0.32, 1.0);
  static const Curve enter = Cubic(0.22, 1.0, 0.36, 1.0);
  static const Curve move = Cubic(0.25, 1.0, 0.5, 1.0);
  static const Curve drawer = Cubic(0.32, 0.72, 0.0, 1.0);
  static const Curve springUi = Cubic(0.22, 1.24, 0.36, 1.0);
}


class ZiThemePrefs {
  const ZiThemePrefs({
    this.preset = ZiThemePreset.orange,
    this.frostOpacity = ZiDesignMetrics.defaultFrostOpacity,
    this.frostBlur = ZiDesignMetrics.defaultFrostBlur,
    this.frostSaturation = ZiDesignMetrics.defaultFrostSaturation,
    this.frostHighlight = 0.55,
    this.desktopBackdropOpacity = 0.0,
    this.fontScale = 1.0,
    this.language = 'zh-CN',
    this.enterAction = 'send',
    this.sendShortcut = 'enter',
    this.asyncInputMode = 'steer',
    this.chatViewMode = 'classic',
    this.outputStyle = 'milestone',
    this.contentStyle = 'product',
    this.stepViewMode = 'compact',
    this.thoughtExpandedByDefault = false,
    this.sidebarBottomOrder = defaultSidebarBottomOrder,
    this.showSidebarUsage = true,
    this.showSidebarSchedules = true,
    this.showSidebarConnections = true,
    this.showSidebarPlatform = true,
    this.bottomLeftItems = defaultBottomLeftItems,
    this.bottomRightItems = defaultBottomRightItems,
    this.showBottomBar = true,
    this.showBottomWorkdir = true,
    this.showBottomCompactions = true,
    this.showBottomTokens = true,
    this.showBottomCache = true,
    this.showBottomSpeed = true,
    this.showBottomElapsed = true,
    this.bottomElapsedAlways = true,
    this.showBottomCost = true,
    this.autoPreview = true,
    this.visualComponents = false,
    this.notifyOnFinish = true,
    this.preventSleep = true,
    this.updateChannel = 'stable',
    this.autoDownloadUpdate = true,
    this.autoArchiveDays = 'never',
this.autoStart = false,
  });

  static const List<String> defaultSidebarBottomOrder = ['usage', 'schedules', 'connections', 'platform'];
  static const List<String> defaultBottomLeftItems = ['workdir'];
  static const List<String> defaultBottomRightItems = ['compactions', 'tokens', 'cache', 'speed', 'elapsed', 'cost'];

  final ZiThemePreset preset;
  final double frostOpacity;
  final double frostBlur;
  final double frostSaturation;
  /// 假玻璃顶部高光强度（0.0..1.0，仅渐变绘制、零模糊开销，全玻璃面统一叠加）。
  final double frostHighlight;
  /// 左侧边栏与顶部栏对 Windows 桌面的淡模糊透映强度（0.0 = 关闭，恢复原版锐利外观且零额外开销；范围 0.0..1.0）。
  final double desktopBackdropOpacity;
  final double fontScale;

  /// 将原本基础上的 120% 比例定义为新的全局默认 100% 基准。
  static const double fontScaleBaseline = 1.20;

  double get effectiveRenderScale => fontScale.clamp(0.80, 1.45) * fontScaleBaseline;
  final String language;
  final String enterAction; // send | newline
  final String sendShortcut; // enter | ctrlEnter | ctrlShiftEnter
  bool get sendOnEnter => sendShortcut == 'enter';
  final String asyncInputMode; // steer | queue
  final String chatViewMode; // classic | timeline
  final String outputStyle; // milestone | silent | explanatory
  final String contentStyle; // product | technical
  final String stepViewMode; // compact | expanded
  final bool thoughtExpandedByDefault;
  bool get traceExpandedByDefault => thoughtExpandedByDefault;
  bool get stepExpandedByDefault => stepViewMode == 'expanded';
  final List<String> sidebarBottomOrder;
  final bool showSidebarUsage;
  final bool showSidebarSchedules;
  final bool showSidebarConnections;
  final bool showSidebarPlatform;
  final List<String> bottomLeftItems;
  final List<String> bottomRightItems;
  final bool showBottomBar;
  final bool showBottomWorkdir;
  final bool showBottomCompactions;
  final bool showBottomTokens;
  final bool showBottomCache;
  final bool showBottomSpeed;
  final bool showBottomElapsed;
  final bool bottomElapsedAlways;
  final bool showBottomCost;
  final bool autoPreview;
  final bool visualComponents;
  final bool notifyOnFinish;
  final bool preventSleep;
  final String updateChannel; // stable | beta | nightly
  final bool autoDownloadUpdate;
  final String autoArchiveDays; // never | 30 | 90
final bool autoStart;

  static bool isDarkPreset(ZiThemePreset p) =>
      p == ZiThemePreset.deepBlue || p == ZiThemePreset.pureBlack;

  static String _normalizeShortcut(String? raw) => switch (raw) {
        'ctrlEnter' => 'ctrlEnter',
        'ctrlShiftEnter' => 'ctrlShiftEnter',
        _ => 'enter',
      };

  static List<String> normalizeSidebarBottomOrder(Iterable<String>? raw) {
    final out = <String>[];
    if (raw != null) {
      for (final id in raw) {
        if (defaultSidebarBottomOrder.contains(id) && !out.contains(id)) out.add(id);
      }
    }
    for (final id in defaultSidebarBottomOrder) {
      if (!out.contains(id)) out.add(id);
    }
    return List<String>.unmodifiable(out);
  }

  bool isSidebarQuickItemVisible(String id) => switch (id) {
        'usage' => showSidebarUsage,
        'schedules' => showSidebarSchedules,
        'connections' => showSidebarConnections,
        'platform' => showSidebarPlatform,
        _ => false,
      };

  ZiThemePrefs setSidebarQuickItemVisible(String id, bool visible) => switch (id) {
        'usage' => copyWith(showSidebarUsage: visible),
        'schedules' => copyWith(showSidebarSchedules: visible),
        'connections' => copyWith(showSidebarConnections: visible),
        'platform' => copyWith(showSidebarPlatform: visible),
        _ => this,
      };

  ZiThemePrefs reorderSidebarBottomItem(String draggedId, String targetId) {
    if (draggedId == targetId) return this;
    final list = List<String>.of(normalizeSidebarBottomOrder(sidebarBottomOrder));
    final from = list.indexOf(draggedId);
    final to = list.indexOf(targetId);
    if (from < 0 || to < 0) return this;
    list.removeAt(from);
    list.insert(to, draggedId);
    return copyWith(sidebarBottomOrder: list);
  }

  static ({List<String> left, List<String> right}) normalizeBottomTelemetryLayout(Iterable<String>? rawLeft, Iterable<String>? rawRight) {
    final valid = {...defaultBottomLeftItems, ...defaultBottomRightItems};
    final left = <String>[];
    final right = <String>[];
    void take(Iterable<String>? raw, List<String> into) {
      if (raw != null) {
        for (final id in raw) {
          if (valid.contains(id) && !left.contains(id) && !right.contains(id)) into.add(id);
        }
      }
    }

    take(rawLeft, left);
    take(rawRight, right);
    for (final id in defaultBottomLeftItems) {
      if (!left.contains(id) && !right.contains(id)) left.add(id);
    }
    for (final id in defaultBottomRightItems) {
      if (!left.contains(id) && !right.contains(id)) right.add(id);
    }
    return (left: List<String>.unmodifiable(left), right: List<String>.unmodifiable(right));
  }

  bool isBottomTelemetryItemVisible(String id) => switch (id) {
        'workdir' => showBottomWorkdir,
        'compactions' => showBottomCompactions,
        'tokens' => showBottomTokens,
        'cache' => showBottomCache,
        'speed' => showBottomSpeed,
        'elapsed' => showBottomElapsed,
        'cost' => showBottomCost,
        _ => false,
      };

  ZiThemePrefs setBottomTelemetryItemVisible(String id, bool visible) => switch (id) {
        'workdir' => copyWith(showBottomWorkdir: visible),
        'compactions' => copyWith(showBottomCompactions: visible),
        'tokens' => copyWith(showBottomTokens: visible),
        'cache' => copyWith(showBottomCache: visible),
        'speed' => copyWith(showBottomSpeed: visible),
        'elapsed' => copyWith(showBottomElapsed: visible),
        'cost' => copyWith(showBottomCost: visible),
        _ => this,
      };

  ZiThemePrefs moveBottomTelemetryItem({required String itemId, required bool toRight, String? beforeId}) {
    final norm = normalizeBottomTelemetryLayout(bottomLeftItems, bottomRightItems);
    final left = List<String>.of(norm.left);
    final right = List<String>.of(norm.right);
    left.remove(itemId);
    right.remove(itemId);
    final target = toRight ? right : left;
    final idx = beforeId != null ? target.indexOf(beforeId) : -1;
    if (idx >= 0) {
      target.insert(idx, itemId);
    } else {
      target.add(itemId);
    }
    return copyWith(bottomLeftItems: left, bottomRightItems: right);
  }

  ZiThemePrefs copyWith({
    ZiThemePreset? preset,
    double? frostOpacity,
    double? frostBlur,
    double? frostSaturation,
    double? frostHighlight,
    double? desktopBackdropOpacity,
    double? fontScale,
    String? language,
    String? enterAction,
    String? sendShortcut,
    bool? sendOnEnter,
    String? asyncInputMode,
    String? chatViewMode,
    String? outputStyle,
    String? contentStyle,
    String? stepViewMode,
    bool? thoughtExpandedByDefault,
    bool? traceExpandedByDefault,
    List<String>? sidebarBottomOrder,
    bool? showSidebarUsage,
    bool? showSidebarSchedules,
    bool? showSidebarConnections,
    bool? showSidebarPlatform,
    List<String>? bottomLeftItems,
    List<String>? bottomRightItems,
    bool? showBottomBar,
    bool? showBottomWorkdir,
    bool? showBottomCompactions,
    bool? showBottomTokens,
    bool? showBottomCache,
    bool? showBottomSpeed,
    bool? showBottomElapsed,
    bool? bottomElapsedAlways,
    bool? showBottomCost,
    bool? autoPreview,
    bool? visualComponents,
    bool? notifyOnFinish,
    bool? preventSleep,
    String? updateChannel,
    bool? autoDownloadUpdate,
    String? autoArchiveDays,
bool? autoStart,
  }) {
    var nextEnterAction = enterAction ?? this.enterAction;
    var nextSendShortcut = sendShortcut != null ? _normalizeShortcut(sendShortcut) : this.sendShortcut;

    if (enterAction != null && sendShortcut == null) {
      if (enterAction == 'send') {
        nextEnterAction = 'send';
        nextSendShortcut = 'enter';
      } else {
        nextEnterAction = 'newline';
        if (nextSendShortcut == 'enter') nextSendShortcut = 'ctrlEnter';
      }
    } else if (sendShortcut != null && enterAction == null) {
      nextEnterAction = nextSendShortcut == 'enter' ? 'send' : 'newline';
    } else if (sendOnEnter != null && enterAction == null && sendShortcut == null) {
      nextEnterAction = sendOnEnter ? 'send' : 'newline';
      nextSendShortcut = sendOnEnter ? 'enter' : (this.sendShortcut == 'enter' ? 'ctrlEnter' : this.sendShortcut);
    } else {
      nextEnterAction = nextSendShortcut == 'enter' ? 'send' : 'newline';
    }

    final bottomNorm = normalizeBottomTelemetryLayout(bottomLeftItems ?? this.bottomLeftItems, bottomRightItems ?? this.bottomRightItems);
    return ZiThemePrefs(
      preset: preset ?? this.preset,
      frostOpacity: frostOpacity ?? this.frostOpacity,
      frostBlur: frostBlur ?? this.frostBlur,
      frostSaturation: frostSaturation ?? this.frostSaturation,
      frostHighlight: (frostHighlight ?? this.frostHighlight).clamp(0.0, 1.0),
      desktopBackdropOpacity: (desktopBackdropOpacity ?? this.desktopBackdropOpacity).clamp(0.0, 1.0),
      fontScale: fontScale ?? this.fontScale,
      language: language ?? this.language,
      enterAction: nextEnterAction,
      sendShortcut: nextSendShortcut,
      asyncInputMode: asyncInputMode == 'queue' ? 'queue' : (asyncInputMode ?? this.asyncInputMode),
      chatViewMode: chatViewMode == 'timeline' ? 'timeline' : (chatViewMode ?? this.chatViewMode),
      outputStyle: const {'milestone', 'silent', 'explanatory'}.contains(outputStyle) ? outputStyle! : this.outputStyle,
      contentStyle: const {'product', 'technical'}.contains(contentStyle) ? contentStyle! : this.contentStyle,
      stepViewMode: const {'compact', 'expanded'}.contains(stepViewMode) ? stepViewMode! : this.stepViewMode,
      thoughtExpandedByDefault: thoughtExpandedByDefault ?? traceExpandedByDefault ?? this.thoughtExpandedByDefault,
      sidebarBottomOrder: sidebarBottomOrder != null
          ? normalizeSidebarBottomOrder(sidebarBottomOrder)
          : normalizeSidebarBottomOrder(this.sidebarBottomOrder),
      showSidebarUsage: showSidebarUsage ?? this.showSidebarUsage,
      showSidebarSchedules: showSidebarSchedules ?? this.showSidebarSchedules,
      showSidebarConnections: showSidebarConnections ?? this.showSidebarConnections,
      showSidebarPlatform: showSidebarPlatform ?? this.showSidebarPlatform,
      bottomLeftItems: bottomNorm.left,
      bottomRightItems: bottomNorm.right,
      showBottomBar: showBottomBar ?? this.showBottomBar,
      showBottomWorkdir: showBottomWorkdir ?? this.showBottomWorkdir,
      showBottomCompactions: showBottomCompactions ?? this.showBottomCompactions,
      showBottomTokens: showBottomTokens ?? this.showBottomTokens,
      showBottomCache: showBottomCache ?? this.showBottomCache,
      showBottomSpeed: showBottomSpeed ?? this.showBottomSpeed,
      showBottomElapsed: showBottomElapsed ?? this.showBottomElapsed,
      bottomElapsedAlways: bottomElapsedAlways ?? this.bottomElapsedAlways,
      showBottomCost: showBottomCost ?? this.showBottomCost,
      autoPreview: autoPreview ?? this.autoPreview,
      // 桌面富视觉组件开关当前永久关闭，保留字段与门控机制待后续重构。
      visualComponents: visualComponents == true ? false : (visualComponents ?? this.visualComponents),
      notifyOnFinish: notifyOnFinish ?? this.notifyOnFinish,
      preventSleep: preventSleep ?? this.preventSleep,
      updateChannel: const {'stable', 'beta', 'nightly'}.contains(updateChannel) ? updateChannel! : this.updateChannel,
      autoDownloadUpdate: autoDownloadUpdate ?? this.autoDownloadUpdate,
      autoArchiveDays: autoArchiveDays ?? this.autoArchiveDays,
autoStart: autoStart ?? this.autoStart,
    );
  }

  ZiDesignPalette resolvePalette([Brightness? _]) => switch (preset) {
        ZiThemePreset.ice => ZiDesignPalette.ice,
        ZiThemePreset.pureWhite => ZiDesignPalette.pureWhite,
        ZiThemePreset.deepBlue => ZiDesignPalette.deepBlue,
        ZiThemePreset.pureBlack => ZiDesignPalette.pureBlack,
        ZiThemePreset.orange => ZiDesignPalette.light,
      };

  static Future<ZiThemePrefs> load() async {
    final file = _prefsFile();
    if (file == null || !await file.exists()) return const ZiThemePrefs();
    try {
      final raw = jsonDecode(await file.readAsString()) as Map<String, dynamic>;
      return ZiThemePrefs.fromJsonMap(raw);
    } catch (_) {
      return const ZiThemePrefs();
    }
  }

  factory ZiThemePrefs.fromJsonMap(Map<String, dynamic> raw) {
      final presetRaw = (raw['preset'] ?? '').toString();
      final legacyMode = (raw['color_mode'] ?? '').toString();
      final legacyLight = (raw['light_preset'] ?? 'orange').toString();
      final legacyDark = (raw['dark_preset'] ?? 'deepBlue').toString();
      final preset = switch (presetRaw) {
        'ice' => ZiThemePreset.ice,
        'pureWhite' => ZiThemePreset.pureWhite,
        'dark' || 'deepBlue' => ZiThemePreset.deepBlue,
        'pureBlack' => ZiThemePreset.pureBlack,
        'orange' => ZiThemePreset.orange,
        _ => legacyMode == 'dark'
            ? (legacyDark == 'pureBlack' ? ZiThemePreset.pureBlack : ZiThemePreset.deepBlue)
            : switch (legacyLight) {
                'ice' => ZiThemePreset.ice,
                'pureWhite' => ZiThemePreset.pureWhite,
                _ => ZiThemePreset.orange,
              },
      };
      final rawOp = (raw['frost_opacity'] as num?)?.toDouble();
      final rawBlur = (raw['frost_blur'] as num?)?.toDouble();
      final rawSat = (raw['frost_saturation'] as num?)?.toDouble();
      final isLegacy = raw['frost_v2'] != true &&
          rawOp != null &&
          (rawOp - 0.70).abs() < 0.01 &&
          rawBlur != null &&
          (rawBlur - 28.0).abs() < 0.5;
      double clampPref(double? rawV, double def, double lo, double hi) =>
          (isLegacy ? def : (rawV ?? def)).clamp(lo, hi);
      final shortcutRaw = raw['send_shortcut']?.toString();
      final sendShortcut = shortcutRaw != null
          ? _normalizeShortcut(shortcutRaw)
          : (raw['send_on_enter'] == false ? 'ctrlEnter' : 'enter');
      final enterAction = sendShortcut == 'enter' ? 'send' : 'newline';
      final rawScale = (raw['font_scale'] as num?)?.toDouble();
      final double migratedScale;
      if (raw['font_scale_v2'] == true) {
        migratedScale = (rawScale ?? 1.0).clamp(0.80, 1.45);
      } else if (rawScale == null || (rawScale - 1.0).abs() < 0.01) {
        migratedScale = 1.0;
      } else {
        migratedScale = (((rawScale / fontScaleBaseline) * 20).round() / 20.0).clamp(0.80, 1.45);
      }
      final rawDesktopBackdrop = (raw['desktop_backdrop_opacity'] as num?)?.toDouble();
      final sidebarOrder = normalizeSidebarBottomOrder(
        (raw['sidebar_bottom_order'] as List?)?.map((e) => e.toString()),
      );
      final bottomNorm = normalizeBottomTelemetryLayout(
        (raw['bottom_left_items'] as List?)?.map((e) => e.toString()),
        (raw['bottom_right_items'] as List?)?.map((e) => e.toString()),
      );
      return ZiThemePrefs(
        preset: preset,
        frostOpacity: clampPref(rawOp, ZiDesignMetrics.defaultFrostOpacity, 0.20, 1.0),
        frostBlur: clampPref(rawBlur, ZiDesignMetrics.defaultFrostBlur, 0.0, 40.0),
        frostSaturation: clampPref(rawSat, ZiDesignMetrics.defaultFrostSaturation, 0.8, 2.0),
        frostHighlight: clampPref((raw['frost_highlight'] as num?)?.toDouble(), 0.55, 0.0, 1.0),
        desktopBackdropOpacity: clampPref(rawDesktopBackdrop, 0.0, 0.0, 1.0),
        fontScale: migratedScale,
        language: raw['language'] == 'en' ? 'en' : 'zh-CN',
        enterAction: enterAction,
        sendShortcut: sendShortcut,
        asyncInputMode: raw['async_input_mode'] == 'queue' ? 'queue' : 'steer',
        chatViewMode: raw['chat_view_mode'] == 'timeline' ? 'timeline' : 'classic',
        outputStyle: const {'milestone', 'silent', 'explanatory'}.contains(raw['output_style']) ? raw['output_style'].toString() : 'milestone',
        contentStyle: const {'product', 'technical'}.contains(raw['content_style']) ? raw['content_style'].toString() : 'product',
        stepViewMode: raw['step_view_mode'] == 'expanded' ? 'expanded' : 'compact',
        thoughtExpandedByDefault: raw['thought_expanded_v2'] == true,
        sidebarBottomOrder: sidebarOrder,
        showSidebarUsage: raw['show_sidebar_usage'] != false,
        showSidebarSchedules: raw['show_sidebar_schedules'] != false,
        showSidebarConnections: raw['show_sidebar_connections'] != false,
        showSidebarPlatform: raw['show_sidebar_platform'] != false,
        bottomLeftItems: bottomNorm.left,
        bottomRightItems: bottomNorm.right,
        showBottomBar: raw['show_bottom_bar'] != false,
        showBottomWorkdir: raw['show_bottom_workdir'] != false,
        showBottomCompactions: raw['show_bottom_compactions'] != false,
        showBottomTokens: raw['show_bottom_tokens'] != false,
        showBottomCache: raw['show_bottom_cache'] != false,
        showBottomSpeed: raw['show_bottom_speed'] != false,
        showBottomElapsed: raw['show_bottom_elapsed'] != false,
        bottomElapsedAlways: raw['bottom_elapsed_always'] != false,
        showBottomCost: raw['show_bottom_cost'] != false,
        autoPreview: raw['auto_preview'] != false,
        visualComponents: false,
        notifyOnFinish: raw['notify_on_finish'] != false,
        preventSleep: raw['prevent_sleep'] != false,
        updateChannel: const {'stable', 'beta', 'nightly'}.contains(raw['update_channel'])
            ? raw['update_channel'].toString()
            : 'stable',
        autoDownloadUpdate: raw['auto_download_update'] != false,
        autoArchiveDays: const {'never', '30', '90'}.contains(raw['auto_archive_days'])
            ? raw['auto_archive_days'].toString()
            : 'never',
        autoStart: raw['auto_start'] == true,
      );
  }

  Map<String, dynamic> toJsonMap() => {
      'preset': preset.name,
      'frost_v2': true,
      'frost_opacity': frostOpacity,
      'frost_blur': frostBlur,
      'frost_saturation': frostSaturation,
      'frost_highlight': frostHighlight,
      'desktop_backdrop_opacity': desktopBackdropOpacity,
      'font_scale_v2': true,
      'font_scale': fontScale,
      'language': language,
      'enter_action': enterAction,
      'send_shortcut': sendShortcut,
      'send_on_enter': sendOnEnter,
      'async_input_mode': asyncInputMode,
      'chat_view_mode': chatViewMode,
      'output_style': outputStyle,
      'content_style': contentStyle,
      'step_view_mode': stepViewMode,
      'thought_expanded_v2': thoughtExpandedByDefault,
      'sidebar_bottom_order': sidebarBottomOrder,
      'show_sidebar_usage': showSidebarUsage,
      'show_sidebar_schedules': showSidebarSchedules,
      'show_sidebar_connections': showSidebarConnections,
      'show_sidebar_platform': showSidebarPlatform,
      'bottom_left_items': bottomLeftItems,
      'bottom_right_items': bottomRightItems,
      'show_bottom_bar': showBottomBar,
      'show_bottom_workdir': showBottomWorkdir,
      'show_bottom_compactions': showBottomCompactions,
      'show_bottom_tokens': showBottomTokens,
      'show_bottom_cache': showBottomCache,
      'show_bottom_speed': showBottomSpeed,
      'show_bottom_elapsed': showBottomElapsed,
      'bottom_elapsed_always': bottomElapsedAlways,
      'show_bottom_cost': showBottomCost,
      'auto_preview': autoPreview,
      'visual_components': visualComponents,
      'notify_on_finish': notifyOnFinish,
      'prevent_sleep': preventSleep,
      'update_channel': updateChannel,
      'auto_download_update': autoDownloadUpdate,
      'auto_archive_days': autoArchiveDays,
      'auto_start': autoStart,
    };

  Future<void> save() async {
    final file = _prefsFile();
    if (file == null) return;
    await file.parent.create(recursive: true);
    await file.writeAsString(jsonEncode(toJsonMap()));
  }

  static File? _prefsFile() {
    final ziHome = DesktopLogger.resolveZiHomeDir();
    if (ziHome == null) return null;
    return File(
      '${ziHome.path}${Platform.pathSeparator}desktop_settings.json',
    );
  }
}

/// 低内存静态 Skia 极光背景 + 左侧边栏/顶部栏实时桌面壁纸淡模糊映射（0 FPS 静置与忙碌零空转）。
/// - 极光底图按主题/尺寸静态烘焙单张低分辨率图，不再在 SwiftShader 上逐帧重绘；
/// - 左侧边栏与顶部栏叠加原生 Windows 壁纸预模糊微图（~80 KB）并按窗口屏幕坐标实时对齐映射，
///   实现类似 Win11 Mica 的柔和通透桌面折射，同时保持主对话区高对比可读与零额外 CPU/GPU 负担。
class ZiAuroraBackdrop extends StatefulWidget {
  const ZiAuroraBackdrop({
    super.key,
    required this.palette,
    required this.frostBlur,
    required this.frostSaturation,
    this.frostOpacity = ZiDesignMetrics.defaultFrostOpacity,
    this.desktopBackdropOpacity = 0.0,
    this.chromeSidebarWidth = 0.0,
    this.chromeTopHeight = 32.0,
    required this.active,
    required this.child,
  });

  final ZiDesignPalette palette;
  final double frostBlur;
  final double frostSaturation;
  final double frostOpacity;
  final double desktopBackdropOpacity;
  final double chromeSidebarWidth;
  final double chromeTopHeight;
  final bool active;
  final Widget child;

  @override
  State<ZiAuroraBackdrop> createState() => _ZiAuroraBackdropState();
}

class _AuroraClock extends ChangeNotifier {
  List<double>? desktopRect;

  void touch() => notifyListeners();

  void updateDesktopRect(List<double> rect) {
    final prev = desktopRect;
    if (prev != null &&
        prev.length == 4 &&
        (prev[0] - rect[0]).abs() < 0.0005 &&
        (prev[1] - rect[1]).abs() < 0.0005 &&
        (prev[2] - rect[2]).abs() < 0.0005 &&
        (prev[3] - rect[3]).abs() < 0.0005) {
      return;
    }
    desktopRect = rect;
    notifyListeners();
  }
}

class _AuroraSurfaceCache {
  ui.FragmentShader? shader;
  ui.Image? image;
  ui.Image? desktopImage;
  Uint8List? desktopPngBytes;
  String? presetId;
  int width = 0, height = 0, epoch = 0, desktopEpoch = 0;
  double sat = -1, blur = -1;
  bool baking = false, disposed = false;

  void invalidateImage() {
    epoch++;
    baking = false;
    image?.dispose();
    image = null;
    width = 0;
    height = 0;
    sat = -1;
    blur = -1;
  }

  void clearDesktopImageOnly() {
    desktopEpoch++;
    desktopImage?.dispose();
    desktopImage = null;
  }

  void dispose() {
    disposed = true;
    invalidateImage();
    clearDesktopImageOnly();
    desktopPngBytes = null;
    shader?.dispose();
    shader = null;
  }
}

class _ZiAuroraBackdropState extends State<ZiAuroraBackdrop> {
  static Future<ui.FragmentProgram?>? _programFuture;
  ui.FragmentProgram? _program;
  late final AppLifecycleListener _lifecycle;
  StreamSubscription<bool>? _visSub;
  StreamSubscription<List<double>>? _rectSub;
  StreamSubscription<DesktopBackdropPayload>? _backdropSub;
  final _AuroraClock _clock = _AuroraClock();
  final _AuroraSurfaceCache _cache = _AuroraSurfaceCache();
  bool _windowVisible = ZiWindowBridge.isVisible;
  bool _desktopReflectionActive = false;

  bool get _wantsDesktopReflection => widget.desktopBackdropOpacity > 0.005;

  @override
  void initState() {
    super.initState();
    _clock.desktopRect = ZiWindowBridge.lastDesktopRect;
    _programFuture ??= ui.FragmentProgram.fromAsset('shaders/aurora_desk.frag')
        .then<ui.FragmentProgram?>((p) => p)
        .catchError((Object e, StackTrace st) {
          DesktopLogger.error('theme', 'Failed to load shaders/aurora_desk.frag', e, st);
          return null;
        });
    _programFuture!.then((prog) {
      if (mounted && prog != null) setState(() => _program = prog);
    });
    _lifecycle = AppLifecycleListener(
      onShow: () => _setVisible(true),
      onResume: () => _setVisible(true),
      onHide: () => _setVisible(false),
      onPause: () => _setVisible(false),
    );
    _visSub = ZiWindowBridge.onVisibilityChanged.listen(_setVisible);
    _syncDesktopReflectionActive();
  }

  @override
  void didUpdateWidget(covariant ZiAuroraBackdrop oldWidget) {
    super.didUpdateWidget(oldWidget);
    if ((oldWidget.desktopBackdropOpacity > 0.005) != _wantsDesktopReflection) {
      _syncDesktopReflectionActive();
    }
  }

  void _syncDesktopReflectionActive() {
    final want = _wantsDesktopReflection;
    if (_desktopReflectionActive == want) return;
    _desktopReflectionActive = want;
    if (want) {
      _rectSub ??= ZiWindowBridge.onDesktopRectChanged.listen(_clock.updateDesktopRect);
      _backdropSub ??= ZiWindowBridge.onDesktopBackdropUpdated.listen(_applyDesktopBackdrop);
      unawaited(ZiWindowBridge.setDesktopBackdropEnabled(true));
      unawaited(_loadInitialDesktopBackdrop());
    } else {
      unawaited(_rectSub?.cancel());
      _rectSub = null;
      unawaited(_backdropSub?.cancel());
      _backdropSub = null;
      unawaited(ZiWindowBridge.setDesktopBackdropEnabled(false));
      _cache.clearDesktopImageOnly();
      _cache.desktopPngBytes = null;
      _clock.touch();
    }
  }

  Future<void> _loadInitialDesktopBackdrop() async {
    final payload = await ZiWindowBridge.getDesktopBackdrop();
    if (!mounted || !_desktopReflectionActive || payload == null) return;
    _applyDesktopBackdrop(payload);
  }

  void _applyDesktopBackdrop(DesktopBackdropPayload payload) {
    if (_cache.disposed || !_desktopReflectionActive) return;
    _cache.desktopPngBytes = payload.pngBytes;
    if (payload.rect != null) _clock.updateDesktopRect(payload.rect!);
    if (_windowVisible) {
      unawaited(_decodeDesktopPng(payload.pngBytes));
    }
  }

  Future<void> _decodeDesktopPng(Uint8List pngBytes) async {
    final myEpoch = ++_cache.desktopEpoch;
    try {
      final codec = await ui.instantiateImageCodec(pngBytes);
      final frame = await codec.getNextFrame();
      codec.dispose();
      final img = frame.image;
      if (_cache.disposed || !_windowVisible || !_desktopReflectionActive || _cache.desktopEpoch != myEpoch) {
        img.dispose();
        return;
      }
      _cache.desktopImage?.dispose();
      _cache.desktopImage = img;
      _clock.touch();
    } catch (_) {}
  }

  void _setVisible(bool visible) {
    if (_windowVisible == visible) return;
    _windowVisible = visible;
    if (!visible) {
      _cache.invalidateImage();
      _cache.clearDesktopImageOnly();
    } else {
      if (_desktopReflectionActive) {
        final bytes = _cache.desktopPngBytes;
        if (bytes != null && _cache.desktopImage == null) {
          unawaited(_decodeDesktopPng(bytes));
        }
      }
      _clock.touch();
    }
  }

  @override
  void dispose() {
    _visSub?.cancel();
    _rectSub?.cancel();
    _backdropSub?.cancel();
    _lifecycle.dispose();
    _clock.dispose();
    _cache.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final sat = widget.frostSaturation.clamp(0.8, 2.0);
    final blurNorm = (widget.frostBlur / 40.0).clamp(0.0, 1.0);
    final bg = RepaintBoundary(
      child: CustomPaint(
        painter: _AuroraPainter(
          program: _program,
          cache: _cache,
          palette: widget.palette,
          clock: _clock,
          blurFactor: blurNorm,
          saturation: sat,
          frostOpacity: widget.frostOpacity.clamp(0.20, 1.0),
          desktopBackdropOpacity: widget.desktopBackdropOpacity.clamp(0.0, 1.0),
          chromeSidebarWidth: widget.chromeSidebarWidth,
          chromeTopHeight: widget.chromeTopHeight,
        ),
        child: const SizedBox.expand(),
      ),
    );
    return Stack(fit: StackFit.expand, children: [bg, widget.child]);
  }
}

class _AuroraPainter extends CustomPainter {
  _AuroraPainter({
    required this.program,
    required this.cache,
    required this.palette,
    required this.clock,
    required this.blurFactor,
    required this.saturation,
    required this.frostOpacity,
    required this.desktopBackdropOpacity,
    required this.chromeSidebarWidth,
    required this.chromeTopHeight,
  }) : super(repaint: clock);

  final ui.FragmentProgram? program;
  final _AuroraSurfaceCache cache;
  final ZiDesignPalette palette;
  final _AuroraClock clock;
  final double blurFactor;
  final double saturation;
  final double frostOpacity;
  final double desktopBackdropOpacity;
  final double chromeSidebarWidth;
  final double chromeTopHeight;

  static (int, int) _cacheDims(Size size) {
    if (size.width <= 0 || size.height <= 0) return (216, 136);
    final aspect = (size.width / size.height).clamp(0.35, 3.5);
    const area = 28800.0;
    final rawW = math.sqrt(area * aspect);
    final rawH = area / rawW;
    return (
      ((rawW / 8.0).round() * 8).clamp(96, 320),
      ((rawH / 8.0).round() * 8).clamp(96, 320),
    );
  }

  void _scheduleBake(int lowWi, int lowHi) {
    cache.baking = true;
    final myEpoch = cache.epoch;
    final lowW = lowWi.toDouble(), lowH = lowHi.toDouble();
    final refSpan = math.max(lowW, lowH);
    final shader = cache.shader ??= program!.fragmentShader();
    final p = palette;
    var i = 0;

    shader.setFloat(i++, lowW);
    shader.setFloat(i++, lowH);
    shader.setFloat(i++, 0.0);
    shader.setFloat(i++, saturation);
    shader.setFloat(i++, 1.0);

    void pushColor(Color c, [double alphaScale = 1.0]) {
      shader.setFloat(i++, c.r);
      shader.setFloat(i++, c.g);
      shader.setFloat(i++, c.b);
      shader.setFloat(i++, (c.a * alphaScale).clamp(0.0, 1.0));
    }

    // 方案丙浅色调：橙/冰主题在烘焙时把背板往品牌色轻染（仍以白为主）；待完整设计同步写入令牌覆盖后可删。
    final tintLight = !p.isDark && (p.presetId == 'orange' || p.presetId == 'ice');
    final bases = p.appBaseColors;
    for (var b = 0; b < 3; b++) {
      final base = b < bases.length ? bases[b] : p.desk;
      pushColor(tintLight ? Color.lerp(base, p.brand, 0.07 + b * 0.03)! : base);
    }
    final cStops = p.auroraConicStops;
    for (var s = 1; s <= 4; s++) {
      shader.setFloat(i++, s < cStops.length ? cStops[s] : s * 0.2);
    }
    final cCols = p.auroraConicColors;
    for (var k = 0; k < 5; k++) {
      pushColor(k < cCols.length ? cCols[k] : p.deskGlowA, tintLight ? 1.45 : 1.0);
    }

    final orbs = p.auroraOrbs;
    final pulses = List<double>.filled(5, 1.0);
    for (var k = 0; k < 5; k++) {
      final o = k < orbs.length ? orbs[k] : orbs.last;
      final x = (o.cx + math.sin(o.ph) * o.ax) * lowW;
      final y = (o.cy + math.cos(o.ph * 1.3) * o.ay) * lowH;
      final rad = o.r * refSpan * (0.94 + 0.085 * math.sin(o.ph));
      pulses[k] = 0.88 + 0.12 * math.sin(o.ph);
      shader.setFloat(i++, x);
      shader.setFloat(i++, y);
      shader.setFloat(i++, 1.0 / math.max(1.0, rad * o.sx));
      shader.setFloat(i++, 1.0 / math.max(1.0, rad * o.sy));
    }
    for (var k = 0; k < 5; k++) {
      pushColor((k < orbs.length ? orbs[k] : orbs.last).inner, pulses[k] * (tintLight ? 1.18 : 1.0));
    }
    for (var k = 0; k < 5; k++) {
      pushColor((k < orbs.length ? orbs[k] : orbs.last).mid, pulses[k] * (tintLight ? 1.18 : 1.0));
    }
    for (var k = 0; k < 5; k++) {
      shader.setFloat(i++, (k < orbs.length ? orbs[k] : orbs.last).midStop);
    }

    final bounds = Rect.fromLTWH(0, 0, lowW, lowH);
    final recorder = ui.PictureRecorder();
    Canvas(recorder, bounds).drawRect(bounds, Paint()..shader = shader);
    final pic = recorder.endRecording();
    final fut = pic.toImage(lowWi, lowHi);
    pic.dispose();
    void finish(ui.Image img) {
      if (cache.disposed || cache.epoch != myEpoch) {
        img.dispose();
        return;
      }
      cache.image?.dispose();
      cache.image = img;
      cache.presetId = p.presetId;
      cache.width = lowWi;
      cache.height = lowHi;
      cache.sat = saturation;
      cache.blur = blurFactor;
      cache.baking = false;
      clock.touch();
    }

    fut.then((rawImg) {
      // 烘焙阶段在低清画布上做真实高斯模糊：参数变化时重烘焙一次，静置帧零开销。
      final sigma = blurFactor * 6.0;
      if (sigma <= 0.05) {
        finish(rawImg);
        return;
      }
      final rec2 = ui.PictureRecorder();
      Canvas(rec2, Rect.fromLTWH(0, 0, lowW, lowH)).drawImage(rawImg, Offset.zero, Paint()..imageFilter = ui.ImageFilter.blur(sigmaX: sigma, sigmaY: sigma, tileMode: ui.TileMode.clamp));
      rec2.endRecording().toImage(lowWi, lowHi).then((blurred) {
        rawImg.dispose();
        finish(blurred);
      }, onError: (_) => finish(rawImg));
    }, onError: (_) {
      if (cache.epoch == myEpoch) cache.baking = false;
    });
  }

  void _paintDesktopChromeReflection(Canvas canvas, Size size) {
    final intensity = desktopBackdropOpacity.clamp(0.0, 1.0);
    if (intensity <= 0.005) return;

    final sideW = chromeSidebarWidth.clamp(0.0, size.width);
    final topH = chromeTopHeight.clamp(0.0, size.height);
    if (sideW <= 0.5 && topH <= 0.5) return;

    // 仅在用户通过滑条主动开启时，在左侧边栏 + 顶部栏壳层区域叠加淡模糊透明桌面映射，保持主对话区干净锐利。
    final chromePath = Path();
    if (sideW > 0.5) {
      chromePath.addRect(Rect.fromLTWH(0, 0, sideW + 6, size.height));
    }
    if (topH > 0.5) {
      chromePath.addRect(Rect.fromLTWH(sideW > 0.5 ? sideW : 0, 0, size.width - (sideW > 0.5 ? sideW : 0), topH + 10));
    }

    final img = cache.desktopImage;
    final p = palette;
    final baseReflectAlpha = switch (p.presetId) {
      'pureWhite' => 0.30,
      'pureBlack' => 0.28,
      'deepBlue' => 0.40,
      _ => 0.42,
    };
    final reflectAlpha = (baseReflectAlpha * intensity).clamp(0.02, 0.55);
    // 背板高斯模糊的真实作用面：重绘时对侧栏/顶栏投影离屏模糊一次（静态图，无逐帧开销）。
    final sigma = blurFactor.clamp(0.0, 1.0) * 24.0;

    // 真拆分：两个不相交矩形各起独立 saveLayer——左栏整高 (0,0,sideW,size.height)
    // 与顶栏剩余 (sideW,0,size.width-sideW,topH)（无左栏时顶栏用整宽）。
    // 双栏常态先前外接矩形 = 全画布、无收益；分片后离屏总面积仅
    // sideW*H + (W-sideW)*topH。每层内仍 clipPath(chromePath) 保壳层形状，
    // 再 clipRect(layerRect) 与之求交，只绘本层区域（左上重叠角不重复绘制）；
    // 任一栏缺席时分片表自然只剩一项，即单层情形。
    // 接缝伪影（已知接受）：分界处对侧分片的模糊采样被本层 saveLayer 边界以
    // clamp 截断复制边缘像素；源为平滑桌面映射 + 雾面层，仅轻微不连续，
    // 且 chromePath 的 +6/+10 出血带亦被分片边界截断——颜色/alpha 公式与改前一致。
    final hasSide = sideW > 0.5;
    final hasTop = topH > 0.5;
    final layerRects = <Rect>[
      if (hasSide) Rect.fromLTWH(0, 0, sideW, size.height),
      if (hasTop) Rect.fromLTWH(hasSide ? sideW : 0, 0, size.width - (hasSide ? sideW : 0), topH),
    ].where((r) => r.width > 0.5 && r.height > 0.5).toList();

    // 绘制内容：全画布坐标绘制（渐变按整窗坐标生成，保证分片两侧颜色连续），
    // 可见范围由外层 clipPath + clipRect 限定，绘制公式与拆分前逐字一致。
    void paintReflectionContent() {
      if (img != null && img.width > 0 && img.height > 0) {
        final r = clock.desktopRect;
        final iw = img.width.toDouble();
        final ih = img.height.toDouble();
        final double nx = (r != null && r.length >= 4) ? r[0] : 0.08;
        final double ny = (r != null && r.length >= 4) ? r[1] : 0.06;
        final double nw = (r != null && r.length >= 4) ? r[2] : 0.72;
        final double nh = (r != null && r.length >= 4) ? r[3] : 0.78;
        final sx0 = (nx * iw).clamp(0.0, math.max(0.0, iw - 2.0)).toDouble();
        final sy0 = (ny * ih).clamp(0.0, math.max(0.0, ih - 2.0)).toDouble();
        final sx1 = ((nx + nw) * iw).clamp(sx0 + 1.0, iw).toDouble();
        final sy1 = ((ny + nh) * ih).clamp(sy0 + 1.0, ih).toDouble();
        final src = Rect.fromLTRB(sx0, sy0, sx1, sy1);
        canvas.drawImageRect(
          img,
          src,
          Offset.zero & size,
          Paint()
            ..filterQuality = FilterQuality.low
            ..color = Color.fromRGBO(255, 255, 255, reflectAlpha),
        );
      }

      // 柔和磨砂雾面层，随自定义滑条平滑缩放，避免默认状态下发虚。
      final veilTop = p.isDark
          ? (p.presetId == 'pureBlack' ? const Color(0xFF141414) : const Color(0xFF131A27))
          : (p.presetId == 'pureWhite' ? const Color(0xFFFFFFFF) : p.surface);
      final veilBot = p.isDark
          ? (p.presetId == 'pureBlack' ? const Color(0xFF0A0A0A) : const Color(0xFF0B1018))
          : p.sidebarBg;
      final veilAlpha = ((p.isDark ? 0.16 : 0.20) * intensity).clamp(0.01, 0.24);
      canvas.drawRect(
        Offset.zero & size,
        Paint()
          ..shader = LinearGradient(
            begin: Alignment.topLeft,
            end: Alignment.bottomRight,
            stops: const [0.0, 0.35, 0.62],
            colors: [
              veilTop.withValues(alpha: veilAlpha * 1.15),
              veilBot.withValues(alpha: veilAlpha * 0.55),
              veilBot.withValues(alpha: 0.0),
            ],
          ).createShader(Offset.zero & size),
      );
    }

    for (final layerRect in layerRects) {
      canvas.save();
      canvas.clipPath(chromePath);
      canvas.clipRect(layerRect);
      if (sigma > 0.05) canvas.saveLayer(layerRect, Paint()..imageFilter = ui.ImageFilter.blur(sigmaX: sigma, sigmaY: sigma, tileMode: ui.TileMode.clamp));
      paintReflectionContent();
      if (sigma > 0.05) canvas.restore();
      canvas.restore();
    }
  }

  @override
  void paint(Canvas canvas, Size size) {
    if (size.isEmpty) return;
    if (program == null) {
      _paintFallback(canvas, size);
      _paintDesktopChromeReflection(canvas, size);
      return;
    }
    final (lowWi, lowHi) = _cacheDims(size);
    final dirty = cache.image == null ||
        cache.presetId != palette.presetId ||
        cache.width != lowWi ||
        cache.height != lowHi ||
        (cache.sat - saturation).abs() > 0.005 ||
        (cache.blur - blurFactor).abs() > 0.005;

    if (dirty && !cache.baking) _scheduleBake(lowWi, lowHi);

    if (cache.image case final img?) {
      canvas.drawImageRect(
        img,
        Rect.fromLTWH(0, 0, img.width.toDouble(), img.height.toDouble()),
        Offset.zero & size,
        Paint()..filterQuality = FilterQuality.low,
      );
    } else {
      _paintFallback(canvas, size);
    }
    _paintDesktopChromeReflection(canvas, size);
  }

  static ui.ColorFilter _saturationFilter(double s) {
    // 标准亮度权重饱和矩阵，与 aurora_desk.frag 的 adjustSat 同口径（回退路径对齐）。
    const wr = 0.2126, wg = 0.7152, wb = 0.0722;
    final inv = 1 - s;
    return ui.ColorFilter.matrix(<double>[
      wr * inv + s, wg * inv, wb * inv, 0, 0,
      wr * inv, wg * inv + s, wb * inv, 0, 0,
      wr * inv, wg * inv, wb * inv + s, 0, 0,
      0, 0, 0, 1, 0,
    ]);
  }

  void _paintFallback(Canvas canvas, Size size) {
    final rect = Offset.zero & size;
    final p = palette;
    final bases = p.appBaseColors;
    final satFilter = (saturation - 1).abs() > 0.01 ? _saturationFilter(saturation) : null;
    final basePaint = Paint()
      ..shader = LinearGradient(begin: Alignment.topLeft, end: Alignment.bottomRight, stops: const [0.0, 0.5, 1.0], colors: bases.length >= 3 ? bases.sublist(0, 3) : [p.desk, p.shell, p.desk]).createShader(rect);
    if (satFilter != null) basePaint.colorFilter = satFilter;
    canvas.drawRect(rect, basePaint);
    final diag = math.max(size.width, size.height);
    for (final o in p.auroraOrbs) {
      final rad = o.r * diag;
      canvas.save();
      canvas.translate(o.cx * size.width, o.cy * size.height);
      canvas.scale(o.sx, o.sy);
      final orbPaint = Paint()
        ..shader = ui.Gradient.radial(Offset.zero, rad, [o.inner, o.mid, o.mid.withValues(alpha: 0.0)], [0.0, o.midStop, 1.0]);
      if (satFilter != null) orbPaint.colorFilter = satFilter;
      canvas.drawCircle(Offset.zero, rad, orbPaint);
      canvas.restore();
    }
  }

  @override
  bool shouldRepaint(covariant _AuroraPainter old) =>
      old.program != program ||
      old.palette.presetId != palette.presetId ||
      (old.blurFactor - blurFactor).abs() > 0.005 ||
      (old.saturation - saturation).abs() > 0.005 ||
      (old.frostOpacity - frostOpacity).abs() > 0.005 ||
      (old.desktopBackdropOpacity - desktopBackdropOpacity).abs() > 0.005 ||
      (old.chromeSidebarWidth - chromeSidebarWidth).abs() > 0.5 ||
      (old.chromeTopHeight - chromeTopHeight).abs() > 0.5;
}

enum ZiGlassLayer { shell, pane, activeTab, composer, popover, card }

/// 轻量通透玻璃容器（纯 Skia 渐变与高光描边，无高耗 GPU `BackdropFilter` 离屏模糊）。
class ZiGlassPanel extends StatelessWidget {
  const ZiGlassPanel({
    super.key,
    required this.palette,
    required this.frostOpacity,
    this.frostHighlight = 0.55,
    this.layer = ZiGlassLayer.pane,
    this.radius = ZiDesignMetrics.paneRadius,
    this.borderRadius,
    this.borderColor,
    this.borderWidth = 1.0,
    this.clipContent = true,
    this.padding,
    this.elevated = false,
    this.bridgeLeft,
    this.bridgeRight,
    this.hideBottomBorder = false,
    this.focusRingColor,
    required this.child,
  });

  ZiGlassPanel.fromPrefs({
    super.key,
    required this.palette,
    required ZiThemePrefs prefs,
    this.layer = ZiGlassLayer.pane,
    this.radius = ZiDesignMetrics.paneRadius,
    this.borderRadius,
    this.borderColor,
    this.borderWidth = 1.0,
    this.clipContent = true,
    this.padding,
    this.elevated = false,
    this.bridgeLeft,
    this.bridgeRight,
    this.hideBottomBorder = false,
    this.focusRingColor,
    required this.child,
  }) : frostOpacity = prefs.frostOpacity, frostHighlight = prefs.frostHighlight;

  final ZiDesignPalette palette;
  final double frostOpacity;
  final double frostHighlight;
  final ZiGlassLayer layer;
  final double radius;
  final BorderRadius? borderRadius;
  final Color? borderColor;
  final double borderWidth;
  final bool clipContent;
  final EdgeInsetsGeometry? padding;
  final bool elevated;
  final double? bridgeLeft;
  final double? bridgeRight;
  final bool hideBottomBorder;
  final Color? focusRingColor;
  final Widget child;

  static BorderRadius _insetBorderRadius(BorderRadius br, double inset) {
    if (inset <= 0 || br == BorderRadius.zero) return br;
    Radius shrink(Radius r) => r == Radius.zero
        ? Radius.zero
        : Radius.elliptical(math.max(0.0, r.x - inset), math.max(0.0, r.y - inset));
    return BorderRadius.only(
      topLeft: shrink(br.topLeft),
      topRight: shrink(br.topRight),
      bottomLeft: shrink(br.bottomLeft),
      bottomRight: shrink(br.bottomRight),
    );
  }

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final op = frostOpacity.clamp(0.20, 1.0);
    final br = borderRadius ?? BorderRadius.circular(radius);
    final isDark = p.isDark;
    final isPureBlack = p.presetId == 'pureBlack';
    final isIce = p.presetId == 'ice';
    final isPureWhite = p.presetId == 'pureWhite';
    double oa(double b, double s, double lo, double hi) => (b + op * s).clamp(lo, hi);
    Color c(Color col, double b, double s, double lo, double hi) => col.withValues(alpha: oa(b, s, lo, hi));

    final hasBridge = bridgeLeft != null && bridgeRight != null && bridgeRight! > bridgeLeft! + 6;

    final (gradColors, begin, end, borderCol, _, _, _) = switch (layer) {
      ZiGlassLayer.shell => (
        isDark
            ? (isPureBlack
                ? [c(const Color(0xFF141414), 0.40, 0.45, 0.30, 0.92), c(const Color(0xFF080808), 0.32, 0.45, 0.24, 0.88)]
                : [c(const Color(0xFF101520), 0.40, 0.45, 0.30, 0.92), c(const Color(0xFF080B11), 0.32, 0.45, 0.24, 0.88)])
            : [c(const Color(0xFFFFFFFF), 0.30, 0.50, 0.20, 0.90), c(p.sidebarBg, 0.18, 0.50, 0.12, 0.82)],
        Alignment.topLeft, Alignment.bottomRight, p.glassBorder, 1.0, 1.08, 0.0,
      ),
      ZiGlassLayer.pane => (
        isDark
            ? (isPureBlack
                ? [c(const Color(0xFF0E0E0E), 0.50, 0.42, 0.38, 0.96), c(const Color(0xFF070707), 0.42, 0.42, 0.32, 0.92), c(const Color(0xFF0B0B0B), 0.46, 0.42, 0.35, 0.94)]
                : [c(const Color(0xFF0E131D), 0.50, 0.42, 0.38, 0.96), c(const Color(0xFF070A10), 0.42, 0.42, 0.32, 0.92), c(const Color(0xFF0B0F17), 0.46, 0.42, 0.35, 0.94)])
            : [c(p.paper, 0.78, 0.20, 0.72, 0.995), c(p.paper, 0.76, 0.20, 0.70, 0.99)],
        Alignment.topCenter, Alignment.bottomCenter, p.paneBorder, 0.55, 1.04, 0.0,
      ),
      ZiGlassLayer.activeTab => (
        isDark
            ? (isPureBlack
                ? [c(const Color(0xFF161616), 0.50, 0.42, 0.38, 0.96), c(const Color(0xFF0E0E0E), 0.46, 0.42, 0.35, 0.94)]
                : [c(const Color(0xFF141A26), 0.50, 0.42, 0.38, 0.96), c(const Color(0xFF0E131D), 0.46, 0.42, 0.35, 0.94)])
            : [c(p.paper, 0.72, 0.22, 0.65, 0.97), c(p.paper, 0.78, 0.20, 0.72, 0.995)],
        Alignment.topCenter, Alignment.bottomCenter, p.paneBorder, 0.92, 1.06, 0.0,
      ),
      // composer 雾面半透：底色不透明度抬高（默认 frost 下约 0.60–0.74），
      // 背后内容只隐约透出大概轮廓、不再看清字；上下色接近保持扁平，靠 rim 描边与软影定形。
      ZiGlassLayer.composer => (
        isDark
            ? (isPureBlack
                ? [c(const Color(0xFF171717), 0.52, 0.30, 0.44, 0.86), c(const Color(0xFF111111), 0.46, 0.28, 0.38, 0.82)]
                : [c(const Color(0xFF151C29), 0.52, 0.30, 0.44, 0.86), c(const Color(0xFF101623), 0.46, 0.28, 0.38, 0.82)])
            : [
                c(isPureWhite ? const Color(0xFFFFFFFF) : (isIce ? const Color(0xFFF4F9FF) : const Color(0xFFFFF7EC)), 0.54, 0.28, 0.48, 0.84),
                c(isPureWhite ? const Color(0xFFFAFAFC) : (isIce ? const Color(0xFFF1F7FF) : const Color(0xFFFFF5EA)), 0.48, 0.26, 0.42, 0.80),
              ],
        Alignment.topCenter, Alignment.bottomCenter, p.composerBorder, 1.10, 1.15, 0.0,
      ),
      ZiGlassLayer.popover => (
        isDark
            ? (isPureBlack
                ? [c(const Color(0xFF171717), 0.80, 0.18, 0.72, 0.995), c(const Color(0xFF0D0D0D), 0.78, 0.18, 0.70, 0.99), c(const Color(0xFF121212), 0.79, 0.18, 0.71, 0.99)]
                : [c(const Color(0xFF171D2A), 0.80, 0.18, 0.72, 0.995), c(const Color(0xFF0D111A), 0.78, 0.18, 0.70, 0.99), c(const Color(0xFF121723), 0.79, 0.18, 0.71, 0.99)])
            : [
                c(const Color(0xFFFFFFFF), 0.82, 0.16, 0.74, 0.995),
                c(isPureWhite ? const Color(0xFFFAFAFC) : (isIce ? const Color(0xFFF6FAFF) : const Color(0xFFFFFCF9)), 0.80, 0.16, 0.72, 0.99),
                c(const Color(0xFFF5F5F7), 0.81, 0.16, 0.73, 0.992),
              ],
        Alignment.topLeft, Alignment.bottomRight,
        isDark ? const Color(0x33FFFFFF) : (isPureWhite ? const Color(0x1C111214) : (isIce ? const Color(0x220F172A) : const Color(0x22221812))),
        1.15, 1.20, 6.0,
      ),
      ZiGlassLayer.card => (
        isDark
            ? (isPureBlack
                ? [c(const Color(0xFF161616), 0.28, 0.48, 0.18, 0.88), c(const Color(0xFF0D0D0D), 0.20, 0.48, 0.12, 0.82)]
                : [c(const Color(0xFF151B27), 0.28, 0.48, 0.18, 0.88), c(const Color(0xFF0D111B), 0.20, 0.48, 0.12, 0.82)])
            : [c(const Color(0xFFFFFFFF), 0.84, 0.14, 0.78, 0.99), c(isPureWhite ? const Color(0xFFF8F8FA) : (isIce ? const Color(0xFFF4F8FF) : const Color(0xFFFCF9F6)), 0.80, 0.14, 0.74, 0.98)],
        Alignment.topLeft, Alignment.bottomRight, p.paneBorder, 0.65, 1.0, 0.0,
      ),
    };

    final effectiveBorderCol = borderColor ?? borderCol;
    final Border? regularBorder = (hasBridge || layer == ZiGlassLayer.composer || layer == ZiGlassLayer.activeTab)
        ? null
        : (hideBottomBorder
            ? Border(
                left: BorderSide(color: effectiveBorderCol, width: borderWidth),
                top: BorderSide(color: effectiveBorderCol, width: borderWidth),
                right: BorderSide(color: effectiveBorderCol, width: borderWidth),
                bottom: BorderSide.none,
              )
            : Border.all(color: effectiveBorderCol, width: borderWidth));

    final shadowRgb = isDark ? (0, 0, 0) : (isPureWhite ? (17, 18, 20) : (isIce ? (15, 23, 42) : (90, 42, 16)));
    BoxShadow glassShadow(double alpha, double blur, double spread, double dy) => BoxShadow(
          color: Color.fromRGBO(shadowRgb.$1, shadowRgb.$2, shadowRgb.$3, alpha),
          blurRadius: blur,
          spreadRadius: spread,
          offset: Offset(0, dy),
        );

    final isFullPaneLayer = layer == ZiGlassLayer.pane || layer == ZiGlassLayer.shell;
    // composer 扁平化：只保留大 blur、低 alpha 的弥散软影（硬边 painter 已移除），
    // 浅色若有若无、深色略增可见度；非 elevated 的 composer（预览顶栏/群聊输入）不带影。
    final shadows = layer == ZiGlassLayer.composer
        ? (elevated ? <BoxShadow>[glassShadow(isDark ? 0.30 : 0.10, 16, -6, 8)] : const <BoxShadow>[])
        : (layer == ZiGlassLayer.activeTab || isFullPaneLayer)
            ? const <BoxShadow>[]
            : elevated
                ? <BoxShadow>[glassShadow(isDark ? 0.38 : 0.065, 10, -2, 4)]
                : <BoxShadow>[glassShadow(isDark ? 0.22 : 0.04, 6, -2, 2)];

    final clippedChild = clipContent && br != BorderRadius.zero && padding == null
        ? ClipRRect(
            borderRadius: _insetBorderRadius(br, regularBorder != null ? borderWidth : 0.0),
            clipBehavior: isFullPaneLayer ? Clip.hardEdge : Clip.antiAlias,
            child: child,
          )
        : child;

    final innerChild = (layer == ZiGlassLayer.pane || layer == ZiGlassLayer.shell)
        ? RepaintBoundary(child: clippedChild)
        : clippedChild;

    final sheenI = frostHighlight.clamp(0.0, 1.0);
    // composer 走扁平透明路线：高光只留四成，避免顶部亮带读作圆柱面立体感。
    final effectiveSheenI = layer == ZiGlassLayer.composer ? sheenI * 0.42 : sheenI;
    // pane 为承载大面积内容的整面层（预览/侧栏，默认层）：高光渐变叠在内容上只读作顶部灰雾，故排除；
    // 小型浮层（composer/popover/card/activeTab）保留 sheen 维持玻璃质感。
    final sheenedChild = effectiveSheenI > 0.01 && layer != ZiGlassLayer.pane
        ? Stack(
            fit: StackFit.passthrough,
            children: [
              innerChild,
              Positioned.fill(child: ZiGlassSheen(intensity: effectiveSheenI, borderRadius: br)),
            ],
          )
        : innerChild;

    Widget surface = Container(
      padding: padding,
      decoration: BoxDecoration(
        borderRadius: br,
        gradient: LinearGradient(
          begin: begin,
          end: end,
          colors: gradColors,
        ),
        border: regularBorder,
        boxShadow: shadows,
      ),
      child: sheenedChild,
    );

    if (hasBridge) {
      surface = CustomPaint(
        foregroundPainter: _BridgedBorderPainter(
          radius: br,
          borderColor: effectiveBorderCol,
          specularColor: p.glassSpecular.withValues(alpha: isDark ? 0.18 : 0.92),
          gapLeft: bridgeLeft!,
          gapRight: bridgeRight!,
        ),
        child: surface,
      );
    } else if (layer == ZiGlassLayer.composer) {
      // 全圆角贴合方向轮廓光 + 极微弱内高光环（消除大圆角顶部截断直线生硬感）
      surface = CustomPaint(
        foregroundPainter: _ComposerRimPainter(
          radius: br,
          isDark: isDark,
          isIce: isIce,
          isNeutralLight: isPureWhite,
          focusRingColor: focusRingColor,
        ),
        child: surface,
      );
    } else if (layer == ZiGlassLayer.popover) {
      // 1:1 inset 0 1px 0 var(--glass-specular) 顶部精致高光
      surface = CustomPaint(
        foregroundPainter: _SpecularTopRimPainter(
          radius: br,
          color: p.glassSpecular.withValues(alpha: isDark ? 0.22 : 0.94),
        ),
        child: surface,
      );
    }

    return surface;
  }
}

/// 桌面端假玻璃顶部高光层：零模糊、单次渐变绘制（强度由 frostHighlight 驱动），
/// 叠在玻璃面内容之上、描边画笔之下，观感接近真玻璃边缘光而无实时模糊开销。
class ZiGlassSheen extends StatelessWidget {
  const ZiGlassSheen({super.key, required this.intensity, this.borderRadius, this.circle = false});

  final double intensity;
  final BorderRadius? borderRadius;
  final bool circle;

  @override
  Widget build(BuildContext context) {
    final i = intensity.clamp(0.0, 1.0);
    if (i <= 0.01) return const SizedBox.shrink();
    return IgnorePointer(
      child: DecoratedBox(
        decoration: BoxDecoration(
          shape: circle ? BoxShape.circle : BoxShape.rectangle,
          borderRadius: circle ? null : borderRadius,
          gradient: LinearGradient(
            begin: Alignment.topCenter,
            end: Alignment.bottomCenter,
            stops: const [0.0, 0.5, 1.0],
            colors: [
              const Color(0xFFFFFFFF).withValues(alpha: 0.26 * i),
              const Color(0xFFFFFFFF).withValues(alpha: 0.08 * i),
              const Color(0x00FFFFFF),
            ],
          ),
        ),
      ),
    );
  }
}

class _ComposerRimPainter extends CustomPainter {
  const _ComposerRimPainter({
    required this.radius,
    required this.isDark,
    required this.isIce,
    this.isNeutralLight = false,
    this.focusRingColor,
  });

  final BorderRadius radius;
  final bool isDark;
  final bool isIce;
  final bool isNeutralLight;
  final Color? focusRingColor;

  @override
  void paint(Canvas canvas, Size size) {
    if (size.width <= 6 || size.height <= 6) return;
    final outerRect = Rect.fromLTWH(0.5, 0.5, size.width - 1.0, size.height - 1.0);
    final outerRRect = radius.toRRect(outerRect);
    final baseRim = isDark
        ? const Color(0x28FFFFFF)
        : (isNeutralLight
            ? const Color(0x16111214)
            : (isIce ? const Color(0x130F172A) : const Color(0x13221812)));
    final outerPaint = Paint()
      ..style = PaintingStyle.stroke
      ..strokeWidth = focusRingColor != null ? 1.35 : 1.0
      ..color = focusRingColor ?? baseRim;
    canvas.drawRRect(outerRRect, outerPaint);

    final innerRect = Rect.fromLTWH(1.5, 1.5, size.width - 3.0, size.height - 3.0);
    if (innerRect.width > 4 && innerRect.height > 4) {
      final innerRRect = BorderRadius.only(
        topLeft: Radius.circular(math.max(0.0, radius.topLeft.x - 1.0)),
        topRight: Radius.circular(math.max(0.0, radius.topRight.x - 1.0)),
        bottomLeft: Radius.circular(math.max(0.0, radius.bottomLeft.x - 1.0)),
        bottomRight: Radius.circular(math.max(0.0, radius.bottomRight.x - 1.0)),
      ).toRRect(innerRect);
      final innerPaint = Paint()
        ..style = PaintingStyle.stroke
        ..strokeWidth = 1.0
        ..shader = ui.Gradient.linear(
          Offset(0, innerRect.top),
          Offset(0, innerRect.bottom),
          // 内高光环降至若有若无：只作玻璃边缘提示，不再形成顶部亮面立体感。
          isDark
              ? const [Color(0x1AFFFFFF), Color(0x00FFFFFF)]
              : const [Color(0x30FFFFFF), Color(0x00FFFFFF)],
          const [0.0, 0.55],
        );
      canvas.drawRRect(innerRRect, innerPaint);
    }
  }

  @override
  bool shouldRepaint(covariant _ComposerRimPainter old) =>
      old.radius != radius ||
      old.isDark != isDark ||
      old.isIce != isIce ||
      old.isNeutralLight != isNeutralLight ||
      old.focusRingColor != focusRingColor;
}

class _SpecularTopRimPainter extends CustomPainter {
  const _SpecularTopRimPainter({required this.radius, required this.color});
  final BorderRadius radius;
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    if (size.width <= 8) return;
    final tl = radius.topLeft.x.clamp(0.0, size.width * 0.45);
    final tr = radius.topRight.x.clamp(0.0, size.width * 0.45);
    final paint = Paint()
      ..color = color
      ..strokeWidth = 1.0;
    canvas.drawLine(Offset(tl + 2, 1.25), Offset(size.width - tr - 2, 1.25), paint);
  }

  @override
  bool shouldRepaint(covariant _SpecularTopRimPainter old) =>
      old.color != color || old.radius != radius;
}

class _BridgedBorderPainter extends CustomPainter {
  const _BridgedBorderPainter({
    required this.radius,
    required this.borderColor,
    required this.specularColor,
    required this.gapLeft,
    required this.gapRight,
  });

  final BorderRadius radius;
  final Color borderColor;
  final Color specularColor;
  final double gapLeft;
  final double gapRight;

  @override
  void paint(Canvas canvas, Size size) {
    final rrect = radius.toRRect(Rect.fromLTWH(0.5, 0.5, size.width - 1, size.height - 1));
    final paint = Paint()
      ..color = borderColor
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.0;

    // 除顶部标签桥接区间外完整绘制边框（evenOdd 裁剪替代 Path.combine，零布尔分配）。
    canvas.save();
    final clip = Path()
      ..fillType = PathFillType.evenOdd
      ..addRect(Offset.zero & size)
      ..addRect(Rect.fromLTRB(
        (gapLeft + 1.0).clamp(0.0, size.width),
        0.0,
        (gapRight - 1.0).clamp(0.0, size.width),
        4.0,
      ));
    canvas.clipPath(clip);
    canvas.drawRRect(rrect, paint);
    final spec = Paint()
      ..color = specularColor
      ..strokeWidth = 1.0;
    canvas.drawLine(Offset(rrect.tlRadiusX, 1.5), Offset(size.width - rrect.trRadiusX, 1.5), spec);
    canvas.restore();
  }

  @override
  bool shouldRepaint(covariant _BridgedBorderPainter old) =>
      old.borderColor != borderColor ||
      old.specularColor != specularColor ||
      old.radius != radius ||
      (old.gapLeft - gapLeft).abs() > 0.5 ||
      (old.gapRight - gapRight).abs() > 0.5;
}

final Map<String, ZiUiPalette> _desktopUiPaletteCache = <String, ZiUiPalette>{};

extension ZiDesignPaletteUiX on ZiDesignPalette {
  ZiUiPalette toUiPalette() => _desktopUiPaletteCache.putIfAbsent(
        presetId,
        () => ZiUiPalette(
          isDark: isDark,
          bg: paper,
          surface: surface,
          surfaceElevated: shell,
          surfaceSubtle: tabIdle,
          borderSubtle: line,
          borderSoft: paneBorder,
          fg: ink,
          fgSecondary: ink.withValues(alpha: 0.78),
          fgMuted: muted,
          fgSubtle: muted.withValues(alpha: 0.65),
          brand: brand,
          brandSoft: brandSoft,
          brandRing: brandRing,
          line: line,
          paper: paper,
          accentBlue: brand,
          accentGreen: success,
          warnAmber: warn,
          dangerRed: danger,
          pillShell: shell,
          dotInactive: ink.withValues(alpha: isDark ? 0.25 : 0.20),
          brandOn: brandOn,
          hover: hover,
          glassSpecular: glassSpecular,
          presetId: presetId,
        ),
      );
}
