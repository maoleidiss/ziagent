import 'dart:async';
import 'dart:io';
import 'dart:math' as math;

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart' hide ZiEffortSparkleSlider;

import '../l10n/strings.g.dart';
import '../protocol/ipc_client.dart';
import '../protocol/models.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'bots_settings_view.dart';
import 'brand_avatar.dart';
import 'connections_settings.dart';
import 'effort_slider.dart';
import 'model_providers_view.dart';
import 'remote_dir_picker.dart';
import 'schedules_view.dart';
import 'usage_settings_view.dart';
import 'zi_controls.dart';

part 'settings_sections.dart';

/// 1:1 Open Design Rev 28 五栏设置主视图（通用 / 主题 / 模型 / 更新 / 归档）：
/// - 容器遵循 `width: calc(100% * 5 / 6)`（上限 `64rem = 1024px`，窄屏 `100%`）居中排版；
/// - 通用/模式/参数采用轻盈无外盒的发丝线 `.setting-rows`，卡片仅用于主题卡、供应商列表、更新卡片与归档列表；
/// - 全部模型目录、思考程度、Shell 执行环境与会话归档均实时联动后端 `ziagent-daemon`。
class ZiSettingsView extends ConsumerStatefulWidget {
  const ZiSettingsView({super.key, required this.palette, required this.prefs});

  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;

  @override
  ConsumerState<ZiSettingsView> createState() => _ZiSettingsViewState();
}

class _ZiSettingsViewState extends ConsumerState<ZiSettingsView> {
  bool _generalExecutionExpanded = false;
  String? _wslBusyId;

  final TextEditingController _archiveSearchCtrl = TextEditingController();
  final FocusNode _archiveSearchFocus = FocusNode();
  final TextEditingController _ctxLimitCtrl = TextEditingController();
  final FocusNode _ctxLimitFocus = FocusNode();
  String _archiveQuery = '';
  String? _confirmDeleteArchiveId;
  bool _confirmClearArchive = false;
  bool _modelPickerOpen = false;
  bool _imageModelPickerOpen = false;
  bool _shellPickerOpen = false;
  final Object _modelRowTapGroup = Object();
  final Object _imageModelRowTapGroup = Object();
  final Object _shellRowTapGroup = Object();
  String? _ctxLimitSyncedTarget;

  String _updateStatus = 'idle'; // idle | checking | checked

  void _mutate(VoidCallback fn) => setState(fn);

  @override
  void dispose() {
    _archiveSearchCtrl.dispose();
    _archiveSearchFocus.dispose();
    _ctxLimitCtrl.dispose();
    _ctxLimitFocus.dispose();
    super.dispose();
  }

  Future<void> _checkLocalUpdates() async {
    if (_updateStatus == 'checking') return;
    setState(() => _updateStatus = 'checking');
    final notifier = ref.read(workbenchProvider.notifier);
    final lang = widget.prefs.language;
    final ok = await notifier.checkLocalBuildHealth();
    if (!mounted) return;
    setState(() => _updateStatus = 'checked');
    notifier.showToast(
      ok
          ? (lang == 'en' ? 'Running latest local build v0.45.0' : '当前已运行最新本地构建版本 v0.45.0')
          : (lang == 'en' ? 'Local build v0.45.0 (daemon disconnected)' : '当前本地版本 v0.45.0（后端守护进程未连接）'),
    );
  }

  @override
  Widget build(BuildContext context) {
    final section = ref.watch(workbenchProvider.select((s) => s.settingsSection));
    final wb = ref.read(workbenchProvider);
    if (section == 'models' || section == 'general') {
      ref.watch(workbenchProvider.select((s) {
        final a = s.activeSession;
        return '${s.activeSessionId}|${s.activeBackendId}|${s.switchingBackend}|${s.connected}|${s.availableBackends.map((b) => '${b.id}:${b.daemonReady}:${b.wslState}').join(',')}|${a?.model ?? ''}|${a?.modelReference ?? ''}|${s.defaultModel}|${s.adminImageModel ?? ''}|${s.modelCatalogRevision}|${a?.effort ?? ''}|${s.adminGlobalEffort ?? ''}|${a?.contextLimit ?? 0}|${a?.contextLimitOverride ?? 0}|${a?.compactionSummaryPercent}|${a?.compactionKeepPercent}|${s.adminDefaultContextWindow}|${s.adminCompactionSummaryPercent}|${s.adminCompactionKeepPercent}|${a?.modelCatalog.length ?? 0}|${s.defaultModelCatalog.length}|${a?.configuredProviders.length ?? 0}|${s.defaultProviders.length}|${s.adminLoaded}|${s.adminProviders.length}|${a?.shellEnv?.defaultShell.kind ?? ''}|${a?.shellEnv?.userOverride ?? ''}|${a?.shellEnv?.selectionReason ?? ''}|${s.workspace}|${s.hasCustomWorkspace}|${s.pricingRules.map((r) => '${r.provider}:${r.pattern}:${r.inputPerMillion}:${r.outputPerMillion}').join(',')}';
      }));
    } else if (section == 'archive') {
      ref.watch(workbenchProvider.select((s) => s.archivedSessions.length));
    }
    final p = widget.palette;
    final lang = widget.prefs.language;

    return LayoutBuilder(
      builder: (context, box) {
        final isNarrow = box.maxWidth <= 780;
        final hPad = isNarrow ? 12.0 : (box.maxWidth * 0.025).clamp(16.0, 32.0);
        final containerW = isNarrow
            ? math.max(160.0, box.maxWidth - 24.0)
            : math.min(box.maxWidth - hPad * 2, math.min(box.maxWidth * 0.90, 1180.0));
        final vTop = (box.maxHeight * 0.028).clamp(18.0, 32.0);

        return SingleChildScrollView(
          key: ValueKey('scroll_$section'),
          padding: EdgeInsets.fromLTRB(hPad, vTop, hPad, 56),
          child: Center(
            child: SizedBox(
              width: containerW,
              child: ZiCrossfadeEntrance(
                key: ValueKey(section),
                offsetY: 6,
                duration: const Duration(milliseconds: 190),
                child: switch (section) {
                  'theme' => _buildThemeSection(p, lang),
                  'models' => _buildModelsSection(wb, p, lang),
                  'usage' => ZiUsageSettingsView(palette: p, lang: lang),
                  'schedules' => ZiSchedulesView(palette: p, lang: lang),
                  'bots' => ZiBotsSettingsView(palette: p, lang: lang),
                  'connections' => ZiConnectionsView(
                      palette: p,
                      lang: lang,
                      onToast: ref.read(workbenchProvider.notifier).showToast,
                    ),
                  'updates' => _buildUpdatesSection(p, lang),
                  'archive' => _buildArchiveSection(wb, p, lang),
                  _ => _buildGeneralSection(wb, p, lang),
                },
              ),
            ),
          ),
        );
      },
    );
  }

  ZiSettingsRow _trailingRow(ZiDesignPalette p, String lang, String titleKey, String subKey, Widget trailing, {bool literal = false}) => ZiSettingsRow(
        title: literal ? titleKey : ZiStrings.tr(lang, titleKey),
        subtitle: literal ? subKey : ZiStrings.tr(lang, subKey),
        palette: p,
        trailing: trailing,
      );

  ZiSettingsRow _toggleRow(ZiDesignPalette p, String lang, String titleKey, String subKey, bool val, ValueChanged<bool> onChanged, {bool literal = false, bool enabled = true}) =>
      _trailingRow(p, lang, titleKey, subKey, ZiToggleSwitch(value: val, palette: p, enabled: enabled, onChanged: onChanged), literal: literal);

