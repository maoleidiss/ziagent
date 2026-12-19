import 'dart:math' as math;

import 'package:flutter/widgets.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';

import 'ui_palette.dart';

final Expando<List<FileDiffView>> _toolDiffCache = Expando<List<FileDiffView>>('zi_tool_diffs');

/// O(1) 快速判定工具条目是否具备行级 Diff 预览（供折叠态跳过昂贵的 LCS 合成）。
bool ziToolHasDiffPreview(DisplayItem item) {
  for (final c in item.changes) {
    if (c.hunks.isNotEmpty) return true;
  }
  if (item.name == 'edit') {
    final a = item.arguments;
    return a['edits'] is List ||
        a.containsKey('old_text') ||
        a.containsKey('old_string') ||
        a.containsKey('new_text') ||
        a.containsKey('new_string');
  }
  if (item.name == 'write') return item.arguments.containsKey('content');
  return false;
}

/// 从工具调用条目提取用于行级对比的 `FileDiffView` 列表：
/// 优先使用后端真实 `changes[].hunks`，仅缺失时按 `edit`/`write` 参数合成并按条目引用缓存。
List<FileDiffView> ziDiffViewsForToolItem(DisplayItem item) {
  try {
    final cached = _toolDiffCache[item];
    if (cached != null) return cached;
  } on ArgumentError {
    // const DisplayItem 跳过 Expando 缓存
  }
  List<FileDiffView> result;
  if (item.changes.isNotEmpty) {
    final allHaveHunks = item.changes.every((c) => c.hunks.isNotEmpty);
    if (allHaveHunks) {
      result = item.changes;
    } else {
      final synth = item.changes.first.hunks.isEmpty ? _synthesizeHunksFromArgs(item.name, item.arguments) : null;
      result = List<FileDiffView>.unmodifiable([
        for (var i = 0; i < item.changes.length; i++)
          if (item.changes[i].hunks.isNotEmpty)
            item.changes[i]
          else if (i == 0 && synth != null)
            FileDiffView(
              path: item.changes[i].path,
              kind: item.changes[i].kind,
              added: item.changes[i].added > 0 ? item.changes[i].added : synth.added,
              removed: item.changes[i].removed > 0 ? item.changes[i].removed : synth.removed,
              hunks: synth.hunks,
            )
          else
            item.changes[i],
      ]);
    }
  } else if (item.name == 'edit' || item.name == 'write') {
    final synth = _synthesizeHunksFromArgs(item.name, item.arguments);
    result = synth != null ? List<FileDiffView>.unmodifiable([synth]) : const [];
  } else {
    result = const [];
  }
  try {
    _toolDiffCache[item] = result;
  } on ArgumentError {
    // ignore const instances
  }
  return result;
}

FileDiffView? _synthesizeHunksFromArgs(String name, Map<Object?, Object?> args) {
  if (args.isEmpty) return null;
  final path = cleanDisplayPath((args['path'] ?? args['file_path'] ?? '').toString());
  if (name == 'edit') {
    final hunks = <DiffHunkView>[];
    var add = 0, del = 0;
    void addPair(String oldStr, String newStr) {
      final h = ziSynthesizeLineHunk(oldStr, newStr);
      if (h == null) return;
      hunks.add(h);
      for (final l in h.lines) {
        if (l.kind == 'added') add++;
        if (l.kind == 'removed') del++;
      }
    }
    if (args['edits'] is List) {
      for (final e in (args['edits'] as List).whereType<Map>()) {
        addPair((e['old_text'] ?? e['old_string'] ?? '').toString(), (e['new_text'] ?? e['new_string'] ?? '').toString());
      }
    } else if (args.containsKey('old_text') || args.containsKey('old_string') || args.containsKey('new_text') || args.containsKey('new_string')) {
      addPair((args['old_text'] ?? args['old_string'] ?? '').toString(), (args['new_text'] ?? args['new_string'] ?? '').toString());
    }
    return hunks.isEmpty ? null : FileDiffView(path: path, kind: 'modified', added: add, removed: del, hunks: hunks);
  }
  if (name == 'write' && args.containsKey('content')) {
    final rawLines = (args['content'] ?? '').toString().replaceAll('\r\n', '\n').replaceAll('\r', '\n').split('\n');
    if (rawLines.isNotEmpty && rawLines.last.isEmpty) rawLines.removeLast();
    final capped = rawLines.length > 200 ? rawLines.sublist(0, 200) : rawLines;
    if (capped.isEmpty) return null;
    final lines = [for (final l in capped) DiffLineView(kind: 'added', text: l)];
    return FileDiffView(path: path, kind: 'created', added: rawLines.length, removed: 0, hunks: [DiffHunkView(oldStart: 1, oldCount: 0, newStart: 1, newCount: rawLines.length, lines: lines)]);
  }
  return null;
}

