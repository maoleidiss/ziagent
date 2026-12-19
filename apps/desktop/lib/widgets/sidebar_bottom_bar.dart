import 'dart:async';
import 'dart:io';

import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../l10n/strings.g.dart';
import '../protocol/models.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/zi_theme.dart';
import 'zi_controls.dart';

enum _BottomBtnKind { settings, usage, schedules, connections, platform }

/// 平台标志矢量图标（Windows 四格徽标 / WSL Linux 终端徽标）。
class ZiPlatformLogoIcon extends StatelessWidget {
  const ZiPlatformLogoIcon({super.key, required this.isWsl, required this.color, this.size = 14.8});
  final bool isWsl;
  final Color color;
  final double size;

  @override
  Widget build(BuildContext context) {
    return CustomPaint(
      size: Size.square(size),
      painter: _PlatformLogoPainter(isWsl: isWsl, color: color),
    );
  }
}

class _PlatformLogoPainter extends CustomPainter {
  const _PlatformLogoPainter({required this.isWsl, required this.color});
  final bool isWsl;
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final s = size.width;
    if (!isWsl) {
      final paint = Paint()..color = color..style = PaintingStyle.fill;
      final pad = s * 0.08;
      final gap = s * 0.11;
      final pane = (s - pad * 2 - gap) / 2;
      final r = Radius.circular((s * 0.08).clamp(0.8, 1.4));
      canvas.drawRRect(RRect.fromRectAndRadius(Rect.fromLTWH(pad, pad, pane, pane), r), paint);
      canvas.drawRRect(RRect.fromRectAndRadius(Rect.fromLTWH(pad + pane + gap, pad, pane, pane), r), paint);
      canvas.drawRRect(RRect.fromRectAndRadius(Rect.fromLTWH(pad, pad + pane + gap, pane, pane), r), paint);
      canvas.drawRRect(RRect.fromRectAndRadius(Rect.fromLTWH(pad + pane + gap, pad + pane + gap, pane, pane), r), paint);
      return;
    }
    // WSL2 / Linux 终端徽标（圆角终端框 + >_）
    final stroke = Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = (s * 0.105).clamp(1.2, 1.8)
      ..strokeCap = StrokeCap.round
      ..strokeJoin = StrokeJoin.round;
    final box = RRect.fromRectAndRadius(
      Rect.fromLTWH(s * 0.08, s * 0.13, s * 0.84, s * 0.74),
      Radius.circular(s * 0.18),
    );
    canvas.drawRRect(box, stroke);
    final prompt = Path()
      ..moveTo(s * 0.28, s * 0.37)
      ..lineTo(s * 0.45, s * 0.50)
      ..lineTo(s * 0.28, s * 0.63);
    canvas.drawPath(prompt, stroke);
    canvas.drawLine(Offset(s * 0.52, s * 0.63), Offset(s * 0.72, s * 0.63), stroke);
  }

  @override
  bool shouldRepaint(covariant _PlatformLogoPainter oldDelegate) =>
      oldDelegate.isWsl != isWsl || oldDelegate.color != color;
}

class ZiSidebarBottomBar extends ConsumerStatefulWidget {
  const ZiSidebarBottomBar({super.key, required this.palette, required this.prefs});
  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;

  @override
  ConsumerState<ZiSidebarBottomBar> createState() => _ZiSidebarBottomBarState();
}

class _ZiSidebarBottomBarState extends ConsumerState<ZiSidebarBottomBar> {
  final LayerLink _barLink = LayerLink();
  final OverlayPortalController _portal = OverlayPortalController();
  final OverlayPortalController _backendPortal = OverlayPortalController();
  Timer? _closeTimer;
  _BottomBtnKind? _hoveredBtn;
  bool _popoverHovered = false;
  bool _backendMenuOpen = false;

  @override
  void dispose() {
    _closeTimer?.cancel();
    super.dispose();
  }

