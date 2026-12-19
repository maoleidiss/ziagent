import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math' as math;

import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:url_launcher/url_launcher.dart';
import 'package:webview_windows/webview_windows.dart';

import '../l10n/strings.g.dart';
import '../platform/window_bridge.dart';
import '../services/desktop_logger.dart';
import '../protocol/ipc_client.dart';
import '../protocol/models.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'preview_diff_view.dart';
import 'preview_docx_write.dart';
import 'preview_find_bar.dart';
import 'preview_hex_view.dart';
import 'preview_markdown_toc.dart';
import 'preview_pdf_view.dart';
import 'preview_table_view.dart';
import 'rich_markdown.dart';
import 'selectable_area.dart';
import 'zi_controls.dart';

export 'preview_terminal_view.dart' show ZiInteractiveTerminalView;

Widget _previewToolbar(ZiDesignPalette p, List<Widget> children, {double hPad = 10}) => Container(
      padding: EdgeInsets.symmetric(horizontal: hPad, vertical: 6),
      decoration: ziBottomLineDeco(p),
      child: Row(children: children),
    );

Widget _previewCenteredPanel(ZiDesignPalette p, String text, {TextStyle? style, String? btnLabel, VoidCallback? onTap}) => Center(
      child: SingleChildScrollView(
        padding: const EdgeInsets.all(20),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Text(text, textAlign: TextAlign.center, style: style ?? TextStyle(fontSize: 12.6, height: 1.6, color: p.muted)),
            if (btnLabel != null && onTap != null) ...[
              const SizedBox(height: 12),
              ZiButton(label: btnLabel, variant: ZiButtonVariant.primary, palette: p, onTap: onTap),
            ],
          ],
        ),
      ),
    );

Widget _barBtn(String label, ZiDesignPalette p, VoidCallback onTap, {ZiButtonVariant variant = ZiButtonVariant.secondary, bool enabled = true}) =>
    ZiButton(label: label, variant: variant, enabled: enabled, fontSize: 11, padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 3), palette: p, onTap: onTap);

Widget _scrollMonoText(String text, Color color, {EdgeInsetsGeometry padding = const EdgeInsets.all(14), double fontSize = 12.0, double height = 1.54, bool mono = true}) =>
    SingleChildScrollView(
      padding: padding,
      child: ZiSelectableArea(child: Text(text, style: mono ? ZiTypography.mono(fontSize: fontSize, height: height, color: color) : TextStyle(fontSize: fontSize, height: height, color: color))),
    );

Future<void> ziPickAndOpenLocalFile(WidgetRef ref, String? sessionId, {XTypeGroup? group}) async {
  final file = await openFile(acceptedTypeGroups: group != null ? [group] : const []);
  if (file != null) {
    final wb = ref.read(workbenchProvider);
    final path = wb.isWslBackend
        ? ZiBackendPath.toBackendPath(file.path, targetIsWsl: true, wslDistro: wb.activeWslDistro)
        : file.path;
    await ref.read(workbenchProvider.notifier).openLocalFilePreview(path, sessionId: sessionId);
  }
}

Future<void> ziRevealPreviewInFolder(WidgetRef ref, String path) async {
  final distro = ref.read(workbenchProvider).activeWslDistro;
  final target = ZiBackendPath.toWindowsUnc(path, wslDistro: distro) ?? path;
  if (!await ZiWindowBridge.revealInFolder(target)) {
    ref.read(workbenchProvider.notifier).showToast('无法定位本地路径：${ziPathLeaf(path)}');
  }
}

String? _previewParentDir(String? raw) {
  final clean = (raw ?? '').trim();
  if (clean.isEmpty) return null;
  if (clean.startsWith('/')) {
    final idx = clean.lastIndexOf('/');
    if (idx <= 0) return '/';
    return clean.substring(0, idx);
  }
  return File(clean).parent.path;
}

Widget _toolIconBtn(String icon, ZiDesignPalette p, String tooltip, VoidCallback? onTap, {bool active = false, bool enabled = true, bool alignEnd = false}) =>
    ZiIconButton(icon: icon, palette: p, size: 26, iconSize: 13.8, radius: 7, active: active, enabled: enabled, tooltip: tooltip, tooltipBelow: true, tooltipAlignEnd: alignEnd, onTap: onTap);

// ── 2. 可编辑代码 / 文本预览（默认富渲染 + 行级 Diff + 显式切换编辑） ───────────

class ZiCodeEditorPreview extends ConsumerStatefulWidget {
  const ZiCodeEditorPreview({super.key, required this.preview, required this.palette, this.sessionId});

  final PreviewState preview;
  final ZiDesignPalette palette;
  final String? sessionId;

  @override
  ConsumerState<ZiCodeEditorPreview> createState() => _ZiCodeEditorPreviewState();
}

class _ZiCodeEditorPreviewState extends ConsumerState<ZiCodeEditorPreview> {
  late TextEditingController _ctrl;
  final FocusNode _focus = FocusNode();
  final TextEditingController _findCtrl = TextEditingController();
  final FocusNode _findFocus = FocusNode();
  final ScrollController _codeVScroll = ScrollController();
  bool _dirty = false;
  bool _findOpen = false;
  bool _findCase = false;
  int _findMatchIdx = 0;
  List<int> _findMatchLines = const [];
  String _loadedKey = '';
  double _initialMdScroll = 0.0;
  Timer? _placeSaveTimer;
  Timer? _watchTimer;
  Timer? _autosaveTimer;
  int? _lastSeenModMs;
  bool _saving = false;

  @override
  void initState() {
    super.initState();
    _ctrl = TextEditingController(text: widget.preview.textContent);
    _loadedKey = '${widget.preview.filePath ?? ''}|${widget.preview.textContent.hashCode}';
    _ctrl.addListener(_onEdited);
    // 状态文本为空但有文件路径（隐藏降本释放后重挂载）：从磁盘回载续显。
    final fp = widget.preview.filePath;
    if (_ctrl.text.isEmpty && fp != null && fp.isNotEmpty) {
      unawaited(() async {
        try {
          final t = await File(fp).readAsString();
          if (mounted && _ctrl.text.isEmpty) {
            _ctrl.text = t;
            _loadedKey = '$fp|${t.hashCode}';
            ref.read(workbenchProvider.notifier).updatePreview((p) => p.copyWith(textContent: t), sessionId: widget.sessionId, tabId: widget.preview.activeTabId);
          }
        } catch (_) {}
      }());
    }
    _restoreReadingPlace();
    _startExternalWatch();
  }

  PreviewState _currentPreviewState() {
    final sid = widget.sessionId;
    if (sid == null) return widget.preview;
    final ps = ref.read(workbenchProvider).previews[sid];
    if (ps == null) return widget.preview;
    for (final t in ps.tabs) {
      if (t.id == widget.preview.activeTabId) return ps.forTab(t);
    }
    return widget.preview;
  }

  /// 本地文件外部变更监听：AI 在左侧会话改稿/外部程序改文件时，右侧自动跟随。
  /// 未编辑时静默重载（保留阅读位置由上层 place 负责）；正在编辑时只标记时间戳，
  /// 交给 didUpdateWidget 的冲突横幅让用户决定重载或覆盖，绝不覆盖手敲内容。
  void _startExternalWatch() {
    final path = widget.preview.filePath;
    if (path == null || path.isEmpty) return;
    _lastSeenModMs = widget.preview.fileModifiedMs;
    _watchTimer = Timer.periodic(const Duration(seconds: 2), (_) => _pollExternal());
  }

  void _pollExternal() {
    if (!mounted || _saving) return;
    final path = widget.preview.filePath;
    if (path == null || path.isEmpty) return;
    try {
      final f = File(path);
      if (!f.existsSync()) return;
      final mod = f.statSync().modified.millisecondsSinceEpoch;
      if (_lastSeenModMs == null) {
        _lastSeenModMs = mod;
        return;
      }
      if (mod == _lastSeenModMs) return;
      _lastSeenModMs = mod;
      if (_currentPreviewState().fileModifiedMs == mod) return;
      if (!_dirty) {
        unawaited(ref.read(workbenchProvider.notifier).reloadPreviewFile(path, sessionId: widget.sessionId, tabId: widget.preview.activeTabId, silent: true));
      } else {
        ref.read(workbenchProvider.notifier).updatePreview((x) => x.copyWith(fileModifiedMs: mod), sessionId: widget.sessionId, tabId: widget.preview.activeTabId);
      }
    } catch (_) {}
  }

  void _scheduleAutosave() {
    _autosaveTimer?.cancel();
    if (!_dirty || _saving) return;
    if ((widget.preview.filePath ?? '').isEmpty) return;
    if (!ziPreviewAutoSaveEffective(_currentPreviewState())) return;
    if (_ctrl.text.length > 2000000) return;
    _autosaveTimer = Timer(const Duration(milliseconds: 1200), () {
      if (mounted && _dirty && !_currentPreviewState().externalChangeConflict) unawaited(_save());
    });
  }