/// 轻量级行级 LCS Diff 合成（供缺失 `hunks` 的 `edit` 工具参数回退展示）。
DiffHunkView? ziSynthesizeLineHunk(String oldText, String newText) {
  final oldLines = oldText.replaceAll('\r\n', '\n').replaceAll('\r', '\n').split('\n');
  final newLines = newText.replaceAll('\r\n', '\n').replaceAll('\r', '\n').split('\n');
  if (oldLines.length * newLines.length > 36000) {
    final lines = [
      for (final l in oldLines.take(100)) DiffLineView(kind: 'removed', text: l),
      for (final l in newLines.take(100)) DiffLineView(kind: 'added', text: l),
    ];
    return DiffHunkView(oldStart: 1, oldCount: oldLines.length, newStart: 1, newCount: newLines.length, lines: lines);
  }
  final m = oldLines.length, n = newLines.length;
  final dp = List.generate(m + 1, (_) => List<int>.filled(n + 1, 0));
  for (var i = m - 1; i >= 0; i--) {
    for (var j = n - 1; j >= 0; j--) {
      dp[i][j] = oldLines[i] == newLines[j] ? dp[i + 1][j + 1] + 1 : math.max(dp[i + 1][j], dp[i][j + 1]);
    }
  }
  final out = <DiffLineView>[];
  var i = 0, j = 0;
  while (i < m && j < n) {
    if (oldLines[i] == newLines[j]) {
      out.add(DiffLineView(kind: 'same', text: oldLines[i++]));
      j++;
    } else if (dp[i + 1][j] >= dp[i][j + 1]) {
      out.add(DiffLineView(kind: 'removed', text: oldLines[i++]));
    } else {
      out.add(DiffLineView(kind: 'added', text: newLines[j++]));
    }
  }
  while (i < m) { out.add(DiffLineView(kind: 'removed', text: oldLines[i++])); }
  while (j < n) { out.add(DiffLineView(kind: 'added', text: newLines[j++])); }
  return out.isEmpty ? null : DiffHunkView(oldStart: 1, oldCount: m, newStart: 1, newCount: n, lines: out);
}

/// 跨端共享红/绿行级可折叠 Diff 对比视图（支持步骤详情、桌面右侧预览窗与移动端弹窗）。
class ZiLineDiffView extends StatefulWidget {
  const ZiLineDiffView({
    super.key,
    required this.files,
    required this.palette,
    this.fontScale = 1.0,
    this.compact = false,
    this.maxHeight,
    this.showFileHeaders = false,
    this.monoStyleBuilder,
    this.chevronBuilder,
    this.textSelectionWrapper,
  });

  final List<FileDiffView> files;
  final ZiUiPalette palette;
  final double fontScale;
  final bool compact, showFileHeaders;
  final double? maxHeight;
  final TextStyle Function({required double fontSize, FontWeight? fontWeight, required Color color, double? height})? monoStyleBuilder;
  final Widget Function(bool open, double size, Color color)? chevronBuilder;
  final Widget Function(Widget child)? textSelectionWrapper;

  @override
  State<ZiLineDiffView> createState() => _ZiLineDiffViewState();
}

class _ZiLineDiffViewState extends State<ZiLineDiffView> {
  final Set<String> _collapsed = {};

  TextStyle _mono(double size, Color color, {FontWeight? weight, double? height}) =>
      widget.monoStyleBuilder?.call(fontSize: size, fontWeight: weight, color: color, height: height) ??
      TextStyle(fontFamily: 'monospace', fontSize: size, fontWeight: weight, color: color, height: height);