  void _enterBtn(_BottomBtnKind kind) {
    if (_backendMenuOpen) return;
    _closeTimer?.cancel();
    setState(() => _hoveredBtn = kind);
    if (Overlay.maybeOf(context) != null && !_portal.isShowing) _portal.show();
    final wb = ref.read(workbenchProvider), n = ref.read(workbenchProvider.notifier);
    if (kind == _BottomBtnKind.usage && wb.usageReport == null && !wb.usageLoading) {
      Future.microtask(() => n.refreshUsage());
    } else if (kind == _BottomBtnKind.schedules && wb.scheduleTimeline == null && !wb.schedulesLoading) {
      Future.microtask(() => n.refreshScheduleTimeline());
    } else if (kind == _BottomBtnKind.connections && wb.gatewayOverview == null && wb.connected) {
      Future.microtask(() => n.refreshConnectionOverview());
    } else if (kind == _BottomBtnKind.platform && Platform.isWindows) {
      Future.microtask(() => n.refreshAvailableBackends());
    }
  }

  void _scheduleHide() {
    _closeTimer?.cancel();
    _closeTimer = Timer(const Duration(milliseconds: 120), () {
      if (!mounted || _popoverHovered) return;
      setState(() => _hoveredBtn = null);
      if (_portal.isShowing) _portal.hide();
    });
  }

  void _closeNow() {
    _closeTimer?.cancel();
    _popoverHovered = false;
    if (_hoveredBtn != null) setState(() => _hoveredBtn = null);
    if (_portal.isShowing) _portal.hide();
  }

  void _toggleBackendMenu() {
    _closeNow();
    final next = !_backendMenuOpen;
    setState(() => _backendMenuOpen = next);
    if (next) {
      if (Overlay.maybeOf(context) != null && !_backendPortal.isShowing) _backendPortal.show();
      unawaited(ref.read(workbenchProvider.notifier).refreshAvailableBackends());
    } else if (_backendPortal.isShowing) {
      _backendPortal.hide();
    }
  }

