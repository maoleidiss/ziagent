import 'dart:async';

import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../protocol/ipc_client.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'zi_controls.dart';

/// 跨后端统一目录选择入口：
/// - Windows 本机后端：调用系统原生目录选择框；
/// - WSL2 后端：弹出基于 `list_directory` RPC 的远程 Linux 目录浏览弹窗（亦支持手输路径与 Windows Explorer UNC 跳转）。
Future<String?> ziPickBackendDirectory(
  BuildContext context,
  WidgetRef ref, {
  String? initialDirectory,
  required ZiDesignPalette palette,
  required ZiThemePrefs prefs,
}) async {
  final wb = ref.read(workbenchProvider);
  if (!wb.isWslBackend) {
    final picked = await getDirectoryPath(initialDirectory: initialDirectory);
    return (picked != null && picked.trim().isNotEmpty) ? picked.trim() : null;
  }
  final initPosix = (initialDirectory != null && ZiBackendPath.isPosixAbs(initialDirectory.trim()))
      ? initialDirectory.trim()
      : (ZiBackendPath.isPosixAbs(wb.workspace) ? wb.workspace : wb.activeBackendProfile.remoteHome);

  return showGeneralDialog<String>(
    context: context,
    barrierDismissible: true,
    barrierLabel: 'Remote Directory Picker',
    barrierColor: const Color(0x66000000),
    transitionDuration: const Duration(milliseconds: 140),
    pageBuilder: (dialogCtx, _, _) => Center(
      child: _RemoteDirPickerModal(
        initialPath: initPosix,
        wslDistro: wb.activeWslDistro,
        palette: palette,
        prefs: prefs,
      ),
    ),
  );
}

class _RemoteDirPickerModal extends ConsumerStatefulWidget {
  const _RemoteDirPickerModal({
    required this.initialPath,
    required this.wslDistro,
    required this.palette,
    required this.prefs,
  });

  final String? initialPath;
  final String? wslDistro;
  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;

  @override
  ConsumerState<_RemoteDirPickerModal> createState() => _RemoteDirPickerModalState();
}

class _RemoteDirPickerModalState extends ConsumerState<_RemoteDirPickerModal> {
  final TextEditingController _pathCtrl = TextEditingController();
  final FocusNode _pathFocus = FocusNode();
  String _currentPath = '';
  String? _parentPath;
  List<ZiRemoteDirEntry> _entries = const [];
  bool _loading = true;
  String? _error;

  @override
  void initState() {
    super.initState();
    _pathCtrl.text = widget.initialPath ?? '';
    unawaited(_loadDir(widget.initialPath));
  }

  @override
  void dispose() {
    _pathCtrl.dispose();
    _pathFocus.dispose();
    super.dispose();
  }

  Future<void> _loadDir([String? target]) async {
    setState(() {
      _loading = true;
      _error = null;
    });
    try {
      final res = await ref.read(workbenchProvider.notifier).listRemoteDirectory(target);
      if (!mounted) return;
      if (res == null) {
        setState(() {
          _loading = false;
          _error = '尚未连接 WSL 后端';
        });
        return;
      }
      setState(() {
        _currentPath = res.path;
        _parentPath = res.parent;
        _entries = res.entries.where((e) => e.isDir).toList();
        _pathCtrl.text = res.path;
        _loading = false;
      });
    } catch (e) {
      if (!mounted) return;
      setState(() {
        _loading = false;
        _error = '$e';
      });
    }
  }