  void _formatJson() {
    try {
      final decoded = const JsonDecoder().convert(_ctrl.text);
      final formatted = const JsonEncoder.withIndent('  ').convert(decoded);
      final selStart = _ctrl.selection.start;
      _ctrl.text = formatted.endsWith('\n') ? formatted : '$formatted\n';
      if (selStart >= 0) _ctrl.selection = TextSelection.collapsed(offset: selStart.clamp(0, _ctrl.text.length));
      ref.read(workbenchProvider.notifier).showToast('JSON 已格式化');
    } catch (e) {
      ref.read(workbenchProvider.notifier).showToast('JSON 格式错误，未修改：$e');
    }
  }

  @override
  void didUpdateWidget(covariant ZiCodeEditorPreview oldWidget) {
    super.didUpdateWidget(oldWidget);
    final fileSwitched = widget.preview.filePath != oldWidget.preview.filePath;
    final nextKey = '${widget.preview.filePath ?? ''}|${widget.preview.textContent.hashCode}';
    if (fileSwitched) {
      _restoreReadingPlace();
    }
    if (!fileSwitched && widget.preview.textContent == _ctrl.text) {
      _loadedKey = nextKey;
      _dirty = false;
    } else if (fileSwitched || (nextKey != _loadedKey && !_dirty)) {
      _loadedKey = nextKey;
      _dirty = false;
      _ctrl.text = widget.preview.textContent;
      if (_findOpen) _recomputeFindMatches();
    } else if (_dirty && !fileSwitched && widget.preview.filePath != null && widget.preview.fileModifiedMs != oldWidget.preview.fileModifiedMs && !widget.preview.externalChangeConflict) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) ref.read(workbenchProvider.notifier).updatePreview((p) => p.copyWith(externalChangeConflict: true), sessionId: widget.sessionId, tabId: widget.preview.activeTabId);
      });
    }
  }

  void _restoreReadingPlace() {
    final path = widget.preview.filePath;
    final saved = ref.read(workbenchProvider.notifier).getPreviewPlace(path);
    _initialMdScroll = saved?.scroll ?? 0.0;
    if (_initialMdScroll > 0 && _codeVScroll.hasClients) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && _codeVScroll.hasClients) {
          _codeVScroll.jumpTo(_initialMdScroll.clamp(0.0, _codeVScroll.position.maxScrollExtent));
        }
      });
    }
  }

  void _schedulePlaceSave({double? scroll, PreviewViewMode? mode}) {
    final path = (widget.preview.filePath ?? '').trim();
    if (path.isEmpty) return;
    _placeSaveTimer?.cancel();
    _placeSaveTimer = Timer(const Duration(milliseconds: 350), () {
      if (!mounted) return;
      ref.read(workbenchProvider.notifier).savePreviewPlace(
            path,
            scroll: scroll ?? (_codeVScroll.hasClients ? _codeVScroll.offset : null),
            viewMode: mode?.name,
          );
    });
  }

  @override
  void dispose() {
    _placeSaveTimer?.cancel();
    _watchTimer?.cancel();
    _autosaveTimer?.cancel();
    _ctrl.removeListener(_onEdited);
    _ctrl.dispose();
    _focus.dispose();
    _findCtrl.dispose();
    _findFocus.dispose();
    _codeVScroll.dispose();
    super.dispose();
  }

  void _onEdited() {
    final nowDirty = _ctrl.text != widget.preview.textContent;
    if (nowDirty != _dirty) setState(() => _dirty = nowDirty);
    if (_findOpen) _recomputeFindMatches();
    _scheduleAutosave();
  }

  void _openFind() {
    setState(() => _findOpen = true);
    _recomputeFindMatches();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _findFocus.requestFocus();
    });
  }

  void _recomputeFindMatches() {
    final q = _findCtrl.text;
    if (q.isEmpty) {
      setState(() {
        _findMatchLines = const [];
        _findMatchIdx = 0;
      });
      return;
    }
    final needle = _findCase ? q : q.toLowerCase();
    final lines = _ctrl.text.replaceAll('\r\n', '\n').split('\n');
    final hits = <int>[];
    for (var i = 0; i < lines.length; i++) {
      final hay = _findCase ? lines[i] : lines[i].toLowerCase();
      if (hay.contains(needle)) hits.add(i);
    }
    setState(() {
      _findMatchLines = hits;
      _findMatchIdx = hits.isEmpty ? 0 : _findMatchIdx.clamp(0, hits.length - 1);
    });
  }

  void _stepFind(int delta) {
    if (_findMatchLines.isEmpty) return;
    setState(() {
      _findMatchIdx = (_findMatchIdx + delta) % _findMatchLines.length;
    });
    if (ziIsMarkdownPreview(widget.preview) && _codeVScroll.hasClients) {
      final totalLines = math.max(1, '\n'.allMatches(_ctrl.text).length + 1);
      final frac = (_findMatchLines[_findMatchIdx] / totalLines).clamp(0.0, 1.0);
      _codeVScroll.animateTo(
        (_codeVScroll.position.maxScrollExtent * frac).clamp(0.0, _codeVScroll.position.maxScrollExtent),
        duration: const Duration(milliseconds: 160),
        curve: Curves.easeOutCubic,
      );
    }
  }

  Future<void> _save({bool force = false}) async {
    final path = widget.preview.filePath, notifier = ref.read(workbenchProvider.notifier), tabId = widget.preview.activeTabId;
    if (path == null || path.isEmpty) {
      notifier.updatePreview((p) => p.copyWith(textContent: _ctrl.text), sessionId: widget.sessionId, tabId: tabId);
      setState(() => _dirty = false);
      notifier.showToast('已更新预览缓冲区');
      return;
    }
    _saving = true;
    try {
      if (await notifier.savePreviewCodeFile(path, _ctrl.text, force: force, sessionId: widget.sessionId, tabId: tabId) && mounted) {
        setState(() { _dirty = false; _loadedKey = '$path|${_ctrl.text.hashCode}'; });
      }
    } finally {
      _saving = false;
    }
  }

  Future<void> _reload() async {
    final path = widget.preview.filePath;
    if (path == null || path.isEmpty) return;
    final next = await ref.read(workbenchProvider.notifier).reloadPreviewFile(path, sessionId: widget.sessionId, tabId: widget.preview.activeTabId);
    if (next != null && mounted) setState(() { _dirty = false; _loadedKey = '$path|${next.hashCode}'; _ctrl.text = next; });
  }

  Future<void> _pickFile() => ziPickAndOpenLocalFile(ref, widget.sessionId);

  @override
  Widget build(BuildContext context) {
    final p = widget.palette, pr = widget.preview, prefs = ref.watch(themePrefsProvider), lang = prefs.language;
    final notifier = ref.read(workbenchProvider.notifier);
    final path = pr.filePath ?? '', ext = ziPreviewFileExt(pr), isHtml = ext == 'html' || ext == 'htm';
    final hasDiff = pr.diffView != null;
    final mode = (pr.diffMode && hasDiff)
        ? PreviewViewMode.diff
        : (pr.viewMode == PreviewViewMode.hex
            ? PreviewViewMode.hex
            : (pr.viewMode == PreviewViewMode.split
                ? PreviewViewMode.split
                : (pr.editMode || pr.viewMode == PreviewViewMode.source ? PreviewViewMode.source : PreviewViewMode.preview)));
    final isDiff = mode == PreviewViewMode.diff;
    final isHex = mode == PreviewViewMode.hex;
    final isSplit = mode == PreviewViewMode.split;
    final isEdit = mode == PreviewViewMode.source;
    final isPreview = mode == PreviewViewMode.preview;
    final hasAnySource = path.isNotEmpty || _ctrl.text.isNotEmpty || hasDiff;

    return Focus(
      onKeyEvent: (_, ev) {
        if (ev is KeyDownEvent && HardwareKeyboard.instance.isControlPressed) {
          if (ev.logicalKey == LogicalKeyboardKey.keyF && hasAnySource && !isHex) {
            _openFind();
            return KeyEventResult.handled;
          }
          if ((isEdit || isSplit) && ev.logicalKey == LogicalKeyboardKey.keyS) {
            unawaited(_save());
            return KeyEventResult.handled;
          }
        }
        return KeyEventResult.ignored;
      },
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          _previewToolbar(p, [
            Expanded(child: Text(path.isNotEmpty ? path : (pr.title.isNotEmpty ? pr.title : (lang == 'en' ? 'File Preview' : '文件预览')), maxLines: 1, overflow: TextOverflow.ellipsis, style: ZiTypography.mono(fontSize: 11.2, color: p.muted))),
            if (_dirty) ...[
              const SizedBox(width: 6),
              ZiBadge(label: lang == 'en' ? 'Modified' : '未保存', color: p.brand, backgroundColor: p.brandSoft, fontSize: 10.5, padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1.5)),
            ],
            const SizedBox(width: 6),
            if (hasDiff) ...[
              _toolIconBtn('file-diff', p, ZiStrings.tr(lang, 'preview.action.diff'), () {
                notifier.updatePreview((x) => x.copyWith(diffMode: true, editMode: false, viewMode: PreviewViewMode.diff), sessionId: widget.sessionId, tabId: pr.activeTabId);
              }, active: isDiff),
              const SizedBox(width: 2),
            ],
            _toolIconBtn('eye', p, ZiStrings.tr(lang, 'preview.action.preview'), () {
              notifier.updatePreview((x) => x.copyWith(diffMode: false, editMode: false, viewMode: PreviewViewMode.preview), sessionId: widget.sessionId, tabId: pr.activeTabId);
              _schedulePlaceSave(mode: PreviewViewMode.preview);
            }, active: isPreview, enabled: hasAnySource),
            const SizedBox(width: 2),
            _toolIconBtn('split-pane', p, lang == 'en' ? 'Split Preview & Edit' : '分栏预览与编辑', () {
              notifier.updatePreview((x) => x.copyWith(diffMode: false, editMode: false, viewMode: PreviewViewMode.split), sessionId: widget.sessionId, tabId: pr.activeTabId);
              _schedulePlaceSave(mode: PreviewViewMode.split);
            }, active: isSplit, enabled: hasAnySource),
            const SizedBox(width: 2),
            _toolIconBtn('edit', p, ZiStrings.tr(lang, 'preview.action.edit'), () {
              notifier.updatePreview((x) => x.copyWith(diffMode: false, editMode: true, viewMode: PreviewViewMode.source), sessionId: widget.sessionId, tabId: pr.activeTabId);
              _schedulePlaceSave(mode: PreviewViewMode.source);
            }, active: isEdit, enabled: hasAnySource),
            if (path.isNotEmpty) ...[
              const SizedBox(width: 2),
              _toolIconBtn('binary', p, lang == 'en' ? 'Hex View' : '十六进制视图', () {
                notifier.updatePreview((x) => x.copyWith(diffMode: false, editMode: false, viewMode: isHex ? PreviewViewMode.preview : PreviewViewMode.hex), sessionId: widget.sessionId, tabId: pr.activeTabId);
                _schedulePlaceSave(mode: isHex ? PreviewViewMode.preview : PreviewViewMode.hex);
              }, active: isHex),
            ],
            const SizedBox(width: 2),
            _toolIconBtn('search', p, lang == 'en' ? 'Find (Ctrl+F)' : '查找 (Ctrl+F)', hasAnySource && !isHex ? () => (_findOpen ? setState(() => _findOpen = false) : _openFind()) : null, active: _findOpen, enabled: hasAnySource && !isHex),
            Container(width: 1, height: 14, margin: const EdgeInsets.symmetric(horizontal: 5), color: p.line),
            if (isHtml) ...[
              _toolIconBtn('play', p, ZiStrings.tr(lang, 'preview.action.runHtml'), () async {
                if (_dirty && path.isNotEmpty) await _save();
                await notifier.openPreviewDirective(PreviewDirectiveView(seq: 0, kind: 'html', title: pr.title, path: path.isNotEmpty ? path : null, content: path.isEmpty ? _ctrl.text : null), sessionId: widget.sessionId);
              }),
              const SizedBox(width: 2),
            ],
            _toolIconBtn('folder-locate', p, ZiStrings.tr(lang, 'preview.action.revealFolder'), path.isNotEmpty ? () => unawaited(ziRevealPreviewInFolder(ref, path)) : null, enabled: path.isNotEmpty),
            const SizedBox(width: 2),
            _toolIconBtn('refresh', p, ZiStrings.tr(lang, 'preview.action.reload'), path.isNotEmpty ? _reload : null, enabled: path.isNotEmpty),
            const SizedBox(width: 2),
            _toolIconBtn('copy', p, ZiStrings.tr(lang, 'preview.action.copy'), _ctrl.text.isNotEmpty ? () { Clipboard.setData(ClipboardData(text: _ctrl.text)); notifier.showToast(lang == 'en' ? 'Copied content' : '已复制全部内容'); } : null, enabled: _ctrl.text.isNotEmpty),
            const SizedBox(width: 2),
            _toolIconBtn('save', p, ZiStrings.tr(lang, 'preview.action.save'), (isEdit || isSplit || _dirty) ? () => unawaited(_save()) : null, active: _dirty, enabled: isEdit || isSplit || _dirty, alignEnd: true),
            if (path.isNotEmpty) ...[
              const SizedBox(width: 2),
              _toolIconBtn('clock', p, lang == 'en' ? 'Auto-save (prose files on by default)' : '自动保存（散文类文件默认开，代码/JSON 默认关）', () {
                final eff = ziPreviewAutoSaveEffective(pr);
                notifier.updatePreview((x) => x.copyWith(autoSave: !eff), sessionId: widget.sessionId, tabId: pr.activeTabId);
              }, active: ziPreviewAutoSaveEffective(pr), enabled: path.isNotEmpty),
            ],
            if (ziIsProsePreview(pr)) ...[
              const SizedBox(width: 4),
              _barBtn(lang == 'en' ? (pr.writingMode ? 'Writing ✓' : 'Writing') : (pr.writingMode ? '写作中 ✓' : '写作模式'), p, () {
                notifier.updatePreview((x) => x.copyWith(writingMode: !pr.writingMode), sessionId: widget.sessionId, tabId: pr.activeTabId);
              }, variant: pr.writingMode ? ZiButtonVariant.primary : ZiButtonVariant.secondary),
            ],
            if (ext == 'json') ...[
              const SizedBox(width: 4),
              _barBtn(lang == 'en' ? 'Format JSON' : '格式化', p, _formatJson),
            ],
          ]),
          if (_findOpen && !isHex)
            ZiPreviewFindBar(
              palette: p,
              language: lang,
              controller: _findCtrl,
              focusNode: _findFocus,
              matchIndex: _findMatchIdx,
              matchCount: _findMatchLines.length,
              caseSensitive: _findCase,
              onToggleCase: () {
                setState(() => _findCase = !_findCase);
                _recomputeFindMatches();
              },
              onChanged: (_) => _recomputeFindMatches(),
              onPrev: () => _stepFind(-1),
              onNext: () => _stepFind(1),
              onClose: () => setState(() => _findOpen = false),
            ),
          if (pr.externalChangeConflict && path.isNotEmpty)
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
              decoration: BoxDecoration(color: p.warn.withValues(alpha: p.isDark ? 0.16 : 0.12), border: Border(bottom: BorderSide(color: p.warn.withValues(alpha: 0.45)))),
              child: Row(
                children: [
                  ZiIcon('alert', size: 13, color: p.warn),
                  const SizedBox(width: 6),
                  Expanded(child: Text('文件已在外部变更，请确认重载或覆盖保存', maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.2, fontWeight: FontWeight.w600, color: p.ink))),
                  _barBtn('重载磁盘', p, _reload),
                  const SizedBox(width: 5),
                  _barBtn('覆盖保存', p, () => unawaited(_save(force: true)), variant: ZiButtonVariant.primary),
                ],
              ),
            ),
          Expanded(
            child: !hasAnySource
                ? _previewCenteredPanel(p, '支持 Markdown / 文档 / 代码高保真预览、分栏编辑、Hex 十六进制与源码编辑', btnLabel: '选择本地文件', onTap: _pickFile)
                : isHex
                    ? ZiHexPreviewView(filePath: path, palette: p)
                    : isDiff
                        ? ZiPreviewDiffBody(diff: pr.diffView!, palette: p, lang: lang, onOpenRendered: path.isNotEmpty ? () => notifier.updatePreview((x) => x.copyWith(diffMode: false, editMode: false, viewMode: PreviewViewMode.preview), sessionId: widget.sessionId, tabId: pr.activeTabId) : null)
                        : isSplit
                            ? ZiSplitResizableView(
                                ratio: pr.splitRatio,
                                palette: p,
                                onRatioChanged: (r) => notifier.updatePreview((x) => x.copyWith(splitRatio: r), sessionId: widget.sessionId, tabId: pr.activeTabId),
                                first: _buildRenderedPreviewBody(p, pr, prefs, notifier),
                                second: _buildCodeSourceEditor(p),
                              )
                            : (isEdit
                                ? _buildCodeSourceEditor(p)
                                : _buildRenderedPreviewBody(p, pr, prefs, notifier)),
          ),
          if (!isHex && !isDiff) _buildWritingStatusBar(p, pr, lang),
        ],
      ),
    );
  }

  Widget _buildWritingStatusBar(ZiDesignPalette p, PreviewState pr, String lang) {
    final en = lang == 'en';
    final auto = ziPreviewAutoSaveEffective(pr);
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
      decoration: BoxDecoration(border: Border(top: BorderSide(color: p.line))),
      child: ValueListenableBuilder<TextEditingValue>(
        valueListenable: _ctrl,
        builder: (_, v, _) {
          final off = v.selection.baseOffset < 0 ? 0 : v.selection.baseOffset;
          final (line, col) = ziCursorLineCol(v.text, off);
          final words = ziPreviewWordCount(v.text);
          final chars = v.text.runes.length;
          final lines = '\n'.allMatches(v.text).length + 1;
          return Row(children: [
            Text(en ? 'Line $line, Col $col' : '第 $line 行，第 $col 列', style: ZiTypography.mono(fontSize: 10.5, color: p.muted)),
            const SizedBox(width: 12),
            Text(en ? '$words words · $chars chars · $lines lines' : '$words 字 · $chars 字符 · $lines 行', style: ZiTypography.mono(fontSize: 10.5, color: p.muted)),
            const Spacer(),
            if (auto) Text(en ? 'Auto-save on' : '自动保存开', style: TextStyle(fontSize: 10.5, fontWeight: FontWeight.w600, color: p.brand)),
            if (auto) const SizedBox(width: 10),
            Text(_dirty ? (en ? 'Unsaved' : '未保存') : (en ? 'Saved' : '已保存'), style: TextStyle(fontSize: 10.5, fontWeight: FontWeight.w600, color: _dirty ? p.warn : p.muted)),
          ]);
        },
      ),
    );
  }

  Widget _buildCodeSourceEditor(ZiDesignPalette p) {
    // 写作模式（小说/文字稿）：无行号、正文行宽、宽行距，沉浸手敲；分栏时右侧同样生效。
    if (widget.preview.writingMode && ziIsProsePreview(widget.preview)) {
      return SingleChildScrollView(
        padding: const EdgeInsets.symmetric(vertical: 18),
        child: Center(
          child: ConstrainedBox(
            constraints: const BoxConstraints(maxWidth: 760),
            child: Padding(
              padding: const EdgeInsets.fromLTRB(28, 6, 28, 48),
              child: ZiInteractiveEditableText(controller: _ctrl, focusNode: _focus, maxLines: null, keyboardType: TextInputType.multiline, style: TextStyle(fontSize: 15.5, height: 1.95, color: p.ink), cursorColor: p.brand, backgroundCursorColor: p.brandSoft),
            ),
          ),
        ),
      );
    }
    final lineCount = math.max(1, '\n'.allMatches(_ctrl.text).length + 1);
    return SingleChildScrollView(
      padding: const EdgeInsets.symmetric(vertical: 10),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Container(
            width: 42,
            padding: const EdgeInsets.only(right: 10),
            decoration: BoxDecoration(border: Border(right: BorderSide(color: p.line))),
            child: Text(
              List.generate(lineCount, (i) => '${i + 1}').join('\n'),
              textAlign: TextAlign.right,
              style: ZiTypography.mono(fontSize: 11.4, height: 1.58, color: p.muted.withValues(alpha: 0.55)),
            ),
          ),
          Expanded(
            child: Padding(
              padding: const EdgeInsets.symmetric(horizontal: 12),
              child: ZiInteractiveEditableText(controller: _ctrl, focusNode: _focus, maxLines: null, keyboardType: TextInputType.multiline, style: ZiTypography.mono(fontSize: 12.2, height: 1.58, color: p.ink), cursorColor: p.brand, backgroundCursorColor: p.brandSoft),
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildRenderedPreviewBody(ZiDesignPalette p, PreviewState pr, ZiThemePrefs prefs, WorkbenchNotifier notifier) {
    final text = _ctrl.text;
    final ext = ziPreviewFileExt(pr);
    if (ext == 'mmd' || ext == 'mermaid') {
      return SingleChildScrollView(
        padding: const EdgeInsets.all(16),
        child: ZiMermaidView(
          source: text,
          palette: p.toUiPalette(),
          onCopyToast: notifier.showToast,
        ),
      );
    }
    if (ziIsMarkdownPreview(pr)) {
      final wsPath = widget.sessionId != null
          ? ref.read(workbenchProvider).sessionWorkspaces[widget.sessionId!]
          : _previewParentDir(pr.filePath);
      final baseDir = _previewParentDir(pr.filePath) ?? wsPath;
      return ZiMarkdownWithToc(
        data: text,
        palette: p,
        prefs: prefs,
        workspace: baseDir ?? wsPath,
        initialScrollOffset: _initialMdScroll,
        externalScrollController: _codeVScroll,
        onScrollChanged: (off) => _schedulePlaceSave(scroll: off),
        onTapImage: (src, alt, bytes) => notifier.openMarkdownImagePreview(src, alt, bytes, sessionId: widget.sessionId),
        onOpenLocalPath: (rel) {
          final isAbs = rel.startsWith('file://') || rel.startsWith('/') || RegExp(r'^[a-zA-Z]:[\\/]').hasMatch(rel);
          final target = (isAbs || baseDir == null)
              ? rel
              : (baseDir.startsWith('/')
                  ? '${baseDir.replaceAll(RegExp(r'/+$'), '')}/${rel.replaceAll(r'\', '/')}'
                  : '$baseDir${Platform.pathSeparator}$rel');
          unawaited(notifier.openLocalFilePreview(target, sessionId: widget.sessionId));
        },
        onToggleTask: (taskIdx, nextChecked) {
          final updated = ziToggleMarkdownTaskAt(_ctrl.text, taskIdx, nextChecked);
          if (updated != _ctrl.text) {
            _ctrl.text = updated;
            if ((pr.filePath ?? '').isNotEmpty) {
              unawaited(_save());
            } else {
              notifier.updatePreview((x) => x.copyWith(textContent: updated), sessionId: widget.sessionId, tabId: pr.activeTabId);
            }
          }
        },
        onCopyToast: notifier.showToast,
      );
    }
    if (ziIsPlainTextPreview(pr)) {
      return SingleChildScrollView(
        controller: _codeVScroll,
        padding: const EdgeInsets.all(16),
        child: ZiSelectableArea(child: Text(text.isEmpty ? '(空文件)' : text, style: TextStyle(fontSize: 13.0, height: 1.72, color: p.ink))),
      );
    }
    return ZiPreviewRichCodeBody(
      code: text,
      language: ext,
      palette: p,
      scrollController: _codeVScroll,
      findQuery: _findOpen ? _findCtrl.text : '',
      caseSensitive: _findCase,
      activeMatchLine: (_findOpen && _findMatchLines.isNotEmpty)
          ? _findMatchLines[_findMatchIdx.clamp(0, _findMatchLines.length - 1)]
          : null,
    );
  }
}

// ── 3. PDF / 电子表格 / Word / Office 文档预览 ─────────────────────────────────

class ZiDocumentPreviewView extends ConsumerStatefulWidget {
  const ZiDocumentPreviewView({super.key, required this.preview, required this.palette, this.sessionId});

  final PreviewState preview;
  final ZiDesignPalette palette;
  final String? sessionId;

  @override
  ConsumerState<ZiDocumentPreviewView> createState() => _ZiDocumentPreviewViewState();
}

class _ZiDocumentPreviewViewState extends ConsumerState<ZiDocumentPreviewView> {
  /// Word 文档三态：阅读（排版渲染）/ 分栏（左排版右正文编辑）/ 编辑正文。
  /// PPT/EPUB 保持纯阅读（无可靠的回写格式），仅支持重载跟随外部修改。
  String _mode = 'read';
  late TextEditingController _ctrl;
  final FocusNode _focus = FocusNode();
  final TextEditingController _findCtrl = TextEditingController();
  final FocusNode _findFocus = FocusNode();
  final ScrollController _editScroll = ScrollController();
  bool _dirty = false;
  bool _conflict = false;
  bool _saving = false;
  bool _backedUp = false;
  bool _findOpen = false;
  bool _findCase = false;
  int _findMatchIdx = 0;
  List<int> _findMatchLines = const [];
  String _baseText = '';
  int? _lastSeenModMs;
  Timer? _watchTimer;

  bool get _isDocx {
    final pr = widget.preview;
    final path = pr.filePath ?? '';
    final ext = (pr.officeFormat.isNotEmpty ? pr.officeFormat : (path.contains('.') ? path.split('.').last : '')).toLowerCase();
    return ext == 'docx';
  }

  bool get _isLocalWindowsPath {
    final path = (widget.preview.filePath ?? '').trim();
    return RegExp(r'^[a-zA-Z]:[\\/]').hasMatch(path) || path.startsWith(r'\\');
  }

  @override
  void initState() {
    super.initState();
    _baseText = widget.preview.textContent;
    _ctrl = TextEditingController(text: _baseText);
    _ctrl.addListener(_onEdited);
    _lastSeenModMs = widget.preview.fileModifiedMs;
    _watchTimer = Timer.periodic(const Duration(seconds: 2), (_) => _pollExternal());
  }

  @override
  void didUpdateWidget(covariant ZiDocumentPreviewView oldWidget) {
    super.didUpdateWidget(oldWidget);
    final fileSwitched = widget.preview.filePath != oldWidget.preview.filePath;
    if (fileSwitched) {
      _baseText = widget.preview.textContent;
      _ctrl.text = _baseText;
      _dirty = false;
      _conflict = false;
      _backedUp = false;
      _mode = 'read';
      _lastSeenModMs = widget.preview.fileModifiedMs;
      return;
    }
    if (!_dirty && widget.preview.textContent != _ctrl.text) {
      // AI/外部改稿后正文经状态同步进来：未编辑时直接跟随刷新，手敲内容永不被覆盖。
      _baseText = widget.preview.textContent;
      _ctrl.text = _baseText;
      if (_findOpen) _recomputeFind();
    } else if (_dirty && widget.preview.fileModifiedMs != null && widget.preview.fileModifiedMs != oldWidget.preview.fileModifiedMs) {
      if (!_conflict) setState(() => _conflict = true);
    }
  }

  @override
  void dispose() {
    _watchTimer?.cancel();
    _ctrl.removeListener(_onEdited);
    _ctrl.dispose();
    _focus.dispose();
    _findCtrl.dispose();
    _findFocus.dispose();
    _editScroll.dispose();
    super.dispose();
  }

  void _onEdited() {
    final nowDirty = _ctrl.text != _baseText;
    if (nowDirty != _dirty) setState(() => _dirty = nowDirty);
    if (_findOpen) _recomputeFind();
  }

  /// 外部变更轮询：左侧 AI 改写 .docx 后，右侧阅读/分栏实时刷新；自己正在编辑时只提示冲突。
  void _pollExternal() {
    if (!mounted || _saving) return;
    final path = widget.preview.filePath;
    if (path == null || path.isEmpty) return;
    try {
      final f = File(path);
      if (!f.existsSync()) return;
      final mod = f.statSync().modified.millisecondsSinceEpoch;
      if (_lastSeenModMs == null) {
        _lastSeenModMs = mod;
        return;
      }
      if (mod == _lastSeenModMs) return;
      _lastSeenModMs = mod;
      if (widget.preview.fileModifiedMs == mod) return;
      if (!_dirty) {
        unawaited(_reloadDocument(silent: true));
      } else {
        ref.read(workbenchProvider.notifier).updatePreview(
              (x) => x.copyWith(fileModifiedMs: mod),
              sessionId: widget.sessionId,
              tabId: widget.preview.activeTabId,
            );
      }
    } catch (_) {}
  }

  Future<void> _reloadDocument({bool silent = false}) async {
    final path = widget.preview.filePath;
    if (path == null || path.isEmpty) return;
    final next = await ref.read(workbenchProvider.notifier).reloadDocumentPreview(path, sessionId: widget.sessionId, tabId: widget.preview.activeTabId, silent: silent);
    if (next != null && mounted) {
      setState(() {
        _baseText = next;
        _ctrl.text = next;
        _dirty = false;
        _conflict = false;
      });
      try {
        _lastSeenModMs = File(path).statSync().modified.millisecondsSinceEpoch;
      } catch (_) {}
    }
  }

  Future<void> _saveDocx({bool force = false}) async {
    final path = (widget.preview.filePath ?? '').trim();
    final notifier = ref.read(workbenchProvider.notifier);
    final en = ref.read(themePrefsProvider).language == 'en';
    if (path.isEmpty || !_isLocalWindowsPath) {
      notifier.showToast(en ? 'Only local Word files can be edited here' : '仅本地 Word 文件可在此编辑保存');
      return;
    }
    try {
      final f = File(path);
      if (!force && _lastSeenModMs != null && f.existsSync() && f.statSync().modified.millisecondsSinceEpoch != _lastSeenModMs) {
        setState(() => _conflict = true);
        notifier.showToast(en ? 'File changed outside — reload or overwrite' : '文件已在外部变更，请先重载或覆盖保存');
        return;
      }
      _saving = true;
      if (!_backedUp && f.existsSync()) {
        try {
          await f.copy('$path.bak');
        } catch (_) {}
        _backedUp = true;
      }
      await f.writeAsBytes(ziBuildDocxBytes(_ctrl.text), flush: true);
      final mod = f.statSync().modified.millisecondsSinceEpoch;
      _lastSeenModMs = mod;
      _baseText = _ctrl.text;
      notifier.updatePreview(
        (x) => x.copyWith(textContent: _ctrl.text, fileModifiedMs: mod, externalChangeConflict: false),
        sessionId: widget.sessionId,
        tabId: widget.preview.activeTabId,
      );
      if (mounted) setState(() { _dirty = false; _conflict = false; });
      notifier.showToast(en ? 'Saved Word document (original backed up as .bak)' : '已保存 Word 文档（原文件已备份为 .bak）');
    } catch (e) {
      notifier.showToast('${en ? 'Save failed' : '保存失败'}：$e');
    } finally {
      _saving = false;
    }
  }

  void _openFind() {
    setState(() => _findOpen = true);
    _recomputeFind();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _findFocus.requestFocus();
    });
  }

  void _recomputeFind() {
    final q = _findCtrl.text;
    if (q.isEmpty) {
      setState(() { _findMatchLines = const []; _findMatchIdx = 0; });
      return;
    }
    final needle = _findCase ? q : q.toLowerCase();
    final lines = _ctrl.text.replaceAll('\r\n', '\n').split('\n');
    final hits = <int>[];
    for (var i = 0; i < lines.length; i++) {
      final hay = _findCase ? lines[i] : lines[i].toLowerCase();
      if (hay.contains(needle)) hits.add(i);
    }
    setState(() {
      _findMatchLines = hits;
      _findMatchIdx = hits.isEmpty ? 0 : _findMatchIdx.clamp(0, hits.length - 1);
    });
  }

  void _stepFind(int delta) {
    if (_findMatchLines.isEmpty) return;
    setState(() => _findMatchIdx = (_findMatchIdx + delta) % _findMatchLines.length);
    if (_editScroll.hasClients) {
      final totalLines = math.max(1, '\n'.allMatches(_ctrl.text).length + 1);
      final frac = (_findMatchLines[_findMatchIdx] / totalLines).clamp(0.0, 1.0);
      _editScroll.animateTo(
        (_editScroll.position.maxScrollExtent * frac).clamp(0.0, _editScroll.position.maxScrollExtent),
        duration: const Duration(milliseconds: 160),
        curve: Curves.easeOutCubic,
      );
    }
  }

  Future<void> _pickDocument() => ziPickAndOpenLocalFile(
        ref,
        widget.sessionId,
        group: const XTypeGroup(label: 'Documents', extensions: ['pdf', 'docx', 'pptx', 'epub', 'xlsx', 'xlsm', 'csv', 'tsv']),
      );

  Widget _buildDocxEditor(ZiDesignPalette p) {
    return SingleChildScrollView(
      controller: _editScroll,
      padding: const EdgeInsets.symmetric(vertical: 18),
      child: Center(
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 760),
          child: Padding(
            padding: const EdgeInsets.fromLTRB(28, 6, 28, 48),
            child: ZiInteractiveEditableText(
              controller: _ctrl,
              focusNode: _focus,
              maxLines: null,
              keyboardType: TextInputType.multiline,
              style: TextStyle(fontSize: 15.5, height: 1.95, color: p.ink),
              cursorColor: p.brand,
              backgroundCursorColor: p.brandSoft,
            ),
          ),
        ),
      ),
    );
  }

  Widget _buildRendered(ZiDesignPalette p, ZiThemePrefs prefs, WorkbenchNotifier notifier) {
    final data = _isDocx ? _ctrl.text : widget.preview.textContent;
    return ZiMarkdownWithToc(
      data: data.isEmpty ? '*(文档暂无可提取内容)*' : data,
      palette: p,
      prefs: prefs,
      onCopyToast: notifier.showToast,
    );
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final pr = widget.preview;
    final prefs = ref.watch(themePrefsProvider);
    final lang = prefs.language;
    final en = lang == 'en';
    final notifier = ref.read(workbenchProvider.notifier);
    final path = pr.filePath ?? '';
    final ext = (pr.officeFormat.isNotEmpty ? pr.officeFormat : (path.contains('.') ? path.split('.').last : '')).toLowerCase();

    if (ext == 'pdf' || path.toLowerCase().endsWith('.pdf')) {
      return ZiPdfPreviewView(
        preview: pr,
        palette: p,
        sessionId: widget.sessionId,
        onPickDocument: () => unawaited(_pickDocument()),
      );
    }

    if (const {'xlsx', 'xlsm', 'csv', 'tsv'}.contains(ext)) {
      return ZiTablePreviewView(
        preview: pr,
        palette: p,
        sessionId: widget.sessionId,
        onPickDocument: () => unawaited(_pickDocument()),
      );
    }

    final isDocx = ext == 'docx';
    final showConflict = _conflict && isDocx && path.isNotEmpty;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        _previewToolbar(p, [
          ZiBadge(label: ext.isNotEmpty ? ext.toUpperCase() : 'DOC', color: p.brand, backgroundColor: p.brandSoft, fontSize: 10.5, fontWeight: FontWeight.w700, padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2)),
          const SizedBox(width: 8),
          Expanded(child: Text(pr.title.isNotEmpty ? pr.title : 'PDF / Office 文档预览', maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 12.2, fontWeight: FontWeight.w600, color: p.ink))),
          if (_dirty) ...[
            const SizedBox(width: 6),
            ZiBadge(label: en ? 'Modified' : '未保存', color: p.brand, backgroundColor: p.brandSoft, fontSize: 10.5, padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1.5)),
          ],
          const SizedBox(width: 2),
          if (isDocx) ...[
            _toolIconBtn('eye', p, ZiStrings.tr(lang, 'preview.action.preview'), () => setState(() => _mode = 'read'), active: _mode == 'read'),
            const SizedBox(width: 2),
            _toolIconBtn('split-pane', p, en ? 'Split Preview & Edit' : '分栏预览与编辑', () => setState(() => _mode = 'split'), active: _mode == 'split'),
            const SizedBox(width: 2),
            _toolIconBtn('edit', p, ZiStrings.tr(lang, 'preview.action.edit'), () => setState(() => _mode = 'edit'), active: _mode == 'edit'),
            const SizedBox(width: 2),
            _toolIconBtn('search', p, en ? 'Find (Ctrl+F)' : '查找 (Ctrl+F)', () => _findOpen ? setState(() => _findOpen = false) : _openFind(), active: _findOpen),
            const SizedBox(width: 2),
          ],
          _toolIconBtn('folder-locate', p, ZiStrings.tr(lang, 'preview.action.revealFolder'), path.isNotEmpty ? () => unawaited(ziRevealPreviewInFolder(ref, path)) : null, enabled: path.isNotEmpty),
          const SizedBox(width: 2),
          _toolIconBtn('refresh', p, ZiStrings.tr(lang, 'preview.action.reload'), path.isNotEmpty ? () => unawaited(_reloadDocument()) : null, enabled: path.isNotEmpty),
          const SizedBox(width: 2),
          _toolIconBtn('copy', p, ZiStrings.tr(lang, 'preview.action.copy'), _ctrl.text.isNotEmpty ? () { Clipboard.setData(ClipboardData(text: _ctrl.text)); notifier.showToast(en ? 'Copied document text' : '已复制文档内容'); } : null, enabled: _ctrl.text.isNotEmpty),
          const SizedBox(width: 2),
          _toolIconBtn('up-right', p, ZiStrings.tr(lang, 'preview.action.openExternal'), path.isNotEmpty ? () => launchUrl(Uri.file(path)) : null, enabled: path.isNotEmpty, alignEnd: !isDocx),
          if (isDocx) ...[
            const SizedBox(width: 2),
            _toolIconBtn('save', p, ZiStrings.tr(lang, 'preview.action.save'), (_mode != 'read' || _dirty) ? () => unawaited(_saveDocx()) : null, active: _dirty, enabled: _mode != 'read' || _dirty, alignEnd: true),
          ],
        ]),
        if (isDocx && _mode != 'read')
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
            color: p.hover.withValues(alpha: 0.55),
            child: Text(
              en
                  ? 'Editing rewrites the document structure: headings, lists and tables are kept; images and complex styles may be simplified. The original is backed up (.bak) on first save.'
                  : '编辑正文保存时会重写文档：标题/列表/表格保留，图片与复杂样式可能简化；首次保存自动备份原文件（.bak）。左侧 AI 改稿后这里会自动刷新。',
              style: TextStyle(fontSize: 10.8, color: p.muted, height: 1.4),
            ),
          ),
        if (_findOpen && isDocx)
          ZiPreviewFindBar(
            palette: p,
            language: lang,
            controller: _findCtrl,
            focusNode: _findFocus,
            matchIndex: _findMatchIdx,
            matchCount: _findMatchLines.length,
            caseSensitive: _findCase,
            onToggleCase: () {
              setState(() => _findCase = !_findCase);
              _recomputeFind();
            },
            onChanged: (_) => _recomputeFind(),
            onPrev: () => _stepFind(-1),
            onNext: () => _stepFind(1),
            onClose: () => setState(() => _findOpen = false),
          ),
        if (showConflict)
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
            decoration: BoxDecoration(color: p.warn.withValues(alpha: p.isDark ? 0.16 : 0.12), border: Border(bottom: BorderSide(color: p.warn.withValues(alpha: 0.45)))),
            child: Row(
              children: [
                ZiIcon('alert', size: 13, color: p.warn),
                const SizedBox(width: 6),
                Expanded(child: Text(en ? 'File changed outside while editing' : '文件已在外部变更（AI 改稿），请确认重载或覆盖保存', maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.2, fontWeight: FontWeight.w600, color: p.ink))),
                _barBtn(en ? 'Reload' : '重载正文', p, () => unawaited(_reloadDocument())),
                const SizedBox(width: 5),
                _barBtn(en ? 'Overwrite' : '覆盖保存', p, () => unawaited(_saveDocx(force: true)), variant: ZiButtonVariant.primary),
              ],
            ),
          ),
        Expanded(
          child: path.isEmpty && pr.textContent.isEmpty
              ? _previewCenteredPanel(p, '支持原生 PDF 连续渲染、Excel/CSV 原生表格及 Word/PPT 高保真结构化阅览', btnLabel: '选择本地文档 / 表格', onTap: () => unawaited(_pickDocument()))
              : isDocx && _mode == 'edit'
                  ? _buildDocxEditor(p)
                  : isDocx && _mode == 'split'
                      ? ZiSplitResizableView(
                          ratio: pr.splitRatio,
                          palette: p,
                          onRatioChanged: (r) => notifier.updatePreview((x) => x.copyWith(splitRatio: r), sessionId: widget.sessionId, tabId: pr.activeTabId),
                          first: _buildRendered(p, prefs, notifier),
                          second: _buildDocxEditor(p),
                        )
                      : _buildRendered(p, prefs, notifier),
        ),
        if (isDocx)
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
            decoration: BoxDecoration(border: Border(top: BorderSide(color: p.line))),
            child: ValueListenableBuilder<TextEditingValue>(
              valueListenable: _ctrl,
              builder: (_, v, _) {
                final words = ziPreviewWordCount(v.text);
                return Row(children: [
                  Text(en ? '$words words · ${v.text.runes.length} chars' : '$words 字 · ${v.text.runes.length} 字符', style: ZiTypography.mono(fontSize: 10.5, color: p.muted)),
                  const Spacer(),
                  Text(_dirty ? (en ? 'Unsaved' : '未保存') : (en ? 'Saved' : '已保存'), style: TextStyle(fontSize: 10.5, fontWeight: FontWeight.w600, color: _dirty ? p.warn : p.muted)),
                ]);
              },
            ),
          ),
      ],
    );
  }
}


