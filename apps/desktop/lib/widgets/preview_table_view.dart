import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:url_launcher/url_launcher.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart' show ziDecodeTextBytes;

import '../l10n/strings.g.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'preview_find_bar.dart';
import 'preview_views.dart';
import 'selectable_area.dart';
import 'zi_controls.dart';

class _TableMergeSpan {
  const _TableMergeSpan(this.top, this.left, this.bottom, this.right);
  final int top, left, bottom, right;
}

class _TablePayload {
  const _TablePayload({
    required this.format,
    required this.sheetNames,
    required this.sheetIndex,
    required this.sheetName,
    required this.totalRows,
    required this.totalCols,
    required this.rowOffset,
    required this.rows,
    required this.colNumeric,
    required this.colWidths,
    required this.merges,
    required this.truncated,
  });

  final String format;
  final List<String> sheetNames;
  final int sheetIndex;
  final String sheetName;
  final int totalRows;
  final int totalCols;
  final int rowOffset;
  final List<List<String>> rows;
  final List<bool> colNumeric;
  final List<double> colWidths;
  final List<_TableMergeSpan> merges;
  final bool truncated;

  factory _TablePayload.fromMap(Map<Object?, Object?> m) {
    final rowsRaw = m['rows'] as List? ?? const [];
    final rows = <List<String>>[
      for (final r in rowsRaw)
        if (r is List) [for (final c in r) c?.toString() ?? ''],
    ];
    final cols = (m['total_cols'] as num?)?.toInt() ?? 0;
    final widthsRaw = m['col_widths'] as List? ?? const [];
    final widths = List<double>.generate(cols, (i) {
      final chars = i < widthsRaw.length ? ((widthsRaw[i] as num?)?.toInt() ?? 8) : 8;
      return (chars * 8.4 + 24.0).clamp(64.0, 260.0);
    });
    final numRaw = m['col_numeric'] as List? ?? const [];
    final numeric = List<bool>.generate(cols, (i) => i < numRaw.length && numRaw[i] == true);
    final mergesRaw = m['merges'] as List? ?? const [];
    final merges = <_TableMergeSpan>[
      for (final mg in mergesRaw)
        if (mg is Map)
          _TableMergeSpan(
            (mg['top'] as num?)?.toInt() ?? 0,
            (mg['left'] as num?)?.toInt() ?? 0,
            (mg['bottom'] as num?)?.toInt() ?? 0,
            (mg['right'] as num?)?.toInt() ?? 0,
          ),
    ];
    final sheetsRaw = m['sheet_names'] as List? ?? const [];
    return _TablePayload(
      format: (m['format'] ?? 'xlsx').toString(),
      sheetNames: [for (final s in sheetsRaw) s.toString()],
      sheetIndex: (m['sheet_index'] as num?)?.toInt() ?? 0,
      sheetName: (m['sheet_name'] ?? '').toString(),
      totalRows: (m['total_rows'] as num?)?.toInt() ?? rows.length,
      totalCols: cols,
      rowOffset: (m['row_offset'] as num?)?.toInt() ?? 0,
      rows: rows,
      colNumeric: numeric,
      colWidths: widths,
      merges: merges,
      truncated: m['truncated'] == true,
    );
  }
}

/// 原生电子表格预览（XLSX / XLSM / CSV / TSV）：
/// - 冻结列标（A/B/C...）与行号列，支持列宽拖拽调整
/// - 合并单元格渲染、点选/拖拽/Shift 框选、Ctrl+C 复制 TSV、选中数值统计
/// - 长文本单元格详情弹窗、大表分页加载、多 Sheet 标签栏、CSV/TSV 表格/分栏/源码切换
class ZiTablePreviewView extends ConsumerStatefulWidget {
  const ZiTablePreviewView({
    super.key,
    required this.preview,
    required this.palette,
    this.sessionId,
    this.onPickDocument,
  });

  final PreviewState preview;
  final ZiDesignPalette palette;
  final String? sessionId;
  final VoidCallback? onPickDocument;

  @override
  ConsumerState<ZiTablePreviewView> createState() => _ZiTablePreviewViewState();
}

class _ZiTablePreviewViewState extends ConsumerState<ZiTablePreviewView> {
  static const int _pageSize = 500;
  static const double _rowHeaderW = 54.0;
  static const double _colHeaderH = 26.0;
  static const double _rowH = 28.0;

  final ScrollController _vBodyCtrl = ScrollController();
  final ScrollController _vNumCtrl = ScrollController();
  final ScrollController _hBodyCtrl = ScrollController();
  final ScrollController _hHeadCtrl = ScrollController();
  final TextEditingController _sourceCtrl = TextEditingController();
  final FocusNode _sourceFocus = FocusNode();
  final FocusNode _gridFocus = FocusNode();
  final TextEditingController _findCtrl = TextEditingController();
  final FocusNode _findFocus = FocusNode();

  _TablePayload? _data;
  List<double> _colWidths = [];
  Map<(int, int), _TableMergeSpan> _mergeAnchors = {};
  Set<(int, int)> _mergeCovered = {};

