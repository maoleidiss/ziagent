import 'dart:convert';

/// 分组件玻璃作用域（对齐来源包 glass_scope 的分组件独立设置）。
enum GlassScope { dock, composer, sheet, popover, panel, chip }

extension GlassScopeX on GlassScope {
  String get labelZh => switch (this) {
        GlassScope.dock => '底部导航',
        GlassScope.composer => '输入框',
        GlassScope.sheet => '面板弹窗',
        GlassScope.popover => '小弹窗',
        GlassScope.panel => '浮层',
        GlassScope.chip => '小组件',
      };

  LiquidGlassParams get defaults => switch (this) {
        GlassScope.dock => glassDockParams,
        GlassScope.composer => glassComposerParams,
        GlassScope.sheet => glassSheetParams,
        GlassScope.popover => glassPopoverParams,
        GlassScope.panel => glassPanelParams,
        GlassScope.chip => glassChipParams,
      };
}

/// 液态玻璃光学参数（默认值对齐来源包 LumeStudioSettingsDefaults：
/// 折射厚度 20、折射因子 1.4、色散 7、眩光因子 90、菲涅尔 20、暗边 30、阴影因子 15/扩散 25；
/// 模糊半径取来源包 Web 表面的常用档位 18–24，tint 为白色染色）。
class LiquidGlassParams {
  const LiquidGlassParams({
    required this.blurRadius,
    required this.saturation,
    required this.tintAlpha,
    required this.refThickness,
    required this.refFactor,
    required this.refDispersion,
    required this.glareFactor,
    required this.fresnelFactor,
    required this.darkEdgeFactor,
    required this.shadowFactor,
    required this.shadowExpand,
  });

  /// 背景模糊半径（逻辑像素，0 = 不开真实模糊、只画光影层）。
  final double blurRadius;

  /// 背景饱和度倍率（1.2 为来源包 Web 表面常用值）。
  final double saturation;

  /// 白色染色层透明度 0..1（来源包默认 0=不染色）。
  final double tintAlpha;

  /// 折射边缘厚度 1..80（驱动边缘亮带宽度）。
  final double refThickness;

  /// 折射因子 1..4（驱动边缘亮带强度）。
  final double refFactor;

  /// 色散强度 0..50（边缘红蓝错位量）。
  final double refDispersion;

  /// 眩光强度 0..120。
  final double glareFactor;

  /// 菲涅尔边缘亮度 0..100。
  final double fresnelFactor;

  /// 暗边强度 0..100。
  final double darkEdgeFactor;

  /// 阴影强度：已停用，恒 0（投影压在下层玻璃面上会叠成黑灰污渍，见 ZiLiquidGlass 说明）。
  final double shadowFactor;

  /// 阴影扩散：已停用，恒 0。
  final double shadowExpand;

  LiquidGlassParams copyWith({
    double? blurRadius,
    double? saturation,
    double? tintAlpha,
    double? refThickness,
    double? refFactor,
    double? refDispersion,
    double? glareFactor,
    double? fresnelFactor,
    double? darkEdgeFactor,
    double? shadowFactor,
    double? shadowExpand,
  }) =>
      LiquidGlassParams(
        blurRadius: blurRadius ?? this.blurRadius,
        saturation: saturation ?? this.saturation,
        tintAlpha: tintAlpha ?? this.tintAlpha,
        refThickness: refThickness ?? this.refThickness,
        refFactor: refFactor ?? this.refFactor,
        refDispersion: refDispersion ?? this.refDispersion,
        glareFactor: glareFactor ?? this.glareFactor,
        fresnelFactor: fresnelFactor ?? this.fresnelFactor,
        darkEdgeFactor: darkEdgeFactor ?? this.darkEdgeFactor,
        shadowFactor: shadowFactor ?? this.shadowFactor,
        shadowExpand: shadowExpand ?? this.shadowExpand,
      );

  Map<String, Object?> toMap() => {
        'blur': blurRadius,
        'sat': saturation,
        'tint': tintAlpha,
        'refT': refThickness,
        'refF': refFactor,
        'disp': refDispersion,
        'glare': glareFactor,
        'fresnel': fresnelFactor,
        'darkEdge': darkEdgeFactor,
        'shadowF': shadowFactor,
        'shadowE': shadowExpand,
      };

  factory LiquidGlassParams.fromMap(Map<Object?, Object?> m, LiquidGlassParams fb) {
    double v(String k, double d) => m[k] is num ? (m[k] as num).toDouble() : d;
    return LiquidGlassParams(
      blurRadius: v('blur', fb.blurRadius),
      saturation: v('sat', fb.saturation),
      tintAlpha: v('tint', fb.tintAlpha),
      refThickness: v('refT', fb.refThickness),
      refFactor: v('refF', fb.refFactor),
      refDispersion: v('disp', fb.refDispersion),
      glareFactor: v('glare', fb.glareFactor),
      fresnelFactor: v('fresnel', fb.fresnelFactor),
      darkEdgeFactor: v('darkEdge', fb.darkEdgeFactor),
      shadowFactor: 0,
      shadowExpand: 0,
    );
  }
}