  ZiSettingsRow _segmentRow<T>(ZiDesignPalette p, String lang, String titleKey, String subKey, T val, List<(T, String)> opts, ValueChanged<T> onChanged, {Map<T, String>? tooltipKeys}) =>
      _trailingRow(p, lang, titleKey, subKey, ZiSegmentControl<T>(
          value: val,
          palette: p,
          options: [for (final o in opts) (o.$1, ZiStrings.tr(lang, o.$2))],
          tooltips: tooltipKeys == null ? null : {for (final e in tooltipKeys.entries) e.key: ZiStrings.tr(lang, e.value)},
          onChanged: onChanged,
        ),
      );

  ZiSettingsRow _sliderRow(ZiDesignPalette p, String lang, String titleKey, String subKey, {required double value, required double min, required double max, required double step, required String unit, ValueChanged<double>? onChanged, ValueChanged<double>? onChangeEnd}) =>
      _trailingRow(p, lang, titleKey, subKey, _LabeledSlider(
          value: value,
          min: min,
          max: max,
          step: step,
          unit: unit,
          palette: p,
          onChanged: onChanged,
          onChangeEnd: onChangeEnd,
        ),
      );

  void _setPref(ZiThemePrefs Function(ZiThemePrefs) transform) =>
      ref.read(themePrefsProvider.notifier).update(transform);