// ── 4. 网页、HTML 与 PDF：按需加载，软件合成器走 Windows 构建已启用的 PixelBuffer 桥。 ──

class ZiWebPreviewView extends ConsumerStatefulWidget {
  const ZiWebPreviewView({super.key, required this.preview, required this.palette, this.occluded = false, this.sessionId});

  final PreviewState preview;
  final ZiDesignPalette palette;
  final bool occluded;
  final String? sessionId;

  @override
  ConsumerState<ZiWebPreviewView> createState() => _ZiWebPreviewViewState();
}

class _ZiWebPreviewViewState extends ConsumerState<ZiWebPreviewView> {
  late final WorkbenchNotifier _workbenchNotifier;
  late final TextEditingController _urlCtrl = TextEditingController(text: widget.preview.browserUrl);
  final FocusNode _urlFocus = FocusNode();
  String? _servedUrl;
  bool _serving = false;
  WebviewController? _wv;
  String? _wvUrl;
  static Future<void>? _webEnvFuture;

  static String _webViewUserDataDir() => '${Directory.systemTemp.path}${Platform.pathSeparator}ziagent_webview2${Platform.pathSeparator}$pid';
  bool _wvFailed = false;
  DateTime? _lastFocusRefresh;
  StreamSubscription<WebErrorStatus>? _wvErrSub;
  bool _showSource = false;
  String? _servedRoot;
  bool _wantServe = false;
  Timer? _serveRetryTimer;
  int _serveAttempts = 0;
  int _wvFailRetries = 0;
  int _loadingRetries = 0;
  Timer? _sleepTimer;
  Timer? _loadingRetryTimer;
  StreamSubscription<bool>? _visSub;
  StreamSubscription<bool>? _focusSub;

