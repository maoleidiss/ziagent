import 'dart:math' as math;

import 'package:flutter/widgets.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart';

import '../theme/mobile_theme.dart';
import 'mobile_glass_motion.dart';
import 'mobile_icon.dart';

/// 移动端模型与思考强度面板（复用共享核 `ZiEffortSparkleSlider`，零重复粒子引擎）：
/// - 上方平滑交叉切换「思考强度滑块 ⇄ 一级供应商→二级模型折叠选单」；
/// - 迷雾羽化渐变底 + 弹簧入场，90/120fps 零 `BackdropFilter` 掉帧。
class ZiMobileModelEffortSheet extends StatefulWidget {
  const ZiMobileModelEffortSheet({
    super.key,
    required this.open,
    required this.palette,
    required this.selectedEffort,
    required this.modelAdmin,
    required this.onEffortChanged,
    required this.onModelChanged,
    required this.onClose,
    this.auraIntensity = 1.0,
    this.allowFollowDefault = false,
    this.selectedModelOverride,
    this.onFollowDefault,
    this.session,
    this.onCompact,
  });

  final bool open;
  final ZiMobilePalette palette;
  final String? selectedEffort;
  final ModelAdminSnapshotView modelAdmin;
  final ValueChanged<String?> onEffortChanged;
  final ValueChanged<String> onModelChanged;
  final VoidCallback onClose;
  final double auraIntensity;
  final bool allowFollowDefault;
  final String? selectedModelOverride;
  final VoidCallback? onFollowDefault;
  final SessionStateView? session;
  final VoidCallback? onCompact;

  @override
  State<ZiMobileModelEffortSheet> createState() => _ZiMobileModelEffortSheetState();
}

