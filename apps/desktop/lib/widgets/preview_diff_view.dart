import 'dart:math' as math;

import 'package:flutter/widgets.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart' as ui;

import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'selectable_area.dart';
import 'zi_controls.dart';

String ziPreviewFileExt(PreviewState pr) {
  final path = (pr.filePath ?? '').trim();
  final idx = path.lastIndexOf('.');
  return (idx >= 0 && idx + 1 < path.length) ? path.substring(idx + 1).toLowerCase() : pr.language.trim().toLowerCase();
}

bool ziIsMarkdownPreview(PreviewState pr) {
  final ext = ziPreviewFileExt(pr);
  return ext == 'md' || ext == 'markdown' || ext == 'mdx';
}

bool ziIsPlainTextPreview(PreviewState pr) {
  final ext = ziPreviewFileExt(pr);
  return ext.isEmpty || ext == 'txt' || ext == 'text' || ext == 'log';
}

/// 散文类文件（小说/文字稿优先自动保存；代码/JSON 默认手动保存防误触改行为）。
bool ziIsProsePreview(PreviewState pr) {
  final ext = ziPreviewFileExt(pr);
  return ext == 'txt' || ext == 'text' || ext == 'log' || ext == 'md' || ext == 'markdown' || ext == 'mdx';
}

/// 自动保存是否生效：显式开关优先，未设置时散文类默认开、其余默认关。
bool ziPreviewAutoSaveEffective(PreviewState pr) => pr.autoSave ?? ziIsProsePreview(pr);

bool _isCjkRune(int r) =>
    (r >= 0x4E00 && r <= 0x9FFF) || (r >= 0x3400 && r <= 0x4DBF) || (r >= 0x3040 && r <= 0x30FF) || (r >= 0xAC00 && r <= 0xD7AF) || (r >= 0xF900 && r <= 0xFAFF);

/// 写作字数：CJK 每字计 1，拉丁/数字词组计 1，标点空白不计（状态栏用）。
int ziPreviewWordCount(String text) {
  var count = 0;
  var inWord = false;
  for (final r in text.runes) {
    if (_isCjkRune(r)) {
      count++;
      inWord = false;
    } else if ((r >= 0x30 && r <= 0x39) || (r >= 0x41 && r <= 0x5A) || (r >= 0x61 && r <= 0x7A) || r == 0x5F) {
      if (!inWord) count++;
      inWord = true;
    } else {
      inWord = false;
    }
  }
  return count;
}

/// 由光标偏移得到 1 基行列（供状态栏显示，offset 越界时钳制）。
(int line, int col) ziCursorLineCol(String text, int offset) {
  final o = offset.clamp(0, text.length);
  final upto = text.substring(0, o);
  final line = '\n'.allMatches(upto).length + 1;
  final lastNl = upto.lastIndexOf('\n');
  return (line, o - lastNl);
}

/// 桌面右侧预览窗按行虚拟化代码语法高亮视图（支持 50,000+ 行零卡顿、行号与查找匹配高亮）。
class ZiPreviewRichCodeBody extends StatefulWidget {
  const ZiPreviewRichCodeBody({
    super.key,
    required this.code,
    required this.language,
    required this.palette,
    this.scrollController,
    this.findQuery = '',
    this.caseSensitive = false,
    this.activeMatchLine,
  });

  final String code, language;
  final ZiDesignPalette palette;
  final ScrollController? scrollController;
  final String findQuery;
  final bool caseSensitive;
  final int? activeMatchLine;

  @override
  State<ZiPreviewRichCodeBody> createState() => _ZiPreviewRichCodeBodyState();
}

class _ZiPreviewRichCodeBodyState extends State<ZiPreviewRichCodeBody> {
  static const double _lineH = 20.0;
  late final ScrollController _ownV = ScrollController();
  final ScrollController _hCtrl = ScrollController();

  List<String> _lines = const [''];
  int _maxCols = 1;

  ScrollController get _vCtrl => widget.scrollController ?? _ownV;

  @override
  void initState() {
    super.initState();
    _recomputeLines();
  }