  bool _loading = false;
  bool _syncingV = false;
  bool _syncingH = false;
  bool _sourceDirty = false;
  bool _findOpen = false;
  bool _findCase = false;
  int _findMatchIdx = 0;
  List<(int, int)> _findMatches = const [];
  String? _error;
  String _loadedPath = '';
  int _sheetIndex = 0;
  int _rowOffset = 0;

  // 单元格选择范围（绝对行号, 列号）
  (int, int)? _anchorCell;
  (int, int)? _focusCell;
  bool _draggingSelect = false;
  ({int row, int col, String text})? _inspectedCell;

  @override
  void initState() {
    super.initState();
    _vBodyCtrl.addListener(() {
      if (_syncingV || !_vNumCtrl.hasClients) return;
      _syncingV = true;
      _vNumCtrl.jumpTo(_vBodyCtrl.offset.clamp(0.0, _vNumCtrl.position.maxScrollExtent));
      _syncingV = false;
    });
    _hBodyCtrl.addListener(() {
      if (_syncingH || !_hHeadCtrl.hasClients) return;
      _syncingH = true;
      _hHeadCtrl.jumpTo(_hBodyCtrl.offset.clamp(0.0, _hHeadCtrl.position.maxScrollExtent));
      _syncingH = false;
    });
    _sourceCtrl.addListener(() {
      final dirty = _sourceCtrl.text != widget.preview.textContent;
      if (dirty != _sourceDirty && mounted) setState(() => _sourceDirty = dirty);
    });
    _syncTable(resetSheet: true);
  }

  @override
  void didUpdateWidget(covariant ZiTablePreviewView oldWidget) {
    super.didUpdateWidget(oldWidget);
    if ((widget.preview.filePath ?? '') != _loadedPath) {
      _syncTable(resetSheet: true);
    }
  }

  @override
  void dispose() {
    _vBodyCtrl.dispose();
    _vNumCtrl.dispose();
    _hBodyCtrl.dispose();
    _hHeadCtrl.dispose();
    _sourceCtrl.dispose();
    _sourceFocus.dispose();
    _gridFocus.dispose();
    _findCtrl.dispose();
    _findFocus.dispose();
    super.dispose();
  }

