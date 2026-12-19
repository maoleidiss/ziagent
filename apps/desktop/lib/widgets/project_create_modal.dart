import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';

import '../l10n/strings.g.dart';
import '../protocol/ipc_client.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'remote_dir_picker.dart';
import 'zi_controls.dart';

/// 液态玻璃「创建新项目 / 打开本地项目」双模式浮窗：
/// - 模式 1（新建本地项目）：项目名称 + 存放父目录选择器 + 完整路径预览 + 可选 `git init` / `AGENTS.md` 脚手架；
/// - 模式 2（打开已有文件夹）：目录选择器 + 最近项目快捷入口 + 本地工程栈与历史会话实时探测；
/// - 确认后自动创建/切换默认本地工作区并打开新会话。
class ZiProjectCreateModal extends ConsumerStatefulWidget {
  const ZiProjectCreateModal({
    super.key,
    required this.palette,
    required this.prefs,
  });

  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;

  @override
  ConsumerState<ZiProjectCreateModal> createState() => _ZiProjectCreateModalState();
}

class _ZiProjectCreateModalState extends ConsumerState<ZiProjectCreateModal> {
  String _mode = 'create'; // create | open
  final TextEditingController _nameCtrl = TextEditingController();
  final FocusNode _nameFocus = FocusNode();
  final TextEditingController _parentCtrl = TextEditingController();
  final FocusNode _parentFocus = FocusNode();
  final TextEditingController _openPathCtrl = TextEditingController();
  final FocusNode _openPathFocus = FocusNode();

  bool _initGit = true;
  bool _initAgentsMd = true;
  bool _submitting = false;
  bool _initialized = false;
  String _errorText = '';
  String _remoteProbePath = '';
  ({bool exists, bool hasGit, bool hasAgentsMd, int savedSessions, List<String> stacks})? _remoteProbe;
  Timer? _remoteProbeTimer;

  @override
  void dispose() {
    _remoteProbeTimer?.cancel();
    _nameCtrl.dispose();
    _nameFocus.dispose();
    _parentCtrl.dispose();
    _parentFocus.dispose();
    _openPathCtrl.dispose();
    _openPathFocus.dispose();
    super.dispose();
  }