  @override
  void didUpdateWidget(covariant ZiPreviewRichCodeBody oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.code != widget.code) {
      _recomputeLines();
    }
    if (widget.activeMatchLine != null && widget.activeMatchLine != oldWidget.activeMatchLine) {
      _scrollToLine(widget.activeMatchLine!);
    }
  }

  @override
  void dispose() {
    _ownV.dispose();
    _hCtrl.dispose();
    super.dispose();
  }

  void _recomputeLines() {
    final normalized = widget.code.replaceAll('\r\n', '\n').replaceAll('\r', '\n');
    final split = normalized.split('\n');
    _lines = split.isEmpty ? const [''] : split;
    var maxLen = 1;
    for (final l in _lines) {
      if (l.length > maxLen) maxLen = l.length;
    }
    _maxCols = maxLen;
  }

  void _scrollToLine(int lineIdx) {
    if (!_vCtrl.hasClients) return;
    final target = (lineIdx * _lineH - 60.0).clamp(0.0, _vCtrl.position.maxScrollExtent);
    _vCtrl.animateTo(target, duration: const Duration(milliseconds: 140), curve: Curves.easeOutCubic);
  }

  List<InlineSpan> _highlightWithFind(String lineText, ZiDesignPalette p, bool activeLine) {
    final baseSpans = ui.ziHighlightCodeSpans(
      lineText.isEmpty ? ' ' : lineText,
      widget.language,
      isDark: p.isDark,
      pureBlack: p.presetId == 'pureBlack',
    );
    final q = widget.findQuery;
    if (q.isEmpty || lineText.isEmpty) return baseSpans;
    final hay = widget.caseSensitive ? lineText : lineText.toLowerCase();
    final needle = widget.caseSensitive ? q : q.toLowerCase();
    if (!hay.contains(needle)) return baseSpans;

    final out = <InlineSpan>[];
    var cursor = 0;
    final hiBg = activeLine ? p.brand.withValues(alpha: 0.36) : p.warn.withValues(alpha: 0.28);
    while (true) {
      final idx = hay.indexOf(needle, cursor);
      if (idx < 0) break;
      if (idx > cursor) out.add(TextSpan(text: lineText.substring(cursor, idx)));
      out.add(TextSpan(
        text: lineText.substring(idx, idx + needle.length),
        style: TextStyle(backgroundColor: hiBg, fontWeight: FontWeight.w700),
      ));
      cursor = idx + needle.length;
    }
    if (cursor < lineText.length) out.add(TextSpan(text: lineText.substring(cursor)));
    return out;
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final lineCount = _lines.length;
    final numWidth = math.max(40.0, ('$lineCount'.length * 8.0) + 18.0);
    final numStyle = ZiTypography.mono(fontSize: 11.4, height: 1.58, color: p.muted.withValues(alpha: 0.55));
    final codeStyle = ZiTypography.mono(fontSize: 12.2, height: 1.58, color: p.ink);
    final estCodeWidth = math.max(360.0, _maxCols * 7.6 + 48.0);

    return LayoutBuilder(
      builder: (_, box) {
        final contentWidth = math.max(box.maxWidth, numWidth + estCodeWidth);
        return RawScrollbar(
          controller: _hCtrl,
          thumbVisibility: contentWidth > box.maxWidth + 4,
          thumbColor: p.muted.withValues(alpha: 0.35),
          radius: const Radius.circular(4),
          thickness: 6,
          child: SingleChildScrollView(
            controller: _hCtrl,
            scrollDirection: Axis.horizontal,
            child: SizedBox(
              width: contentWidth,
              height: box.maxHeight,
              child: ListView.builder(
                controller: _vCtrl,
                padding: const EdgeInsets.symmetric(vertical: 10),
                itemExtent: _lineH,
                itemCount: lineCount,
                itemBuilder: (_, idx) {
                  final isActive = widget.activeMatchLine == idx;
                  return Container(
                    color: isActive ? p.brandSoft.withValues(alpha: 0.55) : null,
                    child: Row(
                      children: [
                        Container(
                          width: numWidth,
                          alignment: Alignment.centerRight,
                          padding: const EdgeInsets.only(right: 10),
                          decoration: BoxDecoration(border: Border(right: BorderSide(color: p.line))),
                          child: Text('${idx + 1}', style: numStyle),
                        ),
                        Expanded(
                          child: Padding(
                            padding: const EdgeInsets.symmetric(horizontal: 14),
                            child: ZiSelectableArea(
                              child: Text.rich(
                                TextSpan(style: codeStyle, children: _highlightWithFind(_lines[idx], p, isActive)),
                                maxLines: 1,
                                softWrap: false,
                                overflow: TextOverflow.clip,
                              ),
                            ),
                          ),
                        ),
                      ],
                    ),
                  );
                },
              ),
            ),
          ),
        );
      },
    );
  }
}