  void _closeBackendMenu() {
    if (!_backendMenuOpen && !_backendPortal.isShowing) return;
    setState(() => _backendMenuOpen = false);
    if (_backendPortal.isShowing) _backendPortal.hide();
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette, lang = widget.prefs.language, n = ref.read(workbenchProvider.notifier);
    final en = lang == 'en';
    final (connected, overview, isWsl, switchingBackend) = ref.watch(workbenchProvider.select((s) => (
          s.connected,
          s.gatewayOverview,
          s.isWslBackend,
          s.switchingBackend,
        )));
    final statusDot = !connected ? p.danger : (overview?.hasError == true ? p.warn : (overview?.hasActiveLink == true ? p.success : p.brand.withValues(alpha: 0.78)));
    final platformDot = switchingBackend ? p.warn : (connected ? (isWsl ? p.brand : p.success) : p.danger);

    final visibleOrder = [
      for (final id in ZiThemePrefs.normalizeSidebarBottomOrder(widget.prefs.sidebarBottomOrder))
        if (widget.prefs.isSidebarQuickItemVisible(id) && (id != 'platform' || Platform.isWindows || isWsl)) id,
    ];

    Widget capsule(List<Widget> children) => Container(
          padding: const EdgeInsets.all(2.5),
          decoration: ziPillCapsuleDecoration(p),
          child: Row(mainAxisSize: MainAxisSize.min, children: children),
        );

    final glassHi = ref.watch(themePrefsProvider).frostHighlight;

    Widget btn(
      _BottomBtnKind k,
      String icon,
      String label,
      VoidCallback onTap, {
      Color? dot,
      bool activeOverride = false,
      Widget Function(Color color)? iconBuilder,
    }) =>
        Semantics(
          label: label,
          button: true,
          child: MouseRegion(
            onEnter: (_) => _enterBtn(k),
            onExit: (_) => _scheduleHide(),
            child: Stack(
              clipBehavior: Clip.none,
              children: [
                ZiIconButton(
                  icon: icon,
                  iconBuilder: iconBuilder,
                  palette: p,
                  active: activeOverride || _hoveredBtn == k,
                  size: 27,
                  iconSize: 14.8,
                  circle: true,
                  onTap: () {
                    if (k != _BottomBtnKind.platform) _closeBackendMenu();
                    _closeNow();
                    onTap();
                  },
                ),
                if (k == _BottomBtnKind.platform)
                  Positioned.fill(child: ZiGlassSheen(intensity: glassHi, circle: true)),
                if (dot != null)
                  Positioned(
                    right: 3.0, bottom: 3.0,
                    child: IgnorePointer(child: Container(width: 6.5, height: 6.5, decoration: BoxDecoration(color: dot, shape: BoxShape.circle, border: Border.all(color: p.sidebarBg, width: 1.1)))),
                  ),
              ],
            ),
          ),
        );

    Widget quickBtn(String id) {
      final (kind, icon, label, onTap, dot, activeOverride, iconBuilder) = switch (id) {
        'usage' => (_BottomBtnKind.usage, 'bar-chart', ZiStrings.tr(lang, 'sidebar.bottom.usage'), () => n.setSettingsSection('usage'), null, false, null),
        'schedules' => (_BottomBtnKind.schedules, 'calendar', ZiStrings.tr(lang, 'sidebar.bottom.schedules'), () => n.setSettingsSection('schedules'), null, false, null),
        'platform' => (
            _BottomBtnKind.platform,
            'terminal',
            en ? 'Switch Windows / WSL2 Backend' : '切换 Windows / WSL2 运行平台',
            _toggleBackendMenu,
            platformDot,
            _backendMenuOpen || isWsl,
            (Color c) => ZiPlatformLogoIcon(isWsl: isWsl, size: 14.2, color: c),
          ),
        _ => (_BottomBtnKind.connections, 'globe', ZiStrings.tr(lang, 'sidebar.bottom.connections'), () => n.setSettingsSection('connections'), statusDot, false, null),
      };
      final rawBtn = btn(kind, icon, label, onTap, dot: dot, activeOverride: activeOverride, iconBuilder: iconBuilder);
      return DragTarget<String>(
        onWillAcceptWithDetails: (d) => d.data.startsWith('sb:') && d.data != 'sb:$id',
        onAcceptWithDetails: (d) {
          final dragged = d.data.substring(3);
          ref.read(themePrefsProvider.notifier).update((x) => x.reorderSidebarBottomItem(dragged, id));
        },
        builder: (_, cand, _) => AnimatedContainer(
          duration: const Duration(milliseconds: 110),
          decoration: cand.isNotEmpty
              ? BoxDecoration(
                  shape: BoxShape.circle,
                  border: Border.all(color: p.brandRing, width: 1.2),
                )
              : null,
          child: ZiDraggable<String>(
            data: 'sb:$id',
            dragDistance: 6.0,
            onDragStarted: () {
              _closeNow();
              _closeBackendMenu();
            },
            feedback: ziDragGhost(label, p),
            childWhenDragging: Opacity(opacity: 0.35, child: rawBtn),
            child: rawBtn,
          ),
        ),
      );
    }

    final row = Padding(
      padding: const EdgeInsets.fromLTRB(4, 4, 4, 0),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        children: [
          capsule([
            btn(_BottomBtnKind.settings, 'settings', ZiStrings.tr(lang, 'sidebar.bottom.settings'), () => n.toggleSettings(true)),
          ]),
          if (visibleOrder.isNotEmpty) ...[
            const SizedBox(width: 6),
            capsule([
              for (var i = 0; i < visibleOrder.length; i++) ...[
                if (i > 0) const SizedBox(width: 2),
                quickBtn(visibleOrder[i]),
              ],
            ]),
          ],
        ],
      ),
    );