  void _initDefaults(WorkbenchState wb) {
    if (_initialized) return;
    _initialized = true;
    final isWsl = wb.isWslBackend;
    final home = isWsl
        ? (wb.activeBackendProfile.remoteHome ?? '')
        : (Platform.environment['USERPROFILE'] ?? Platform.environment['HOME'] ?? '');
    String defaultParent = '';
    for (final raw in wb.recentWorkspaces) {
      final clean = raw.trim().replaceAll(RegExp(r'[\\/]+$'), '');
      if (clean.isEmpty || ziIsDefaultDailyWorkspace(clean)) continue;
      if (isWsl) {
        if (!ZiBackendPath.isPosixAbs(clean)) continue;
        final idx = clean.lastIndexOf('/');
        final parent = idx > 0 ? clean.substring(0, idx) : '/';
        if (parent.isNotEmpty) {
          defaultParent = parent;
          break;
        }
      } else {
        final parent = Directory(clean).parent.path;
        if (parent.isNotEmpty && Directory(parent).existsSync()) {
          defaultParent = parent;
          break;
        }
      }
    }
    if (defaultParent.isEmpty && home.isNotEmpty) {
      if (isWsl) {
        defaultParent = home;
      } else {
        final projDir = Directory('$home${Platform.pathSeparator}Projects');
        defaultParent = projDir.existsSync() ? projDir.path : home;
      }
    }
    if (defaultParent.isEmpty) {
      defaultParent = isWsl ? '/home' : Directory.current.path;
    }
    _parentCtrl.text = defaultParent;

    final openDefault = wb.recentWorkspaces.firstWhere(
      (w) => w.trim().isNotEmpty && !ziIsDefaultDailyWorkspace(w) && (!isWsl || ZiBackendPath.isPosixAbs(w.trim())),
      orElse: () => defaultParent,
    );
    _openPathCtrl.text = openDefault;
    if (isWsl) _scheduleRemoteProbe(openDefault);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && _mode == 'create') _nameFocus.requestFocus();
    });
  }

  static String _joinPath(String parent, String leaf, {bool posix = false}) =>
      ziJoinWorkspacePath(parent, leaf, separator: (posix || parent.trim().startsWith('/')) ? '/' : Platform.pathSeparator);

  void _scheduleRemoteProbe(String rawPath) {
    final clean = rawPath.trim().replaceAll(RegExp(r'[\\/]+$'), '');
    _remoteProbeTimer?.cancel();
    if (clean.isEmpty) {
      _remoteProbePath = '';
      _remoteProbe = null;
      return;
    }
    _remoteProbeTimer = Timer(const Duration(milliseconds: 160), () async {
      final res = await ref.read(workbenchProvider.notifier).probeRemoteWorkspace(clean);
      if (!mounted) return;
      setState(() {
        _remoteProbePath = clean;
        _remoteProbe = res;
      });
    });
  }

  ({
    bool exists,
    bool hasGit,
    bool hasAgentsMd,
    int savedSessions,
    List<String> stacks,
  }) _probeWorkspace(String rawPath, {required bool isWsl}) {
    final clean = rawPath.trim().replaceAll(RegExp(r'[\\/]+$'), '');
    if (clean.isEmpty) {
      return (exists: false, hasGit: false, hasAgentsMd: false, savedSessions: 0, stacks: const []);
    }
    if (isWsl) {
      if (_remoteProbePath == clean && _remoteProbe != null) return _remoteProbe!;
      return (exists: false, hasGit: false, hasAgentsMd: false, savedSessions: 0, stacks: const []);
    }
    final dir = Directory(clean);
    if (!dir.existsSync()) {
      return (exists: false, hasGit: false, hasAgentsMd: false, savedSessions: 0, stacks: const []);
    }
    bool existsFile(String name) => File('$clean${Platform.pathSeparator}$name').existsSync();
    bool existsDir(String name) => Directory('$clean${Platform.pathSeparator}$name').existsSync();

    final stacks = <String>[];
    if (existsFile('Cargo.toml')) stacks.add('Rust');
    if (existsFile('pubspec.yaml')) stacks.add('Flutter / Dart');
    if (existsFile('package.json')) stacks.add('Node.js');
    if (existsFile('pyproject.toml') || existsFile('requirements.txt')) stacks.add('Python');
    if (existsFile('go.mod')) stacks.add('Go');

    var savedSessions = 0;
    final sessDir = Directory('$clean${Platform.pathSeparator}.ziagent${Platform.pathSeparator}sessions');
    if (sessDir.existsSync()) {
      try {
        for (final ent in sessDir.listSync(followLinks: false)) {
          if (ent is Directory) savedSessions++;
        }
      } catch (_) {}
    }

    return (
      exists: true,
      hasGit: existsDir('.git'),
      hasAgentsMd: existsFile('AGENTS.md'),
      savedSessions: savedSessions,
      stacks: stacks,
    );
  }

  Future<void> _pickDirectory(TextEditingController ctrl) async {
    final cur = ctrl.text.trim();
    final isWsl = ref.read(workbenchProvider).isWslBackend;
    final picked = await ziPickBackendDirectory(
      context,
      ref,
      initialDirectory: (!isWsl && cur.isNotEmpty && Directory(cur).existsSync()) ? cur : (isWsl ? cur : null),
      palette: widget.palette,
      prefs: widget.prefs,
    );
    if (picked != null && picked.trim().isNotEmpty && mounted) {
      setState(() {
        ctrl.text = picked.trim();
        _errorText = '';
      });
      if (isWsl && identical(ctrl, _openPathCtrl)) {
        _scheduleRemoteProbe(picked.trim());
      }
    }
  }

  Future<void> _submit(WorkbenchNotifier notifier, String lang) async {
    if (_submitting) return;
    final isWsl = ref.read(workbenchProvider).isWslBackend;
    if (_mode == 'create') {
      final rawName = _nameCtrl.text.trim();
      if (!ziIsValidProjectFolderName(rawName)) {
        setState(() => _errorText = ZiStrings.tr(lang, 'project.modal.invalidName'));
        _nameFocus.requestFocus();
        return;
      }
      final parent = _parentCtrl.text.trim();
      if (parent.isEmpty) {
        setState(() => _errorText = lang == 'en' ? 'Please choose a parent folder' : '请选择存放位置');
        return;
      }
      final targetPath = _joinPath(parent, rawName, posix: isWsl);
      await _runProjectSubmit(
        notifier,
        path: targetPath,
        createNew: true,
        initGit: _initGit,
        createAgentsMd: _initAgentsMd,
      );
      return;
    }

    final targetPath = _openPathCtrl.text.trim();
    if (targetPath.isEmpty || (!isWsl && !Directory(targetPath).existsSync())) {
      setState(() => _errorText = ZiStrings.tr(lang, 'project.modal.probeMissing'));
      _openPathFocus.requestFocus();
      return;
    }
    await _runProjectSubmit(notifier, path: targetPath, createNew: false);
  }

  Future<void> _runProjectSubmit(
    WorkbenchNotifier notifier, {
    required String path,
    required bool createNew,
    bool initGit = false,
    bool createAgentsMd = false,
  }) async {
    setState(() {
      _submitting = true;
      _errorText = '';
    });
    final ok = await notifier.createOrOpenProject(
      path: path,
      createNew: createNew,
      initGit: initGit,
      createAgentsMd: createAgentsMd,
    );
    if (!ok && mounted) {
      setState(() => _submitting = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    ref.watch(workbenchProvider.select((s) => (s.recentWorkspaces, s.workspace, s.activeBackendId)));
    final wb = ref.read(workbenchProvider);
    _initDefaults(wb);
    final notifier = ref.read(workbenchProvider.notifier);
    final p = widget.palette;
    final lang = widget.prefs.language;
    final en = lang == 'en';
    final isWsl = wb.isWslBackend;

    final createTarget = _joinPath(_parentCtrl.text, _nameCtrl.text, posix: isWsl);
    final createNameValid = ziIsValidProjectFolderName(_nameCtrl.text);
    final createExists = createNameValid && !isWsl && Directory(createTarget).existsSync();

    final openProbe = _mode == 'open' ? _probeWorkspace(_openPathCtrl.text, isWsl: isWsl) : null;
    final recentProjects = [
      for (final w in wb.recentWorkspaces)
        if (w.trim().isNotEmpty &&
            !ziIsDefaultDailyWorkspace(w) &&
            (isWsl ? ZiBackendPath.isPosixAbs(w.trim()) : Directory(w.trim()).existsSync()))
          w.trim(),
    ];

    return ZiModalShell(
      palette: p,
      prefs: widget.prefs,
      maxWidth: 530,
      maxHeight: 610,
      padding: const EdgeInsets.all(20),
      onClose: notifier.closeProjectModal,
      child: CallbackShortcuts(
        bindings: {
          const SingleActivator(LogicalKeyboardKey.escape): notifier.closeProjectModal,
        },
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            ziModalHeaderRow(
              p,
              ZiStrings.tr(lang, 'project.modal.titleCreate'),
              notifier.closeProjectModal,
              subtitle: ZiStrings.tr(lang, 'project.modal.subtitle'),
              leading: Container(
                width: 34,
                height: 34,
                decoration: BoxDecoration(
                  color: p.brandSoft,
                  borderRadius: BorderRadius.circular(10),
                  border: Border.all(color: p.brandRing),
                ),
                child: Center(child: ZiIcon('folder', size: 17, color: p.brand)),
              ),
            ),
            const SizedBox(height: 14),
            Align(
              alignment: Alignment.centerLeft,
              child: ZiSegmentControl<String>(
                value: _mode,
                palette: p,
                options: [
                  ('create', ZiStrings.tr(lang, 'project.modal.tabCreate')),
                  ('open', ZiStrings.tr(lang, 'project.modal.tabOpen')),
                ],
                onChanged: (next) => setState(() {
                  _mode = next;
                  _errorText = '';
                }),
              ),
            ),
            const SizedBox(height: 14),
            Flexible(
              child: SingleChildScrollView(
                child: ZiCrossfadeEntrance(
                  key: ValueKey('proj-mode-$_mode'),
                  offsetY: 4,
                  duration: const Duration(milliseconds: 160),
                  child: _mode == 'create'
                      ? _buildCreateBody(p, lang, en, createTarget, createNameValid, createExists, notifier)
                      : _buildOpenBody(p, lang, en, openProbe!, recentProjects, notifier),
                ),
              ),
            ),
            if (_errorText.isNotEmpty) ...[
              const SizedBox(height: 10),
              ZiErrorBanner(message: _errorText, palette: p, margin: EdgeInsets.zero, padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 8), fontSize: 11.8),
            ],
            const SizedBox(height: 16),
            Row(
              mainAxisAlignment: MainAxisAlignment.end,
              children: [
                ZiButton(
                  label: ZiStrings.tr(lang, 'project.modal.cancel'),
                  palette: p,
                  enabled: !_submitting,
                  onTap: notifier.closeProjectModal,
                ),
                const SizedBox(width: 8),
                ZiButton(
                  label: _submitting
                      ? (en ? 'Opening...' : '正在准备...')
                      : ZiStrings.tr(lang, _mode == 'create' ? 'project.modal.submitCreate' : 'project.modal.submitOpen'),
                  icon: _mode == 'create' ? 'plus' : 'folder',
                  variant: ZiButtonVariant.primary,
                  palette: p,
                  enabled: !_submitting && (_mode == 'create' ? createNameValid : openProbe!.exists),
                  onTap: () => _submit(notifier, lang),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildCreateBody(
    ZiDesignPalette p,
    String lang,
    bool en,
    String targetPath,
    bool nameValid,
    bool targetExists,
    WorkbenchNotifier notifier,
  ) =>
      Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(ZiStrings.tr(lang, 'project.modal.nameLabel'), style: TextStyle(fontSize: 11.8, fontWeight: FontWeight.w600, color: p.ink)),
          const SizedBox(height: 5),
          ZiTextFieldBox(
            controller: _nameCtrl,
            focusNode: _nameFocus,
            palette: p,
            leadingIcon: 'folder',
            placeholder: ZiStrings.tr(lang, 'project.modal.namePlaceholder'),
            focusedBorderColor: p.brandRing,
            onChanged: (_) => setState(() => _errorText = ''),
            onSubmitted: (_) => _submit(notifier, lang),
          ),
          const SizedBox(height: 13),
          Text(ZiStrings.tr(lang, 'project.modal.parentLabel'), style: TextStyle(fontSize: 11.8, fontWeight: FontWeight.w600, color: p.ink)),
          const SizedBox(height: 5),
          _buildDirectoryInputRow(
            controller: _parentCtrl,
            focusNode: _parentFocus,
            palette: p,
            lang: lang,
            notifier: notifier,
          ),
          const SizedBox(height: 12),
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 9),
            decoration: ziMutedCardDeco(p, radius: 9),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Row(
                  children: [
                    Text(ZiStrings.tr(lang, 'project.modal.pathPreview'), style: TextStyle(fontSize: 11.0, fontWeight: FontWeight.w600, color: p.muted)),
                    const Spacer(),
                    if (nameValid)
                      ZiBadge(
                        label: ZiStrings.tr(lang, targetExists ? 'project.modal.existsWarn' : 'project.modal.readyNew'),
                        color: targetExists ? p.warn : p.success,
                        backgroundColor: (targetExists ? p.warn : p.success).withValues(alpha: 0.13),
                        fontSize: 10.0,
                        padding: const EdgeInsets.symmetric(horizontal: 6.5, vertical: 1.5),
                      ),
                  ],
                ),
                const SizedBox(height: 4),
                Text(
                  targetPath.isNotEmpty ? targetPath : '--',
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                  style: ZiTypography.mono(fontSize: 11.5, color: p.ink, lang: lang),
                ),
              ],
            ),
          ),
          const SizedBox(height: 13),
          Text(ZiStrings.tr(lang, 'project.modal.optionsLabel'), style: TextStyle(fontSize: 11.8, fontWeight: FontWeight.w600, color: p.ink)),
          const SizedBox(height: 7),
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              _ProjectOptionChip(
                label: ZiStrings.tr(lang, 'project.modal.initGit'),
                selected: _initGit,
                palette: p,
                onTap: () => setState(() => _initGit = !_initGit),
              ),
              _ProjectOptionChip(
                label: ZiStrings.tr(lang, 'project.modal.initAgentsMd'),
                selected: _initAgentsMd,
                palette: p,
                onTap: () => setState(() => _initAgentsMd = !_initAgentsMd),
              ),
            ],
          ),
        ],
      );

  Widget _buildDirectoryInputRow({
    required TextEditingController controller,
    required FocusNode focusNode,
    required ZiDesignPalette palette,
    required String lang,
    required WorkbenchNotifier notifier,
    String? leadingIcon,
    String? placeholder,
  }) =>
      Row(
        children: [
          Expanded(
            child: ZiTextFieldBox(
              controller: controller,
              focusNode: focusNode,
              palette: palette,
              leadingIcon: leadingIcon,
              placeholder: placeholder,
              style: ZiTypography.mono(fontSize: 11.8, color: palette.ink, lang: lang),
              focusedBorderColor: palette.brandRing,
              onChanged: (_) {
                setState(() => _errorText = '');
                if (ref.read(workbenchProvider).isWslBackend && identical(controller, _openPathCtrl)) {
                  _scheduleRemoteProbe(controller.text);
                }
              },
              onSubmitted: (_) => _submit(notifier, lang),
            ),
          ),
          const SizedBox(width: 8),
          ZiButton(
            label: ZiStrings.tr(lang, 'project.modal.browse'),
            icon: 'folder',
            palette: palette,
            onTap: () => _pickDirectory(controller),
          ),
        ],
      );

  Widget _buildOpenBody(
    ZiDesignPalette p,
    String lang,
    bool en,
    ({bool exists, bool hasGit, bool hasAgentsMd, int savedSessions, List<String> stacks}) probe,
    List<String> recentProjects,
    WorkbenchNotifier notifier,
  ) =>
      Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(ZiStrings.tr(lang, 'project.modal.folderLabel'), style: TextStyle(fontSize: 11.8, fontWeight: FontWeight.w600, color: p.ink)),
          const SizedBox(height: 5),
          _buildDirectoryInputRow(
            controller: _openPathCtrl,
            focusNode: _openPathFocus,
            palette: p,
            lang: lang,
            notifier: notifier,
            leadingIcon: 'folder',
            placeholder: ZiStrings.tr(lang, 'project.modal.folderPlaceholder'),
          ),
          const SizedBox(height: 12),
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 9),
            decoration: ziMutedCardDeco(p, radius: 9),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(ZiStrings.tr(lang, 'project.modal.probeTitle'), style: TextStyle(fontSize: 11.0, fontWeight: FontWeight.w600, color: p.muted)),
                const SizedBox(height: 6),
                if (!probe.exists)
                  Text(ZiStrings.tr(lang, 'project.modal.probeMissing'), style: TextStyle(fontSize: 11.8, color: p.danger))
                else
                  Wrap(
                    spacing: 6,
                    runSpacing: 6,
                    children: [
                      ZiBadge(
                        label: ziPathLeaf(_openPathCtrl.text.trim()),
                        icon: 'folder',
                        color: p.ink,
                        backgroundColor: p.ink.withValues(alpha: p.isDark ? 0.10 : 0.06),
                      ),
                      if (probe.hasGit)
                        ZiBadge(
                          label: ZiStrings.tr(lang, 'project.modal.probeGit'),
                          color: p.success,
                          backgroundColor: p.success.withValues(alpha: 0.13),
                        ),
                      if (probe.hasAgentsMd)
                        ZiBadge(
                          label: 'AGENTS.md',
                          color: p.brand,
                          backgroundColor: p.brandSoft,
                        ),
                      for (final st in probe.stacks)
                        ZiBadge(
                          label: st,
                          color: p.muted,
                          backgroundColor: p.ink.withValues(alpha: p.isDark ? 0.10 : 0.06),
                        ),
                      if (probe.savedSessions > 0)
                        ZiBadge(
                          label: ZiStrings.tr(lang, 'project.modal.probeSessions', {'n': probe.savedSessions}),
                          color: p.brand,
                          backgroundColor: p.brandSoft,
                        ),
                    ],
                  ),
              ],
            ),
          ),
          if (recentProjects.isNotEmpty) ...[
            const SizedBox(height: 13),
            Text(ZiStrings.tr(lang, 'project.modal.recentTitle'), style: TextStyle(fontSize: 11.8, fontWeight: FontWeight.w600, color: p.ink)),
            const SizedBox(height: 6),
            for (final w in recentProjects.take(5))
              Padding(
                padding: const EdgeInsets.only(bottom: 4),
                child: ZiMenuRow(
                  icon: 'folder',
                  label: ziPathLeaf(w),
                  selected: _openPathCtrl.text.trim().toLowerCase() == w.toLowerCase(),
                  trailing: Flexible(
                    child: Text(
                      w,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: ZiTypography.mono(fontSize: 10.6, color: p.muted, lang: lang),
                    ),
                  ),
                  palette: p,
                  onTap: () {
                    setState(() {
                      _openPathCtrl.text = w;
                      _errorText = '';
                    });
                    if (ref.read(workbenchProvider).isWslBackend) _scheduleRemoteProbe(w);
                  },
                ),
              ),
          ],
        ],
      );
}