  Widget _buildGeneralSection(WorkbenchState wb, ZiDesignPalette p, String lang) {
    final prefs = widget.prefs;
    final wbNotifier = ref.read(workbenchProvider.notifier);
    final shellEnv = wb.activeSession?.shellEnv;
    // 设置页展示的是「默认工作区」（显式设定或按日生成的每日目录），不是当前项目工作区。
    final resolvedDefaultWs = WorkbenchNotifier.resolveDefaultLocalWorkspace(create: false, backendId: wb.activeBackendId, remoteHome: wb.activeBackendProfile.remoteHome);
    final workspaceDir = resolvedDefaultWs.path.isNotEmpty ? resolvedDefaultWs.path : (wb.workspace.isNotEmpty ? wb.workspace : Directory.current.path);

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        ZiSettingsPageHead(title: ZiStrings.tr(lang, 'general.title'), palette: p),
        ZiSettingsGroup(
          title: ZiStrings.tr(lang, 'general.group.interface'),
          palette: p,
          rows: [
            _segmentRow<String>(
              p, lang, 'general.lang.label', 'general.lang.desc', prefs.language,
              const [('zh-CN', 'general.lang.zh'), ('en', 'general.lang.en')],
              (next) {
                _setPref((x) => x.copyWith(language: next));
                wbNotifier.showToast(ZiStrings.tr(next, 'general.lang.toast'));
              },
            ),
            _trailingRow(p, lang, 'general.fontScale.label', 'general.fontScale.desc', Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  _LabeledSlider(
                    value: (prefs.fontScale * 100).roundToDouble(),
                    min: 80, max: 145, step: 5, unit: '%', valueWidth: 38, palette: p,
                    onChanged: (v) => _setPref((x) => x.copyWith(fontScale: v / 100.0)),
                  ),
                  const SizedBox(width: 6),
                  ZiButton(
                    label: ZiStrings.tr(lang, 'general.fontScale.reset'),
                    variant: ZiButtonVariant.link,
                    enabled: (prefs.fontScale - 1.0).abs() > 0.01,
                    palette: p,
                    onTap: () {
                      ref.read(themePrefsProvider.notifier).resetFontScale();
                      wbNotifier.showToast(ZiStrings.tr(lang, 'general.fontScale.resetToast'));
                    },
                  ),
                ],
              ),
            ),

            _segmentRow<String>(
              p,
              lang,
              'general.send.label',
              switch (prefs.sendShortcut) {
                'ctrlEnter' => 'general.send.descCtrlEnter',
                'ctrlShiftEnter' => 'general.send.descCtrlShiftEnter',
                _ => 'general.send.descEnter',
              },
              prefs.sendShortcut,
              const [
                ('enter', 'general.send.enter'),
                ('ctrlEnter', 'general.send.modifier'),
                ('ctrlShiftEnter', 'general.send.ctrlShiftEnter'),
              ],
              (v) => _setPref((x) => x.copyWith(sendShortcut: v)),
            ),
          ],
        ),
        const SizedBox(height: 28),
        GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: () => setState(() => _generalExecutionExpanded = !_generalExecutionExpanded),
          child: Row(children: [
            Expanded(child: Text(ZiStrings.tr(lang, 'general.group.execution'), style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w600, color: p.ink))),
            Text(_generalExecutionExpanded ? (lang == 'en' ? 'Collapse' : '收起') : (lang == 'en' ? 'Expand' : '展开'), style: TextStyle(fontSize: 12, color: p.brand)),
          ]),
        ),
        const SizedBox(height: 10),
        ZiCollapsible(
          expanded: _generalExecutionExpanded,
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        ZiSettingsGroup(
          title: ZiStrings.tr(lang, 'general.group.execution'),
          palette: p,
          rows: [
            _segmentRow<bool>(p, lang, 'general.trace.label', 'general.trace.desc', prefs.thoughtExpandedByDefault,
                const [(false, 'general.trace.collapse'), (true, 'general.trace.expand')], (v) => _setPref((x) => x.copyWith(thoughtExpandedByDefault: v))),
            _segmentRow<String>(p, lang, 'general.steps.label', 'general.steps.desc', prefs.stepViewMode,
                const [('compact', 'general.steps.compact'), ('expanded', 'general.steps.expand')], (v) => _setPref((x) => x.copyWith(stepViewMode: v))),
            _segmentRow<String>(p, lang, 'general.asyncInput.label', 'general.asyncInput.desc', prefs.asyncInputMode,
                const [('steer', 'general.asyncInput.steer'), ('queue', 'general.asyncInput.queue')], (v) => _setPref((x) => x.copyWith(asyncInputMode: v))),
            _segmentRow<String>(
              p,
              lang,
              'general.outputStyle.label',
              'general.outputStyle.desc',
              prefs.outputStyle,
              const [
                ('explanatory', 'general.outputStyle.explanatory'),
                ('milestone', 'general.outputStyle.milestone'),
                ('silent', 'general.outputStyle.silent'),
              ],
              (v) {
                _setPref((x) => x.copyWith(outputStyle: v));
                wbNotifier.setOutputStyle(v);
              },
              tooltipKeys: const {
                'explanatory': 'general.outputStyle.explanatoryTip',
                'milestone': 'general.outputStyle.milestoneTip',
                'silent': 'general.outputStyle.silentTip',
              },
            ),
            _segmentRow<String>(
              p,
              lang,
              'general.contentStyle.label',
              'general.contentStyle.desc',
              prefs.contentStyle,
              const [
                ('product', 'general.contentStyle.product'),
                ('technical', 'general.contentStyle.technical'),
              ],
              (v) {
                _setPref((x) => x.copyWith(contentStyle: v));
                wbNotifier.setContentStyle(v);
              },
              tooltipKeys: const {
                'product': 'general.contentStyle.productTip',
                'technical': 'general.contentStyle.technicalTip',
              },
            ),
            _toggleRow(p, lang, 'general.autoPreview.label', 'general.autoPreview.desc', prefs.autoPreview, (v) => _setPref((x) => x.copyWith(autoPreview: v))),
            _toggleRow(
              p,
              lang,
              lang == 'en' ? 'Desktop Rich Visual Components' : '桌面富视觉组件（按需延迟加载）',
              lang == 'en'
                  ? 'Permanently turned off in this build; toggle and gate mechanism retained while standard Markdown/LaTeX is used.'
                  : '当前已永久关闭（开关与门控机制保留），回复统一使用标准 Markdown/LaTeX 呈现。',
              false,
              (_) {
                _setPref((x) => x.copyWith(visualComponents: false));
                wbNotifier.setVisualComponents(false);
              },
              literal: true,
              enabled: false,
            ),
            _buildShellPickerRow(shellEnv, p, lang, wbNotifier),
          ],
        ),
          ]),
        ),
        const SizedBox(height: 28),
        ZiSettingsGroup(
          title: ZiStrings.tr(lang, 'general.group.bars'),
          headTrailing: ZiButton(
            label: ZiStrings.tr(lang, 'general.bars.reset'),
            variant: ZiButtonVariant.link,
            palette: p,
            onTap: () => _setPref((x) => x.copyWith(
                  sidebarBottomOrder: ZiThemePrefs.defaultSidebarBottomOrder,
                  showSidebarUsage: true,
                  showSidebarSchedules: true,
                  showSidebarConnections: true,
                  showSidebarPlatform: true,
                  bottomLeftItems: ZiThemePrefs.defaultBottomLeftItems,
                  bottomRightItems: ZiThemePrefs.defaultBottomRightItems,
                  showBottomBar: true,
                  showBottomWorkdir: true,
                  showBottomCompactions: true,
                  showBottomTokens: true,
                  showBottomCache: true,
                  showBottomSpeed: true,
                  showBottomElapsed: true,
                  bottomElapsedAlways: true,
                  showBottomCost: true,
                )),
          ),
          palette: p,
          rows: [
            _buildSidebarBarsEditor(prefs, p, lang),
            _buildBottomTelemetryEditor(prefs, p, lang),
          ],
        ),
        const SizedBox(height: 28),
        ZiSettingsGroup(
          title: ZiStrings.tr(lang, 'general.group.desktop'),
          palette: p,
          rows: [
            if (Platform.isWindows || wb.availableBackends.length > 1)
              _buildBackendSwitcherRow(wb, p, lang, wbNotifier),
            _toggleRow(p, lang, 'general.notify.label', 'general.notify.desc', prefs.notifyOnFinish, (v) => _setPref((x) => x.copyWith(notifyOnFinish: v))),
            _toggleRow(p, lang, 'general.sleep.label', 'general.sleep.desc', prefs.preventSleep, (v) => _setPref((x) => x.copyWith(preventSleep: v))),
            if (Platform.isWindows) _toggleRow(p, lang, lang == 'en' ? 'Auto-start on login' : '开机自启', lang == 'en' ? 'Launch ZiAgent automatically after Windows sign-in; the registered path follows app updates.' : '登录 Windows 后自动启动 ZiAgent，注册路径会随应用升级自动更新。', prefs.autoStart, (v) => _setPref((x) => x.copyWith(autoStart: v)), literal: true),
            _trailingRow(p, lang, 'general.workspace.label', 'general.workspace.dailyDesc', ziWorkspacePathRow(
                path: workspaceDir,
                palette: p,
                chooseLabel: ZiStrings.tr(lang, 'general.workspace.change'),
                onChoose: () async {
                  final picked = await ziPickBackendDirectory(
                    context,
                    ref,
                    initialDirectory: workspaceDir,
                    palette: p,
                    prefs: prefs,
                  );
                  if (picked != null && picked.trim().isNotEmpty) await wbNotifier.setDefaultWorkspace(picked);
                },
                resetLabel: resolvedDefaultWs.custom ? ZiStrings.tr(lang, 'general.workspace.reset') : null,
                onReset: resolvedDefaultWs.custom ? () => wbNotifier.setDefaultWorkspace(null) : null,
                resetFirst: true,
              ),
            ),
          ],
        ),
      ],
    );
  }

  Future<void> _installWslBackend(WorkbenchNotifier n, ZiBackendProfile b) async {
    if (_wslBusyId != null) return;
    setState(() => _wslBusyId = b.id);
    try {
      final r = await n.installWslBackend(b);
      if (!mounted) return;
      n.showToast(r.message, isError: !r.ok);
    } finally {
      if (mounted) setState(() => _wslBusyId = null);
    }
  }

  Future<void> _enableWslResident(WorkbenchNotifier n, ZiBackendProfile b) async {
    if (_wslBusyId != null) return;
    setState(() => _wslBusyId = b.id);
    try {
      final r = await n.enableWslResident(b);
      if (!mounted) return;
      n.showToast(r.message, isError: !r.ok);
    } finally {
      if (mounted) setState(() => _wslBusyId = null);
    }
  }

  Widget _buildBackendSwitcherRow(
    WorkbenchState wb,
    ZiDesignPalette p,
    String lang,
    WorkbenchNotifier wbNotifier,
  ) {
    final en = lang == 'en';
    final backends = wb.availableBackends;
    final activeProf = wb.activeBackendProfile;
    return _trailingRow(p, lang, en ? 'Execution Backend (Windows / WSL2)' : '运行后端（Windows / WSL2）', activeProf.isWsl
          ? (en
              ? 'Connected to Linux ziagent-daemon inside WSL (${activeProf.distro}) · sessions, models, and drafts are isolated per backend'
              : '当前直连 WSL (${activeProf.distro}) 内的 Linux ziagent-daemon · 会话、草稿与模型配置按后端独立隔离')
          : (en
              ? 'Running on native Windows ziagent-daemon · switch anytime to any WSL2 distro with ziagent-daemon installed · not-installed distros can install in one click'
              : '当前运行本机 Windows ziagent-daemon · 可随时无重启热切换至已安装 ziagent-daemon 的 WSL2 发行版，未安装的发行版可点「安装后端」一键部署'), Wrap(
        spacing: 6,
        runSpacing: 6,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: [
          for (final b in backends)
            ZiButton(
              label: b.isWsl
                  ? (b.daemonReady ? b.displayLabel(lang) : '${b.displayLabel(lang)} (${en ? 'No daemon' : '未就绪'})')
                  : b.displayLabel(lang),
              variant: b.id == wb.activeBackendId ? ZiButtonVariant.primary : ZiButtonVariant.secondary,
              selected: b.id == wb.activeBackendId,
              enabled: !wb.switchingBackend,
              palette: p,
              onTap: () {
                if (b.id != wb.activeBackendId) {
                  unawaited(wbNotifier.switchBackend(b.id));
                }
              },
            ),
          for (final b in backends)
            if (b.isWsl && !b.daemonReady && !b.unsupported && b.arch.isNotEmpty)
              ZiButton(
                label: _wslBusyId == b.id ? (en ? 'Installing…' : '安装中…') : (en ? 'Install backend' : '安装后端'),
                variant: ZiButtonVariant.secondary,
                enabled: _wslBusyId == null && !wb.switchingBackend,
                palette: p,
                onTap: () => _installWslBackend(wbNotifier, b),
              ),
          for (final b in backends)
            if (b.isWsl && b.daemonReady && b.systemdReady && b.systemdService != 'enabled' && !b.unsupported)
              ZiButton(
                label: _wslBusyId == b.id ? (en ? 'Enabling…' : '启用中…') : (en ? 'Set resident' : '设为常驻'),
                variant: ZiButtonVariant.secondary,
                enabled: _wslBusyId == null && !wb.switchingBackend,
                palette: p,
                onTap: () => _enableWslResident(wbNotifier, b),
              ),
          ZiIconButton(
            icon: 'refresh',
            palette: p,
            size: 26,
            iconSize: 13.5,
            tooltip: en ? 'Rescan WSL distros' : '重新探测 WSL 发行版',
            enabled: !wb.switchingBackend,
            onTap: () => unawaited(wbNotifier.refreshAvailableBackends()),
          ),
        ],
      ), literal: true);
  }

  Widget _buildSidebarBarsEditor(ZiThemePrefs prefs, ZiDesignPalette p, String lang) {
    final order = ZiThemePrefs.normalizeSidebarBottomOrder(prefs.sidebarBottomOrder);
    final en = lang == 'en';
    (String icon, String label) meta(String id) => switch (id) {
          'usage' => ('bar-chart', ZiStrings.tr(lang, 'sidebar.bottom.usage')),
          'schedules' => ('calendar', ZiStrings.tr(lang, 'sidebar.bottom.schedules')),
          'platform' => ('terminal', en ? 'Runtime Platform' : '运行平台'),
          _ => ('globe', ZiStrings.tr(lang, 'sidebar.bottom.connections')),
        };

    Widget chip(String id) {
      final (icon, label) = meta(id);
      final visible = prefs.isSidebarQuickItemVisible(id);
      final body = Container(
        padding: const EdgeInsets.fromLTRB(9, 6, 7, 6),
        decoration: BoxDecoration(
          color: visible ? p.surface.withValues(alpha: 0.85) : p.surface.withValues(alpha: 0.35),
          borderRadius: BorderRadius.circular(9),
          border: Border.all(color: visible ? p.line : p.seamSoft),
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            ZiIcon('grip', size: 11.5, color: p.muted.withValues(alpha: 0.65)),
            const SizedBox(width: 5),
            ZiIcon(icon, size: 13.0, color: visible ? p.ink : p.muted),
            const SizedBox(width: 6),
            Text(
              label,
              style: TextStyle(
                fontSize: 12.0,
                fontWeight: FontWeight.w500,
                color: visible ? p.ink : p.muted,
              ),
            ),
            const SizedBox(width: 8),
            Transform.scale(
              scale: 0.78,
              child: ZiToggleSwitch(
                value: visible,
                palette: p,
                onChanged: (v) => _setPref((x) => x.setSidebarQuickItemVisible(id, v)),
              ),
            ),
          ],
        ),
      );

      return DragTarget<String>(
        onWillAcceptWithDetails: (d) => d.data.startsWith('set-sb:') && d.data != 'set-sb:$id',
        onAcceptWithDetails: (d) {
          final dragged = d.data.substring('set-sb:'.length);
          _setPref((x) => x.reorderSidebarBottomItem(dragged, id));
        },
        builder: (_, cand, _) => AnimatedContainer(
          duration: const Duration(milliseconds: 110),
          decoration: cand.isNotEmpty
              ? BoxDecoration(
                  borderRadius: BorderRadius.circular(10),
                  border: Border.all(color: p.brandRing, width: 1.4),
                )
              : null,
          child: ZiDraggable<String>(
            data: 'set-sb:$id',
            dragDistance: 6.0,
            feedback: ziDragGhost(label, p),
            childWhenDragging: Opacity(opacity: 0.35, child: body),
            child: body,
          ),
        ),
      );
    }

    return Container(
      padding: const EdgeInsets.symmetric(vertical: 12),
      decoration: ziBottomLineDeco(p),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(ZiStrings.tr(lang, 'general.bars.sidebarTitle'), style: TextStyle(fontSize: 13, fontWeight: FontWeight.w600, height: 1.4, color: p.ink)),
          const SizedBox(height: 2),
          Text(ZiStrings.tr(lang, 'general.bars.sidebarDesc'), style: TextStyle(fontSize: 12, height: 1.45, color: p.muted)),
          const SizedBox(height: 10),
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              for (final id in order) chip(id),
            ],
          ),
        ],
      ),
    );
  }


  Widget _buildBottomTelemetryEditor(ZiThemePrefs prefs, ZiDesignPalette p, String lang) {
    final norm = ZiThemePrefs.normalizeBottomTelemetryLayout(prefs.bottomLeftItems, prefs.bottomRightItems);
    (String icon, String label) meta(String id) => switch (id) {
          'workdir' => ('folder', ZiStrings.tr(lang, 'general.bars.item.workdir')),
          'compactions' => ('compact', ZiStrings.tr(lang, 'general.bars.item.compactions')),
          'tokens' => ('bar-chart', ZiStrings.tr(lang, 'general.bars.item.tokens')),
          'cache' => ('cache', ZiStrings.tr(lang, 'general.bars.item.cache')),
          'speed' => ('bolt', ZiStrings.tr(lang, 'general.bars.item.speed')),
          'elapsed' => ('clock', ZiStrings.tr(lang, 'general.bars.item.elapsed')),
          _ => ('spark', ZiStrings.tr(lang, 'general.bars.item.cost')),
        };

    Widget itemChip(String id, bool inRight) {
      final (icon, label) = meta(id);
      final visible = prefs.isBottomTelemetryItemVisible(id);
      final card = Container(
        padding: const EdgeInsets.fromLTRB(8, 5, 6, 5),
        decoration: BoxDecoration(
          color: visible ? p.surface.withValues(alpha: 0.85) : p.surface.withValues(alpha: 0.35),
          borderRadius: BorderRadius.circular(8),
          border: Border.all(color: visible ? p.line : p.seamSoft),
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            ZiIcon('grip', size: 11.0, color: p.muted.withValues(alpha: 0.65)),
            const SizedBox(width: 4),
            ZiIcon(icon, size: 12.2, color: visible ? p.ink : p.muted),
            const SizedBox(width: 5),
            Text(
              label,
              style: TextStyle(fontSize: 11.8, fontWeight: FontWeight.w500, color: visible ? p.ink : p.muted),
            ),
            const SizedBox(width: 6),
            Transform.scale(
              scale: 0.74,
              child: ZiToggleSwitch(
                value: visible,
                palette: p,
                onChanged: (v) => _setPref((x) => x.setBottomTelemetryItemVisible(id, v)),
              ),
            ),
          ],
        ),
      );

      return DragTarget<String>(
        onWillAcceptWithDetails: (d) => d.data.startsWith('set-bt:') && d.data != 'set-bt:$id',
        onAcceptWithDetails: (d) {
          final dragged = d.data.substring('set-bt:'.length);
          _setPref((x) => x.moveBottomTelemetryItem(itemId: dragged, toRight: inRight, beforeId: id));
        },
        builder: (_, cand, _) => AnimatedContainer(
          duration: const Duration(milliseconds: 110),
          decoration: cand.isNotEmpty
              ? BoxDecoration(
                  borderRadius: BorderRadius.circular(9),
                  border: Border(left: BorderSide(color: p.brandRing, width: 2.0)),
                )
              : null,
          child: ZiDraggable<String>(
            data: 'set-bt:$id',
            dragDistance: 6.0,
            feedback: ziDragGhost(label, p),
            childWhenDragging: Opacity(opacity: 0.35, child: card),
            child: card,
          ),
        ),
      );
    }

    Widget zoneBox({required bool isRight, required List<String> ids}) => Expanded(
          child: DragTarget<String>(
            onWillAcceptWithDetails: (d) => d.data.startsWith('set-bt:'),
            onAcceptWithDetails: (d) {
              final dragged = d.data.substring('set-bt:'.length);
              _setPref((x) => x.moveBottomTelemetryItem(itemId: dragged, toRight: isRight));
            },
            builder: (_, cand, _) => AnimatedContainer(
              duration: const Duration(milliseconds: 120),
              constraints: const BoxConstraints(minHeight: 54),
              padding: const EdgeInsets.all(8),
              decoration: BoxDecoration(
                color: cand.isNotEmpty ? p.brandSoft.withValues(alpha: 0.35) : p.surface.withValues(alpha: 0.32),
                borderRadius: BorderRadius.circular(10),
                border: Border.all(color: cand.isNotEmpty ? p.brandRing : p.line),
              ),
              child: Column(
                crossAxisAlignment: isRight ? CrossAxisAlignment.end : CrossAxisAlignment.start,
                children: [
                  Text(
                    ZiStrings.tr(lang, isRight ? 'general.bars.rightZone' : 'general.bars.leftZone'),
                    style: ZiTypography.mono(fontSize: 10.2, fontWeight: FontWeight.w600, color: p.muted),
                  ),
                  const SizedBox(height: 6),
                  if (ids.isEmpty)
                    Text('—', style: TextStyle(fontSize: 11, color: p.muted.withValues(alpha: 0.6)))
                  else
                    Wrap(
                      alignment: isRight ? WrapAlignment.end : WrapAlignment.start,
                      spacing: 6,
                      runSpacing: 6,
                      children: [
                        for (final id in ids) itemChip(id, isRight),
                      ],
                    ),
                ],
              ),
            ),
          ),
        );

    return Container(
      padding: const EdgeInsets.symmetric(vertical: 12),
      decoration: ziBottomLineDeco(p),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Row(
            children: [
              Expanded(child: Text(ZiStrings.tr(lang, 'general.bars.bottomTitle'), style: TextStyle(fontSize: 13, fontWeight: FontWeight.w600, height: 1.4, color: p.ink))),
              ZiToggleSwitch(
                value: prefs.showBottomBar,
                palette: p,
                onChanged: (v) => _setPref((x) => x.copyWith(showBottomBar: v)),
              ),
            ],
          ),
          const SizedBox(height: 2),
          Text(ZiStrings.tr(lang, 'general.bars.bottomDesc'), style: TextStyle(fontSize: 12, height: 1.45, color: p.muted)),
          const SizedBox(height: 10),
          Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              zoneBox(isRight: false, ids: norm.left),
              const SizedBox(width: 10),
              zoneBox(isRight: true, ids: norm.right),
            ],
          ),
          const SizedBox(height: 6),
          _toggleRow(p, lang, 'general.bars.elapsedAlways', 'general.bars.elapsedAlwaysDesc', prefs.bottomElapsedAlways, (v) => _setPref((x) => x.copyWith(bottomElapsedAlways: v))),
        ],
      ),
    );
  }

  Widget _buildShellPickerRow(
    ShellEnvView? shellEnv,
    ZiDesignPalette p,
    String lang,
    WorkbenchNotifier notifier,
  ) {
    final autoMode = shellEnv == null || shellEnv.userOverride == null;
    final currentLabel = autoMode
        ? (shellEnv != null
            ? '${ZiStrings.tr(lang, 'settings.general.shellAuto')} (${shellEnv.defaultShell.label})'
            : ZiStrings.tr(lang, 'settings.general.shellAuto'))
        : shellEnv.defaultShell.label;
    final subtitle = shellEnv != null
        ? '${shellEnv.os}/${shellEnv.arch} · ${shellEnv.defaultShell.label}（${shellEnv.selectionReason}）'
        : ZiStrings.tr(lang, 'settings.general.shellDesc');

    return _buildModelPickerRow(
      tapGroup: _shellRowTapGroup,
      isOpen: _shellPickerOpen,
      onToggle: () => setState(() => _shellPickerOpen = !_shellPickerOpen),
      onClose: () => setState(() => _shellPickerOpen = false),
      title: ZiStrings.tr(lang, 'settings.general.shellTitle'),
      subtitle: subtitle,
      displayLabel: currentLabel,
      leadingIcon: 'terminal',
      maxWidth: 260,
      lang: lang,
      p: p,
      popoverBuilder: () => ziPopupMenuCard(
        palette: p,
        prefs: widget.prefs,
        width: 248,
        children: [
          ZiMenuRow(
            icon: 'spark',
            label: ZiStrings.tr(lang, 'settings.general.shellAuto'),
            selected: autoMode,
            glassSelected: true,
            showCheck: true,
            radius: 8,
            fontSize: 12.0,
            trailing: shellEnv != null
                ? Text(shellEnv.defaultShell.kind, style: ZiTypography.mono(fontSize: 10.2, color: p.muted, lang: lang))
                : null,
            palette: p,
            onTap: () {
              setState(() => _shellPickerOpen = false);
              notifier.setShell(null);
            },
          ),
          if ((shellEnv?.available ?? const <ShellSpecView>[]).isNotEmpty) ziMenuDivider(p),
          for (final sh in shellEnv?.available ?? const <ShellSpecView>[])
            ZiMenuRow(
              icon: 'terminal',
              label: sh.label,
              selected: shellEnv?.userOverride != null && shellEnv?.defaultShell.kind == sh.kind,
              glassSelected: true,
              showCheck: true,
              radius: 8,
              fontSize: 12.0,
              trailing: Text(sh.kind, style: ZiTypography.mono(fontSize: 10.2, color: p.muted, lang: lang)),
              palette: p,
              onTap: () {
                setState(() => _shellPickerOpen = false);
                notifier.setShell(sh.kind);
              },
            ),
        ],
      ),
    );
  }

  Widget _buildModelPickerRow({
    required Object tapGroup,
    required bool isOpen,
    required VoidCallback onToggle,
    required VoidCallback onClose,
    required String title,
    required String subtitle,
    required String displayLabel,
    required Widget Function() popoverBuilder,
    required ZiDesignPalette p,
    String? leadingIcon,
    double? maxWidth,
    String? lang,
  }) =>
      TapRegion(
        groupId: tapGroup,
        onTapOutside: (_) {
          if (isOpen) onClose();
        },
        child: GestureDetector(
          behavior: HitTestBehavior.translucent,
          onTap: onToggle,
          onSecondaryTapUp: (_) => onToggle(),
          child: ZiSettingsRow(
            title: title,
            subtitle: subtitle,
            palette: p,
            trailing: ZiAnchoredPopover(
              isOpen: isOpen,
              tapGroupId: tapGroup,
              wrapOuterTapRegion: false,
              targetAnchor: Alignment.bottomRight,
              followerAnchor: Alignment.topRight,
              offset: const Offset(0, 6),
              onTapOutside: onClose,
              popoverBuilder: (_) => popoverBuilder(),
              child: ZiHoverTap(
                pressScale: 0.97,
                onTap: onToggle,
                onSecondaryTapUp: (_) => onToggle(),
                builder: (_, hovered, _) {
                  final box = AnimatedContainer(
                    duration: const Duration(milliseconds: 140),
                    padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
                    decoration: BoxDecoration(
                      color: hovered || isOpen ? p.selected : p.surface.withValues(alpha: 0.78),
                      borderRadius: BorderRadius.circular(8),
                      border: Border.all(color: isOpen ? p.brandRing : (hovered ? p.brandRing.withValues(alpha: 0.65) : p.line)),
                    ),
                    child: Row(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        if (leadingIcon != null) ...[ZiIcon(leadingIcon, size: 12.5, color: p.muted), const SizedBox(width: 6)],
                        Flexible(
                          child: Text(
                            displayLabel,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: ZiTypography.mono(fontSize: leadingIcon != null ? 12.0 : 12.2, fontWeight: FontWeight.w500, color: p.ink, lang: lang),
                          ),
                        ),
                        const SizedBox(width: 6),
                        ziAnimatedChevron(isOpen, icon: 'down', openTurns: 0.5, color: p.muted),
                      ],
                    ),
                  );
                  return maxWidth != null ? ConstrainedBox(constraints: BoxConstraints(maxWidth: maxWidth), child: box) : box;
                },
              ),
            ),
          ),
        ),
      );

  Widget _buildDefaultModelRow(
    WorkbenchState wb,
    SessionStateView? s,
    String effectiveModel,
    ZiDesignPalette p,
    String lang,
    WorkbenchNotifier notifier,
  ) =>
      _buildModelPickerRow(
        tapGroup: _modelRowTapGroup,
        isOpen: _modelPickerOpen,
        onToggle: () => setState(() {
          _modelPickerOpen = !_modelPickerOpen;
          if (_modelPickerOpen) _imageModelPickerOpen = false;
        }),
        onClose: () => setState(() => _modelPickerOpen = false),
        title: ZiStrings.tr(lang, 'models.default.label'),
        subtitle: '${ZiStrings.tr(lang, 'models.default.desc')} · ${ZiStrings.tr(lang, 'models.default.pickerHint')}',
        displayLabel: _displayModelLabel(effectiveModel, wb.effectiveCatalogFor(s), modelReference: s?.modelReference),
        popoverBuilder: () => _buildCatalogModelPickerPopover(
          wb: wb,
          s: s,
          p: p,
          lang: lang,
          title: ZiStrings.tr(lang, 'models.default.pickerTitle'),
          selectedModel: effectiveModel,
          activeEntry: wb.resolveModelEntryFor(s),
          showProbe: true,
          onProbe: notifier.probeModels,
          onPick: (m) {
            setState(() => _modelPickerOpen = false);
            notifier.setDefaultModel(m.id, sessionId: s?.sessionId);
          },
        ),
        p: p,
      );

  Widget _buildImageModelRow(
    WorkbenchState wb,
    SessionStateView? s,
    ZiDesignPalette p,
    String lang,
    WorkbenchNotifier notifier,
  ) {
    final raw = (wb.adminImageModel ?? '').trim();
    final catalog = wb.effectiveCatalogFor(s);
    final label = raw.isEmpty ? ZiStrings.tr(lang, 'models.image.unset') : _displayModelLabel(raw, catalog);
    return _buildModelPickerRow(
      tapGroup: _imageModelRowTapGroup,
      isOpen: _imageModelPickerOpen,
      onToggle: () => setState(() {
        _imageModelPickerOpen = !_imageModelPickerOpen;
        if (_imageModelPickerOpen) _modelPickerOpen = false;
      }),
      onClose: () => setState(() => _imageModelPickerOpen = false),
      title: ZiStrings.tr(lang, 'models.image.label'),
      subtitle: ZiStrings.tr(lang, 'models.image.desc'),
      displayLabel: label,
      popoverBuilder: () => _buildCatalogModelPickerPopover(
        wb: wb,
        s: s,
        p: p,
        lang: lang,
        title: ZiStrings.tr(lang, 'models.image.pickerTitle'),
        selectedModel: raw,
        activeEntry: raw.isNotEmpty ? ziResolveCatalogEntry(catalog, raw) : null,
        onClear: raw.isNotEmpty
            ? () {
                setState(() => _imageModelPickerOpen = false);
                unawaited(notifier.updateModelPolicy(
                  imageModel: 'clear',
                  toastMessage: ZiStrings.tr(lang, 'models.image.clearedToast'),
                ));
              }
            : null,
        onPick: (m) {
          setState(() => _imageModelPickerOpen = false);
          unawaited(notifier.updateModelPolicy(
            imageModel: m.id,
            toastMessage: ZiStrings.tr(lang, 'models.image.savedToast', {'model': m.preferredLabel}),
          ));
        },
      ),
      p: p,
    );
  }

  Widget _buildModelsSection(WorkbenchState wb, ZiDesignPalette p, String lang) {
    final notifier = ref.read(workbenchProvider.notifier);
    final s = wb.activeSession;
    final effectiveModel = wb.effectiveModelFor(s);
    final summaryPct = (wb.adminLoaded ? wb.adminCompactionSummaryPercent : (s?.compactionSummaryPercent ?? wb.adminCompactionSummaryPercent)).clamp(60, 120);
    final keepPct = (wb.adminLoaded ? wb.adminCompactionKeepPercent : (s?.compactionKeepPercent ?? wb.adminCompactionKeepPercent)).clamp(1, 40);
    final globalCtx = wb.adminDefaultContextWindow;
    final ctxOverride = s?.contextLimitOverride;

    AdminModelItemView? activeAdminModel;
    final refShort = ziShortModelId((s?.modelReference?.trim().isNotEmpty == true) ? s!.modelReference! : effectiveModel);
    if (refShort.isNotEmpty) {
      final allModels = [for (final prov in wb.adminProviders) ...prov.models];
      activeAdminModel = allModels.cast<AdminModelItemView?>().firstWhere(
        (m) => m!.id == refShort,
        orElse: () => allModels.cast<AdminModelItemView?>().firstWhere(
          (m) => m!.requestId == refShort || (m.displayName != null && m.displayName == refShort),
          orElse: () => null,
        ),
      );
    }
    final modelCtxLen = activeAdminModel?.contextLength;
    final globalLabel = ziFormatGroupedInt(globalCtx);
    final ctxDesc = ctxOverride != null
        ? ZiStrings.tr(lang, 'models.contextLimit.globalDescSession', {
            'limit': globalLabel,
            'overrideLimit': ziFormatGroupedInt(ctxOverride),
          })
        : (modelCtxLen != null
            ? ZiStrings.tr(lang, 'models.contextLimit.globalDescModel', {
                'limit': globalLabel,
                'model': activeAdminModel!.title,
                'modelLimit': ziFormatGroupedInt(modelCtxLen),
              })
            : ZiStrings.tr(lang, 'models.contextLimit.globalDescDefault', {'limit': globalLabel}));

    final targetCtxStr = globalCtx.toString();
    if (_ctxLimitSyncedTarget != targetCtxStr) {
      _ctxLimitSyncedTarget = targetCtxStr;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && !_ctxLimitFocus.hasFocus && _ctxLimitCtrl.text != targetCtxStr) {
          _ctxLimitCtrl.value = TextEditingValue(text: targetCtxStr, selection: TextSelection.collapsed(offset: targetCtxStr.length));
        }
      });
    }

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        ZiSettingsPageHead(title: ZiStrings.tr(lang, 'models.title'), palette: p),
        ZiSettingsGroup(
          title: ZiStrings.tr(lang, 'models.group.routing'),
          palette: p,
          rows: [
            _buildDefaultModelRow(wb, s, effectiveModel, p, lang, notifier),
            _buildImageModelRow(wb, s, p, lang, notifier),
            _trailingRow(p, lang, 'models.effort.label', 'models.effort.desc', ConstrainedBox(
                constraints: const BoxConstraints(maxWidth: 360),
                child: Row(children: [
                  Expanded(child: SizedBox(height: 56, child: ZiEffortSparkleSlider(palette: p, value: wb.adminGlobalEffort, language: lang, compact: true, onChanged: (v) => notifier.updateModelPolicy(globalEffort: v ?? 'default')))),
                  const SizedBox(width: 10),
                  _SettingsEffortBadge(label: ZiEffortSparkleSlider.effortLabel(wb.adminGlobalEffort, language: lang), tier: ZiEffortSparkleSlider.tierFor(wb.adminGlobalEffort), palette: p),
                ]),
              ),
            ),
          ],
        ),
        const SizedBox(height: 28),
        ZiSettingsGroup(
          title: ZiStrings.tr(lang, 'models.compact.groupTitle'),
          palette: p,
          rows: [
            _trailingRow(p, lang, ZiStrings.tr(lang, 'models.contextLimit.globalLabel'), ctxDesc, Wrap(
                spacing: 6,
                runSpacing: 6,
                crossAxisAlignment: WrapCrossAlignment.center,
                alignment: WrapAlignment.end,
                children: [
                  SizedBox(
                    width: 132,
                    child: ZiTextFieldBox(
                      controller: _ctxLimitCtrl,
                      focusNode: _ctxLimitFocus,
                      palette: p,
                      keyboardType: TextInputType.number,
                      inputFormatters: [FilteringTextInputFormatter.allow(RegExp(r'[0-9kKmM]'))],
                      placeholder: ZiStrings.tr(lang, 'models.contextLimit.placeholder'),
                      radius: 7,
                      padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 5.5),
                      style: ZiTypography.mono(fontSize: 12.0, color: p.ink),
                      backgroundColor: p.surface.withValues(alpha: 0.78),
                      focusedBorderColor: p.brandRing,
                      onSubmitted: (_) => _applyCustomContextLimit(notifier, lang, globalCtx),
                    ),
                  ),
                  ZiButton(
                    label: ZiStrings.tr(lang, 'models.contextLimit.apply'),
                    palette: p,
                    onTap: () => _applyCustomContextLimit(notifier, lang, globalCtx),
                  ),
                  if (ctxOverride != null)
                    ZiButton(
                      label: ZiStrings.tr(lang, 'models.contextLimit.clearSessionOverride'),
                      variant: ZiButtonVariant.link,
                      palette: p,
                      onTap: () => notifier.setContextLimit(null),
                    ),
                ],
              ), literal: true),
            _sliderRow(
              p, lang, 'models.compact.summaryLabel', 'models.compact.summaryDesc',
              value: summaryPct.toDouble(), min: 60, max: 120, step: 1, unit: '%',
              onChangeEnd: (v) {
                final next = v.round();
                if (next != summaryPct) {
                  notifier.updateModelPolicy(
                    compactionSummaryPercent: next,
                    toastMessage: ZiStrings.tr(lang, 'models.compact.savedToast', {'summary': next, 'keep': keepPct}),
                  );
                }
              },
            ),
            _sliderRow(
              p, lang, 'models.compact.keepLabel', 'models.compact.keepDesc',
              value: keepPct.toDouble(), min: 1, max: 40, step: 1, unit: '%',
              onChangeEnd: (v) {
                final next = v.round();
                if (next != keepPct) {
                  notifier.updateModelPolicy(
                    compactionKeepPercent: next,
                    toastMessage: ZiStrings.tr(lang, 'models.compact.savedToast', {'summary': summaryPct, 'keep': next}),
                  );
                }
              },
            ),
          ],
        ),
        const SizedBox(height: 28),
        ZiModelProvidersView(palette: p, lang: lang),
      ],
    );
  }

  Widget _buildProviderGroup(
    ProviderCatalogEntry prov,
    List<ModelCatalogEntry> models,
    String selectedModel,
    ModelCatalogEntry? activeEntry,
    ZiDesignPalette p,
    String lang,
    ValueChanged<ModelCatalogEntry> onPick,
  ) =>
      Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
            decoration: BoxDecoration(color: p.shell, borderRadius: BorderRadius.circular(7)),
            child: Row(children: [
              ZiProviderBadge(size: 18, spec: ziProviderBadgeSpec(providerId: prov.id, name: prov.displayName, baseUrl: prov.baseUrl)),
              const SizedBox(width: 7),
              Text(prov.displayName, style: ZiTypography.mono(fontSize: 11.2, fontWeight: FontWeight.w700, color: p.brand)),
              if (prov.protocol.isNotEmpty) ...[
                const SizedBox(width: 6),
                ZiBadge(label: prov.protocol, color: p.muted, backgroundColor: p.ink.withValues(alpha: p.isDark ? 0.10 : 0.06), fontSize: 9.8, padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 1), mono: true),
              ],
              const Spacer(),
              Text('${models.length}', style: ZiTypography.mono(fontSize: 10.5, color: p.muted)),
            ]),
          ),
          if (models.isEmpty)
            Padding(padding: const EdgeInsets.fromLTRB(10, 6, 8, 4), child: Text(ZiStrings.tr(lang, 'models.default.noModels'), style: TextStyle(fontSize: 11.2, color: p.muted)))
          else
            for (final m in models)
              Padding(
                padding: const EdgeInsets.only(left: 10),
                child: ZiMenuRow(
                  label: (m.preferredLabel != (m.requestId.isNotEmpty ? m.requestId : ziShortModelId(m.id)))
                      ? '${m.preferredLabel} · ${m.requestId.isNotEmpty ? m.requestId : ziShortModelId(m.id)}'
                      : m.preferredLabel,
                  selected: activeEntry != null ? m.id == activeEntry.id : (selectedModel.isNotEmpty && m.matchesModel(selectedModel)),
                  glassSelected: true, showCheck: true, radius: 8, fontSize: 11.8, fontWeight: FontWeight.w500,
                  trailing: m.contextWindow != null ? Text(ziFormatCompactTokenCount(m.contextWindow), style: ZiTypography.mono(fontSize: 10.2, color: p.muted)) : null,
                  palette: p,
                  onTap: () => onPick(m),
                ),
              ),
        ],
      );

  Widget _buildCatalogModelPickerPopover({
    required WorkbenchState wb,
    required SessionStateView? s,
    required ZiDesignPalette p,
    required String lang,
    required String title,
    required String selectedModel,
    required ModelCatalogEntry? activeEntry,
    required ValueChanged<ModelCatalogEntry> onPick,
    bool showProbe = false,
    VoidCallback? onProbe,
    VoidCallback? onClear,
  }) {
    final catalog = wb.effectiveCatalogFor(s);
    final groups = ziGroupModelsByProvider(wb.effectiveProvidersFor(s), catalog, includeEmpty: true);
    return ZiGlassPanel.fromPrefs(
      palette: p, prefs: widget.prefs, layer: ZiGlassLayer.popover, radius: 15, elevated: true, padding: const EdgeInsets.all(8),
      child: SizedBox(
        width: 336,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Padding(
              padding: const EdgeInsets.fromLTRB(6, 2, 4, 6),
              child: Row(children: [
                Expanded(child: Text(title, style: TextStyle(fontSize: 12.2, fontWeight: FontWeight.w700, color: p.ink))),
                if (onClear != null)
                  ZiButton(label: ZiStrings.tr(lang, 'models.image.clear'), variant: ZiButtonVariant.link, fontSize: 11.2, palette: p, onTap: onClear),
                if (showProbe && onProbe != null)
                  ZiButton(label: lang == 'en' ? 'Probe' : '探测', variant: ZiButtonVariant.link, fontSize: 11.2, palette: p, onTap: onProbe),
              ]),
            ),
            ConstrainedBox(
              constraints: const BoxConstraints(maxHeight: 320),
              child: SingleChildScrollView(
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    if (groups.isEmpty)
                      Padding(padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 14), child: Text(ZiStrings.tr(lang, 'models.default.noModels'), style: TextStyle(fontSize: 12, color: p.muted))),
                    for (var i = 0; i < groups.length; i++) ...[
                      if (i > 0) const SizedBox(height: 6),
                      _buildProviderGroup(groups[i].provider, groups[i].models, selectedModel, activeEntry, p, lang, onPick),
                    ],
                  ],
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildUpdatesSection(ZiDesignPalette p, String lang) {
    final prefs = widget.prefs;
    final checking = _updateStatus == 'checking';
    final statusBadge = checking ? ZiStrings.tr(lang, 'updates.checkingBtn') : ZiStrings.tr(lang, 'updates.upToDateBadge');
    final statusBg = checking ? p.ink.withValues(alpha: p.isDark ? 0.12 : 0.06) : p.success.withValues(alpha: 0.12);
    final statusFg = checking ? p.muted : p.success;
    final btnLabel = checking ? ZiStrings.tr(lang, 'updates.checkingBtn') : ZiStrings.tr(lang, 'updates.checkBtn');

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        ZiSettingsPageHead(title: ZiStrings.tr(lang, 'updates.title'), palette: p),
        ZiGlassCard(
          palette: p, useGradient: true, padding: const EdgeInsets.all(16),
          child: Row(children: [
            ZiBrandAvatar(size: 42),
            const SizedBox(width: 13),
            Expanded(
              child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                Wrap(spacing: 8, runSpacing: 4, crossAxisAlignment: WrapCrossAlignment.center, children: [
                  Text(ZiStrings.tr(lang, 'updates.currentVersion'), style: TextStyle(fontSize: 14, fontWeight: FontWeight.w600, color: p.ink)),
                  ZiBadge(label: 'v0.45.0', color: p.ink, backgroundColor: p.ink.withValues(alpha: p.isDark ? 0.12 : 0.06), fontSize: 11, padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2), mono: true),
                  ZiBadge(label: statusBadge, color: statusFg, backgroundColor: statusBg, fontSize: 11, padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2)),
                ]),
                const SizedBox(height: 3),
                Text('${ZiStrings.tr(lang, Platform.isMacOS ? 'updates.buildMac' : 'updates.buildWin')} · ${ZiStrings.tr(lang, _updateStatus == 'checked' ? 'updates.lastCheckedNow' : 'updates.lastChecked')}', style: TextStyle(fontSize: 12, color: p.muted)),
              ]),
            ),
            const SizedBox(width: 10),
            ZiButton(label: btnLabel, icon: checking ? null : 'refresh', variant: ZiButtonVariant.secondary, palette: p, onTap: checking ? null : _checkLocalUpdates),
          ]),
        ),
        const SizedBox(height: 28),
        ZiSettingsGroup(
          title: ZiStrings.tr(lang, 'updates.group.prefs'),
          palette: p,
          rows: [
            _segmentRow<String>(
              p, lang, 'updates.channel.label', 'updates.channel.desc', prefs.updateChannel,
              const [('stable', 'updates.channel.stable'), ('beta', 'updates.channel.beta'), ('nightly', 'updates.channel.nightly')],
              (c) => _setPref((x) => x.copyWith(updateChannel: c)),
            ),
            _toggleRow(p, lang, 'updates.autoDownload.label', 'updates.autoDownload.desc', prefs.autoDownloadUpdate, (v) => _setPref((x) => x.copyWith(autoDownloadUpdate: v))),
          ],
        ),
        const SizedBox(height: 28),
        Text(ZiStrings.tr(lang, 'updates.group.notes'), style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w600, color: p.ink)),
        const SizedBox(height: 10),
        for (final code in const ['v0450', 'v0446', 'v0445', 'v0443', 'v0442', 'v0441', 'v0440', 'v0430', 'v042161', 'v04036', 'v04034', 'v04033', 'v04032', 'v04031', 'v04030', 'v04028', 'v04026', 'v04025', 'v04024', 'v04020', 'v04018', 'v04017', 'v04016', 'v04015', 'v04014', 'v04013', 'v04012', 'v04011', 'v04010', 'v0409', 'v0408', 'v0407', 'v0406', 'v0405', 'v0404', 'v0402', 'v0401', 'v0400', 'v0390', 'v0381', 'v0380', 'v0370', 'v0360', 'v0351', 'v0350', 'v0340', 'v0330', 'v0321', 'v0320', 'v0313', 'v0312', 'v0311', 'v0310', 'v0301', 'v0300', 'v0290', 'v0280', 'v0270', 'v0262', 'v0261', 'v0260', 'v0250', 'v0240', 'v0230', 'v0221', 'v0220', 'v0210', 'v0200', 'v0190', 'v0181', 'v0180', 'v0176', 'v0175', 'v0174', 'v0173', 'v0172', 'v0171', 'v0170', 'v0161', 'v0160', 'v0150', 'v0141', 'v0140', 'v0131', 'v0130', 'v0120', 'v0110', 'v0100']) _buildUpdateNoteCard(code, p, lang),
      ],
    );
  }

  Widget _buildUpdateNoteCard(String code, ZiDesignPalette p, String lang) => ZiGlassCard(
        palette: p,
        useGradient: true,
        padding: const EdgeInsets.fromLTRB(14, 12, 14, 12),
        margin: const EdgeInsets.only(bottom: 10),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Row(
              children: [
                Expanded(child: Text(ZiStrings.tr(lang, 'updates.note.$code.title'), style: TextStyle(fontSize: 13, fontWeight: FontWeight.w600, color: p.ink))),
                Text(ZiStrings.tr(lang, 'updates.note.$code.date'), style: ZiTypography.mono(fontSize: 11, color: p.muted)),
              ],
            ),
            const SizedBox(height: 6),
            for (final line in ZiStrings.tr(lang, 'updates.note.$code.items').split('|'))
              Padding(
                padding: const EdgeInsets.only(bottom: 3),
                child: Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text('•  ', style: TextStyle(fontSize: 12.2, color: p.muted)),
                    Expanded(child: Text(line, style: TextStyle(fontSize: 12.2, height: 1.5, color: p.muted))),
                  ],
                ),
              ),
          ],
        ),
      );

  void _applyCustomContextLimit(WorkbenchNotifier notifier, String lang, int currentGlobal) {
    final raw = _ctxLimitCtrl.text.trim();
    if (raw.isEmpty) {
      if (currentGlobal != 700000) {
        _ctxLimitFocus.unfocus();
        notifier.updateModelPolicy(
          resetContextWindow: true,
          toastMessage: ZiStrings.tr(lang, 'models.contextLimit.savedToast', {'limit': ziFormatGroupedInt(700000)}),
        );
      } else {
        notifier.showToast(ZiStrings.tr(lang, 'models.contextLimit.invalid'));
      }
      return;
    }
    final parsedRes = ziParseTokenLengthInput(raw);
    final parsed = parsedRes.value;
    if (!parsedRes.valid || parsed == null) {
      notifier.showToast(ZiStrings.tr(lang, 'models.contextLimit.invalid'));
      return;
    }
    _ctxLimitFocus.unfocus();
    notifier.updateModelPolicy(
      defaultContextWindow: parsed,
      toastMessage: ZiStrings.tr(lang, 'models.contextLimit.savedToast', {'limit': ziFormatGroupedInt(parsed)}),
    );
  }
  static String _displayModelLabel(
    String raw,
    List<ModelCatalogEntry> catalog, {
    String? modelReference,
  }) {
    final target = (modelReference != null && modelReference.trim().isNotEmpty) ? modelReference.trim() : raw.trim();
    if (target.isEmpty) return '--';
    final resolved = ziResolveCatalogEntry(catalog, target);
    if (resolved != null) return resolved.preferredLabel;
    final short = ziShortModelId(raw.trim().isNotEmpty ? raw.trim() : target);
    return short.isNotEmpty ? short : '--';
  }
}