    if (Overlay.maybeOf(context) == null) return row;
    return OverlayPortal(
      controller: _backendPortal,
      overlayChildBuilder: (_) => _backendMenuOpen ? _buildBackendMenuOverlay(p, lang) : const SizedBox.shrink(),
      child: OverlayPortal(
        controller: _portal,
        overlayChildBuilder: (_) {
          final kind = _hoveredBtn;
          if (kind == null || _backendMenuOpen) return const SizedBox.shrink();
          return Positioned(
            left: 0, top: 0,
            child: CompositedTransformFollower(
              link: _barLink, showWhenUnlinked: false,
              targetAnchor: Alignment.topLeft, followerAnchor: Alignment.bottomLeft, offset: const Offset(2, -8),
              child: MouseRegion(
                onEnter: (_) { _closeTimer?.cancel(); _popoverHovered = true; },
                onExit: (_) { _popoverHovered = false; _scheduleHide(); },
                child: ZiCrossfadeEntrance(offsetY: 4, duration: const Duration(milliseconds: 130), child: _buildPopover(kind, p, lang)),
              ),
            ),
          );
        },
        child: CompositedTransformTarget(link: _barLink, child: row),
      ),
    );
  }

  Widget _buildBackendMenuOverlay(ZiDesignPalette p, String lang) {
    final en = lang == 'en';
    final n = ref.read(workbenchProvider.notifier);
    final (activeBackendId, switchingBackend, backends) = ref.watch(workbenchProvider.select((s) => (
          s.activeBackendId,
          s.switchingBackend,
          s.availableBackends,
        )));

    return Stack(
      children: [
        Positioned.fill(
          child: GestureDetector(
            behavior: HitTestBehavior.translucent,
            onTap: _closeBackendMenu,
            onSecondaryTap: _closeBackendMenu,
          ),
        ),
        Positioned(
          left: 0, top: 0,
          child: CompositedTransformFollower(
            link: _barLink,
            showWhenUnlinked: false,
            targetAnchor: Alignment.topLeft,
            followerAnchor: Alignment.bottomLeft,
            offset: const Offset(2, -8),
            child: ZiCrossfadeEntrance(
              offsetY: 6,
              duration: const Duration(milliseconds: 140),
              child: ziPopupMenuCard(
                palette: p,
                prefs: widget.prefs,
                width: 232,
                children: [
                  Padding(
                    padding: const EdgeInsets.fromLTRB(8, 4, 4, 4),
                    child: Row(
                      children: [
                        Expanded(
                          child: Text(
                            en ? 'Runtime Platform' : '运行平台',
                            style: TextStyle(fontSize: 10.8, fontWeight: FontWeight.w600, color: p.muted),
                          ),
                        ),
                        ZiIconButton(
                          icon: 'refresh',
                          palette: p,
                          size: 22,
                          iconSize: 12,
                          tooltip: en ? 'Rescan WSL' : '刷新探测',
                          onTap: () => unawaited(n.refreshAvailableBackends()),
                        ),
                      ],
                    ),
                  ),
                  for (final b in backends)
                    ZiMenuRow(
                      iconBuilder: (c) => ZiPlatformLogoIcon(isWsl: b.isWsl, size: 13.5, color: c),
                      label: b.displayLabel(lang),
                      trailing: b.isWsl && !b.daemonReady
                          ? ZiBadge(
                              label: en ? 'No bin' : '未就绪',
                              color: p.warn,
                              backgroundColor: p.warn.withValues(alpha: 0.14),
                              fontSize: 9.5,
                            )
                          : null,
                      selected: activeBackendId == b.id,
                      selectedBg: p.selected,
                      showCheck: true,
                      fontSize: 12.0,
                      fontWeight: FontWeight.w400,
                      padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 6),
                      palette: p,
                      onTap: () {
                        _closeBackendMenu();
                        if (b.isWsl && !b.daemonReady && b.id != activeBackendId && !switchingBackend) {
                          n.showToast(
                            b.unsupported
                                ? b.unsupportedReason
                                : (en ? 'Linux backend is not installed in ${b.distro}. Open Settings → Execution Backend and tap Install.' : '该发行版尚未安装 Linux 后端，请在「设置 → 运行后端」点「安装后端」。'),
                            isError: true,
                          );
                          return;
                        }
                        if (b.id != activeBackendId && !switchingBackend) {
                          unawaited(n.switchBackend(b.id));
                        }
                      },
                    ),
                  if (backends.length <= 1)
                    Padding(
                      padding: const EdgeInsets.fromLTRB(8, 4, 8, 2),
                      child: Text(
                        en ? 'No WSL2 distros detected yet. Click refresh to rescan.' : '暂未探测到其他 WSL2 发行版，可点击右上角刷新探测。',
                        style: TextStyle(fontSize: 10.2, height: 1.35, color: p.muted),
                      ),
                    ),
                ],
              ),
            ),
          ),
        ),
      ],
    );
  }

  Widget _kv(ZiDesignPalette p, String k, String v, {Color? vc, bool mono = true}) => Padding(
        padding: const EdgeInsets.only(top: 3),
        child: Row(children: [
          Expanded(child: Text(k, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11, color: p.muted))),
          const SizedBox(width: 8),
          Text(v, style: mono ? ZiTypography.mono(fontSize: 11, fontWeight: FontWeight.w600, color: vc ?? p.ink) : TextStyle(fontSize: 11, fontWeight: FontWeight.w600, color: vc ?? p.ink)),
        ]),
      );

  Widget _head(ZiDesignPalette p, String title, {String? badge, Color? bc}) => Row(children: [
        Expanded(child: Text(title, style: TextStyle(fontSize: 12.2, fontWeight: FontWeight.w700, color: p.ink))),
        if (badge != null) ZiBadge(label: badge, color: bc ?? p.muted, backgroundColor: (bc ?? p.ink).withValues(alpha: bc != null ? 0.14 : (p.isDark ? 0.12 : 0.06)), fontSize: 9.8, mono: bc != null),
      ]);

  Widget _buildPopover(_BottomBtnKind kind, ZiDesignPalette p, String lang) {
    final en = lang == 'en';
    if (kind == _BottomBtnKind.settings) {
      return Container(
        padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 5),
        decoration: BoxDecoration(color: p.ink, borderRadius: BorderRadius.circular(7)),
        child: Text('${ZiStrings.tr(lang, 'sidebar.bottom.settings')}  Ctrl+,', style: TextStyle(fontSize: 11, fontWeight: FontWeight.w500, color: p.paper)),
      );
    }
    ref.watch(workbenchProvider.select((s) => switch (kind) {
          _BottomBtnKind.usage => (s.usageReport, s.usageLoading, s.pricingRules),
          _BottomBtnKind.schedules => (s.scheduleTimeline, s.schedulesLoading),
          _BottomBtnKind.platform => (s.activeBackendId, s.switchingBackend, s.availableBackends, s.connected),
          _ => (s.gatewayOverview, s.connected, s.transportName),
        }));
    final wb = ref.read(workbenchProvider);
    final Widget body;
    if (kind == _BottomBtnKind.platform) {
      final isWsl = wb.isWslBackend;
      final chipText = isWsl ? (wb.activeWslDistro ?? 'WSL') : 'Win';
      final bc = wb.switchingBackend ? p.warn : (wb.connected ? (isWsl ? p.brand : p.success) : p.danger);
      final activeLabel = wb.availableBackends.where((b) => b.id == wb.activeBackendId).map((b) => b.displayLabel(lang)).firstOrNull ?? (isWsl ? 'WSL2' : 'Windows');
      body = Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        _head(p, en ? 'Runtime Platform' : '运行平台', badge: chipText, bc: bc),
        const SizedBox(height: 5),
        _kv(p, en ? 'Active' : '当前后端', activeLabel, vc: isWsl ? p.brand : p.ink, mono: false),
        _kv(p, en ? 'Detected' : '已探测平台', en ? '${wb.availableBackends.length} backend(s)' : '${wb.availableBackends.length} 个', mono: false),
        const SizedBox(height: 6),
        Text(en ? 'Click to switch Windows / WSL2' : '点击选择 Windows / WSL2 平台', style: TextStyle(fontSize: 10.2, color: p.brand)),
      ]);
    } else if (kind == _BottomBtnKind.usage) {
      final u = wb.usageReport, s = u?.summary;
      final rules = (u?.pricingRules.isNotEmpty ?? false) ? u!.pricingRules : wb.pricingRules;
      final costStr = s == null || s.costs.isEmpty ? (en ? 'Unpriced' : '暂无已匹配费用') : s.costs.map((c) => ziFmtCost(c.currency, c.amount)).join(' + ');
      final top = [if (u != null) for (final m in u.models.where((x) => x.totalTokens > 0 || x.calls > 0).take(3)) m];
      body = Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        _head(p, ZiStrings.tr(lang, 'sidebar.bottom.usage'), badge: s == null ? null : (en ? '${s.totalSessions} ses · ${s.totalCalls} calls' : '${s.totalSessions} 会话 · ${s.totalCalls} 次')),
        if (u == null && wb.usageLoading)
          Padding(padding: const EdgeInsets.symmetric(vertical: 8), child: Text(en ? 'Loading usage...' : '正在统计用量…', style: TextStyle(fontSize: 11, color: p.muted)))
        else if (s != null) ...[
          const SizedBox(height: 5),
          _kv(p, en ? 'Total Tokens' : '总 Tokens', '${ziFmtTokens(s.totalTokens)} (${ziFmtTokens(s.inputTokens)}/${ziFmtTokens(s.outputTokens)})'),
          _kv(p, en ? 'Est. Cost' : '估算费用', costStr, vc: s.costs.isNotEmpty ? p.brand : p.muted),
          _kv(p, en ? 'Cache Hit Rate' : '缓存命中率', '${s.cacheHitPercent.toStringAsFixed(1)}% · ${ziFmtTokens(s.cachedTokens)}', vc: s.cacheHitPercent > 0 ? p.success : p.ink),
          _kv(p, en ? 'Pricing Rules' : '单价规则', rules.isEmpty ? (en ? 'None' : '未配置') : (en ? '${rules.length} active' : '${rules.length} 条')),
          for (final r in rules.take(2))
            Padding(padding: const EdgeInsets.only(top: 1.5), child: Text('${r.pattern}  \$${r.inputPerMillion}/\$${r.outputPerMillion} /1M', maxLines: 1, overflow: TextOverflow.ellipsis, style: ZiTypography.mono(fontSize: 9.8, color: p.muted))),
          if (top.isNotEmpty) ...[
            Container(height: 1, margin: const EdgeInsets.symmetric(vertical: 5), color: p.line),
            Text(en ? 'Top Models' : 'Top 模型', style: TextStyle(fontSize: 10.2, fontWeight: FontWeight.w600, color: p.muted)),
            for (final m in top) _kv(p, m.displayName, '${ziFmtTokens(m.totalTokens)}${m.cost != null ? ' · ${ziFmtCost(m.currency ?? 'USD', m.cost!)}' : ''}'),
          ],
        ],
        const SizedBox(height: 6),
        Text(en ? 'Click to open Model Usage' : '点击打开模型用量统计', style: TextStyle(fontSize: 10.2, color: p.brand)),
      ]);
    } else if (kind == _BottomBtnKind.schedules) {
      final tl = wb.scheduleTimeline, rows = tl?.rows ?? const <ScheduleTimelineRowView>[];
      body = Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        _head(p, ZiStrings.tr(lang, 'sidebar.bottom.schedules'), badge: tl == null ? null : (en ? '${tl.enabledCount} on · ${tl.pausedCount} off' : '${tl.enabledCount} 启用 · ${tl.pausedCount} 暂停')),
        if (tl == null && wb.schedulesLoading)
          Padding(padding: const EdgeInsets.symmetric(vertical: 8), child: Text(en ? 'Loading schedules...' : '正在加载任务…', style: TextStyle(fontSize: 11, color: p.muted)))
        else if (rows.isEmpty)
          Padding(padding: const EdgeInsets.symmetric(vertical: 6), child: Text(en ? 'No scheduled tasks' : '暂无定时任务', style: TextStyle(fontSize: 11, color: p.muted)))
        else ...[
          const SizedBox(height: 5),
          for (final r in rows.take(4))
            Padding(
              padding: const EdgeInsets.only(top: 3),
              child: Row(children: [
                Container(width: 6, height: 6, decoration: BoxDecoration(shape: BoxShape.circle, color: r.job.running ? p.brand : (r.job.enabled ? p.success : p.muted))),
                const SizedBox(width: 6),
                Expanded(child: Text(r.job.name, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.2, fontWeight: FontWeight.w500, color: p.ink))),
                const SizedBox(width: 6),
                Text(r.triggerLabel.isNotEmpty ? r.triggerLabel : r.job.trigger.kind, style: ZiTypography.mono(fontSize: 10, color: p.muted)),
              ]),
            ),
        ],
        const SizedBox(height: 6),
        Text(en ? 'Click to manage Schedules' : '点击管理定时任务', style: TextStyle(fontSize: 10.2, color: p.brand)),
      ]);
    } else {
      final ov = wb.gatewayOverview, plats = ov?.platforms ?? const [];
      final active = plats.where((x) => x.state != 'dormant').toList(), dormant = plats.length - active.length;
      String pName(String id) => switch (id) { 'qq' => 'QQ', 'wechat' => en ? 'WeChat' : '微信', 'feishu' => en ? 'Feishu' : '飞书', 'telegram' => 'Telegram', 'discord' => 'Discord', _ => id };
      String pState(String s) => switch (s) { 'connected' => en ? 'Connected' : '已连接', 'connecting' => en ? 'Connecting' : '连接中', 'qr_ready' => en ? 'Scan QR' : '待扫码', 'error' => en ? 'Error' : '异常', _ => en ? 'Standby' : '未开启' };
      body = Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        _head(p, ZiStrings.tr(lang, 'sidebar.bottom.connections'), badge: wb.connected ? wb.transportName : (en ? 'Offline' : '未连接'), bc: wb.connected ? p.success : p.danger),
        const SizedBox(height: 5),
        if (active.isEmpty)
          _kv(p, en ? 'Channels' : '消息通道', dormant > 0 ? (en ? '$dormant standby' : '$dormant 个待连接') : (en ? 'Ready' : '暂无活跃通道'), vc: p.muted, mono: false)
        else ...[
          for (final pl in active.take(4)) _kv(p, pName(pl.id), pState(pl.state), vc: pl.state == 'connected' ? p.success : (pl.state == 'error' ? p.danger : p.warn), mono: false),
          if (dormant > 0) _kv(p, en ? 'Other Channels' : '其他通道', en ? '$dormant standby' : '$dormant 个未开启', vc: p.muted, mono: false),
        ],
        _kv(p, en ? 'Paired Mobile' : '已配对手机', (ov?.pairedDevices.length ?? 0) > 0 ? (en ? '${ov!.pairedDevices.length} device(s)' : '${ov!.pairedDevices.length} 台') : (en ? 'None' : '未配对')),
        if ((ov?.totalPeers ?? 0) > 0) _kv(p, en ? 'Peer Mesh' : '互联电脑', '${ov!.connectedPeers}/${ov.totalPeers}'),
        const SizedBox(height: 6),
        Text(en ? 'Click to open Connections' : '点击前往连接与扫码配对', style: TextStyle(fontSize: 10.2, color: p.brand)),
      ]);
    }

    return ZiGlassPanel.fromPrefs(
      palette: p, prefs: widget.prefs,
      layer: ZiGlassLayer.popover, radius: 12, elevated: true, padding: const EdgeInsets.fromLTRB(11, 9, 11, 9),
      child: SizedBox(width: 228, child: body),
    );
  }
}