class _ZiMobileModelEffortSheetState extends State<ZiMobileModelEffortSheet>
    with SingleTickerProviderStateMixin {
  bool _catalogMode = false;
  bool _contextMode = false;

  late final AnimationController _sheetCtrl = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 280),
    reverseDuration: const Duration(milliseconds: 200),
    value: widget.open ? 1.0 : 0.0,
  );
  late final Animation<double> _sheetFade = CurvedAnimation(
    parent: _sheetCtrl,
    curve: const Interval(0.0, 0.78, curve: Curves.easeOut),
    reverseCurve: Curves.easeIn,
  );
  late final Animation<Offset> _sheetSlide = Tween<Offset>(
    begin: const Offset(0, 0.08),
    end: Offset.zero,
  ).animate(CurvedAnimation(
    parent: _sheetCtrl,
    curve: ZiMobileMotion.spring,
    reverseCurve: ZiMobileMotion.out,
  ));
  late final Animation<double> _sheetScale = Tween<double>(
    begin: 0.97,
    end: 1.0,
  ).animate(CurvedAnimation(
    parent: _sheetCtrl,
    curve: ZiMobileMotion.spring,
    reverseCurve: ZiMobileMotion.out,
  ));

  List<({String id, String name, String protocol, List<({String id, String title, String meta})> models})> get _groups => [
        for (final prov in widget.modelAdmin.providers)
          if (prov.models.isNotEmpty)
            (
              id: prov.id,
              name: prov.name.trim().isNotEmpty ? prov.name.trim() : prov.id,
              protocol: prov.protocol.label,
              models: [
                for (final m in prov.models)
                  (
                    id: m.id,
                    title: m.title,
                    meta: [
                      if (m.requestId.isNotEmpty && m.requestId != m.title) m.requestId,
                      if (m.contextLength != null) ziFormatCompactTokenCount(m.contextLength),
                    ].join(' · '),
                  ),
              ],
            ),
      ];

  String _resolveActiveModelId(String raw) {
    final trimmed = raw.trim();
    final short = ziShortModelId(trimmed);
    if (short.isEmpty) return '';
    for (final prov in widget.modelAdmin.providers) {
      for (final m in prov.models) {
        if (m.id == trimmed || ziShortModelId(m.id) == short) return m.id;
      }
    }
    return trimmed;
  }

  String _resolveModelLabel(String raw) {
    final targetId = _resolveActiveModelId(raw);
    for (final prov in widget.modelAdmin.providers) {
      for (final m in prov.models) {
        if (m.id == targetId) return m.title;
      }
    }
    final short = ziShortModelId(raw);
    return short.isNotEmpty ? short : raw;
  }

  @override
  void didUpdateWidget(covariant ZiMobileModelEffortSheet oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.open != oldWidget.open) {
      if (widget.open) {
        _sheetCtrl.forward();
      } else {
        _sheetCtrl.reverse();
        if (_catalogMode || _contextMode) {
          _catalogMode = false;
          _contextMode = false;
        }
      }
    }
  }

  @override
  void dispose() {
    _sheetCtrl.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    if (!widget.open && _sheetCtrl.value <= 0.002 && !_sheetCtrl.isAnimating) {
      return const SizedBox.shrink();
    }
    final p = widget.palette;
    return AnimatedBuilder(
      animation: _sheetCtrl,
      builder: (_, child) {
        if (_sheetCtrl.value <= 0.002 && !widget.open) return const SizedBox.shrink();
        return TickerMode(
          enabled: TickerMode.valuesOf(context).enabled &&
              (widget.open || _sheetCtrl.isAnimating),
          child: IgnorePointer(
            ignoring: !widget.open,
            child: FadeTransition(
              opacity: _sheetFade,
              child: SlideTransition(
                position: _sheetSlide,
                child: ScaleTransition(
                  scale: _sheetScale,
                  alignment: Alignment.bottomCenter,
                  child: child,
                ),
              ),
            ),
          ),
        );
      },
      child: Stack(
        clipBehavior: Clip.none,
        children: [
          Positioned(
            left: 0,
            right: 0,
            top: -38,
            bottom: -10,
            child: IgnorePointer(
              child: RepaintBoundary(
                child: DecoratedBox(
                  decoration: BoxDecoration(
                    gradient: LinearGradient(
                      begin: Alignment.topCenter,
                      end: Alignment.bottomCenter,
                      stops: const [0.0, 0.22, 0.56, 1.0],
                      colors: p.sheetFogColors,
                    ),
                  ),
                ),
              ),
            ),
          ),
          AnimatedSize(
            duration: const Duration(milliseconds: 220),
            curve: ZiMobileMotion.out,
            alignment: Alignment.bottomCenter,
            child: ClipRect(
              child: AnimatedSwitcher(
                duration: const Duration(milliseconds: 200),
                switchInCurve: ZiMobileMotion.out,
                switchOutCurve: ZiMobileMotion.out,
                transitionBuilder: (child, anim) {
                  final sign = child.key == const ValueKey('catalog') ? 1.0 : -1.0;
                  return FadeTransition(
                    opacity: anim,
                    child: SlideTransition(
                      position: Tween<Offset>(
                        begin: Offset(sign * 0.08, 0),
                        end: Offset.zero,
                      ).animate(anim),
                      child: child,
                    ),
                  );
                },
                child: _contextMode
                    ? _buildContextPane(p)
                    : (_catalogMode ? _buildCatalogPane(p) : _buildEffortPane(p)),
              ),
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildEffortPane(ZiMobilePalette p) {
    final sess = widget.session;
    final currentModelId = widget.selectedModelOverride ??
        (sess?.modelReference?.isNotEmpty == true ? sess!.modelReference! : null) ??
        (sess?.model.isNotEmpty == true ? sess!.model : null) ??
        (widget.modelAdmin.defaultModel.isNotEmpty ? widget.modelAdmin.defaultModel : 'default');
    final modelName = _resolveModelLabel(currentModelId);
    final used = sess?.contextTokens ?? 0;
    final spec = ziResolveCatalogEntry(widget.modelAdmin.catalogEntries, currentModelId);
    final limit = (sess?.contextLimit ?? 0) > 0 ? sess!.contextLimit! : (spec?.contextWindow ?? 0);
    final ctxPct = limit > 0 ? ((used / limit) * 100).clamp(0.0, 100.0) : 0.0;
    void openCatalog() => setState(() { _contextMode = false; _catalogMode = true; });
    return Padding(
      key: const ValueKey('effort'),
      padding: const EdgeInsets.fromLTRB(20, 22, 20, 16),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          ZiBlockShellSwipe(child: ZiEffortSparkleSlider(
            palette: p.toUiPalette(),
            value: widget.selectedEffort,
            iceTheme: false,
            tier4GradColors: p.tier4GradColors,
            tier5GradColors: p.tier5GradColors,
            onStepHaptic: (_) => ZiHaptics.tick(),
            onHeaderTap: openCatalog,
            onChanged: widget.onEffortChanged,
            subtitle: ZiSpringTap(
              onTap: openCatalog,
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    ConstrainedBox(
                      constraints: const BoxConstraints(maxWidth: 210),
                      child: Text(
                        modelName,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(fontSize: 12.2, fontWeight: FontWeight.w500, color: p.fgSecondary),
                      ),
                    ),
                    const SizedBox(width: 4),
                    ZiMobileIcon('chev-r', size: 12, color: p.fgMuted),
                  ],
                ),
              ),
            ),
          )),
          if (sess != null && widget.onCompact != null) ...[
            const SizedBox(height: 10),
            ZiSpringTap(
              onTap: () => setState(() { _catalogMode = false; _contextMode = true; }),
              child: Container(
                padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 7),
                decoration: BoxDecoration(
                  color: p.surfaceSubtle.withValues(alpha: 0.72),
                  borderRadius: BorderRadius.circular(11),
                  border: Border.all(color: p.borderSubtle),
                ),
                child: Row(
                  children: [
                    SizedBox(
                      width: 16,
                      height: 16,
                      child: CustomPaint(
                        painter: ZiContextRingPainter(
                          pct: ctxPct,
                          trackColor: p.borderSoft,
                          ringColor: ctxPct > 80 ? p.toUiPalette().dangerRed : (ctxPct > 55 ? p.warnAmber : p.brand),
                        ),
                      ),
                    ),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Text(
                        limit > 0
                            ? '上下文 ${ctxPct.round()}% · ${ziFmtTokens(used)} / ${ziFmtTokens(limit)}'
                            : '上下文 ${ziFmtTokens(used)} tokens',
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(fontFamily: 'monospace', fontSize: 11.0, fontWeight: FontWeight.w600, color: p.fgSecondary),
                      ),
                    ),
                    Text('详情', style: TextStyle(fontSize: 11.0, fontWeight: FontWeight.w600, color: p.brand)),
                    const SizedBox(width: 2),
                    ZiMobileIcon('chev-r', size: 11.5, color: p.brand),
                  ],
                ),
              ),
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildContextPane(ZiMobilePalette p) {
    final sess = widget.session;
    final currentModelId = widget.selectedModelOverride ??
        sess?.modelReference ??
        sess?.model ??
        widget.modelAdmin.defaultModel;
    return Padding(
      key: const ValueKey('context'),
      padding: const EdgeInsets.fromLTRB(16, 12, 16, 14),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              ZiSpringTap(
                onTap: () => setState(() => _contextMode = false),
                child: Row(mainAxisSize: MainAxisSize.min, children: [
                  ZiMobileIcon('chev-l', size: 14, color: p.fgMuted),
                  const SizedBox(width: 4),
                  Text('思考强度', style: TextStyle(fontSize: 11.8, fontWeight: FontWeight.w600, color: p.fgSecondary)),
                ]),
              ),
              const Spacer(),
              ZiSpringTap(onTap: widget.onClose, child: ZiMobileIcon('close', size: 15, color: p.fgMuted)),
            ],
          ),
          const SizedBox(height: 10),
          ZiContextBreakdownPanel(
            session: sess,
            effectiveModel: currentModelId,
            catalog: widget.modelAdmin.catalogEntries,
            palette: p.toUiPalette(),
            compactLeadingIcon: ZiMobileIcon('refresh', size: 13.5, color: p.brand),
            onCompact: () {
              widget.onClose();
              widget.onCompact?.call();
            },
          ),
        ],
      ),
    );
  }

  Widget _buildCatalogPane(ZiMobilePalette p) {
    final groups = _groups;
    final activeId = _resolveActiveModelId(
        widget.selectedModelOverride ?? widget.modelAdmin.defaultModel);
    final entries = <Widget>[
      if (widget.allowFollowDefault)
        _buildCatalogRow(
          p,
          title: 'Follow Default',
          meta: '继承全局默认模型 (${ziShortModelId(widget.modelAdmin.defaultModel)})',
          selected: widget.selectedModelOverride == null,
          onTap: () {
            widget.onFollowDefault?.call();
            widget.onClose();
          },
        ),
      for (var gi = 0; gi < groups.length; gi++) ...[
        Padding(
          padding: EdgeInsets.fromLTRB(4, gi == 0 && !widget.allowFollowDefault ? 2 : 8, 4, 4),
          child: Row(
            children: [
              Container(
                width: 6,
                height: 6,
                decoration: BoxDecoration(shape: BoxShape.circle, color: p.brand),
              ),
              const SizedBox(width: 6),
              Expanded(
                child: Text(
                  groups[gi].name,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(fontSize: 11.4, fontWeight: FontWeight.w700, color: p.fgSecondary),
                ),
              ),
              Text('${groups[gi].models.length}', style: TextStyle(fontSize: 10.6, color: p.fgMuted)),
            ],
          ),
        ),
        for (final m in groups[gi].models)
          Padding(
            padding: const EdgeInsets.only(left: 10),
            child: _buildCatalogRow(
              p,
              title: m.title,
              meta: m.meta,
              selected: m.id == activeId,
              onTap: () {
                widget.onModelChanged(m.id);
                setState(() => _catalogMode = false);
              },
            ),
          ),
      ],
    ];
    final listH = math.min(256.0, math.max(58.0, entries.length * 46.0 + 8.0));

    return Padding(
      key: const ValueKey('catalog'),
      padding: const EdgeInsets.fromLTRB(16, 32, 16, 18),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          Row(
            children: [
              ZiSpringTap(
                onTap: () => setState(() => _catalogMode = false),
                child: Padding(
                  padding: const EdgeInsets.fromLTRB(4, 5, 10, 5),
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      ZiMobileIcon('chev-l', size: 15, color: p.fg),
                      const SizedBox(width: 4),
                      Text('返回', style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w600, color: p.fg)),
                    ],
                  ),
                ),
              ),
              const Spacer(),
              Text('选择推理模型', style: TextStyle(fontSize: 12.6, fontWeight: FontWeight.w600, color: p.fgMuted)),
            ],
          ),
          const SizedBox(height: 8),
          SizedBox(
            height: listH,
            child: ListView(padding: EdgeInsets.zero, children: entries),
          ),
        ],
      ),
    );
  }

  Widget _buildCatalogRow(
    ZiMobilePalette p, {
    required String title,
    required String meta,
    required bool selected,
    required VoidCallback onTap,
  }) =>
      ZiSpringTap(
        onTap: onTap,
        pressDelta: 0.025,
        child: Container(
          margin: const EdgeInsets.only(bottom: 3),
          padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 8),
          decoration: BoxDecoration(
            gradient: selected
                ? LinearGradient(
                    begin: Alignment.topLeft,
                    end: Alignment.bottomRight,
                    colors: p.catalogSelColors,
                  )
                : null,
            borderRadius: BorderRadius.circular(11),
            border: Border.all(
              color: selected ? p.catalogSelBorder : const Color(0x00000000),
            ),
          ),
          child: Row(
            children: [
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      title,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(
                        fontSize: 13.2,
                        fontWeight: selected ? FontWeight.w700 : FontWeight.w500,
                        color: p.fg,
                      ),
                    ),
                    if (meta.isNotEmpty) ...[
                      const SizedBox(height: 1),
                      Text(
                        meta,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(fontSize: 11, color: p.fgMuted),
                      ),
                    ],
                  ],
                ),
              ),
              if (selected) ZiMobileIcon('check', size: 15, color: p.fg),
            ],
          ),
        ),
      );
}