class _ProjectOptionChip extends StatelessWidget {
  const _ProjectOptionChip({
    required this.label,
    required this.selected,
    required this.palette,
    required this.onTap,
  });

  final String label;
  final bool selected;
  final ZiDesignPalette palette;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return ZiHoverTap(
      pressScale: 0.97,
      onTap: onTap,
      builder: (_, hovered, _) => AnimatedContainer(
        duration: const Duration(milliseconds: 110),
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
        decoration: BoxDecoration(
          color: selected ? p.brandSoft : (hovered ? p.hover : p.surface),
          borderRadius: BorderRadius.circular(8),
          border: Border.all(color: selected ? p.brandRing : p.line),
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            Container(
              width: 15,
              height: 15,
              decoration: BoxDecoration(
                color: selected ? p.brand : const Color(0x00000000),
                borderRadius: BorderRadius.circular(4),
                border: Border.all(color: selected ? p.brand : p.line),
              ),
              child: selected ? Center(child: ZiIcon('check', size: 10, color: p.brandOn, strokeWidth: 2.3)) : null,
            ),
            const SizedBox(width: 7),
            Text(label, style: TextStyle(fontSize: 11.8, fontWeight: FontWeight.w500, color: selected ? p.ink : p.muted)),
          ],
        ),
      ),
    );
  }
}