  void _openFind() {
    setState(() => _findOpen = true);
    _recomputeTableFind();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _findFocus.requestFocus();
    });
  }

  void _recomputeTableFind() {
    final d = _data;
    final q = _findCtrl.text;
    if (d == null || q.isEmpty) {
      setState(() {
        _findMatches = const [];
        _findMatchIdx = 0;
      });
      return;
    }
    final needle = _findCase ? q : q.toLowerCase();
    final hits = <(int, int)>[];
    for (var lr = 0; lr < d.rows.length; lr++) {
      final row = d.rows[lr];
      for (var c = 0; c < row.length; c++) {
        final hay = _findCase ? row[c] : row[c].toLowerCase();
        if (hay.contains(needle)) {
          hits.add((d.rowOffset + lr, c));
        }
      }
    }
    setState(() {
      _findMatches = hits;
      _findMatchIdx = hits.isEmpty ? 0 : _findMatchIdx.clamp(0, hits.length - 1);
    });
    if (hits.isNotEmpty) _focusCellAt(hits[_findMatchIdx]);
  }

  void _stepTableFind(int delta) {
    if (_findMatches.isEmpty) return;
    setState(() {
      _findMatchIdx = (_findMatchIdx + delta) % _findMatches.length;
    });
    _focusCellAt(_findMatches[_findMatchIdx]);
  }

  void _focusCellAt((int, int) cell) {
    final d = _data;
    if (d == null) return;
    setState(() {
      _anchorCell = cell;
      _focusCell = cell;
    });
    final localR = cell.$1 - d.rowOffset;
    if (_vBodyCtrl.hasClients && localR >= 0) {
      final targetY = (localR * _rowH - 80.0).clamp(0.0, _vBodyCtrl.position.maxScrollExtent);
      unawaited(_vBodyCtrl.animateTo(targetY, duration: const Duration(milliseconds: 140), curve: Curves.easeOutCubic));
    }
    if (_hBodyCtrl.hasClients && cell.$2 < _colWidths.length) {
      var x = 0.0;
      for (var c = 0; c < cell.$2; c++) {
        x += _colWidths[c];
      }
      final targetX = (x - 80.0).clamp(0.0, _hBodyCtrl.position.maxScrollExtent);
      unawaited(_hBodyCtrl.animateTo(targetX, duration: const Duration(milliseconds: 140), curve: Curves.easeOutCubic));
    }
  }

  void _syncTable({bool resetSheet = false}) {
    final path = (widget.preview.filePath ?? '').trim();
    _loadedPath = path;
    if (resetSheet) {
      _sheetIndex = 0;
      _rowOffset = 0;
      _anchorCell = null;
      _focusCell = null;
      _inspectedCell = null;
    }
    if (path.isNotEmpty) {
      unawaited(_loadTable(path));
      unawaited(_loadRawSourceIfText(path));
    }
  }

  Future<void> _loadRawSourceIfText(String path) async {
    final ext = path.split('.').last.toLowerCase();
    if (ext != 'csv' && ext != 'tsv') return;
    try {
      final raw = await ref.read(workbenchProvider.notifier).readRemoteOrLocalBytes(path, maxBytes: 4 * 1024 * 1024);
      if (raw != null) {
        final txt = ziDecodeTextBytes(raw);
        if (txt != null && mounted && path == _loadedPath) {
          _sourceCtrl.text = txt;
          _sourceDirty = false;
          ref.read(workbenchProvider.notifier).updatePreview(
                (x) => x.copyWith(textContent: txt),
                sessionId: widget.sessionId,
                tabId: widget.preview.activeTabId,
              );
        }
      }
    } catch (_) {}
  }

  Future<void> _loadTable(String path) async {
    setState(() {
      _loading = true;
      _error = null;
      _inspectedCell = null;
    });
    try {
      final raw = await ref.read(workbenchProvider.notifier).readTablePreview(
            path,
            sheet: _sheetIndex,
            rowOffset: _rowOffset,
            rowLimit: _pageSize,
          );
      if (!mounted || path != _loadedPath) return;
      final payload = _TablePayload.fromMap(raw);
      final anchors = <(int, int), _TableMergeSpan>{};
      final covered = <(int, int)>{};
      for (final m in payload.merges) {
        anchors[(m.top, m.left)] = m;
        for (var r = m.top; r <= m.bottom; r++) {
          for (var c = m.left; c <= m.right; c++) {
            if (r != m.top || c != m.left) covered.add((r, c));
          }
        }
      }
      setState(() {
        _data = payload;
        _colWidths = List<double>.from(payload.colWidths);
        _mergeAnchors = anchors;
        _mergeCovered = covered;
        _loading = false;
      });
    } catch (e) {
      if (!mounted || path != _loadedPath) return;
      setState(() {
        _loading = false;
        _error = '$e';
      });
    }
  }

  Future<void> _saveSource() async {
    final path = _loadedPath;
    if (path.isEmpty) return;
    final ok = await ref.read(workbenchProvider.notifier).savePreviewCodeFile(
          path,
          _sourceCtrl.text,
          sessionId: widget.sessionId,
          tabId: widget.preview.activeTabId,
        );
    if (ok && mounted) {
      setState(() => _sourceDirty = false);
      await _loadTable(path);
    }
  }

  static String _colLetters(int index) {
    var n = index + 1;
    final buf = StringBuffer();
    while (n > 0) {
      final rem = (n - 1) % 26;
      buf.writeCharCode(65 + rem);
      n = (n - 1) ~/ 26;
    }
    return buf.toString().split('').reversed.join();
  }

  String _cellValueAt(int absRow, int col) {
    final d = _data;
    if (d == null) return '';
    final local = absRow - d.rowOffset;
    if (local < 0 || local >= d.rows.length) return '';
    final row = d.rows[local];
    return col < row.length ? row[col] : '';
  }

  ({int top, int left, int bottom, int right})? _selectionRect() {
    final a = _anchorCell;
    final b = _focusCell ?? a;
    if (a == null || b == null) return null;
    return (
      top: math.min(a.$1, b.$1),
      left: math.min(a.$2, b.$2),
      bottom: math.max(a.$1, b.$1),
      right: math.max(a.$2, b.$2),
    );
  }

  void _copySelection() {
    final rect = _selectionRect();
    if (rect == null || _data == null) return;
    final lines = <String>[];
    for (var r = rect.top; r <= rect.bottom; r++) {
      final cols = <String>[];
      for (var c = rect.left; c <= rect.right; c++) {
        cols.add(_cellValueAt(r, c).replaceAll('\t', ' ').replaceAll('\r\n', ' ').replaceAll('\n', ' '));
      }
      lines.add(cols.join('\t'));
    }
    Clipboard.setData(ClipboardData(text: lines.join('\n')));
    final count = (rect.bottom - rect.top + 1) * (rect.right - rect.left + 1);
    ref.read(workbenchProvider.notifier).showToast(count > 1 ? '已复制 $count 个单元格 (TSV)' : '已复制单元格内容');
  }

  String _selectionSummary(bool en) {
    final rect = _selectionRect();
    if (rect == null) return '';
    final coord = (rect.top == rect.bottom && rect.left == rect.right)
        ? '${_colLetters(rect.left)}${rect.top + 1}'
        : '${_colLetters(rect.left)}${rect.top + 1}:${_colLetters(rect.right)}${rect.bottom + 1}';
    if (rect.top == rect.bottom && rect.left == rect.right) return coord;
    var sum = 0.0;
    var numCount = 0;
    final total = (rect.bottom - rect.top + 1) * (rect.right - rect.left + 1);
    if (total <= 2500) {
      for (var r = rect.top; r <= rect.bottom; r++) {
        for (var c = rect.left; c <= rect.right; c++) {
          final v = double.tryParse(_cellValueAt(r, c).replaceAll(',', '').replaceAll('%', '').trim());
          if (v != null && v.isFinite) {
            sum += v;
            numCount++;
          }
        }
      }
    }
    if (numCount > 1) {
      final avg = sum / numCount;
      final sumStr = sum == sum.roundToDouble() ? '${sum.round()}' : sum.toStringAsFixed(2);
      return en
          ? '$coord · $total cells · SUM $sumStr · AVG ${avg.toStringAsFixed(2)}'
          : '$coord · $total 格 · 求和 $sumStr · 均值 ${avg.toStringAsFixed(2)}';
    }
    return en ? '$coord · $total cells' : '$coord · $total 单元格';
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final pr = widget.preview;
    final lang = ref.watch(themePrefsProvider.select((x) => x.language));
    final en = lang == 'en';
    final notifier = ref.read(workbenchProvider.notifier);
    final path = pr.filePath ?? '';
    final ext = pr.officeFormat.toLowerCase();
    final isTextDelimited = ext == 'csv' || ext == 'tsv';
    final mode = isTextDelimited ? pr.viewMode : PreviewViewMode.preview;

    return Focus(
      focusNode: _gridFocus,
      onKeyEvent: (_, ev) {
        if (ev is KeyDownEvent && HardwareKeyboard.instance.isControlPressed) {
          if (ev.logicalKey == LogicalKeyboardKey.keyF && path.isNotEmpty) {
            _openFind();
            return KeyEventResult.handled;
          }
          if (ev.logicalKey == LogicalKeyboardKey.keyC && mode == PreviewViewMode.preview) {
            _copySelection();
            return KeyEventResult.handled;
          }
          if (ev.logicalKey == LogicalKeyboardKey.keyS && isTextDelimited && mode != PreviewViewMode.preview) {
            unawaited(_saveSource());
            return KeyEventResult.handled;
          }
        }
        return KeyEventResult.ignored;
      },
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          _buildToolbar(p, pr, lang, en, notifier, path, isTextDelimited, mode),
          if (_findOpen && path.isNotEmpty)
            ZiPreviewFindBar(
              palette: p,
              language: lang,
              controller: _findCtrl,
              focusNode: _findFocus,
              matchIndex: _findMatchIdx,
              matchCount: _findMatches.length,
              caseSensitive: _findCase,
              onToggleCase: () {
                setState(() => _findCase = !_findCase);
                _recomputeTableFind();
              },
              onChanged: (_) => _recomputeTableFind(),
              onPrev: () => _stepTableFind(-1),
              onNext: () => _stepTableFind(1),
              onClose: () => setState(() => _findOpen = false),
            ),
          Expanded(
            child: path.isEmpty
                ? ziEmptyPanel(
                    palette: p,
                    leading: ZiIcon('table', size: 30, color: p.muted),
                    title: en ? 'Select an XLSX, CSV, or TSV spreadsheet' : '支持原生 XLSX 多表、合并单元格与 CSV/TSV 高速预览',
                    buttonLabel: en ? 'Open Table' : '选择本地表格',
                    onAction: widget.onPickDocument,
                  )
                : switch (mode) {
                    PreviewViewMode.source => _buildSourceEditor(p),
                    PreviewViewMode.split => ZiSplitResizableView(
                        ratio: pr.splitRatio,
                        palette: p,
                        onRatioChanged: (r) => notifier.updatePreview(
                          (x) => x.copyWith(splitRatio: r),
                          sessionId: widget.sessionId,
                          tabId: pr.activeTabId,
                        ),
                        first: _buildGridStage(p, en),
                        second: _buildSourceEditor(p),
                      ),
                    _ => _buildGridStage(p, en),
                  },
          ),
          if (_data != null && mode != PreviewViewMode.source) _buildFooter(p, en),
        ],
      ),
    );
  }

  Widget _buildToolbar(
    ZiDesignPalette p,
    PreviewState pr,
    String lang,
    bool en,
    WorkbenchNotifier notifier,
    String path,
    bool isTextDelimited,
    PreviewViewMode mode,
  ) {
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
      decoration: ziBottomLineDeco(p),
      child: Row(
        children: [
          ZiBadge(
            label: (_data?.format ?? pr.officeFormat).toUpperCase(),
            color: p.brand,
            backgroundColor: p.brandSoft,
            fontSize: 10.5,
            fontWeight: FontWeight.w700,
            padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
          ),
          const SizedBox(width: 8),
          Expanded(
            child: Text(
              pr.title.isNotEmpty ? pr.title : (en ? 'Table Preview' : '表格预览'),
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: TextStyle(fontSize: 12.2, fontWeight: FontWeight.w600, color: p.ink),
            ),
          ),
          if (_sourceDirty) ...[
            ZiBadge(
              label: en ? 'Modified' : '未保存',
              color: p.brand,
              backgroundColor: p.brandSoft,
              fontSize: 10.5,
              padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1.5),
            ),
            const SizedBox(width: 6),
          ],
          if (isTextDelimited) ...[
            ZiIconButton(
              icon: 'table',
              palette: p,
              size: 26,
              iconSize: 13.8,
              radius: 7,
              active: mode == PreviewViewMode.preview,
              tooltip: en ? 'Table View' : '表格视图',
              tooltipBelow: true,
              onTap: () => notifier.updatePreview(
                (x) => x.copyWith(viewMode: PreviewViewMode.preview, editMode: false, diffMode: false),
                sessionId: widget.sessionId,
                tabId: pr.activeTabId,
              ),
            ),
            const SizedBox(width: 2),
            ZiIconButton(
              icon: 'split-pane',
              palette: p,
              size: 26,
              iconSize: 13.8,
              radius: 7,
              active: mode == PreviewViewMode.split,
              tooltip: en ? 'Split Table & Source' : '分栏预览与编辑',
              tooltipBelow: true,
              onTap: () => notifier.updatePreview(
                (x) => x.copyWith(viewMode: PreviewViewMode.split, editMode: false, diffMode: false),
                sessionId: widget.sessionId,
                tabId: pr.activeTabId,
              ),
            ),
            const SizedBox(width: 2),
            ZiIconButton(
              icon: 'edit',
              palette: p,
              size: 26,
              iconSize: 13.8,
              radius: 7,
              active: mode == PreviewViewMode.source,
              tooltip: ZiStrings.tr(lang, 'preview.action.edit'),
              tooltipBelow: true,
              onTap: () => notifier.updatePreview(
                (x) => x.copyWith(viewMode: PreviewViewMode.source, editMode: true, diffMode: false),
                sessionId: widget.sessionId,
                tabId: pr.activeTabId,
              ),
            ),
            if (mode != PreviewViewMode.preview) ...[
              const SizedBox(width: 2),
              ZiIconButton(
                icon: 'save',
                palette: p,
                size: 26,
                iconSize: 13.8,
                radius: 7,
                active: _sourceDirty,
                enabled: _sourceDirty,
                tooltip: ZiStrings.tr(lang, 'preview.action.save'),
                tooltipBelow: true,
                onTap: _sourceDirty ? () => unawaited(_saveSource()) : null,
              ),
            ],
            Container(width: 1, height: 14, margin: const EdgeInsets.symmetric(horizontal: 5), color: p.line),
          ],
          ZiIconButton(
            icon: 'search',
            palette: p,
            size: 26,
            iconSize: 13.8,
            radius: 7,
            active: _findOpen,
            enabled: _data != null,
            tooltip: en ? 'Find in sheet (Ctrl+F)' : '在表格中查找 (Ctrl+F)',
            tooltipBelow: true,
            onTap: _data != null ? () => (_findOpen ? setState(() => _findOpen = false) : _openFind()) : null,
          ),
          const SizedBox(width: 2),
          ZiIconButton(
            icon: 'copy',
            palette: p,
            size: 26,
            iconSize: 13.8,
            radius: 7,
            enabled: _anchorCell != null,
            tooltip: en ? 'Copy selected cells (Ctrl+C)' : '复制选中区域 (Ctrl+C)',
            tooltipBelow: true,
            onTap: _anchorCell != null ? _copySelection : null,
          ),
          const SizedBox(width: 2),
          ZiIconButton(
            icon: 'refresh',
            palette: p,
            size: 26,
            iconSize: 13.8,
            radius: 7,
            enabled: path.isNotEmpty && !_loading,
            tooltip: ZiStrings.tr(lang, 'preview.action.reload'),
            tooltipBelow: true,
            onTap: path.isNotEmpty && !_loading ? () => unawaited(_loadTable(path)) : null,
          ),
          const SizedBox(width: 2),
          ZiIconButton(
            icon: 'folder-locate',
            palette: p,
            size: 26,
            iconSize: 13.8,
            radius: 7,
            enabled: path.isNotEmpty,
            tooltip: ZiStrings.tr(lang, 'preview.action.revealFolder'),
            tooltipBelow: true,
            onTap: path.isNotEmpty ? () => unawaited(ziRevealPreviewInFolder(ref, path)) : null,
          ),
          const SizedBox(width: 2),
          ZiIconButton(
            icon: 'up-right',
            palette: p,
            size: 26,
            iconSize: 13.8,
            radius: 7,
            enabled: path.isNotEmpty,
            tooltip: ZiStrings.tr(lang, 'preview.action.openExternal'),
            tooltipBelow: true,
            tooltipAlignEnd: true,
            onTap: path.isNotEmpty ? () => launchUrl(Uri.file(path)) : null,
          ),
        ],
      ),
    );
  }

  Widget _buildSourceEditor(ZiDesignPalette p) {
    final lineCount = math.max(1, '\n'.allMatches(_sourceCtrl.text).length + 1);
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
              child: ZiInteractiveEditableText(
                controller: _sourceCtrl,
                focusNode: _sourceFocus,
                maxLines: null,
                keyboardType: TextInputType.multiline,
                style: ZiTypography.mono(fontSize: 12.2, height: 1.58, color: p.ink),
                cursorColor: p.brand,
                backgroundCursorColor: p.brandSoft,
              ),
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildGridStage(ZiDesignPalette p, bool en) {
    if (_loading && _data == null) {
      return Center(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            ZiSpinIcon(size: 20, color: p.muted),
            const SizedBox(height: 10),
            Text(en ? 'Parsing spreadsheet…' : '正在解析工作表与单元格样式…', style: TextStyle(fontSize: 12.2, color: p.muted)),
          ],
        ),
      );
    }
    if (_error != null) {
      return Center(child: Text(_error!, style: TextStyle(fontSize: 12.4, color: p.danger)));
    }
    final d = _data;
    if (d == null || d.totalCols == 0 || d.rows.isEmpty) {
      return Center(child: Text(en ? 'Empty sheet' : '当前工作表为空', style: TextStyle(color: p.muted)));
    }

    final totalW = _colWidths.fold<double>(0.0, (a, b) => a + b);
    final sel = _selectionRect();

    return Stack(
      children: [
        Column(
          children: [
            // 冻结列头行
            SizedBox(
              height: _colHeaderH,
              child: Row(
                children: [
                  Container(
                    width: _rowHeaderW,
                    height: _colHeaderH,
                    alignment: Alignment.center,
                    decoration: BoxDecoration(
                      color: p.surface.withValues(alpha: p.isDark ? 0.65 : 0.92),
                      border: Border(right: BorderSide(color: p.line), bottom: BorderSide(color: p.line)),
                    ),
                    child: Text('#', style: ZiTypography.mono(fontSize: 10.5, color: p.muted)),
                  ),
                  Expanded(
                    child: SingleChildScrollView(
                      controller: _hHeadCtrl,
                      scrollDirection: Axis.horizontal,
                      physics: const NeverScrollableScrollPhysics(),
                      child: SizedBox(
                        width: totalW,
                        height: _colHeaderH,
                        child: Row(
                          children: [
                            for (var c = 0; c < d.totalCols; c++) _buildColHeaderCell(p, c, sel),
                          ],
                        ),
                      ),
                    ),
                  ),
                ],
              ),
            ),
            // 冻结行号列 + 虚拟化数据区
            Expanded(
              child: Row(
                children: [
                  SizedBox(
                    width: _rowHeaderW,
                    child: ListView.builder(
                      controller: _vNumCtrl,
                      physics: const NeverScrollableScrollPhysics(),
                      itemCount: d.rows.length,
                      itemExtent: _rowH,
                      itemBuilder: (_, localR) {
                        final absR = d.rowOffset + localR;
                        final inSel = sel != null && absR >= sel.top && absR <= sel.bottom;
                        return Container(
                          alignment: Alignment.centerRight,
                          padding: const EdgeInsets.only(right: 8),
                          decoration: BoxDecoration(
                            color: inSel
                                ? p.brandSoft.withValues(alpha: 0.75)
                                : p.surface.withValues(alpha: p.isDark ? 0.50 : 0.86),
                            border: Border(right: BorderSide(color: p.line), bottom: BorderSide(color: p.line.withValues(alpha: 0.65))),
                          ),
                          child: Text(
                            '${absR + 1}',
                            style: ZiTypography.mono(
                              fontSize: 10.6,
                              fontWeight: inSel ? FontWeight.w700 : FontWeight.w400,
                              color: inSel ? p.brand : p.muted,
                            ),
                          ),
                        );
                      },
                    ),
                  ),
                  Expanded(
                    child: RawScrollbar(
                      controller: _hBodyCtrl,
                      thumbVisibility: true,
                      thumbColor: p.muted.withValues(alpha: 0.35),
                      radius: const Radius.circular(4),
                      thickness: 6,
                      child: SingleChildScrollView(
                        controller: _hBodyCtrl,
                        scrollDirection: Axis.horizontal,
                        child: SizedBox(
                          width: totalW,
                          child: ListView.builder(
                            controller: _vBodyCtrl,
                            itemCount: d.rows.length,
                            itemExtent: _rowH,
                            itemBuilder: (_, localR) => _buildRow(p, d, localR, sel),
                          ),
                        ),
                      ),
                    ),
                  ),
                ],
              ),
            ),
          ],
        ),
        if (_inspectedCell != null) _buildCellInspector(p, en, _inspectedCell!),
      ],
    );
  }

  Widget _buildColHeaderCell(ZiDesignPalette p, int col, ({int top, int left, int bottom, int right})? sel) {
    final w = _colWidths[col];
    final inSel = sel != null && col >= sel.left && col <= sel.right;
    return Container(
      width: w,
      height: _colHeaderH,
      decoration: BoxDecoration(
        color: inSel ? p.brandSoft.withValues(alpha: 0.75) : p.surface.withValues(alpha: p.isDark ? 0.55 : 0.88),
        border: Border(right: BorderSide(color: p.line), bottom: BorderSide(color: p.line)),
      ),
      child: Stack(
        children: [
          Center(
            child: Text(
              _colLetters(col),
              style: ZiTypography.mono(
                fontSize: 10.8,
                fontWeight: inSel ? FontWeight.w700 : FontWeight.w600,
                color: inSel ? p.brand : p.muted,
              ),
            ),
          ),
          Positioned(
            right: 0,
            top: 0,
            bottom: 0,
            width: 7,
            child: MouseRegion(
              cursor: SystemMouseCursors.resizeColumn,
              child: GestureDetector(
                behavior: HitTestBehavior.translucent,
                onHorizontalDragUpdate: (det) {
                  setState(() {
                    _colWidths[col] = (_colWidths[col] + det.delta.dx).clamp(44.0, 520.0);
                  });
                },
                child: const SizedBox.expand(),
              ),
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildRow(
    ZiDesignPalette p,
    _TablePayload d,
    int localR,
    ({int top, int left, int bottom, int right})? sel,
  ) {
    final absR = d.rowOffset + localR;
    final rowData = d.rows[localR];
    final isHeaderRow = absR == 0;

    return Row(
      children: [
        for (var c = 0; c < d.totalCols; c++) ...[
          () {
            if (_mergeCovered.contains((absR, c))) {
              return SizedBox(width: _colWidths[c], height: _rowH);
            }
            final merge = _mergeAnchors[(absR, c)];
            var cellW = _colWidths[c];
            if (merge != null && merge.right > merge.left) {
              cellW = 0;
              for (var k = merge.left; k <= math.min(merge.right, d.totalCols - 1); k++) {
                cellW += _colWidths[k];
              }
            }
            final val = c < rowData.length ? rowData[c] : '';
            final isNumeric = !isHeaderRow && c < d.colNumeric.length && d.colNumeric[c];
            final inSel = sel != null && absR >= sel.top && absR <= sel.bottom && c >= sel.left && c <= sel.right;
            final isPrimary = _anchorCell == (absR, c);
            final stripeBg = isHeaderRow
                ? p.surface.withValues(alpha: p.isDark ? 0.55 : 0.78)
                : (localR.isOdd ? p.hover.withValues(alpha: 0.25) : null);

            final cell = GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTapDown: (_) {
                _gridFocus.requestFocus();
                final shift = HardwareKeyboard.instance.isShiftPressed;
                setState(() {
                  if (shift && _anchorCell != null) {
                    _focusCell = (absR, c);
                  } else {
                    _anchorCell = (absR, c);
                    _focusCell = (absR, c);
                    _draggingSelect = true;
                  }
                });
              },
              onTapUp: (_) => _draggingSelect = false,
              onDoubleTap: () {
                if (val.isNotEmpty) {
                  setState(() => _inspectedCell = (row: absR, col: c, text: val));
                }
              },
              child: MouseRegion(
                onEnter: (_) {
                  if (_draggingSelect) {
                    setState(() => _focusCell = (absR, c));
                  }
                },
                child: Container(
                  width: cellW,
                  height: _rowH,
                  alignment: isNumeric ? Alignment.centerRight : Alignment.centerLeft,
                  padding: const EdgeInsets.symmetric(horizontal: 8),
                  decoration: BoxDecoration(
                    color: inSel ? p.brandSoft.withValues(alpha: isPrimary ? 0.95 : 0.55) : stripeBg,
                    border: Border(
                      right: BorderSide(color: isPrimary ? p.brand : p.line.withValues(alpha: 0.7), width: isPrimary ? 1.5 : 0.7),
                      bottom: BorderSide(color: isPrimary ? p.brand : p.line.withValues(alpha: 0.7), width: isPrimary ? 1.5 : 0.7),
                      left: isPrimary ? BorderSide(color: p.brand, width: 1.5) : BorderSide.none,
                      top: isPrimary ? BorderSide(color: p.brand, width: 1.5) : BorderSide.none,
                    ),
                  ),
                  child: Text(
                    val.replaceAll('\n', ' '),
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: isNumeric
                        ? ZiTypography.mono(fontSize: 11.4, color: p.ink)
                        : TextStyle(
                            fontSize: 11.8,
                            fontWeight: isHeaderRow ? FontWeight.w600 : FontWeight.w400,
                            color: p.ink,
                          ),
                  ),
                ),
              ),
            );
            if (merge != null && merge.right > merge.left) {
              // 占据跨列宽度并在后续列跳过绘制
              c = math.min(merge.right, d.totalCols - 1);
            }
            return cell;
          }(),
        ],
      ],
    );
  }

  Widget _buildCellInspector(ZiDesignPalette p, bool en, ({int row, int col, String text}) cell) {
    final coord = '${_colLetters(cell.col)}${cell.row + 1}';
    return Positioned(
      right: 14,
      bottom: 14,
      child: ZiGlassPanel.fromPrefs(
        palette: p,
        prefs: ref.watch(themePrefsProvider),
        layer: ZiGlassLayer.popover,
        radius: 12,
        elevated: true,
        padding: const EdgeInsets.all(10),
        child: SizedBox(
          width: 300,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Row(
                children: [
                  ZiBadge(label: coord, color: p.brand, backgroundColor: p.brandSoft, fontSize: 10.5),
                  const Spacer(),
                  ZiIconButton(
                    icon: 'copy',
                    palette: p,
                    size: 24,
                    iconSize: 13,
                    tooltip: en ? 'Copy' : '复制',
                    onTap: () {
                      Clipboard.setData(ClipboardData(text: cell.text));
                      ref.read(workbenchProvider.notifier).showToast(en ? 'Copied cell' : '已复制单元格');
                    },
                  ),
                  ZiIconButton(
                    icon: 'close',
                    palette: p,
                    size: 24,
                    iconSize: 13,
                    onTap: () => setState(() => _inspectedCell = null),
                  ),
                ],
              ),
              const SizedBox(height: 6),
              ConstrainedBox(
                constraints: const BoxConstraints(maxHeight: 160),
                child: SingleChildScrollView(
                  child: ZiSelectableArea(
                    child: Text(cell.text, style: ZiTypography.mono(fontSize: 11.8, height: 1.5, color: p.ink)),
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }

  Widget _buildFooter(ZiDesignPalette p, bool en) {
    final d = _data!;
    final startRow = d.totalRows == 0 ? 0 : d.rowOffset + 1;
    final endRow = d.rowOffset + d.rows.length;
    final hasPrev = d.rowOffset > 0;
    final hasNext = endRow < d.totalRows;
    final summary = _selectionSummary(en);

    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
      decoration: ziTopLineDeco(p, color: p.surface.withValues(alpha: p.isDark ? 0.52 : 0.86)),
      child: Row(
        children: [
          if (d.sheetNames.length > 1)
            Expanded(
              child: SingleChildScrollView(
                scrollDirection: Axis.horizontal,
                child: Row(
                  children: [
                    for (var i = 0; i < d.sheetNames.length; i++) ...[
                      if (i > 0) const SizedBox(width: 4),
                      ZiButton(
                        label: d.sheetNames[i],
                        variant: ZiButtonVariant.chip,
                        selected: i == d.sheetIndex,
                        fontSize: 11,
                        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
                        palette: p,
                        onTap: () {
                          _sheetIndex = i;
                          _rowOffset = 0;
                          _anchorCell = null;
                          _focusCell = null;
                          unawaited(_loadTable(_loadedPath));
                        },
                      ),
                    ],
                  ],
                ),
              ),
            )
          else
            Expanded(
              child: Text(
                summary.isNotEmpty
                    ? summary
                    : (en ? 'Double-click any cell to inspect full text' : '拖拽或 Shift 选择区域，Ctrl+C 复制 TSV，双击查看完整内容'),
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: ZiTypography.mono(fontSize: 10.8, color: summary.isNotEmpty ? p.brand : p.muted),
              ),
            ),
          const SizedBox(width: 8),
          Text(
            '$startRow–$endRow / ${d.totalRows} ${en ? 'rows' : '行'} × ${d.totalCols} ${en ? 'cols' : '列'}',
            style: ZiTypography.mono(fontSize: 10.6, color: p.muted),
          ),
          if (d.totalRows > _pageSize) ...[
            const SizedBox(width: 6),
            ZiIconButton(
              icon: 'left',
              palette: p,
              size: 22,
              iconSize: 12,
              enabled: hasPrev && !_loading,
              onTap: hasPrev && !_loading
                  ? () {
                      _rowOffset = math.max(0, d.rowOffset - _pageSize);
                      unawaited(_loadTable(_loadedPath));
                    }
                  : null,
            ),
            ZiIconButton(
              icon: 'right',
              palette: p,
              size: 22,
              iconSize: 12,
              enabled: hasNext && !_loading,
              onTap: hasNext && !_loading
                  ? () {
                      _rowOffset = d.rowOffset + _pageSize;
                      unawaited(_loadTable(_loadedPath));
                    }
                  : null,
            ),
          ],
        ],
      ),
    );
  }
}

/// 轻量可拖拽分栏容器（左右分隔，双击恢复 48% 比例）。
class ZiSplitResizableView extends StatelessWidget {
  const ZiSplitResizableView({
    super.key,
    required this.ratio,
    required this.palette,
    required this.onRatioChanged,
    required this.first,
    required this.second,
  });

  final double ratio;
  final ZiDesignPalette palette;
  final ValueChanged<double> onRatioChanged;
  final Widget first;
  final Widget second;

  @override
  Widget build(BuildContext context) {
    final r = ratio.clamp(0.22, 0.78);
    return LayoutBuilder(
      builder: (context, constraints) {
        final w = math.max(120.0, constraints.maxWidth - 6.0);
        return Row(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            SizedBox(width: w * r, child: first),
            MouseRegion(
              cursor: SystemMouseCursors.resizeColumn,
              child: GestureDetector(
                behavior: HitTestBehavior.opaque,
                onDoubleTap: () => onRatioChanged(0.48),
                onHorizontalDragUpdate: (det) => onRatioChanged(((w * r + det.delta.dx) / w).clamp(0.22, 0.78)),
                child: Container(
                  width: 6,
                  alignment: Alignment.center,
                  color: palette.line.withValues(alpha: 0.25),
                  child: Container(width: 1.5, height: 28, color: palette.muted.withValues(alpha: 0.45)),
                ),
              ),
            ),
            Expanded(child: second),
          ],
        );
      },
    );
  }
}