  /// WebView2 进程树常驻数百 MB：标签非激活/窗口不可见/长时间失焦时延迟销毁，
  /// 回到前台自动重建（页面重载一次，换取后台零驻留）。
  bool get _webHidden => widget.occluded || !ZiWindowBridge.isVisible || !ZiWindowBridge.isFocused;

  void _scheduleWebSleep(Duration delay) {
    _sleepTimer?.cancel();
    _sleepTimer = Timer(delay, () {
      if (mounted && _webHidden) {
        _disposeWebview();
        setState(() {});
      }
    });
  }

  void _wakeWebView() {
    _sleepTimer?.cancel();
    _sleepTimer = null;
    if (mounted) setState(() {});
  }

  @override
  void initState() {
    super.initState();
    // dispose 里不能再用 ref（元素已停用会抛 Bad state，日志实测见 2026-12-12 16:11），
    // 在 initState 保存 notifier 引用供销毁时使用。
    _workbenchNotifier = ref.read(workbenchProvider.notifier);
    _visSub = ZiWindowBridge.onVisibilityChanged.listen((v) => v ? _wakeWebView() : _scheduleWebSleep(const Duration(seconds: 5)));
    _focusSub = ZiWindowBridge.onFocusChanged.listen((v) => v ? _wakeWebView() : _scheduleWebSleep(const Duration(seconds: 60)));
    if (widget.occluded) _scheduleWebSleep(const Duration(seconds: 2));
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      final pr = widget.preview;
      final hasFile = (pr.filePath ?? '').trim().isNotEmpty;
      final hasHtml = pr.htmlContent.trim().isNotEmpty;
      final hasHttp = pr.browserUrl.trim().startsWith('http');
      // 被遮住的标签不抢跑启动本地服务，转为活动标签时唤醒分支补启（恢复多标签齐启互相拖慢）。
      if ((hasFile || hasHtml) && !hasHttp && _servedUrl == null && !_serving && !widget.occluded) {
        _wantServe = true;
        unawaited(_autoStartServe());
      }
    });
  }

  @override
  void didUpdateWidget(covariant ZiWebPreviewView oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.occluded != oldWidget.occluded) {
      if (widget.occluded) {
        _scheduleWebSleep(const Duration(seconds: 2));
      } else {
        _wakeWebView();
        // 标签/窗口重新可见时若自动服务还没就绪（启动初期客户端未连上等），补试一次自动打开。
        final pr = widget.preview;
        final hasFile = (pr.filePath ?? '').trim().isNotEmpty;
        final hasHtml = pr.htmlContent.trim().isNotEmpty;
        final hasHttp = pr.browserUrl.trim().startsWith('http');
        if ((hasFile || hasHtml) && !hasHttp && _servedUrl == null && !_serving) {
          _wantServe = true;
          unawaited(_autoStartServe());
        }
      }
    }
    if (widget.preview.browserUrl != oldWidget.preview.browserUrl && !_urlFocus.hasFocus) _urlCtrl.text = widget.preview.browserUrl;
    if (widget.preview.filePath != oldWidget.preview.filePath) {
      final oldRoot = _servedRoot;
      _servedUrl = null;
      _servedRoot = null;
      _serveAttempts = 0;
      _wvFailRetries = 0;
      if (oldRoot != null) unawaited(_workbenchNotifier.previewServeStop(oldRoot));
      _disposeWebview();
      _wvFailed = false;
      _showSource = false;
      final hasFile = (widget.preview.filePath ?? '').trim().isNotEmpty;
      final hasHttp = widget.preview.browserUrl.trim().startsWith('http');
      if (hasFile && !hasHttp) {
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (!mounted || _servedUrl != null || _serving || widget.occluded) return;
          _wantServe = true;
          unawaited(_autoStartServe());
        });
      }
    } else if (widget.preview.browserUrl != oldWidget.preview.browserUrl) {
      _disposeWebview();
      _wvFailed = false;
      _showSource = false;
    }
  }

  @override
  void dispose() {
    _sleepTimer?.cancel();
    _serveRetryTimer?.cancel();
    _loadingRetryTimer?.cancel();
    _visSub?.cancel();
    _focusSub?.cancel();
    if (_servedUrl != null) {
      unawaited(_workbenchNotifier.previewServeStop(_servedRoot));
    }
    _disposeWebview();
    _urlCtrl.dispose();
    _urlFocus.dispose();
    super.dispose();
  }

  void _disposeWebview() {
    _wvErrSub?.cancel();
    _wvErrSub = null;
    _wv?.dispose();
    _wv = null;
    _wvUrl = null;
  }

  /// 自动打开：确保本地托管成功为止（失败自动退避重试，不再一次性放弃）。
  Future<void> _autoStartServe() async {
    if (_servedUrl != null || _serving) return;
    final pr = widget.preview;
    final path = (pr.filePath ?? '').trim();
    if (path.isNotEmpty) {
      final dir = _previewParentDir(path) ?? path;
      final leaf = Uri.encodeComponent(ziPathLeaf(path));
      await _serveFromDir(dir, leaf);
      return;
    }
    final html = pr.htmlContent.trim();
    if (html.isEmpty) return;
    try {
      final dir = Directory('${Directory.systemTemp.path}${Platform.pathSeparator}ziagent_html_preview');
      await dir.create(recursive: true);
      final name = 'inline_${html.hashCode.toUnsigned(32)}.html';
      final file = File('${dir.path}${Platform.pathSeparator}$name');
      await file.writeAsString(html, flush: true);
      await _serveFromDir(dir.path, name);
    } catch (e) {
      _onServeFailed(e);
    }
  }

  Future<void> _serveFromDir(String dir, String leaf) async {
    if (_servedUrl != null || _serving) return;
    setState(() => _serving = true);
    try {
      final res = await _workbenchNotifier.previewServeStart(dir);
      if (!mounted) return;
      if (res != null && res.baseUrl.isNotEmpty) {
        final full = '${res.baseUrl}/$leaf';
        setState(() {
          _servedUrl = full;
          _servedRoot = dir;
          _serving = false;
          _serveAttempts = 0;
        });
        _urlCtrl.text = full;
        _workbenchNotifier.showToast('本地静态服务已就绪：$full');
      } else {
        _onServeFailed(null);
      }
    } catch (e) {
      if (mounted) _onServeFailed(e);
    }
  }

  /// 托管失败：自动退避重试到成功（窗口未连上守护、端口冲突等瞬时问题自愈），
  /// 达上限才停在播放面板等手动点击（手动点击会重置计数重新尝试）。
  void _onServeFailed(Object? e) {
    if (!mounted) return;
    setState(() => _serving = false);
    if (e != null && _serveAttempts == 0) _workbenchNotifier.showToast('启动静态预览服务失败：$e（自动重试中）');
    _scheduleServeRetry();
  }

  void _scheduleServeRetry() {
    _serveRetryTimer?.cancel();
    _serveRetryTimer = null;
    if (!mounted || !_wantServe || _servedUrl != null || _serving) return;
    if (_serveAttempts >= 30) return;
    final shift = _serveAttempts > 4 ? 4 : _serveAttempts;
    final delay = Duration(milliseconds: 400 << shift);
    _serveAttempts++;
    _serveRetryTimer = Timer(delay, () {
      if (mounted && _wantServe && _servedUrl == null && !_serving) unawaited(_autoStartServe());
    });
  }

  Future<void> _ensureWebview(String url) async {
    if (_wvUrl == url || _wvFailed || widget.occluded) return;
    if (_webHidden) {
      // 焦点状态可能已过期（原生事件到不了 Dart）：回查原生确认后再决定是否创建。
      final now = DateTime.now();
      if (_lastFocusRefresh == null || now.difference(_lastFocusRefresh!) > const Duration(seconds: 2)) {
        _lastFocusRefresh = now;
        await ZiWindowBridge.refreshFocusFromNative();
      }
      if (_webHidden) return;
    }
    _disposeWebview();
    setState(() => _wvUrl = url);
    try {
      // 每进程独立 WebView2 用户数据目录：多预览窗共用默认目录会单例锁冲突，
      // 后启窗口的 initialize 永久挂起（实测页面一直“正在加载”）。环境每进程只初始化一次。
      _webEnvFuture ??= WebviewController.initializeEnvironment(userDataPath: _webViewUserDataDir());
      await _webEnvFuture;
    } catch (e) {
      DesktopLogger.info('webview', 'initializeEnvironment failed: $e');
    }
    final controller = WebviewController();
    _wv = controller;
    try {
      await controller.initialize();
      if (!mounted || _wvUrl != url) {
        controller.dispose();
        if (_wv == controller) _wv = null;
        return;
      }
      await controller.loadUrl(url);
      // 加载错误监听:导航失败(如本地服务不可达)时走失败回退(源码/系统浏览器),不留白屏转圈。
      _wvErrSub = controller.onLoadError.listen((_) {
        if (mounted && _wvUrl == url && _wv == controller) _onWebViewFailed(url);
      });
      if (mounted) setState(() {});
    } catch (_) {
      if (_wv == controller) _wv = null;
      controller.dispose();
      if (mounted) _onWebViewFailed(url);
    }
  }

  /// 页面加载失败（本地地址失效/服务被换端口等）不再永久回退播放面板：
  /// 自动清地址、重新托管、重载，递增退避；多次仍失败才停在失败面板等手动点击。
  void _onWebViewFailed(String url) {
    if (!mounted || _wvFailed) return;
    if (_wvUrl != null && _wvUrl != url) return;
    _wvFailRetries++;
    setState(() => _wvFailed = true);
    if (_wvFailRetries > 8) return;
    final delay = Duration(milliseconds: 600 * (_wvFailRetries > 4 ? 4 : _wvFailRetries));
    Timer(delay, () {
      if (!mounted) return;
      setState(() {
        _wvFailed = false;
        _servedUrl = null;
        _servedRoot = null;
      });
      _disposeWebview();
      _wantServe = true;
      _serveAttempts = 0;
      unawaited(_autoStartServe());
    });
  }

  Widget _buildPreviewBody(ZiDesignPalette p, PreviewState pr, {required bool hasUrl, required bool hasFile, required bool hasHtml, required bool en}) {
    final browser = pr.browserUrl.trim();
    final effectiveUrl = _servedUrl ?? (browser.startsWith('http://') || browser.startsWith('https://') ? browser : null);
    if (_showSource) {
      return hasHtml
          ? _scrollMonoText(pr.htmlContent, p.ink, fontSize: 11.8)
          : _previewCenteredPanel(p, en ? 'Source is not loaded for this file.' : '该文件暂无可显示的源码。', btnLabel: (hasUrl || hasFile) ? '在系统默认浏览器中打开' : null, onTap: (hasUrl || hasFile) ? _openExternalTarget : null);
    }
    if (effectiveUrl != null && !_wvFailed) {
      if (_wvUrl != effectiveUrl) {
        _loadingRetries = 0;
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (mounted) unawaited(_ensureWebview(effectiveUrl));
        });
        // 焦点事件到不了 Dart、窗在后台启动时不会自动重建：加载占位每秒重试一次
        // （创建成功/失败后分支不再进入，自然停）；后台时刷新查询会被节流挡住。
        _loadingRetryTimer?.cancel();
        _loadingRetryTimer = Timer(const Duration(seconds: 1), () {
          if (!mounted || _wvFailed || _wv != null) return;
          // Cap the 1s rebuild loop: an unreachable preview server must not
          // spin forever re-requesting artifacts every second.
          if (++_loadingRetries >= 30) return;
          setState(() {});
        });
        return _previewCenteredPanel(p, en ? 'Loading page…' : '正在加载页面…');
      }
      final c = _wv;
      if (c == null || !c.value.isInitialized) {
        return _previewCenteredPanel(p, en ? 'Loading page…' : '正在加载页面…');
      }
      // scaleFactor 必须传已补偿全局渲染缩放的 MediaQuery 设备像素比（真实 DPR×effectiveRenderScale）：
      // 插件默认取 window.devicePixelRatio（真实 DPR），WebView 纹理便少约 1.2 倍像素，
      // 再被外层 Transform.scale(1.2) 双线性放大 → HTML/PDF 预览模糊。显式传入补偿后的 DPR，
      // 纹理按物理像素全分辨率光栅，放大后依然锐利。
      _wvFailRetries = 0;
      _loadingRetries = 0;
      return ClipRRect(child: Webview(c, scaleFactor: MediaQuery.devicePixelRatioOf(context)));
    }
    if (_serving) return _previewCenteredPanel(p, en ? 'Starting local preview server…' : '正在启动本地预览服务…');
    if (_wvFailed && _wvFailRetries <= 8) return _previewCenteredPanel(p, en ? 'Page failed to load, retrying…' : '页面加载失败，正在自动重试…');
    if (_wvFailed && hasHtml) return _scrollMonoText(pr.htmlContent, p.ink, fontSize: 11.8);
    if (hasFile || hasHtml) {
      return _previewCenteredPanel(p, en ? 'Click the play button to render this page here via the local preview server, or open it in your system browser.' : '点击播放按钮通过本地预览服务在此渲染页面，或直接在系统浏览器打开。', btnLabel: '在系统默认浏览器中打开', onTap: _openExternalTarget);
    }
    return _previewCenteredPanel(p, (hasUrl || hasFile) ? '在系统默认浏览器中打开' : '输入网页地址后在此渲染，或打开本地 HTML 文件。', btnLabel: (hasUrl || hasFile) ? '在系统默认浏览器中打开' : null, onTap: (hasUrl || hasFile) ? _openExternalTarget : null);
  }

  Future<void> _toggleStaticServe() async {
    final notifier = ref.read(workbenchProvider.notifier);
    if (_servedUrl != null) {
      _wantServe = false;
      _serveRetryTimer?.cancel();
      _serveRetryTimer = null;
      _serveAttempts = 0;
      _wvFailRetries = 0;
      final root = _servedRoot;
      setState(() {
        _servedUrl = null;
        _servedRoot = null;
      });
      await notifier.previewServeStop(root);
      notifier.showToast('已停止本地预览静态服务器');
      return;
    }
    // 手动播放视为明确意图：重置重试计数立即尝试，此后失败仍自动重试到成功。
    _wantServe = true;
    _serveAttempts = 0;
    _wvFailRetries = 0;
    final path = (widget.preview.filePath ?? '').trim();
    if (path.isEmpty) {
      await _autoStartServe();
      return;
    }
    final dir = _previewParentDir(path) ?? path;
    final leaf = Uri.encodeComponent(ziPathLeaf(path));
    await _serveFromDir(dir, leaf);
  }

  void _openExternalTarget() {
    final pr = widget.preview, url = (_servedUrl ?? pr.browserUrl).trim(), path = (pr.filePath ?? '').trim();
    if (url.isNotEmpty) {
      final u = Uri.tryParse(url);
      if (u != null) launchUrl(u);
    } else if (path.isNotEmpty) {
      launchUrl(Uri.file(path));
    }
  }

  void _navigateToInput([String? raw]) {
    var target = (raw ?? _urlCtrl.text).trim();
    if (target.isEmpty) return;
    if (!target.startsWith('http://') && !target.startsWith('https://')) target = 'https://$target';
    _urlCtrl.text = target;
    ref.read(workbenchProvider.notifier).updatePreview((p) => p.copyWith(browserUrl: target, htmlContent: '', title: Uri.tryParse(target)?.host ?? target), sessionId: widget.sessionId, tabId: widget.preview.activeTabId);
  }

  Future<void> _pickHtmlOrGame() => ziPickAndOpenLocalFile(ref, widget.sessionId, group: const XTypeGroup(label: 'HTML', extensions: ['html', 'htm']));

  @override
  Widget build(BuildContext context) {
    final p = widget.palette, pr = widget.preview, lang = ref.watch(themePrefsProvider.select((x) => x.language));
    final hasUrl = pr.browserUrl.trim().isNotEmpty || _servedUrl != null, hasFile = (pr.filePath ?? '').trim().isNotEmpty, hasHtml = pr.htmlContent.trim().isNotEmpty;
    final notifier = ref.read(workbenchProvider.notifier);
    final en = lang == 'en';

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        _previewToolbar(p, [
          Expanded(
            child: ZiTextFieldBox(
              controller: _urlCtrl, focusNode: _urlFocus, palette: p, radius: 8,
              padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 5),
              backgroundColor: p.surface.withValues(alpha: p.isDark ? 0.55 : 0.85),
              style: ZiTypography.mono(fontSize: 11.6, color: p.ink),
              placeholder: '输入网页地址或打开本地 HTML…',
              onSubmitted: _navigateToInput,
            ),
          ),
          const SizedBox(width: 6),
          if (hasFile) ...[
            _toolIconBtn('play', p, _servedUrl != null ? (en ? 'Stop local static server' : '停止本地静态预览服务') : (en ? 'Serve via localhost' : '启动本地静态预览服务'), _serving ? null : () => unawaited(_toggleStaticServe()), active: _servedUrl != null, enabled: !_serving),
            const SizedBox(width: 2),
          ],
          if (hasHtml || hasFile) ...[
            _toolIconBtn('code', p, _showSource ? (en ? 'Show rendered page' : '显示渲染页面') : (en ? 'Show source' : '显示源码'), () => setState(() => _showSource = !_showSource), active: _showSource),
            const SizedBox(width: 2),
          ],
          _toolIconBtn('folder', p, ZiStrings.tr(lang, 'preview.action.openHtml'), _pickHtmlOrGame),
          if (hasFile) ...[const SizedBox(width: 2), _toolIconBtn('folder-locate', p, ZiStrings.tr(lang, 'preview.action.revealFolder'), () => unawaited(ziRevealPreviewInFolder(ref, pr.filePath!)))],
          if (hasUrl || hasFile) ...[const SizedBox(width: 2), _toolIconBtn('up-right', p, ZiStrings.tr(lang, 'preview.action.openBrowser'), _openExternalTarget, alignEnd: true)],
          if (_servedUrl != null) ...[
            const SizedBox(width: 2),
            _toolIconBtn('copy', p, en ? 'Copy local URL' : '复制本地访问 URL', () {
              Clipboard.setData(ClipboardData(text: _servedUrl!));
              notifier.showToast('已复制静态服务地址');
            }),
          ],
          if (hasUrl || hasFile) ...[
            const SizedBox(width: 8),
            ZiButton(label: en ? 'Open in browser' : '在浏览器中打开', variant: ZiButtonVariant.primary, fontSize: 11.5, padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5), palette: p, onTap: _openExternalTarget),
          ],
        ], hPad: 8),
        Expanded(
          child: !(hasUrl || hasFile || hasHtml)
              ? _previewCenteredPanel(p, en ? 'Enter a URL or open a local HTML file.' : '输入网址或打开本地 HTML 文件。', btnLabel: en ? 'Open HTML' : '打开本地 HTML', onTap: _pickHtmlOrGame)
              : _buildPreviewBody(p, pr, hasUrl: hasUrl, hasFile: hasFile, hasHtml: hasHtml, en: en),
        ),
      ],
    );
  }
}