class _SettingsEffortBadge extends StatelessWidget {
  const _SettingsEffortBadge({required this.label, required this.tier, required this.palette});

  final String label;
  final int tier;
  final ZiDesignPalette palette;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final glowColor = tier >= 2 ? ZiEffortSparkleSlider.glowForTier(p, tier) : null;
    final fg = switch (tier) {
      0 => p.muted,
      1 => p.brand,
      2 => p.effortTextHigh,
      3 => p.effortTextSuperHigh,
      _ => const Color(0xFFFFFFFF),
    };
    Widget labelWidget = Text(label, style: TextStyle(fontSize: 12.2, fontWeight: tier == 0 ? FontWeight.w600 : FontWeight.w700, color: fg));
    if (tier >= 4) {
      labelWidget = ShaderMask(
        shaderCallback: (bounds) => LinearGradient(colors: tier >= 5 ? p.effortTextUltraGradient : p.effortTextMaxGradient).createShader(bounds),
        child: labelWidget,
      );
    }

    return AnimatedContainer(
      duration: const Duration(milliseconds: 220),
      constraints: const BoxConstraints(minWidth: 66),
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
      decoration: BoxDecoration(
        color: p.shell,
        borderRadius: BorderRadius.circular(999),
        border: Border.all(color: tier >= 2 ? p.brand.withValues(alpha: (0.30 + (tier - 2) * 0.13).clamp(0.3, 0.72)) : p.line),
        boxShadow: glowColor != null ? [BoxShadow(color: glowColor, blurRadius: 10.0 + (tier - 2) * 3.0, spreadRadius: tier >= 4 ? 0.5 : -1.0, offset: const Offset(0, 2))] : null,
      ),
      child: Center(child: labelWidget),
    );
  }
}