  Future<void> _pickViaWindowsExplorer() async {
    final unc = widget.wslDistro != null && _currentPath.isNotEmpty
        ? ZiBackendPath.toWindowsUnc(_currentPath, wslDistro: widget.wslDistro)
        : null;
    final picked = await getDirectoryPath(initialDirectory: unc);
    if (picked == null || picked.trim().isEmpty || !mounted) return;
    final mapped = ZiBackendPath.toBackendPath(
      picked.trim(),
      targetIsWsl: true,
      wslDistro: widget.wslDistro,
    );
    Navigator.of(context).pop(mapped);
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final en = widget.prefs.language == 'en';
    final distroLabel = widget.wslDistro ?? 'WSL';

    return ZiModalShell(
      palette: p,
      prefs: widget.prefs,
      maxWidth: 520,
      maxHeight: 540,
      padding: const EdgeInsets.all(18),
      onClose: () => Navigator.of(context).pop(),
      child: CallbackShortcuts(
        bindings: {
          const SingleActivator(LogicalKeyboardKey.escape): () => Navigator.of(context).pop(),
        },
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            ziModalHeaderRow(
              p,
              en ? 'Browse WSL Directory ($distroLabel)' : '选择 WSL 目录 ($distroLabel)',
              () => Navigator.of(context).pop(),
              subtitle: en
                  ? 'Navigate Linux folders inside WSL2 or paste a POSIX path'
                  : '直接浏览 WSL2 Linux 文件系统，或输入任意 POSIX 路径',
              leading: Container(
                width: 32,
                height: 32,
                decoration: BoxDecoration(
                  color: p.brandSoft,
                  borderRadius: BorderRadius.circular(9),
                  border: Border.all(color: p.brandRing),
                ),
                child: Center(child: ZiIcon('folder', size: 16, color: p.brand)),
              ),
            ),
            const SizedBox(height: 12),
            Row(
              children: [
                ZiIconButton(
                  icon: 'arrow-up',
                  palette: p,
                  size: 30,
                  iconSize: 14,
                  enabled: !_loading && _parentPath != null && _parentPath!.isNotEmpty,
                  tooltip: en ? 'Parent folder' : '上一级目录',
                  onTap: _parentPath != null ? () => unawaited(_loadDir(_parentPath)) : null,
                ),
                const SizedBox(width: 6),
                Expanded(
                  child: ZiTextFieldBox(
                    controller: _pathCtrl,
                    focusNode: _pathFocus,
                    palette: p,
                    radius: 8,
                    padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 7),
                    backgroundColor: p.shell.withValues(alpha: 0.72),
                    style: ZiTypography.mono(fontSize: 11.8, color: p.ink),
                    placeholder: '/home/user/project',
                    onSubmitted: (v) => unawaited(_loadDir(v.trim())),
                  ),
                ),
                const SizedBox(width: 6),
                ZiButton(
                  label: en ? 'Go' : '跳转',
                  palette: p,
                  enabled: !_loading,
                  onTap: () => unawaited(_loadDir(_pathCtrl.text.trim())),
                ),
              ],
            ),
            const SizedBox(height: 10),
            Expanded(
              child: Container(
                decoration: BoxDecoration(
                  color: p.shell.withValues(alpha: 0.55),
                  borderRadius: BorderRadius.circular(10),
                  border: Border.all(color: p.line),
                ),
                child: _loading
                    ? Center(child: ZiSpinIcon(size: 18, color: p.muted))
                    : _error != null
                        ? Center(
                            child: Padding(
                              padding: const EdgeInsets.all(16),
                              child: Text(_error!, textAlign: TextAlign.center, style: TextStyle(fontSize: 12, color: p.danger)),
                            ),
                          )
                        : _entries.isEmpty
                            ? Center(
                                child: Text(
                                  en ? 'No subdirectories' : '当前目录下无子文件夹',
                                  style: TextStyle(fontSize: 12, color: p.muted),
                                ),
                              )
                            : ListView.builder(
                                padding: const EdgeInsets.symmetric(vertical: 4, horizontal: 6),
                                itemCount: _entries.length,
                                itemBuilder: (_, i) {
                                  final ent = _entries[i];
                                  return ZiMenuRow(
                                    icon: 'folder',
                                    label: ent.name,
                                    palette: p,
                                    onTap: () => unawaited(_loadDir(ent.path)),
                                  );
                                },
                              ),
              ),
            ),
            const SizedBox(height: 12),
            Row(
              children: [
                ZiButton(
                  label: en ? 'Windows Explorer…' : '本机资源管理器…',
                  palette: p,
                  onTap: _pickViaWindowsExplorer,
                ),
                const Spacer(),
                ZiButton(
                  label: en ? 'Cancel' : '取消',
                  palette: p,
                  onTap: () => Navigator.of(context).pop(),
                ),
                const SizedBox(width: 8),
                ZiButton(
                  label: en ? 'Select This Folder' : '选择当前目录',
                  icon: 'check',
                  variant: ZiButtonVariant.primary,
                  palette: p,
                  enabled: _pathCtrl.text.trim().isNotEmpty,
                  onTap: () => Navigator.of(context).pop(_pathCtrl.text.trim()),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }
}