  Widget _chev(bool open, Color color) =>
      widget.chevronBuilder?.call(open, 11.5, color) ?? Text(open ? '▾' : '▸', style: TextStyle(fontSize: 11, color: color));

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    if (!widget.files.any((f) => f.hunks.isNotEmpty)) return const SizedBox.shrink();
    final body = Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        for (var fi = 0; fi < widget.files.length; fi++)
          if (widget.files[fi].hunks.isNotEmpty) ...[
            if (widget.showFileHeaders || widget.files.length > 1) _buildFileHeader(widget.files[fi], p),
            for (var hi = 0; hi < widget.files[fi].hunks.length; hi++) _buildHunkBlock(fi, hi, widget.files[fi].hunks[hi], p),
          ],
      ],
    );
    return Container(
      decoration: BoxDecoration(
        color: p.resolvedPaper.withValues(alpha: p.isDark ? 0.52 : 0.78),
        borderRadius: BorderRadius.circular(widget.compact ? 7 : 10),
        border: Border.all(color: p.resolvedLine),
      ),
      clipBehavior: Clip.antiAlias,
      child: widget.maxHeight != null
          ? ConstrainedBox(constraints: BoxConstraints(maxHeight: widget.maxHeight!), child: SingleChildScrollView(child: body))
          : body,
    );
  }

  Widget _buildFileHeader(FileDiffView f, ZiUiPalette p) => Container(
        padding: EdgeInsets.symmetric(horizontal: widget.compact ? 8 : 11, vertical: 5),
        decoration: BoxDecoration(
          color: p.surface.withValues(alpha: p.isDark ? 0.55 : 0.72),
          border: Border(bottom: BorderSide(color: p.resolvedLine, width: 0.7)),
        ),
        child: Row(
          children: [
            Expanded(child: Text(f.path, maxLines: 1, overflow: TextOverflow.ellipsis, style: _mono((widget.compact ? 10.6 : 11.4) * widget.fontScale, p.fg, weight: FontWeight.w600))),
            if (f.added > 0) ...[const SizedBox(width: 8), Text('+${f.added}', style: _mono(10.5 * widget.fontScale, p.accentGreen, weight: FontWeight.w600))],
            if (f.removed > 0) ...[const SizedBox(width: 5), Text('-${f.removed}', style: _mono(10.5 * widget.fontScale, p.dangerRed, weight: FontWeight.w600))],
          ],
        ),
      );

  Widget _buildHunkBlock(int fi, int hi, DiffHunkView hunk, ZiUiPalette p) {
    final id = '$fi:$hi';
    final open = !_collapsed.contains(id);
    var add = 0, del = 0;
    for (final l in hunk.lines) {
      if (l.kind == 'added') add++;
      if (l.kind == 'removed') del++;
    }
    final fs = (widget.compact ? 10.6 : 11.6) * widget.fontScale;
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: () => setState(() {
            if (!_collapsed.remove(id)) _collapsed.add(id);
          }),
          child: Container(
            padding: EdgeInsets.symmetric(horizontal: widget.compact ? 8 : 10, vertical: widget.compact ? 4 : 5.5),
            decoration: BoxDecoration(
              color: p.accentBlue.withValues(alpha: p.isDark ? 0.10 : 0.065),
              border: Border(
                top: (fi > 0 || hi > 0) ? BorderSide(color: p.resolvedLine, width: 0.6) : BorderSide.none,
                bottom: open ? BorderSide(color: p.resolvedLine, width: 0.6) : BorderSide.none,
              ),
            ),
            child: Row(
              children: [
                _chev(open, p.fgMuted),
                const SizedBox(width: 5),
                Expanded(child: Text('@@ -${hunk.oldStart},${hunk.oldCount} +${hunk.newStart},${hunk.newCount} @@', maxLines: 1, overflow: TextOverflow.ellipsis, style: _mono(fs * 0.92, p.fgMuted, weight: FontWeight.w500))),
                if (add > 0) Text('+$add', style: _mono(fs * 0.90, p.accentGreen, weight: FontWeight.w600)),
                if (add > 0 && del > 0) const SizedBox(width: 5),
                if (del > 0) Text('-$del', style: _mono(fs * 0.90, p.dangerRed, weight: FontWeight.w600)),
              ],
            ),
          ),
        ),
        if (open) _buildHunkLines(hunk, p, fs),
      ],
    );
  }

  Widget _buildHunkLines(DiffHunkView hunk, ZiUiPalette p, double fs) {
    final rows = <_RenderedDiffRow>[];
    var oldNo = hunk.oldStart, newNo = hunk.newStart, idx = 0;
    final lines = hunk.lines;
    while (idx < lines.length) {
      if (lines[idx].kind == 'removed') {
        final delRun = <int>[], addRun = <int>[];
        while (idx < lines.length && lines[idx].kind == 'removed') { delRun.add(idx++); }
        while (idx < lines.length && lines[idx].kind == 'added') { addRun.add(idx++); }
        final paired = delRun.length == addRun.length && delRun.length <= 8;
        for (var k = 0; k < delRun.length; k++) {
          final txt = lines[delRun[k]].text;
          rows.add(_RenderedDiffRow('removed', oldNo++, null, txt, paired ? _inlineSpan(txt, lines[addRun[k]].text, isOld: true) : null));
        }
        for (var k = 0; k < addRun.length; k++) {
          final txt = lines[addRun[k]].text;
          rows.add(_RenderedDiffRow('added', null, newNo++, txt, paired ? _inlineSpan(lines[delRun[k]].text, txt, isOld: false) : null));
        }
      } else {
        final l = lines[idx++];
        rows.add(l.kind == 'added' ? _RenderedDiffRow('added', null, newNo++, l.text, null) : _RenderedDiffRow('same', oldNo++, newNo++, l.text, null));
      }
    }
    final maxLineNo = math.max(1, math.max(oldNo, newNo) - 1);
    final numWidth = math.max(26.0, ('$maxLineNo'.length * fs * 0.65) + 6);
    final delBg = p.dangerRed.withValues(alpha: p.isDark ? 0.14 : 0.10), delHi = p.dangerRed.withValues(alpha: p.isDark ? 0.30 : 0.24);
    final addBg = p.accentGreen.withValues(alpha: p.isDark ? 0.14 : 0.10), addHi = p.accentGreen.withValues(alpha: p.isDark ? 0.30 : 0.24);
    final gutterStyle = _mono(fs * 0.88, p.fgSubtle, height: 1.52);

    final linesCol = Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        for (final r in rows)
          Container(
            padding: EdgeInsets.symmetric(horizontal: widget.compact ? 6 : 8, vertical: 1.5),
            color: r.kind == 'removed' ? delBg : (r.kind == 'added' ? addBg : null),
            child: Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                SelectionContainer.disabled(
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      SizedBox(width: numWidth, child: Text((r.newNo ?? r.oldNo)?.toString() ?? '', textAlign: TextAlign.right, style: gutterStyle)),
                      const SizedBox(width: 7),
                      Text(r.kind == 'removed' ? '-' : (r.kind == 'added' ? '+' : ' '), style: _mono(fs, r.kind == 'removed' ? p.dangerRed : (r.kind == 'added' ? p.accentGreen : p.fgSubtle), weight: FontWeight.w700, height: 1.52)),
                      const SizedBox(width: 6),
                    ],
                  ),
                ),
                _buildCodeText(r, p, fs, r.kind == 'removed' ? delHi : addHi),
              ],
            ),
          ),
      ],
    );

    return LayoutBuilder(
      builder: (_, box) => SingleChildScrollView(
        scrollDirection: Axis.horizontal,
        child: ConstrainedBox(
          constraints: BoxConstraints(minWidth: box.maxWidth),
          child: IntrinsicWidth(child: widget.textSelectionWrapper?.call(linesCol) ?? linesCol),
        ),
      ),
    );
  }

  Widget _buildCodeText(_RenderedDiffRow r, ZiUiPalette p, double fs, Color hiBg) {
    final baseStyle = _mono(fs, p.fg, height: 1.52);
    final hi = r.highlightRange;
    if (hi == null || hi.start >= hi.end || hi.end > r.text.length) return Text(r.text.isEmpty ? ' ' : r.text, style: baseStyle, softWrap: false);
    return Text.rich(
      TextSpan(
        style: baseStyle,
        children: [
          if (hi.start > 0) TextSpan(text: r.text.substring(0, hi.start)),
          TextSpan(text: r.text.substring(hi.start, hi.end), style: TextStyle(backgroundColor: hiBg)),
          if (hi.end < r.text.length) TextSpan(text: r.text.substring(hi.end)),
        ],
      ),
      softWrap: false,
    );
  }

  ({int start, int end})? _inlineSpan(String oldStr, String newStr, {required bool isOld}) {
    if (oldStr == newStr) return null;
    final target = isOld ? oldStr : newStr;
    final minLen = math.min(oldStr.length, newStr.length);
    var prefix = 0, suffix = 0;
    while (prefix < minLen && oldStr.codeUnitAt(prefix) == newStr.codeUnitAt(prefix)) { prefix++; }
    while (suffix < minLen - prefix && oldStr.codeUnitAt(oldStr.length - 1 - suffix) == newStr.codeUnitAt(newStr.length - 1 - suffix)) { suffix++; }
    final end = target.length - suffix;
    return end <= prefix ? null : (start: prefix, end: end);
  }
}

class _RenderedDiffRow {
  const _RenderedDiffRow(this.kind, this.oldNo, this.newNo, this.text, this.highlightRange);
  final String kind;
  final int? oldNo, newNo;
  final String text;
  final ({int start, int end})? highlightRange;
}