/// 来源包默认光学参数（LumeStudioSettingsDefaults），模糊/染色按作用域取其表面常用档。
const double _kRefThickness = 20;
const double _kRefFactor = 1.4;
const double _kRefDispersion = 7;
const double _kGlareFactor = 90;
const double _kFresnelFactor = 20;
const double _kDarkEdgeFactor = 30;
const double _kShadowFactor = 0;
const double _kShadowExpand = 0;

const LiquidGlassParams glassDockParams = LiquidGlassParams(
  blurRadius: 16, saturation: 1.2, tintAlpha: 0.06,
  refThickness: _kRefThickness, refFactor: _kRefFactor, refDispersion: _kRefDispersion,
  glareFactor: _kGlareFactor, fresnelFactor: _kFresnelFactor, darkEdgeFactor: _kDarkEdgeFactor,
  shadowFactor: _kShadowFactor, shadowExpand: _kShadowExpand,
);
const LiquidGlassParams glassComposerParams = LiquidGlassParams(
  blurRadius: 14, saturation: 1.15, tintAlpha: 0.06,
  refThickness: _kRefThickness, refFactor: _kRefFactor, refDispersion: _kRefDispersion,
  glareFactor: _kGlareFactor, fresnelFactor: _kFresnelFactor, darkEdgeFactor: _kDarkEdgeFactor,
  shadowFactor: _kShadowFactor, shadowExpand: _kShadowExpand,
);
const LiquidGlassParams glassSheetParams = LiquidGlassParams(
  blurRadius: 20, saturation: 1.2, tintAlpha: 0.07,
  refThickness: _kRefThickness, refFactor: _kRefFactor, refDispersion: _kRefDispersion,
  glareFactor: _kGlareFactor, fresnelFactor: _kFresnelFactor, darkEdgeFactor: _kDarkEdgeFactor,
  shadowFactor: _kShadowFactor, shadowExpand: _kShadowExpand,
);
const LiquidGlassParams glassPopoverParams = LiquidGlassParams(
  blurRadius: 16, saturation: 1.2, tintAlpha: 0.07,
  refThickness: _kRefThickness, refFactor: _kRefFactor, refDispersion: _kRefDispersion,
  glareFactor: _kGlareFactor, fresnelFactor: _kFresnelFactor, darkEdgeFactor: _kDarkEdgeFactor,
  shadowFactor: _kShadowFactor, shadowExpand: _kShadowExpand,
);
const LiquidGlassParams glassPanelParams = LiquidGlassParams(
  blurRadius: 12, saturation: 1.15, tintAlpha: 0.06,
  refThickness: _kRefThickness, refFactor: _kRefFactor, refDispersion: _kRefDispersion,
  glareFactor: _kGlareFactor, fresnelFactor: _kFresnelFactor, darkEdgeFactor: _kDarkEdgeFactor,
  shadowFactor: _kShadowFactor, shadowExpand: _kShadowExpand,
);

/// 小组件（图标按钮/胶囊）：来源包纪律——小元素不开真实背景模糊，只用平面染色+光影层。
const LiquidGlassParams glassChipParams = LiquidGlassParams(
  blurRadius: 0, saturation: 1.0, tintAlpha: 0.08,
  refThickness: 12, refFactor: 1.2, refDispersion: 4,
  glareFactor: 50, fresnelFactor: 12, darkEdgeFactor: 18,
  shadowFactor: 0, shadowExpand: 0,
);

LiquidGlassParams liquidGlassFor(Map<GlassScope, LiquidGlassParams> m, GlassScope s) =>
    m[s] ?? s.defaults;

Map<String, Object?> encodeGlassParams(Map<GlassScope, LiquidGlassParams> m) => {
      for (final e in m.entries) e.key.name: e.value.toMap(),
    };

Map<GlassScope, LiquidGlassParams> decodeGlassParams(Object? raw) {
  try {
    final decoded = raw is String ? jsonDecode(raw) : raw;
    if (decoded is! Map) return const {};
    final out = <GlassScope, LiquidGlassParams>{};
    for (final scope in GlassScope.values) {
      final v = decoded[scope.name];
      if (v is Map) {
        out[scope] = LiquidGlassParams.fromMap(v.cast<Object?, Object?>(), scope.defaults);
      }
    }
    return out;
  } catch (_) {
    return const {};
  }
}