/// 桌面右侧预览窗行级红/绿可折叠 Diff 对比视图。
class ZiPreviewDiffBody extends StatelessWidget {
  const ZiPreviewDiffBody({super.key, required this.diff, required this.palette, required this.lang, this.onOpenRendered});

  final FileDiffView diff;
  final ZiDesignPalette palette;
  final String lang;
  final VoidCallback? onOpenRendered;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final kindLabel = switch (diff.kind) { 'created' => lang == 'en' ? 'Created' : '新建', 'deleted' => lang == 'en' ? 'Deleted' : '删除', _ => lang == 'en' ? 'Modified' : '修改' };
    final kindCol = switch (diff.kind) { 'created' => p.success, 'deleted' => p.danger, _ => p.brand };

    return SingleChildScrollView(
      padding: const EdgeInsets.all(14),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 7),
            margin: const EdgeInsets.only(bottom: 10),
            decoration: BoxDecoration(color: p.surface.withValues(alpha: p.isDark ? 0.50 : 0.78), borderRadius: BorderRadius.circular(9), border: Border.all(color: p.line)),
            child: Row(
              children: [
                ZiBadge(label: kindLabel, color: kindCol, backgroundColor: kindCol.withValues(alpha: 0.14), fontSize: 10.5, padding: const EdgeInsets.symmetric(horizontal: 6.5, vertical: 2)),
                const SizedBox(width: 8),
                Expanded(child: Text(diff.path, maxLines: 1, overflow: TextOverflow.ellipsis, style: ZiTypography.mono(fontSize: 11.4, fontWeight: FontWeight.w600, color: p.ink))),
                if (diff.added > 0) ...[const SizedBox(width: 8), Text('+${diff.added}', style: ZiTypography.mono(fontSize: 11.2, fontWeight: FontWeight.w700, color: p.success))],
                if (diff.removed > 0) ...[const SizedBox(width: 5), Text('-${diff.removed}', style: ZiTypography.mono(fontSize: 11.2, fontWeight: FontWeight.w700, color: p.danger))],
                if (onOpenRendered != null) ...[
                  const SizedBox(width: 8),
                  ZiIconButton(icon: 'eye', size: 24, iconSize: 13.5, radius: 6, palette: p, tooltip: lang == 'en' ? 'View rendered file' : '查看渲染预览', tooltipBelow: true, tooltipAlignEnd: true, onTap: onOpenRendered),
                ],
              ],
            ),
          ),
          if (diff.hunks.isNotEmpty)
            ui.ZiLineDiffView(
              files: [diff],
              palette: p.toUiPalette(),
              monoStyleBuilder: ({required double fontSize, FontWeight? fontWeight, required Color color, double? height}) => ZiTypography.mono(fontSize: fontSize, fontWeight: fontWeight, color: color, height: height),
              chevronBuilder: (open, size, color) => AnimatedRotation(turns: open ? 0.25 : 0.0, duration: const Duration(milliseconds: 140), child: ZiIcon('chevron', size: size, color: color)),
              textSelectionWrapper: (child) => ZiSelectableArea(child: child),
            )
          else
            Container(
              padding: const EdgeInsets.all(16),
              decoration: BoxDecoration(color: p.surface.withValues(alpha: p.isDark ? 0.35 : 0.65), borderRadius: BorderRadius.circular(10), border: Border.all(color: p.line)),
              child: ZiSelectableArea(child: Text(lang == 'en' ? 'Summary only (+${diff.added} / -${diff.removed}); no line-level hunks captured.' : '本次变更统计为 +${diff.added} / -${diff.removed}（暂无逐行差异块）。', style: TextStyle(fontSize: 12.2, color: p.muted))),
            ),
        ],
      ),
    );
  }
}
