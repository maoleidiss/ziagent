import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/gestures.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'mermaid_diagram.dart';
import 'ui_palette.dart';
import 'user_attachments.dart';

part 'rich_latex.dart';

/// 跨端共享零 WebView 原生 GFM Markdown + 多语言语法高亮 + 递归 LaTeX 数学公式渲染器。
/// - 支持标题、段落、流式围栏代码块、嵌套有序/无序/任务列表、列对齐表格、引用块；
/// - 内置 LRU 块缓存（`ziTrimMarkdownCache`）、行内代码/公式占位防串扰与货币 `$100` 守卫；
/// - 桌面端与手机/平板端单一实现，零重复解析。
class ZiRichMarkdown extends StatelessWidget {
  const ZiRichMarkdown({
    super.key,
    required this.data,
    required this.palette,
    this.fontScale = 1.0,
    this.streaming = false,
    this.onOpenUrl,
    this.onOpenAnchor,
    this.onOpenLocalPath,
    this.localPathExists,
    this.onOpenPathWithDefaultApp,
    this.onRevealLocalPath,
    this.onToggleTask,
    this.onCopyToast,
    this.loadImageBytes,
    this.onTapImage,
    this.monoStyleBuilder,
    this.copyBadgeBuilder,
    this.checkIconBuilder,
    this.horizontalScrollWrapper,
    this.showHorizontalScrollbars = false,
    this.footnotes,
  });

  final String data;
  final ZiUiPalette palette;
  final double fontScale;
  final bool streaming;
  final ValueChanged<String>? onOpenUrl;
  final ValueChanged<String>? onOpenAnchor;
  final ValueChanged<String>? onOpenLocalPath;
  /// 本地路径存在性同步核验（桌面端注入：真实存在才链接化，杜绝普通文字误判为目录）。
  final bool Function(String)? localPathExists;
  final ValueChanged<String>? onOpenPathWithDefaultApp;
  final ValueChanged<String>? onRevealLocalPath;
  final void Function(int taskIndex, bool nextChecked)? onToggleTask;
  final ValueChanged<String>? onCopyToast;
  final Future<Uint8List?> Function(String src)? loadImageBytes;
  final void Function(String src, String alt, Uint8List? bytes)? onTapImage;
  final Map<String, String>? footnotes;
  final TextStyle Function({
    required double fontSize,
    double? height,
    FontWeight? fontWeight,
    Color? color,
  })? monoStyleBuilder;
  final Widget Function({
    required String text,
    required String toast,
    required String idleLabel,
    required double fontSize,
    required bool darkSlate,
    required bool showIcon,
  })? copyBadgeBuilder;
  final Widget Function(Color color)? checkIconBuilder;
  final Widget Function(bool isHorizontalOverflowing, Widget child)? horizontalScrollWrapper;
  final bool showHorizontalScrollbars;

  TextStyle _mono({
    required double fontSize,
    double? height,
    FontWeight? fontWeight,
    Color? color,
  }) =>
      monoStyleBuilder?.call(
        fontSize: fontSize,
        height: height,
        fontWeight: fontWeight,
        color: color,
      ) ??
      TextStyle(
        fontFamily: 'monospace',
        fontSize: fontSize,
        height: height,
        fontWeight: fontWeight,
        color: color,
      );

  @override
  Widget build(BuildContext context) {
    final doc = _parseDocCached(data, streaming: streaming);
    final blocks = doc.blocks;
    final fnMap = footnotes ?? doc.footnotes;
    if (blocks.isEmpty && doc.footnotes.isEmpty) return const SizedBox.shrink();
    final showFootnotes = footnotes == null && doc.footnotes.isNotEmpty;
    final splitAt = streaming && doc.settledCount > 0 && doc.settledCount < blocks.length
        ? doc.settledCount
        : 0;
    if (splitAt > 0) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          RepaintBoundary(
            key: ValueKey('mdb_settled_$splitAt'),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              mainAxisSize: MainAxisSize.min,
              children: [
                for (var i = 0; i < splitAt; i++) ...[
                  if (i > 0) SizedBox(height: blocks[i].topSpacing * fontScale),
                  KeyedSubtree(
                    key: ValueKey('mdb_$i'),
                    child: _buildBlock(blocks[i], doc, fnMap),
                  ),
                ],
              ],
            ),
          ),
          for (var i = splitAt; i < blocks.length; i++) ...[
            SizedBox(height: blocks[i].topSpacing * fontScale),
            KeyedSubtree(
              key: ValueKey('mdb_$i'),
              child: _buildBlock(blocks[i], doc, fnMap),
            ),
          ],
          if (showFootnotes) ...[
            SizedBox(height: 12 * fontScale),
            _buildFootnotesSection(doc.footnotes),
          ],
        ],
      );
    }
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        for (var i = 0; i < blocks.length; i++) ...[
          if (i > 0) SizedBox(height: blocks[i].topSpacing * fontScale),
          KeyedSubtree(
            key: ValueKey('mdb_$i'),
            child: _buildBlock(blocks[i], doc, fnMap),
          ),
        ],
        if (showFootnotes) ...[
          SizedBox(height: 12 * fontScale),
          _buildFootnotesSection(doc.footnotes),
        ],
      ],
    );
  }

  Widget _buildBlock(_MdBlock b, _MdDoc doc, Map<String, String> fnMap) {
    final p = palette;
    final fs = 14.0 * fontScale;
    switch (b.kind) {
      case _MdBlockKind.heading:
        final size = switch (b.level) {
          1 => 19.0 * fontScale,
          2 => 17.0 * fontScale,
          3 => 15.0 * fontScale,
          _ => 14.0 * fontScale,
        };
        return Padding(
          padding: EdgeInsets.only(top: b.level <= 2 ? 4 : 2, bottom: 2),
          child: _buildInlineRich(
            b.text,
            TextStyle(
              fontSize: size,
              fontWeight: FontWeight.w700,
              height: 1.35,
              color: p.fg,
              letterSpacing: -0.22,
            ),
            fnMap: fnMap,
          ),
        );
      case _MdBlockKind.paragraph:
        return _buildInlineRich(
          b.text,
          TextStyle(fontSize: fs, height: 1.70, color: p.fg),
          fnMap: fnMap,
        );
      case _MdBlockKind.hr:
        return Container(
          height: 1,
          margin: const EdgeInsets.symmetric(vertical: 6),
          color: p.resolvedLine,
        );
      case _MdBlockKind.blockquote:
        final callout = _parseCalloutHeader(b.text);
        if (callout != null) {
          return _buildCalloutBlock(callout.kind, callout.title, callout.body, fnMap);
        }
        return Container(
          padding: const EdgeInsets.fromLTRB(11, 2, 2, 2),
          decoration: BoxDecoration(
            border: Border(
              left: BorderSide(
                color: p.fg.withValues(alpha: p.isDark ? 0.18 : 0.16),
                width: 1.5,
              ),
            ),
          ),
          child: DefaultTextStyle.merge(
            style: TextStyle(
              fontSize: 13.0 * fontScale,
              color: p.fg.withValues(alpha: p.isDark ? 0.80 : 0.78),
            ),
            child: ZiRichMarkdown(
              data: b.text,
              palette: p,
              fontScale: fontScale * 0.94,
              streaming: streaming,
              onOpenUrl: onOpenUrl,
              onOpenAnchor: onOpenAnchor,
              onOpenLocalPath: onOpenLocalPath,
              localPathExists: localPathExists,
              onOpenPathWithDefaultApp: onOpenPathWithDefaultApp,
              onRevealLocalPath: onRevealLocalPath,
              onCopyToast: onCopyToast,
              loadImageBytes: loadImageBytes,
              onTapImage: onTapImage,
              monoStyleBuilder: monoStyleBuilder,
              copyBadgeBuilder: copyBadgeBuilder,
              checkIconBuilder: checkIconBuilder,
              horizontalScrollWrapper: horizontalScrollWrapper,
              showHorizontalScrollbars: showHorizontalScrollbars,
              footnotes: fnMap,
            ),
          ),
        );
      case _MdBlockKind.details:
        return _DetailsDisclosureBlock(
          summary: b.lang,
          body: b.text,
          palette: p,
          fontScale: fontScale,
          streaming: streaming,
          onOpenUrl: onOpenUrl,
          onOpenAnchor: onOpenAnchor,
          onOpenLocalPath: onOpenLocalPath,
          localPathExists: localPathExists,
              onOpenPathWithDefaultApp: onOpenPathWithDefaultApp,
              onRevealLocalPath: onRevealLocalPath,
          onCopyToast: onCopyToast,
          loadImageBytes: loadImageBytes,
          onTapImage: onTapImage,
          monoStyleBuilder: monoStyleBuilder,
          copyBadgeBuilder: copyBadgeBuilder,
          checkIconBuilder: checkIconBuilder,
          horizontalScrollWrapper: horizontalScrollWrapper,
          showHorizontalScrollbars: showHorizontalScrollbars,
          footnotes: fnMap,
        );
      case _MdBlockKind.toc:
        return _buildInlineTocBlock(doc);
      case _MdBlockKind.codeFence:
        if (b.lang.trim().toLowerCase() == 'mermaid') {
          return ZiMermaidView(
            source: b.text,
            palette: p,
            fontScale: fontScale,
            streaming: streaming,
            onCopyToast: onCopyToast,
            copyBadgeBuilder: copyBadgeBuilder,
            codeFallbackBuilder: (src) => _CodeFenceBlock(
              lang: 'mermaid',
              code: src,
              palette: p,
              fontScale: fontScale,
              mono: _mono,
              copyBadgeBuilder: copyBadgeBuilder,
              onCopyToast: onCopyToast,
              horizontalScrollWrapper: horizontalScrollWrapper,
              showHorizontalScrollbar: showHorizontalScrollbars,
            ),
          );
        }
        final tree = ziParseDirTree(b.text, b.lang);
        if (tree != null) {
          return _DirTreeBlock(
            nodes: tree,
            code: b.text,
            lang: b.lang,
            palette: p,
            fontScale: fontScale,
            mono: _mono,
            copyBadgeBuilder: copyBadgeBuilder,
            onCopyToast: onCopyToast,
            horizontalScrollWrapper: horizontalScrollWrapper,
            showHorizontalScrollbar: showHorizontalScrollbars,
            onOpenLocalPath: onOpenLocalPath,
            onOpenPathWithDefaultApp: onOpenPathWithDefaultApp,
            onRevealLocalPath: onRevealLocalPath,
          );
        }
        return _CodeFenceBlock(
          lang: b.lang,
          code: b.text,
          palette: p,
          fontScale: fontScale,
          mono: _mono,
          copyBadgeBuilder: copyBadgeBuilder,
          onCopyToast: onCopyToast,
          horizontalScrollWrapper: horizontalScrollWrapper,
          showHorizontalScrollbar: showHorizontalScrollbars,
        );
      case _MdBlockKind.mathBlock:
        return _MathDisplayBlock(
          tex: b.text,
          palette: p,
          fontScale: fontScale,
          copyBadgeBuilder: copyBadgeBuilder,
          onCopyToast: onCopyToast,
          horizontalScrollWrapper: horizontalScrollWrapper,
          showHorizontalScrollbar: showHorizontalScrollbars,
        );
      case _MdBlockKind.image:
        return Align(
          alignment: Alignment.centerLeft,
          child: ZiMarkdownImageView(
            src: b.lang,
            alt: b.text,
            palette: p,
            fontScale: fontScale,
            block: true,
            loadBytes: loadImageBytes,
            onTapImage: onTapImage,
          ),
        );
      case _MdBlockKind.list:
        final counters = <int, int>{};
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            for (var i = 0; i < b.listItems.length; i++)
              _buildListItem(b.listItems[i], i, b.startIndex, counters, fs, p, fnMap),
          ],
        );
      case _MdBlockKind.table:
        return LayoutBuilder(
          builder: (context, box) {
            Widget tableCell(String text, TextStyle style, int c) {
              final align = c < b.tableAligns.length ? b.tableAligns[c] : 'left';
              return Padding(
                padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6.5),
                child: Align(
                  alignment: align == 'center'
                      ? Alignment.center
                      : (align == 'right' ? Alignment.centerRight : Alignment.centerLeft),
                  child: _buildInlineRich(
                    text,
                    style,
                    textAlign: align == 'center'
                        ? TextAlign.center
                        : (align == 'right' ? TextAlign.right : TextAlign.left),
                    fnMap: fnMap,
                  ),
                ),
              );
            }

            final table = Table(
              defaultColumnWidth: const IntrinsicColumnWidth(),
              children: [
                if (b.tableHeaders.isNotEmpty)
                  TableRow(
                    decoration: BoxDecoration(
                      color: p.fg.withValues(alpha: p.isDark ? 0.065 : 0.045),
                      border: Border(bottom: BorderSide(color: p.resolvedLine)),
                    ),
                    children: [
                      for (var c = 0; c < b.tableHeaders.length; c++)
                        tableCell(
                          b.tableHeaders[c],
                          TextStyle(
                            fontSize: 12.6 * fontScale,
                            fontWeight: FontWeight.w600,
                            color: p.fg,
                          ),
                          c,
                        ),
                    ],
                  ),
                for (var r = 0; r < b.tableRows.length; r++)
                  TableRow(
                    decoration: r < b.tableRows.length - 1
                        ? BoxDecoration(
                            border: Border(bottom: BorderSide(color: p.resolvedLine)),
                          )
                        : null,
                    children: [
                      for (var c = 0; c < b.tableHeaders.length; c++)
                        tableCell(
                          c < b.tableRows[r].length ? b.tableRows[r][c] : '',
                          TextStyle(
                            fontSize: 12.6 * fontScale,
                            height: 1.55,
                            color: p.fg,
                          ),
                          c,
                        ),
                    ],
                  ),
              ],
            );
            return Container(
              decoration: BoxDecoration(
                color: p.surface.withValues(alpha: p.isDark ? 0.42 : 0.78),
                borderRadius: BorderRadius.circular(10),
                border: Border.all(color: p.borderSoft),
              ),
              child: ClipRRect(
                borderRadius: BorderRadius.circular(9),
                child: _MarkdownHorizontalScroller(
                  wrapper: horizontalScrollWrapper,
                  showScrollbar: showHorizontalScrollbars,
                  palette: p,
                  showEdgeFade: true,
                  child: ConstrainedBox(
                    constraints: BoxConstraints(
                      minWidth: box.maxWidth.isFinite ? math.max(0.0, box.maxWidth - 2) : 0.0,
                    ),
                    child: table,
                  ),
                ),
              ),
            );
          },
        );
    }
  }

  Widget _buildCalloutBlock(
    String kind,
    String title,
    String body,
    Map<String, String> fnMap,
  ) {
    final p = palette;
    final dotColor = switch (kind) {
      'WARNING' => p.warnAmber.withValues(alpha: 0.85),
      'CAUTION' => p.dangerRed.withValues(alpha: 0.85),
      _ => p.fg.withValues(alpha: p.isDark ? 0.68 : 0.62),
    };
    final labelColor = switch (kind) {
      'CAUTION' => p.dangerRed.withValues(alpha: 0.88),
      'WARNING' => p.fg,
      _ => p.fg,
    };
    final label = title.isNotEmpty
        ? title
        : switch (kind) {
            'TIP' => 'TIP · 提示',
            'IMPORTANT' => 'IMPORTANT · 重要',
            'WARNING' => 'WARNING · 注意',
            'CAUTION' => 'CAUTION · 警告',
            _ => 'NOTE · 说明',
          };
    return Container(
      padding: const EdgeInsets.fromLTRB(11, 3, 2, 3),
      decoration: BoxDecoration(
        border: Border(
          left: BorderSide(
            color: p.fg.withValues(alpha: p.isDark ? 0.20 : 0.18),
            width: 1.5,
          ),
        ),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              Container(
                width: 5,
                height: 5,
                decoration: BoxDecoration(color: dotColor, shape: BoxShape.circle),
              ),
              const SizedBox(width: 6),
              Expanded(
                child: Text(
                  label,
                  style: TextStyle(
                    fontSize: 12.0 * fontScale,
                    fontWeight: FontWeight.w600,
                    color: labelColor,
                  ),
                ),
              ),
            ],
          ),
          if (body.trim().isNotEmpty) ...[
            const SizedBox(height: 5),
            ZiRichMarkdown(
              data: body,
              palette: p,
              fontScale: fontScale * 0.94,
              streaming: streaming,
              onOpenUrl: onOpenUrl,
              onOpenAnchor: onOpenAnchor,
              onOpenLocalPath: onOpenLocalPath,
              localPathExists: localPathExists,
              onOpenPathWithDefaultApp: onOpenPathWithDefaultApp,
              onRevealLocalPath: onRevealLocalPath,
              onCopyToast: onCopyToast,
              loadImageBytes: loadImageBytes,
              onTapImage: onTapImage,
              monoStyleBuilder: monoStyleBuilder,
              copyBadgeBuilder: copyBadgeBuilder,
              checkIconBuilder: checkIconBuilder,
              horizontalScrollWrapper: horizontalScrollWrapper,
              showHorizontalScrollbars: showHorizontalScrollbars,
              footnotes: fnMap,
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildInlineTocBlock(_MdDoc doc) {
    final p = palette;
    final headings = [
      for (final b in doc.blocks)
        if (b.kind == _MdBlockKind.heading) (level: b.level, text: b.text),
    ];
    if (headings.isEmpty) return const SizedBox.shrink();
    return Container(
      padding: const EdgeInsets.fromLTRB(12, 9, 12, 9),
      decoration: BoxDecoration(
        color: p.surface.withValues(alpha: p.isDark ? 0.45 : 0.80),
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: p.borderSoft),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Text(
            '目录 · Table of Contents',
            style: TextStyle(
              fontSize: 11.4 * fontScale,
              fontWeight: FontWeight.w700,
              color: p.fgMuted,
            ),
          ),
          const SizedBox(height: 5),
          for (final h in headings)
            GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTap: onOpenAnchor != null ? () => onOpenAnchor!(_headingSlug(h.text)) : null,
              child: Padding(
                padding: EdgeInsets.only(left: ((h.level - 1) * 12.0).clamp(0.0, 48.0), top: 2.5, bottom: 2.5),
                child: Text(
                  h.text,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(
                    fontSize: 12.2 * fontScale,
                    color: onOpenAnchor != null ? p.brand : p.fg,
                    decoration: onOpenAnchor != null ? TextDecoration.underline : null,
                    decorationColor: p.brand.withValues(alpha: 0.4),
                  ),
                ),
              ),
            ),
        ],
      ),
    );
  }

  Widget _buildFootnotesSection(Map<String, String> fnMap) {
    final p = palette;
    final entries = fnMap.entries.toList();
    return Container(
      padding: const EdgeInsets.only(top: 10),
      decoration: BoxDecoration(border: Border(top: BorderSide(color: p.resolvedLine))),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          for (var i = 0; i < entries.length; i++)
            Padding(
              padding: const EdgeInsets.only(bottom: 4),
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    '[${entries[i].key}] ',
                    style: TextStyle(
                      fontSize: 11.4 * fontScale,
                      fontWeight: FontWeight.w700,
                      color: p.brand,
                    ),
                  ),
                  Expanded(
                    child: _buildInlineRich(
                      entries[i].value,
                      TextStyle(fontSize: 11.8 * fontScale, height: 1.5, color: p.fgSecondary),
                      fnMap: fnMap,
                    ),
                  ),
                ],
              ),
            ),
        ],
      ),
    );
  }

  Widget _buildListItem(
    _MdListItem item,
    int idx,
    int rootStart,
    Map<int, int> counters,
    double fs,
    ZiUiPalette p,
    Map<String, String> fnMap,
  ) {
    final lvl = item.indentLevel.clamp(0, 4);
    if (item.ordered) {
      counters[lvl] = (counters[lvl] ?? (lvl == 0 ? rootStart - 1 : 0)) + 1;
    }
    final bullet = switch (lvl % 3) {
      0 => '•',
      1 => '◦',
      _ => '▪',
    };
    final canToggle = item.taskChecked != null && item.taskIndex != null && onToggleTask != null;
    Widget checkboxBox = Container(
      width: 15,
      height: 15,
      decoration: BoxDecoration(
        borderRadius: BorderRadius.circular(4),
        color: item.taskChecked == true ? p.brand : const Color(0x00000000),
        border: Border.all(
          color: item.taskChecked == true ? p.brand : p.fgMuted.withValues(alpha: 0.7),
          width: 1.4,
        ),
      ),
      child: item.taskChecked == true
          ? Center(
              child: checkIconBuilder?.call(p.resolvedBrandOn) ??
                  Text(
                    '✓',
                    style: TextStyle(
                      fontSize: 10,
                      height: 1.0,
                      fontWeight: FontWeight.w800,
                      color: p.resolvedBrandOn,
                    ),
                  ),
            )
          : null,
    );
    if (canToggle) {
      checkboxBox = MouseRegion(
        cursor: SystemMouseCursors.click,
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: () => onToggleTask!(item.taskIndex!, !(item.taskChecked!)),
          child: checkboxBox,
        ),
      );
    }

    return Padding(
      padding: EdgeInsets.only(top: idx == 0 ? 0 : 3.5, left: lvl * 18.0 * fontScale),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          SizedBox(
            width: item.ordered
                ? 24 * fontScale
                : (item.taskChecked != null ? 22 * fontScale : 18 * fontScale),
            child: item.taskChecked != null
                ? Padding(
                    padding: EdgeInsets.only(top: 4 * fontScale),
                    child: Align(alignment: Alignment.centerLeft, child: checkboxBox),
                  )
                : Text(
                    item.ordered ? '${counters[lvl]}.' : bullet,
                    style: TextStyle(
                      fontSize: fs,
                      fontWeight: item.ordered ? FontWeight.w500 : FontWeight.w700,
                      color: p.fgMuted,
                      height: 1.66,
                    ),
                  ),
          ),
          Expanded(
            child: _buildInlineRich(
              item.text,
              TextStyle(
                fontSize: fs,
                height: 1.66,
                color: item.taskChecked == true ? p.fgMuted : p.fg,
                decoration:
                    item.taskChecked == true ? TextDecoration.lineThrough : null,
              ),
              fnMap: fnMap,
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildInlineRich(
    String text,
    TextStyle base, {
    TextAlign textAlign = TextAlign.start,
    Map<String, String> fnMap = const {},
  }) =>
      _ManagedRichText(
        text: text,
        base: base,
        palette: palette,
        fontScale: fontScale,
        textAlign: textAlign,
        onOpenUrl: onOpenUrl,
        onOpenAnchor: onOpenAnchor,
        onOpenLocalPath: onOpenLocalPath,
        localPathExists: localPathExists,
              onOpenPathWithDefaultApp: onOpenPathWithDefaultApp,
              onRevealLocalPath: onRevealLocalPath,
        onCopyToast: onCopyToast,
        loadImageBytes: loadImageBytes,
        onTapImage: onTapImage,
        footnotes: fnMap,
        mono: _mono,
      );
}

class _DetailsDisclosureBlock extends StatefulWidget {
  const _DetailsDisclosureBlock({
    required this.summary,
    required this.body,
    required this.palette,
    required this.fontScale,
    required this.streaming,
    this.onOpenUrl,
    this.onOpenAnchor,
    this.onOpenLocalPath,
    this.localPathExists,
    this.onOpenPathWithDefaultApp,
    this.onRevealLocalPath,
    this.onCopyToast,
    this.loadImageBytes,
    this.onTapImage,
    this.monoStyleBuilder,
    this.copyBadgeBuilder,
    this.checkIconBuilder,
    this.horizontalScrollWrapper,
    this.showHorizontalScrollbars = false,
    this.footnotes = const {},
  });

  final String summary, body;
  final ZiUiPalette palette;
  final double fontScale;
  final bool streaming;
  final ValueChanged<String>? onOpenUrl, onOpenAnchor, onOpenLocalPath, onCopyToast;
  final bool Function(String)? localPathExists;
  final ValueChanged<String>? onOpenPathWithDefaultApp, onRevealLocalPath;
  final Future<Uint8List?> Function(String src)? loadImageBytes;
  final void Function(String src, String alt, Uint8List? bytes)? onTapImage;
  final TextStyle Function({required double fontSize, double? height, FontWeight? fontWeight, Color? color})? monoStyleBuilder;
  final Widget Function({required String text, required String toast, required String idleLabel, required double fontSize, required bool darkSlate, required bool showIcon})? copyBadgeBuilder;
  final Widget Function(Color color)? checkIconBuilder;
  final Widget Function(bool isHorizontalOverflowing, Widget child)? horizontalScrollWrapper;
  final bool showHorizontalScrollbars;
  final Map<String, String> footnotes;

  @override
  State<_DetailsDisclosureBlock> createState() => _DetailsDisclosureBlockState();
}

class _DetailsDisclosureBlockState extends State<_DetailsDisclosureBlock> {
  bool _expanded = false;

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    return Container(
      decoration: BoxDecoration(
        color: p.surface.withValues(alpha: p.isDark ? 0.42 : 0.78),
        borderRadius: BorderRadius.circular(9),
        border: Border.all(color: p.borderSoft),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          MouseRegion(
            cursor: SystemMouseCursors.click,
            child: GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTap: () => setState(() => _expanded = !_expanded),
              child: Padding(
                padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 8),
                child: Row(
                  children: [
                    Text(
                      _expanded ? '▾' : '▸',
                      style: TextStyle(fontSize: 12.0 * widget.fontScale, fontWeight: FontWeight.w700, color: p.brand),
                    ),
                    const SizedBox(width: 7),
                    Expanded(
                      child: Text(
                        widget.summary.isNotEmpty ? widget.summary : '详细信息',
                        style: TextStyle(fontSize: 13.0 * widget.fontScale, fontWeight: FontWeight.w600, color: p.fg),
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
          if (_expanded && widget.body.trim().isNotEmpty)
            Container(
              padding: const EdgeInsets.fromLTRB(12, 6, 12, 10),
              decoration: BoxDecoration(border: Border(top: BorderSide(color: p.resolvedLine))),
              child: ZiRichMarkdown(
                data: widget.body,
                palette: p,
                fontScale: widget.fontScale * 0.95,
                streaming: widget.streaming,
                onOpenUrl: widget.onOpenUrl,
                onOpenAnchor: widget.onOpenAnchor,
                onOpenLocalPath: widget.onOpenLocalPath,
                localPathExists: widget.localPathExists,
                onOpenPathWithDefaultApp: widget.onOpenPathWithDefaultApp,
                onRevealLocalPath: widget.onRevealLocalPath,
                onCopyToast: widget.onCopyToast,
                loadImageBytes: widget.loadImageBytes,
                onTapImage: widget.onTapImage,
                monoStyleBuilder: widget.monoStyleBuilder,
                copyBadgeBuilder: widget.copyBadgeBuilder,
                checkIconBuilder: widget.checkIconBuilder,
                horizontalScrollWrapper: widget.horizontalScrollWrapper,
                showHorizontalScrollbars: widget.showHorizontalScrollbars,
                footnotes: widget.footnotes,
              ),
            ),
        ],
      ),
    );
  }
}

class _ManagedRichText extends StatefulWidget {
  const _ManagedRichText({
    required this.text,
    required this.base,
    required this.palette,
    required this.fontScale,
    required this.mono,
    this.textAlign = TextAlign.start,
    this.onOpenUrl,
    this.onOpenAnchor,
    this.onOpenLocalPath,
    this.localPathExists,
    this.onOpenPathWithDefaultApp,
    this.onRevealLocalPath,
    this.onCopyToast,
    this.loadImageBytes,
    this.onTapImage,
    this.footnotes = const {},
  });

  final String text;
  final TextStyle base;
  final ZiUiPalette palette;
  final double fontScale;
  final TextAlign textAlign;
  final ValueChanged<String>? onOpenUrl;
  final ValueChanged<String>? onOpenAnchor;
  final ValueChanged<String>? onOpenLocalPath;
  final bool Function(String)? localPathExists;
  final ValueChanged<String>? onOpenPathWithDefaultApp;
  final ValueChanged<String>? onRevealLocalPath;
  final ValueChanged<String>? onCopyToast;
  final Future<Uint8List?> Function(String src)? loadImageBytes;
  final void Function(String src, String alt, Uint8List? bytes)? onTapImage;
  final Map<String, String> footnotes;
  final TextStyle Function({
    required double fontSize,
    double? height,
    FontWeight? fontWeight,
    Color? color,
  }) mono;

  @override
  State<_ManagedRichText> createState() => _ManagedRichTextState();
}

class _ManagedRichTextState extends State<_ManagedRichText> {
  final List<TapGestureRecognizer> _recognizers = [];
  List<InlineSpan>? _cachedSpans;

  void _clearRecognizers() {
    for (final r in _recognizers) {
      r.dispose();
    }
    _recognizers.clear();
  }

  void _rebuildSpans() {
    _clearRecognizers();
    _cachedSpans = _parseInlineSpans(
      widget.text,
      widget.base,
      widget.palette,
      widget.fontScale,
      _recognizers,
      widget.onOpenUrl,
      widget.onOpenAnchor,
      widget.onOpenLocalPath,
      widget.onCopyToast,
      widget.loadImageBytes,
      widget.onTapImage,
      widget.footnotes,
      widget.mono,
      widget.localPathExists,
    );
  }

  @override
  void initState() {
    super.initState();
    _rebuildSpans();
  }

  @override
  void didUpdateWidget(covariant _ManagedRichText oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.text != widget.text ||
        oldWidget.base != widget.base ||
        oldWidget.fontScale != widget.fontScale ||
        oldWidget.palette.presetId != widget.palette.presetId ||
        oldWidget.palette.fg != widget.palette.fg ||
        oldWidget.palette.brand != widget.palette.brand ||
        oldWidget.footnotes.length != widget.footnotes.length ||
        (oldWidget.onOpenUrl == null) != (widget.onOpenUrl == null) ||
        (oldWidget.onOpenAnchor == null) != (widget.onOpenAnchor == null) ||
        (oldWidget.onOpenLocalPath == null) != (widget.onOpenLocalPath == null) ||
        (oldWidget.localPathExists == null) != (widget.localPathExists == null) ||
        (oldWidget.loadImageBytes == null) != (widget.loadImageBytes == null) ||
        (oldWidget.onTapImage == null) != (widget.onTapImage == null)) {
      _rebuildSpans();
    }
  }

  @override
  void dispose() {
    _clearRecognizers();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Text.rich(
        TextSpan(style: widget.base, children: _cachedSpans ?? const []),
        textAlign: widget.textAlign,
      );
}

class _CodeFenceBlock extends StatelessWidget {
  const _CodeFenceBlock({
    required this.lang,
    required this.code,
    required this.palette,
    required this.fontScale,
    required this.mono,
    this.copyBadgeBuilder,
    this.onCopyToast,
    this.horizontalScrollWrapper,
    this.showHorizontalScrollbar = false,
  });

  final String lang;
  final String code;
  final ZiUiPalette palette;
  final double fontScale;
  final TextStyle Function({
    required double fontSize,
    double? height,
    FontWeight? fontWeight,
    Color? color,
  }) mono;
  final Widget Function({
    required String text,
    required String toast,
    required String idleLabel,
    required double fontSize,
    required bool darkSlate,
    required bool showIcon,
  })? copyBadgeBuilder;
  final ValueChanged<String>? onCopyToast;
  final Widget Function(bool isHorizontalOverflowing, Widget child)? horizontalScrollWrapper;
  final bool showHorizontalScrollbar;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final pureBlack = p.presetId == 'pureBlack';
    final cardBg = p.isDark
        ? (pureBlack
            ? const Color(0xCC111113)
            : Color.alphaBlend(p.fg.withValues(alpha: 0.032), p.surface.withValues(alpha: 0.74)))
        : Color.alphaBlend(p.fg.withValues(alpha: 0.022), p.surface.withValues(alpha: 0.88));
    final headerBg = p.fg.withValues(alpha: p.isDark ? 0.042 : 0.030);
    final headerLine = p.resolvedLine.withValues(alpha: p.isDark ? 0.72 : 0.65);
    final codeColor = p.isDark
        ? (pureBlack ? const Color(0xFFE5E5E5) : p.fg)
        : p.fg;
    return Container(
      width: double.infinity,
      decoration: BoxDecoration(
        color: cardBg,
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: p.borderSoft),
      ),
      child: ClipRRect(
        borderRadius: BorderRadius.circular(9),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 5),
              decoration: BoxDecoration(
                color: headerBg,
                border: Border(bottom: BorderSide(color: headerLine)),
              ),
              child: Row(
                children: [
                  Text(
                    lang.isEmpty ? 'text' : lang,
                    style: mono(
                      fontSize: 10.6 * fontScale,
                      fontWeight: FontWeight.w600,
                      color: p.fgMuted,
                    ),
                  ),
                  const Spacer(),
                  copyBadgeBuilder?.call(
                        text: code,
                        toast: '已复制代码',
                        idleLabel: 'Copy',
                        fontSize: 10.2 * fontScale,
                        darkSlate: p.isDark,
                        showIcon: true,
                      ) ??
                      GestureDetector(
                        onTap: () {
                          Clipboard.setData(ClipboardData(text: code));
                          onCopyToast?.call('已复制代码');
                        },
                        child: Padding(
                          padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 1),
                          child: Text(
                            'Copy',
                            style: TextStyle(
                              fontSize: 10.6 * fontScale,
                              fontWeight: FontWeight.w600,
                              color: p.fgSecondary,
                            ),
                          ),
                        ),
                      ),
                ],
              ),
            ),
            _MarkdownHorizontalScroller(
              wrapper: horizontalScrollWrapper,
              showScrollbar: showHorizontalScrollbar,
              palette: p,
              darkSurface: p.isDark,
              padding: const EdgeInsets.fromLTRB(12, 10, 12, 10),
              child: Text.rich(
                TextSpan(
                  style: mono(
                    fontSize: 12.2 * fontScale,
                    height: 1.62,
                    color: codeColor,
                  ),
                  children: ziHighlightCodeSpans(code, lang, isDark: p.isDark, pureBlack: pureBlack),
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

/// 目录树解析节点：depth 从 0 起；relPath 为自根连接的相对路径（斜杠分隔，含根段）。
typedef ZiDirTreeNode = ({
  int depth,
  String label,
  String annotation,
  String relPath,
  String prefix,
  bool isDir,
});

/// 将围栏代码块识别为目录树时返回节点列表，否则返回 null（按普通代码块渲染）。
/// 保守判定：仅空/text/tree 等语言围栏；树形符号至少 2 行，或纯缩进清单每行都像路径。
List<ZiDirTreeNode>? ziParseDirTree(String code, String lang) {
  final normLang = lang.trim().toLowerCase();
  if (!{'', 'text', 'txt', 'tree', 'dir', 'directory', 'folder'}.contains(normLang)) return null;
  final rawLines = [for (final l in code.split('\n')) l.replaceAll('\r', '')].where((l) => l.trim().isNotEmpty).toList();
  if (rawLines.length < 3) return null;

  final branchRe = RegExp(r'^([ \t│|]*)(├──|└──|──)?\s*(.*)$');
  final parsed = <({int indentWidth, bool hasBranch, String prefix, String label, String annotation, bool trailingSlash})>[];
  var branchLines = 0;
  for (final line in rawLines) {
    final m = branchRe.firstMatch(line);
    if (m == null) return null;
    final indent = m.group(1) ?? '';
    final branch = m.group(2);
    if (branch != null) branchLines++;
    var rest = (m.group(3) ?? '').trim();
    if (rest.isEmpty) return null;
    if (rest.contains('{') || rest.contains('}') || rest.contains('=>') || rest.contains('()')) return null;
    var annotation = '';
    final hashIdx = rest.indexOf(' #');
    if (hashIdx > 0) {
      annotation = rest.substring(hashIdx + 2).trim();
      rest = rest.substring(0, hashIdx).trim();
    } else {
      final parts = rest.split(RegExp(r'\s{2,}'));
      if (parts.length > 1) {
        annotation = parts.skip(1).join(' ').trim();
        rest = parts.first.trim();
      }
    }
    if (rest.isEmpty) return null;
    final indentWidth = indent.replaceAll('│', ' ').replaceAll('|', ' ').replaceAll('\t', '    ').length;
    final prefix = branch != null ? '$indent$branch ' : indent;
    parsed.add((
      indentWidth: indentWidth,
      hasBranch: branch != null,
      prefix: prefix,
      label: rest,
      annotation: annotation,
      trailingSlash: rest.endsWith('/') || rest.endsWith('\\'),
    ));
  }

  bool pathLike(String label) =>
      label.contains('/') ||
      label.contains('\\') ||
      label.endsWith('/') ||
      RegExp(r'\.[A-Za-z0-9]{1,10}$').hasMatch(label);

  if (branchLines < 2) {
    if (!parsed.every((p) => pathLike(p.label))) return null;
    final withSep = parsed.where((p) => p.label.contains('/') || p.label.contains('\\')).length;
    if (withSep < 2 && !parsed.any((p) => p.indentWidth > 0)) return null;
  }

  final hasRoot = !parsed.first.hasBranch;
  var unit = 4;
  for (final p in parsed) {
    if (p.indentWidth > 0 && p.indentWidth < unit) unit = p.indentWidth;
  }
  if (unit <= 0) unit = 4;
  if (unit > 4) unit = 4;

  final stack = <String>[];
  final temp = <({int depth, String label, String annotation, String relPath, String prefix, bool trailingSlash})>[];
  var prevDepth = -1;
  for (var i = 0; i < parsed.length; i++) {
    final p = parsed[i];
    var depth = (p.indentWidth / unit).round();
    if (p.hasBranch && hasRoot) depth += 1;
    if (i == 0) depth = 0;
    if (depth > prevDepth + 1) depth = prevDepth + 1;
    if (depth < 0) depth = 0;
    prevDepth = depth;
    final clean = p.label.replaceAll('\\', '/').replaceAll(RegExp(r'/$'), '');
    final segments = [for (final s in clean.split('/')) if (s.trim().isNotEmpty && s.trim() != '.') s.trim()];
    while (stack.length > depth) {
      stack.removeLast();
    }
    while (stack.length < depth) {
      stack.add('');
    }
    stack.add(segments.join('/'));
    final relPath = stack.where((s) => s.isNotEmpty).join('/');
    temp.add((depth: depth, label: p.label, annotation: p.annotation, relPath: relPath, prefix: p.prefix, trailingSlash: p.trailingSlash));
  }
  return [
    for (var i = 0; i < temp.length; i++)
      (
        depth: temp[i].depth,
        label: temp[i].label,
        annotation: temp[i].annotation,
        relPath: temp[i].relPath,
        prefix: temp[i].prefix,
        isDir: temp[i].trailingSlash || (i + 1 < temp.length && temp[i + 1].depth > temp[i].depth),
      ),
  ];
}

/// 目录结构专用渲染：层级分明、可点击定位、右键菜单（预览/默认应用打开/跳转目录/复制路径）。
class _DirTreeBlock extends StatelessWidget {
  const _DirTreeBlock({
    required this.nodes,
    required this.code,
    required this.lang,
    required this.palette,
    required this.fontScale,
    required this.mono,
    this.copyBadgeBuilder,
    this.onCopyToast,
    this.horizontalScrollWrapper,
    this.showHorizontalScrollbar = false,
    this.onOpenLocalPath,
    this.onOpenPathWithDefaultApp,
    this.onRevealLocalPath,
  });

  final List<ZiDirTreeNode> nodes;
  final String code;
  final String lang;
  final ZiUiPalette palette;
  final double fontScale;
  final TextStyle Function({
    required double fontSize,
    double? height,
    FontWeight? fontWeight,
    Color? color,
  }) mono;
  final Widget Function({
    required String text,
    required String toast,
    required String idleLabel,
    required double fontSize,
    required bool darkSlate,
    required bool showIcon,
  })? copyBadgeBuilder;
  final ValueChanged<String>? onCopyToast;
  final Widget Function(bool isHorizontalOverflowing, Widget child)? horizontalScrollWrapper;
  final bool showHorizontalScrollbar;
  final ValueChanged<String>? onOpenLocalPath, onOpenPathWithDefaultApp, onRevealLocalPath;

  bool _clickable(ZiDirTreeNode n) =>
      n.relPath.isNotEmpty && (n.isDir ? (onRevealLocalPath != null || onOpenLocalPath != null) : onOpenLocalPath != null);

  void _showNodeMenu(BuildContext context, Offset globalPos, ZiDirTreeNode node) {
    if (node.relPath.isEmpty) return;
    if (onOpenLocalPath == null && onOpenPathWithDefaultApp == null && onRevealLocalPath == null) return;
    final overlay = Overlay.maybeOf(context, rootOverlay: true) ?? Overlay.maybeOf(context);
    if (overlay == null) return;
    final p = palette;
    final win = MediaQuery.sizeOf(context);
    final items = <({String label, VoidCallback fn})>[
      if (onOpenLocalPath != null)
        (label: node.isDir ? '打开目录预览' : '打开文件预览', fn: () => onOpenLocalPath!(node.relPath)),
      if (onOpenPathWithDefaultApp != null)
        (label: '用默认应用打开', fn: () => onOpenPathWithDefaultApp!(node.relPath)),
      if (onRevealLocalPath != null) (label: '跳转到目录', fn: () => onRevealLocalPath!(node.relPath)),
      (
        label: '复制路径',
        fn: () {
          Clipboard.setData(ClipboardData(text: node.relPath));
          onCopyToast?.call('已复制路径');
        },
      ),
    ];
    const menuW = 196.0;
    final menuH = items.length * 34.0 + 12.0;
    final maxLeft = win.width - menuW - 8;
    final left = (globalPos.dx + 4).clamp(8.0, maxLeft > 8 ? maxLeft : 8.0).toDouble();
    final below = globalPos.dy + menuH + 8 <= win.height;
    final maxTop = win.height - menuH - 8;
    final top = (below ? globalPos.dy + 4 : globalPos.dy - menuH - 4).clamp(8.0, maxTop > 8 ? maxTop : 8.0).toDouble();
    late OverlayEntry entry;
    void close() {
      if (entry.mounted) entry.remove();
    }

    entry = OverlayEntry(
      builder: (_) => Stack(
        children: [
          Positioned.fill(
            child: GestureDetector(
              behavior: HitTestBehavior.translucent,
              onTap: close,
              onSecondaryTap: close,
            ),
          ),
          Positioned(
            left: left,
            top: top,
            child: Container(
              width: menuW,
              padding: const EdgeInsets.all(6),
              decoration: BoxDecoration(
                color: p.surface.withValues(alpha: p.isDark ? 0.97 : 0.99),
                borderRadius: BorderRadius.circular(10),
                border: Border.all(color: p.borderSoft),
                
              ),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  for (final it in items)
                    GestureDetector(
                      behavior: HitTestBehavior.opaque,
                      onTap: () {
                        close();
                        it.fn();
                      },
                      child: Padding(
                        padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 7),
                        child: Text(it.label, style: TextStyle(fontSize: 12.5 * fontScale, color: p.fg)),
                      ),
                    ),
                ],
              ),
            ),
          ),
        ],
      ),
    );
    overlay.insert(entry);
  }

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final pureBlack = p.presetId == 'pureBlack';
    final cardBg = p.isDark
        ? (pureBlack ? const Color(0xCC111113) : Color.alphaBlend(p.fg.withValues(alpha: 0.032), p.surface.withValues(alpha: 0.74)))
        : Color.alphaBlend(p.fg.withValues(alpha: 0.022), p.surface.withValues(alpha: 0.88));
    final headerBg = p.fg.withValues(alpha: p.isDark ? 0.042 : 0.030);
    final headerLine = p.resolvedLine.withValues(alpha: p.isDark ? 0.72 : 0.65);
    final codeColor = p.isDark ? (pureBlack ? const Color(0xFFE5E5E5) : p.fg) : p.fg;
    return Container(
      width: double.infinity,
      decoration: BoxDecoration(color: cardBg, borderRadius: BorderRadius.circular(10), border: Border.all(color: p.borderSoft)),
      child: ClipRRect(
        borderRadius: BorderRadius.circular(9),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 5),
              decoration: BoxDecoration(color: headerBg, border: Border(bottom: BorderSide(color: headerLine))),
              child: Row(
                children: [
                  Text(
                    lang.isEmpty ? '目录结构' : lang,
                    style: mono(fontSize: 10.6 * fontScale, fontWeight: FontWeight.w600, color: p.fgMuted),
                  ),
                  const Spacer(),
                  copyBadgeBuilder?.call(
                        text: code,
                        toast: '已复制目录树',
                        idleLabel: 'Copy',
                        fontSize: 10.2 * fontScale,
                        darkSlate: p.isDark,
                        showIcon: true,
                      ) ??
                      GestureDetector(
                        onTap: () {
                          Clipboard.setData(ClipboardData(text: code));
                          onCopyToast?.call('已复制目录树');
                        },
                        child: Padding(
                          padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 1),
                          child: Text('Copy', style: TextStyle(fontSize: 10.6 * fontScale, fontWeight: FontWeight.w600, color: p.fgSecondary)),
                        ),
                      ),
                ],
              ),
            ),
            _MarkdownHorizontalScroller(
              wrapper: horizontalScrollWrapper,
              showScrollbar: showHorizontalScrollbar,
              palette: p,
              darkSurface: p.isDark,
              padding: const EdgeInsets.fromLTRB(12, 10, 12, 10),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                mainAxisSize: MainAxisSize.min,
                children: [
                  for (final n in nodes)
                    GestureDetector(
                      behavior: HitTestBehavior.opaque,
                      onTap: _clickable(n)
                          ? () {
                              if (n.isDir) {
                                (onRevealLocalPath ?? onOpenLocalPath)!(n.relPath);
                              } else {
                                onOpenLocalPath!(n.relPath);
                              }
                            }
                          : null,
                      onSecondaryTapDown: (d) => _showNodeMenu(context, d.globalPosition, n),
                      child: MouseRegion(
                        cursor: _clickable(n) ? SystemMouseCursors.click : SystemMouseCursors.basic,
                        child: Padding(
                          padding: const EdgeInsets.symmetric(horizontal: 2, vertical: 1.5),
                          child: Row(
                            mainAxisSize: MainAxisSize.min,
                            children: [
                              if (n.prefix.isNotEmpty)
                                Text(n.prefix, style: mono(fontSize: 12.2 * fontScale, height: 1.55, color: p.fgMuted)),
                              Text(
                                n.label,
                                style: mono(
                                  fontSize: 12.2 * fontScale,
                                  height: 1.55,
                                  fontWeight: n.isDir ? FontWeight.w600 : FontWeight.w400,
                                  color: _clickable(n) ? p.brand : codeColor,
                                ),
                              ),
                              if (n.annotation.isNotEmpty)
                                Text('  ${n.annotation}', style: mono(fontSize: 12.2 * fontScale, height: 1.55, color: p.fgMuted)),
                            ],
                          ),
                        ),
                      ),
                    ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class _MathDisplayBlock extends StatefulWidget {
  const _MathDisplayBlock({
    required this.tex,
    required this.palette,
    required this.fontScale,
    this.copyBadgeBuilder,
    this.onCopyToast,
    this.horizontalScrollWrapper,
    this.showHorizontalScrollbar = false,
  });

  final String tex;
  final ZiUiPalette palette;
  final double fontScale;
  final Widget Function({
    required String text,
    required String toast,
    required String idleLabel,
    required double fontSize,
    required bool darkSlate,
    required bool showIcon,
  })? copyBadgeBuilder;
  final ValueChanged<String>? onCopyToast;
  final Widget Function(bool isHorizontalOverflowing, Widget child)? horizontalScrollWrapper;
  final bool showHorizontalScrollbar;

  @override
  State<_MathDisplayBlock> createState() => _MathDisplayBlockState();
}

class _MathDisplayBlockState extends State<_MathDisplayBlock> {
  bool _hovered = false;

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    return MouseRegion(
      onEnter: (_) => setState(() => _hovered = true),
      onExit: (_) => setState(() => _hovered = false),
      child: Container(
        width: double.infinity,
        padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 13),
        decoration: BoxDecoration(
          color: p.surface.withValues(alpha: p.isDark ? 0.36 : 0.86),
          borderRadius: BorderRadius.circular(11),
          border: Border.all(color: p.borderSoft),
          
        ),
        child: Stack(
          alignment: Alignment.center,
          children: [
            _MarkdownHorizontalScroller(
              wrapper: widget.horizontalScrollWrapper,
              showScrollbar: widget.showHorizontalScrollbar,
              palette: p,
              child: ZiLatexView(
                tex: widget.tex,
                displayMode: true,
                palette: p,
                fontSize: 17.5 * widget.fontScale,
              ),
            ),
            if (widget.copyBadgeBuilder != null)
              Positioned(
                right: 0,
                top: 0,
                child: AnimatedOpacity(
                  duration: const Duration(milliseconds: 150),
                  opacity: _hovered ? 1.0 : 0.0,
                  child: IgnorePointer(
                    ignoring: !_hovered,
                    child: widget.copyBadgeBuilder!(
                      text: widget.tex,
                      toast: '已复制 LaTeX',
                      idleLabel: 'TeX',
                      fontSize: 10.2,
                      darkSlate: false,
                      showIcon: false,
                    ),
                  ),
                ),
              ),
          ],
        ),
      ),
    );
  }
}

class _MarkdownHorizontalScroller extends StatefulWidget {
  const _MarkdownHorizontalScroller({
    required this.wrapper,
    required this.showScrollbar,
    required this.palette,
    required this.child,
    this.padding = EdgeInsets.zero,
    this.darkSurface = false,
    this.showEdgeFade = false,
  });

  final Widget Function(bool isHorizontalOverflowing, Widget child)? wrapper;
  final bool showScrollbar;
  final ZiUiPalette palette;
  final Widget child;
  final EdgeInsets padding;
  final bool darkSurface;
  final bool showEdgeFade;

  @override
  State<_MarkdownHorizontalScroller> createState() => _MarkdownHorizontalScrollerState();
}

class _MarkdownHorizontalScrollerState extends State<_MarkdownHorizontalScroller> {
  final ScrollController _ctrl = ScrollController();
  bool _overflowing = false;
  bool _canLeft = false;
  bool _canRight = false;
  bool _hovered = false;
  bool _barHovered = false;
  bool _pendingSync = false;

  @override
  void initState() {
    super.initState();
    _ctrl.addListener(_syncFromController);
  }

  @override
  void dispose() {
    _ctrl.removeListener(_syncFromController);
    _ctrl.dispose();
    super.dispose();
  }

  void _syncFromController() {
    if (_ctrl.hasClients) _updateMetrics(_ctrl.position);
  }

  void _updateMetrics(ScrollMetrics metrics) {
    final nextOverflow = metrics.maxScrollExtent > 0.5;
    final nextLeft = nextOverflow && metrics.pixels > 1.5;
    final nextRight = nextOverflow && (metrics.maxScrollExtent - metrics.pixels) > 1.5;
    if (nextOverflow == _overflowing && nextLeft == _canLeft && nextRight == _canRight) return;
    final phase = SchedulerBinding.instance.schedulerPhase;
    if (phase == SchedulerPhase.persistentCallbacks || phase == SchedulerPhase.midFrameMicrotasks) {
      if (_pendingSync) return;
      _pendingSync = true;
      SchedulerBinding.instance.addPostFrameCallback((_) {
        _pendingSync = false;
        if (!mounted) return;
        if (_ctrl.hasClients) {
          final pos = _ctrl.position;
          final ov = pos.maxScrollExtent > 0.5;
          final cl = ov && pos.pixels > 1.5;
          final cr = ov && (pos.maxScrollExtent - pos.pixels) > 1.5;
          if (ov != _overflowing || cl != _canLeft || cr != _canRight) {
            setState(() {
              _overflowing = ov;
              _canLeft = cl;
              _canRight = cr;
            });
          }
        } else if (nextOverflow != _overflowing || nextLeft != _canLeft || nextRight != _canRight) {
          setState(() {
            _overflowing = nextOverflow;
            _canLeft = nextLeft;
            _canRight = nextRight;
          });
        }
      });
    } else if (mounted) {
      setState(() {
        _overflowing = nextOverflow;
        _canLeft = nextLeft;
        _canRight = nextRight;
      });
    }
  }

  void _scrollBy(double delta) {
    if (!_ctrl.hasClients) return;
    final pos = _ctrl.position;
    final target = (pos.pixels + delta).clamp(pos.minScrollExtent, pos.maxScrollExtent);
    if ((target - pos.pixels).abs() > 0.2) _ctrl.jumpTo(target);
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final showBar = widget.showScrollbar && _overflowing;
    final effectivePad = showBar
        ? EdgeInsets.fromLTRB(
            widget.padding.left,
            widget.padding.top,
            widget.padding.right,
            math.max(widget.padding.bottom, 0.0) + 13.0,
          )
        : widget.padding;

    Widget scroller = SingleChildScrollView(
      controller: _ctrl,
      scrollDirection: Axis.horizontal,
      padding: effectivePad,
      child: widget.child,
    );

    if (widget.showScrollbar) {
      final thumbCol = widget.darkSurface
          ? Color.fromRGBO(226, 232, 240, _hovered || _barHovered ? 0.62 : 0.36)
          : p.fgMuted.withValues(alpha: _hovered || _barHovered ? 0.66 : 0.40);
      final trackCol = widget.darkSurface
          ? const Color(0x14FFFFFF)
          : p.fg.withValues(alpha: p.isDark ? 0.06 : 0.04);
      final trackBorder = widget.darkSurface
          ? const Color(0x1EFFFFFF)
          : p.resolvedLine.withValues(alpha: 0.45);
      scroller = RawScrollbar(
        controller: _ctrl,
        scrollbarOrientation: ScrollbarOrientation.bottom,
        thumbVisibility: showBar,
        trackVisibility: showBar,
        interactive: true,
        thickness: _barHovered ? 7.5 : 5.5,
        minThumbLength: 32.0,
        radius: const Radius.circular(999),
        thumbColor: thumbCol,
        trackColor: trackCol,
        trackBorderColor: trackBorder,
        padding: const EdgeInsets.fromLTRB(8, 0, 8, 3),
        child: scroller,
      );
    }

    if (widget.showEdgeFade && _overflowing) {
      final edgeColor = widget.darkSurface
          ? (p.presetId == 'pureBlack' ? const Color(0xFF090909) : const Color(0xFF0F1420))
          : p.surface;
      scroller = Stack(
        children: [
          scroller,
          if (_canLeft)
            Positioned(
              left: 0,
              top: 0,
              bottom: showBar ? 13 : 0,
              width: 14,
              child: IgnorePointer(
                child: DecoratedBox(
                  decoration: BoxDecoration(
                    gradient: LinearGradient(
                      begin: Alignment.centerLeft,
                      end: Alignment.centerRight,
                      colors: [edgeColor.withValues(alpha: 0.72), edgeColor.withValues(alpha: 0.0)],
                    ),
                  ),
                ),
              ),
            ),
          if (_canRight)
            Positioned(
              right: 0,
              top: 0,
              bottom: showBar ? 13 : 0,
              width: 18,
              child: IgnorePointer(
                child: DecoratedBox(
                  decoration: BoxDecoration(
                    gradient: LinearGradient(
                      begin: Alignment.centerRight,
                      end: Alignment.centerLeft,
                      colors: [edgeColor.withValues(alpha: 0.82), edgeColor.withValues(alpha: 0.0)],
                    ),
                  ),
                ),
              ),
            ),
        ],
      );
    }

    if (widget.showScrollbar) {
      scroller = MouseRegion(
        onEnter: (_) => setState(() => _hovered = true),
        onExit: (_) => setState(() {
          _hovered = false;
          _barHovered = false;
        }),
        onHover: (event) {
          if (!showBar) return;
          final renderH = context.size?.height ?? 0.0;
          final overBottom = renderH > 0.0 && event.localPosition.dy >= renderH - 16.0;
          if (overBottom != _barHovered) setState(() => _barHovered = overBottom);
        },
        child: Listener(
          onPointerSignal: (event) {
            if (event is! PointerScrollEvent || !_overflowing) return;
            final renderH = context.size?.height ?? 0.0;
            final overBottom = showBar && renderH > 0.0 && event.localPosition.dy >= renderH - 16.0;
            final shift = HardwareKeyboard.instance.isShiftPressed;
            if (!(shift || overBottom)) return;
            if (event.scrollDelta.dx.abs() >= 0.1 || event.scrollDelta.dy.abs() < 0.1) return;
            GestureBinding.instance.pointerSignalResolver.register(
              event,
              (e) => _scrollBy((e as PointerScrollEvent).scrollDelta.dy),
            );
          },
          child: scroller,
        ),
      );
    }

    final wrapped = NotificationListener<ScrollNotification>(
      onNotification: (n) {
        if (n.depth == 0) _updateMetrics(n.metrics);
        return false;
      },
      child: NotificationListener<ScrollMetricsNotification>(
        onNotification: (n) {
          if (n.depth == 0) _updateMetrics(n.metrics);
          return false;
        },
        child: scroller,
      ),
    );

    final wrapper = widget.wrapper;
    return wrapper == null ? wrapped : wrapper(_overflowing, wrapped);
  }
}

// ── Markdown 块级解析与 LRU 缓存 ──────────────────────────────────────────────

enum _MdBlockKind {
  heading,
  paragraph,
  hr,
  blockquote,
  details,
  toc,
  codeFence,
  mathBlock,
  image,
  list,
  table,
}

class _MdListItem {
  const _MdListItem(
    this.text, {
    this.taskChecked,
    this.taskIndex,
    this.indentLevel = 0,
    this.ordered = false,
  });
  final String text;
  final bool? taskChecked;
  final int? taskIndex;
  final int indentLevel;
  final bool ordered;
}

class _MdBlock {
  const _MdBlock({
    required this.kind,
    this.text = '',
    this.lang = '',
    this.level = 0,
    this.startIndex = 1,
    this.listItems = const [],
    this.tableHeaders = const [],
    this.tableAligns = const [],
    this.tableRows = const [],
  });

  final _MdBlockKind kind;
  final String text;
  final String lang;
  final int level;
  final int startIndex;
  final List<_MdListItem> listItems;
  final List<String> tableHeaders;
  final List<String> tableAligns;
  final List<List<String>> tableRows;

  double get topSpacing => switch (kind) {
        _MdBlockKind.heading => 13.0,
        _MdBlockKind.codeFence || _MdBlockKind.mathBlock || _MdBlockKind.table || _MdBlockKind.image || _MdBlockKind.details || _MdBlockKind.toc => 10.0,
        _ => 7.0,
      };
}

class _MdDoc {
  const _MdDoc({
    required this.blocks,
    this.footnotes = const {},
    this.settledCount = 0,
  });
  final List<_MdBlock> blocks;
  final Map<String, String> footnotes;
  final int settledCount;
}

String _headingSlug(String title) => title
    .trim()
    .toLowerCase()
    .replaceAll(RegExp(r'[*_`\[\]]'), '')
    .replaceAll(RegExp(r'\s+'), '-');

/// 将 Markdown 文本中第 `taskIndex` 个任务列表勾选框 (`- [ ]` / `- [x]`) 原地切换。
String ziToggleMarkdownTaskAt(String markdown, int taskIndex, bool nextChecked) {
  if (taskIndex < 0 || markdown.isEmpty) return markdown;
  final usesCrlf = markdown.contains('\r\n');
  final lines = markdown.replaceAll('\r\n', '\n').split('\n');
  var inFence = false;
  var fence = '';
  var hit = 0;
  final taskLineRe = RegExp(r'^(\s*(?:[-*+]|\d+\.)\s+\[)([ xX])(\].*)$');
  for (var i = 0; i < lines.length; i++) {
    final t = lines[i].trimLeft();
    if (t.startsWith('```') || t.startsWith('~~~')) {
      final f = t.substring(0, 3);
      if (!inFence) {
        inFence = true;
        fence = f;
      } else if (t.startsWith(fence)) {
        inFence = false;
      }
      continue;
    }
    if (inFence) continue;
    final m = taskLineRe.firstMatch(lines[i]);
    if (m != null) {
      if (hit == taskIndex) {
        lines[i] = '${m.group(1)}${nextChecked ? 'x' : ' '}${m.group(3)}';
        return lines.join(usesCrlf ? '\r\n' : '\n');
      }
      hit++;
    }
  }
  return markdown;
}

({String kind, String title, String body})? _parseCalloutHeader(String blockText) {
  final lines = blockText.split('\n');
  if (lines.isEmpty) return null;
  final m = RegExp(r'^\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\](?:\s+(.*))?$', caseSensitive: false)
      .firstMatch(lines.first.trim());
  if (m == null) return null;
  return (
    kind: m.group(1)!.toUpperCase(),
    title: (m.group(2) ?? '').trim(),
    body: lines.skip(1).join('\n'),
  );
}

final _hrRe = RegExp(r'^(-{3,}|\*{3,}|_{3,})$');
final _headingRe = RegExp(r'^(#{1,6})\s+(.+)$');
final _headingPrefixRe = RegExp(r'^#{1,6}\s');
final _tocRe = RegExp(r'^\[{1,2}toc\]{1,2}$', caseSensitive: false);
final _footnoteDefRe = RegExp(r'^\[\^([A-Za-z0-9_-]+)\]:\s*(.*)$');
final _quotePrefixRe = RegExp(r'^>\s?');
final _ulRe = RegExp(r'^(\s*)[-*+]\s+(.+)$');
final _olRe = RegExp(r'^(\s*)(\d+)\.\s+(.+)$');
final _taskRe = RegExp(r'^\[([ xX])\]\s*(.*)$');
final _listBreakRe = RegExp(r'^(\s*)([-*+]|\d+\.)\s+');
final _tableSepCharsRe = RegExp(r'^[:\-\s|]+$');
final _tableDashRe = RegExp(r'^:?-{2,}:?$');
final _blockImageRe = RegExp(r'^!\[([^\]\n]*)\]\(([^)\n]+?)(?:\s+"[^"]*")?\)$');
final _inlineImageRe = RegExp(r'!\[([^\]\n]*)\]\(([^)\n]+?)(?:\s+"[^"]*")?\)');
final _inlineFootnoteRe = RegExp(r'\[\^([A-Za-z0-9_-]+)\](?!:)');
final _escapeInlineRe = RegExp(r'\\([*_$#\[\]~`<>|])');
final _texAlphaRe = RegExp(r'[a-zA-Z]');
final _texDigitRe = RegExp(r'[0-9]');
final _texNumCharRe = RegExp(r'[0-9.]');

final Map<String, _MdDoc> _mdBlockCache = <String, _MdDoc>{};
int _mdBlockCacheChars = 0;

class _MdStreamCacheEntry {
  const _MdStreamCacheEntry({
    required this.settledPrefix,
    required this.settledBlocks,
  });

  final String settledPrefix;
  final List<_MdBlock> settledBlocks;
}

final List<_MdStreamCacheEntry> _mdStreamCache = <_MdStreamCacheEntry>[];
final Map<String, List<TextSpan>> _codeHighlightCache = <String, List<TextSpan>>{};

/// 主动清理 Markdown LRU 块级解析与代码高亮缓存（切页或窗口隐藏释放内存时调用）。
void ziTrimMarkdownCache({bool soft = false}) {
  if (!soft) {
    _mdBlockCache.clear();
    _mdBlockCacheChars = 0;
    _mdStreamCache.clear();
    _codeHighlightCache.clear();
    ziTrimMarkdownImageCache();
    return;
  }
  while (_mdBlockCache.length > 6) {
    _mdBlockCacheChars -= _mdBlockCache.keys.first.length;
    _mdBlockCache.remove(_mdBlockCache.keys.first);
  }
  while (_mdStreamCache.length > 3) {
    _mdStreamCache.removeAt(0);
  }
  while (_codeHighlightCache.length > 10) {
    _codeHighlightCache.remove(_codeHighlightCache.keys.first);
  }
  ziTrimMarkdownImageCache(soft: true);
}

/// Markdown 缓存占用快照（桌面端 memstat 自报用）。
({int blockEntries, int blockChars, int streamEntries, int codeEntries}) ziMarkdownCacheStats() => (
      blockEntries: _mdBlockCache.length,
      blockChars: _mdBlockCacheChars,
      streamEntries: _mdStreamCache.length,
      codeEntries: _codeHighlightCache.length,
    );

_MdDoc _parseDocCached(String raw, {bool streaming = false}) {
  if (!streaming) {
    final hit = _mdBlockCache.remove(raw);
    if (hit != null) {
      _mdBlockCache[raw] = hit;
      return hit;
    }
    final parsed = _parseBlocks(raw, streaming: false);
    final doc = _MdDoc(
      blocks: List<_MdBlock>.unmodifiable(parsed.blocks),
      footnotes: Map<String, String>.unmodifiable(parsed.footnotes),
    );
    _mdBlockCache[raw] = doc;
    _mdBlockCacheChars += raw.length;
    while (_mdBlockCache.length > 16 || _mdBlockCacheChars > 4000000) {
      final oldest = _mdBlockCache.keys.first;
      _mdBlockCache.remove(oldest);
      _mdBlockCacheChars -= oldest.length;
    }
    return doc;
  }

  final norm = raw.contains('\r') ? raw.replaceAll('\r\n', '\n').replaceAll('\r', '\n') : raw;
  _MdStreamCacheEntry? best;
  var bestIdx = -1;
  for (var idx = _mdStreamCache.length - 1; idx >= 0; idx--) {
    final entry = _mdStreamCache[idx];
    if (norm.length >= entry.settledPrefix.length &&
        norm.startsWith(entry.settledPrefix) &&
        (best == null || entry.settledPrefix.length > best.settledPrefix.length)) {
      best = entry;
      bestIdx = idx;
    }
  }
  if (best != null) {
    final tail = norm.substring(best.settledPrefix.length);
    final tailParsed = _parseBlocks(tail, streaming: true, preNormalized: true);
    var settledLen = best.settledBlocks.length;
    if (tailParsed.settledEnd > 0) {
      final nextPrefix = best.settledPrefix + tail.substring(0, tailParsed.settledEnd);
      final nextSettled = List<_MdBlock>.unmodifiable([
        ...best.settledBlocks,
        ...tailParsed.blocks.take(tailParsed.settledCount),
      ]);
      settledLen = nextSettled.length;
      _mdStreamCache.removeAt(bestIdx);
      _mdStreamCache.add(_MdStreamCacheEntry(
        settledPrefix: nextPrefix,
        settledBlocks: nextSettled,
      ));
    } else {
      _mdStreamCache.removeAt(bestIdx);
      _mdStreamCache.add(best);
    }
    return _MdDoc(
      blocks: <_MdBlock>[...best.settledBlocks, ...tailParsed.blocks],
      footnotes: tailParsed.footnotes,
      settledCount: settledLen,
    );
  }

  final parsed = _parseBlocks(norm, streaming: true, preNormalized: true);
  if (parsed.settledEnd > 0) {
    if (_mdStreamCache.length >= 8) _mdStreamCache.removeAt(0);
    _mdStreamCache.add(_MdStreamCacheEntry(
      settledPrefix: norm.substring(0, parsed.settledEnd),
      settledBlocks: List<_MdBlock>.unmodifiable(parsed.blocks.take(parsed.settledCount)),
    ));
  }
  return _MdDoc(
    blocks: parsed.blocks,
    footnotes: parsed.footnotes,
    settledCount: parsed.settledCount,
  );
}

({List<_MdBlock> blocks, Map<String, String> footnotes, int settledEnd, int settledCount}) _parseBlocks(
  String raw, {
  bool streaming = false,
  bool preNormalized = false,
}) {
  final norm = preNormalized || !raw.contains('\r')
      ? raw
      : raw.replaceAll('\r\n', '\n').replaceAll('\r', '\n');
  final lines = norm.split('\n');
  final blocks = <_MdBlock>[];
  final footnotes = <String, String>{};
  var taskCounter = 0;
  var lineStarts = const <int>[];
  if (streaming) {
    lineStarts = List<int>.filled(lines.length + 1, 0);
    var pos = 0;
    for (var k = 0; k < lines.length; k++) {
      lineStarts[k] = pos;
      pos += lines[k].length + 1;
    }
    lineStarts[lines.length] = norm.length;
  }
  var settledEnd = 0;
  var settledCount = 0;
  var i = 0;

  void markSettled({required bool safeAtNextLine}) {
    if (!streaming || !safeAtNextLine || i >= lines.length) return;
    settledEnd = lineStarts[i];
    settledCount = blocks.length;
  }

  while (i < lines.length) {
    final line = lines[i];
    final trimmed = line.trim();
    if (trimmed.isEmpty) {
      i++;
      continue;
    }

    if (trimmed.startsWith('```') || trimmed.startsWith('~~~')) {
      final fence = trimmed.startsWith('~~~') ? '~~~' : '```';
      final lang = trimmed.substring(3).trim();
      final buf = <String>[];
      var closed = false;
      i++;
      while (i < lines.length) {
        if (lines[i].trim().startsWith(fence)) {
          closed = true;
          i++;
          break;
        }
        buf.add(lines[i]);
        i++;
      }
      if (closed || streaming || buf.isNotEmpty) {
        blocks.add(_MdBlock(kind: _MdBlockKind.codeFence, lang: lang, text: buf.join('\n')));
        if (closed) markSettled(safeAtNextLine: i < lines.length);
      }
      continue;
    }

    // <details> 折叠块
    if (trimmed.toLowerCase().startsWith('<details')) {
      final buf = <String>[];
      var closed = false;
      while (i < lines.length) {
        final cur = lines[i];
        buf.add(cur);
        i++;
        if (cur.toLowerCase().contains('</details>')) {
          closed = true;
          break;
        }
      }
      var joined = buf.join('\n');
      joined = joined.replaceFirst(RegExp(r'^\s*<details[^>]*>', caseSensitive: false), '');
      joined = joined.replaceFirst(RegExp(r'</details>\s*$', caseSensitive: false), '');
      var summary = '';
      final sm = RegExp(r'<summary[^>]*>([\s\S]*?)</summary>', caseSensitive: false).firstMatch(joined);
      if (sm != null) {
        summary = sm.group(1)!.replaceAll(RegExp(r'<[^>]+>'), '').trim();
        joined = joined.replaceRange(sm.start, sm.end, '').trim();
      }
      blocks.add(_MdBlock(kind: _MdBlockKind.details, lang: summary, text: joined.trim()));
      if (closed) markSettled(safeAtNextLine: i < lines.length);
      continue;
    }

    // 脚注定义 [^id]: text
    final fnm = _footnoteDefRe.firstMatch(trimmed);
    if (fnm != null) {
      final id = fnm.group(1)!;
      final body = StringBuffer(fnm.group(2)!.trim());
      i++;
      while (i < lines.length && (lines[i].startsWith('  ') || lines[i].startsWith('\t'))) {
        final cont = lines[i].trim();
        if (cont.isEmpty) break;
        if (body.isNotEmpty) body.write(' ');
        body.write(cont);
        i++;
      }
      footnotes[id] = body.toString();
      continue;
    }

    if (_tocRe.hasMatch(trimmed)) {
      blocks.add(const _MdBlock(kind: _MdBlockKind.toc));
      i++;
      markSettled(safeAtNextLine: i < lines.length);
      continue;
    }

    if (trimmed.startsWith(r'$$') || trimmed.startsWith(r'\[')) {
      final isDollar = trimmed.startsWith(r'$$');
      final close = isDollar ? r'$$' : r'\]';
      final firstInner = trimmed.substring(2).trim();
      if (firstInner.endsWith(close) && firstInner.length >= 2) {
        blocks.add(_MdBlock(
          kind: _MdBlockKind.mathBlock,
          text: firstInner.substring(0, firstInner.length - 2).trim(),
        ));
        i++;
        markSettled(safeAtNextLine: i < lines.length);
        continue;
      }
      final buf = <String>[if (firstInner.isNotEmpty) firstInner];
      var closed = false;
      i++;
      while (i < lines.length) {
        final cur = lines[i].trim();
        if (cur.endsWith(close)) {
          final prefix = cur.substring(0, cur.length - 2).trim();
          if (prefix.isNotEmpty) buf.add(prefix);
          closed = true;
          i++;
          break;
        }
        buf.add(lines[i]);
        i++;
      }
      blocks.add(_MdBlock(kind: _MdBlockKind.mathBlock, text: buf.join('\n').trim()));
      if (closed) markSettled(safeAtNextLine: i < lines.length);
      continue;
    }

    if (_hrRe.hasMatch(trimmed)) {
      blocks.add(const _MdBlock(kind: _MdBlockKind.hr));
      i++;
      markSettled(safeAtNextLine: i < lines.length);
      continue;
    }

    final im = _blockImageRe.firstMatch(trimmed);
    if (im != null) {
      var src = im.group(2)!.trim();
      if (src.startsWith('<') && src.endsWith('>') && src.length > 2) {
        src = src.substring(1, src.length - 1).trim();
      }
      blocks.add(_MdBlock(kind: _MdBlockKind.image, text: im.group(1)!.trim(), lang: src));
      i++;
      markSettled(safeAtNextLine: i < lines.length);
      continue;
    }

    final hm = _headingRe.firstMatch(trimmed);
    if (hm != null) {
      final rawH = hm.group(2)!.trim().replaceFirst(_trailingHeadingHashRe, '');
      blocks.add(_MdBlock(
        kind: _MdBlockKind.heading,
        level: hm.group(1)!.length,
        text: rawH,
      ));
      i++;
      markSettled(safeAtNextLine: i < lines.length);
      continue;
    }

    if (trimmed.startsWith('>')) {
      final buf = <String>[];
      while (i < lines.length && lines[i].trim().startsWith('>')) {
        buf.add(lines[i].trim().replaceFirst(_quotePrefixRe, ''));
        i++;
      }
      blocks.add(_MdBlock(kind: _MdBlockKind.blockquote, text: buf.join('\n')));
      markSettled(safeAtNextLine: i + 1 < lines.length && lines[i].trim().isEmpty);
      continue;
    }

    if (trimmed.contains('|') &&
        i + 1 < lines.length &&
        _isTableSeparator(lines[i + 1])) {
      final headers = _splitTableRow(trimmed);
      final aligns = _splitTableRow(lines[i + 1]).map((c) {
        if (c.startsWith(':') && c.endsWith(':')) return 'center';
        if (c.endsWith(':')) return 'right';
        return 'left';
      }).toList();
      i += 2;
      final rows = <List<String>>[];
      while (i < lines.length &&
          lines[i].trim().contains('|') &&
          !lines[i].trim().startsWith('```')) {
        rows.add(_splitTableRow(lines[i].trim()));
        i++;
      }
      blocks.add(_MdBlock(
        kind: _MdBlockKind.table,
        tableHeaders: headers,
        tableAligns: aligns,
        tableRows: rows,
      ));
      markSettled(safeAtNextLine: i + 1 < lines.length && lines[i].trim().isEmpty);
      continue;
    }

    final ulm = _ulRe.firstMatch(line);
    final olm = _olRe.firstMatch(line);
    if (ulm != null || olm != null) {
      final startIdx = olm != null ? (int.tryParse(olm.group(2)!) ?? 1) : 1;
      final items = <_MdListItem>[];
      while (i < lines.length) {
        final l = lines[i];
        final um = _ulRe.firstMatch(l);
        final om = _olRe.firstMatch(l);
        if (um == null && om == null) break;
        final spaces = (um?.group(1) ?? om!.group(1))!;
        final indent = spaces.replaceAll('\t', '  ').length ~/ 2;
        var body = (um?.group(2) ?? om!.group(3))!;
        bool? checked;
        int? tIdx;
        final tm = _taskRe.firstMatch(body);
        if (tm != null) {
          checked = tm.group(1)!.toLowerCase() == 'x';
          tIdx = taskCounter++;
          body = tm.group(2)!;
        }
        items.add(_MdListItem(
          body,
          taskChecked: checked,
          taskIndex: tIdx,
          indentLevel: indent,
          ordered: om != null,
        ));
        i++;
      }
      blocks.add(_MdBlock(
        kind: _MdBlockKind.list,
        startIndex: startIdx,
        listItems: items,
      ));
      markSettled(safeAtNextLine: i + 1 < lines.length && lines[i].trim().isEmpty);
      continue;
    }

    final para = <String>[trimmed];
    i++;
    while (i < lines.length) {
      final rawNext = lines[i];
      final next = rawNext.trim();
      if (next.isEmpty ||
          next.startsWith('```') ||
          next.startsWith(r'$$') ||
          next.startsWith(r'\[') ||
          next.startsWith('>') ||
          next.toLowerCase().startsWith('<details') ||
          _tocRe.hasMatch(next) ||
          _footnoteDefRe.hasMatch(next) ||
          _hrRe.hasMatch(next) ||
          _blockImageRe.hasMatch(next) ||
          _headingPrefixRe.hasMatch(next) ||
          _listBreakRe.hasMatch(rawNext) ||
          (next.contains('|') && i + 1 < lines.length && _isTableSeparator(lines[i + 1]))) {
        break;
      }
      para.add(next);
      i++;
    }
    blocks.add(_MdBlock(kind: _MdBlockKind.paragraph, text: para.join('\n')));
    markSettled(safeAtNextLine: i + 1 < lines.length && lines[i].trim().isEmpty);
  }

  return (blocks: blocks, footnotes: footnotes, settledEnd: settledEnd, settledCount: settledCount);
}

final _trailingHeadingHashRe = RegExp(r'\s+#+$');
final _brTagRe = RegExp(r'<br\s*/?>', caseSensitive: false);

List<String> _splitTableRow(String line) {
  var s = line.trim().replaceAll(r'\|', '\u0000PIPE\u0000');
  if (s.startsWith('|')) s = s.substring(1);
  if (s.endsWith('|')) s = s.substring(0, s.length - 1);
  return s
      .split('|')
      .map((c) => c
          .trim()
          .replaceAll('\u0000PIPE\u0000', '|')
          .replaceAll(_brTagRe, '\n'))
      .toList();
}

bool _isTableSeparator(String line) {
  final t = line.trim();
  if (!t.contains('|') && !_tableSepCharsRe.hasMatch(t)) return false;
  final cells = _splitTableRow(t);
  return cells.isNotEmpty && cells.every(_tableDashRe.hasMatch);
}

// ── 受保护的行内占位符解析 ────────────────────────────────────────────────────

final _inlineCodeRe = RegExp(r'`([^`\n]+?)`');
final _inlineParenMathRe = RegExp(r'\\\((.+?)\\\)');
final _inlineDollarMathRe = RegExp(r'(^|[^\\])\$([^\s$](?:[^$\n]*?[^\s$])?)\$');
final _currencyGuardRe = RegExp(r'^[0-9,.]+(?:\s*[a-zA-Z%]*)$');
final _inlineFmtRe = RegExp(
  '\x00MDSLOT(\\d+)\x00'
  r'|\[([^\]\n]+)\]\(([^)\s]+)\)'
  r'|\*\*([^\n*](?:[\s\S]*?[^\n*])?)\*\*'
  r'|__([^\n_](?:[\s\S]*?[^\n_])?)__'
  r'|~~([^\n~](?:[\s\S]*?[^\n~])?)~~'
  r'|\*([^\s*](?:[^*\n]*?[^\s*])?)\*',
);

/// 正文路径的两层呈现：只显示叶子标注名 + 蓝色跳转标记，悬停约 350ms 浮出完整路径。
class _PathAnnotationChip extends StatefulWidget {
  const _PathAnnotationChip({
    required this.rawPath,
    required this.label,
    required this.style,
    required this.palette,
    required this.onTap,
  });
  final String rawPath;
  final String label;
  final TextStyle style;
  final ZiUiPalette palette;
  final VoidCallback onTap;
  @override
  State<_PathAnnotationChip> createState() => _PathAnnotationChipState();
}

class _PathAnnotationChipState extends State<_PathAnnotationChip> {
  final LayerLink _link = LayerLink();
  final OverlayPortalController _portal = OverlayPortalController();
  Timer? _timer;

  @override
  void dispose() {
    _timer?.cancel();
    if (_portal.isShowing) _portal.hide();
    super.dispose();
  }

  void _schedule() {
    _timer?.cancel();
    _timer = Timer(const Duration(milliseconds: 350), () {
      if (mounted && !_portal.isShowing && Overlay.maybeOf(context) != null) _portal.show();
    });
  }

  void _cancel() {
    _timer?.cancel();
    if (_portal.isShowing) _portal.hide();
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final card = Container(
      constraints: const BoxConstraints(maxWidth: 460),
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 7),
      decoration: BoxDecoration(
        color: p.surfaceElevated,
        borderRadius: BorderRadius.circular(9),
        border: Border.all(color: p.borderSubtle),
        boxShadow: const [BoxShadow(color: Color(0x33000000), blurRadius: 12, offset: Offset(0, 5))],
      ),
      child: Text(
        widget.rawPath,
        style: TextStyle(fontSize: 11.5, color: p.fg),
      ),
    );
    return OverlayPortal(
      controller: _portal,
      overlayChildBuilder: (_) => Positioned(
        left: 0,
        top: 0,
        child: CompositedTransformFollower(
          link: _link,
          showWhenUnlinked: false,
          targetAnchor: Alignment.topLeft,
          followerAnchor: Alignment.bottomLeft,
          offset: const Offset(0, -6),
          child: IgnorePointer(child: card),
        ),
      ),
      child: CompositedTransformTarget(
        link: _link,
        child: MouseRegion(
          cursor: SystemMouseCursors.click,
          onEnter: (_) => _schedule(),
          onExit: (_) => _cancel(),
          child: GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTap: widget.onTap,
            child: Text.rich(
              TextSpan(style: widget.style, children: [
                TextSpan(text: widget.label, style: TextStyle(color: p.fgMuted)),
                TextSpan(text: ' ↗', style: TextStyle(color: p.brand, fontWeight: FontWeight.w700)),
              ]),
            ),
          ),
        ),
      ),
    );
  }
}

List<InlineSpan> _parseInlineSpans(
  String text,
  TextStyle base,
  ZiUiPalette palette,
  double fontScale,
  List<TapGestureRecognizer> recognizers,
  ValueChanged<String>? onOpenUrl,
  ValueChanged<String>? onOpenAnchor,
  ValueChanged<String>? onOpenLocalPath,
  ValueChanged<String>? onCopyToast,
  Future<Uint8List?> Function(String src)? loadImageBytes,
  void Function(String src, String alt, Uint8List? bytes)? onTapImage,
  Map<String, String> footnotes,
  TextStyle Function({
    required double fontSize,
    double? height,
    FontWeight? fontWeight,
    Color? color,
  }) mono,
  bool Function(String)? localPathExists,
) {
  final slots = <InlineSpan>[];
  String hold(InlineSpan span) {
    final token = '\u0000MDSLOT${slots.length}\u0000';
    slots.add(span);
    return token;
  }

  var s = text;
  final codeBg = palette.fg.withValues(alpha: palette.isDark ? 0.075 : 0.042);
  final baseInk = base.color ?? palette.fg;
  final codeFg = Color.lerp(baseInk, palette.brand, palette.isDark ? 0.24 : 0.16) ?? baseInk;

  s = s.replaceAllMapped(_inlineCodeRe, (m) {
    return hold(TextSpan(
      text: m.group(1)!,
      style: mono(
        fontSize: (base.fontSize ?? 14) * 0.90,
        height: 1.38,
        color: codeFg,
      ).copyWith(backgroundColor: codeBg),
    ));
  });

  s = s.replaceAllMapped(_escapeInlineRe, (m) => hold(TextSpan(text: m.group(1)!)));

  s = s.replaceAllMapped(_inlineImageRe, (m) {
    var src = m.group(2)!.trim();
    if (src.startsWith('<') && src.endsWith('>') && src.length > 2) {
      src = src.substring(1, src.length - 1).trim();
    }
    return hold(WidgetSpan(
      alignment: PlaceholderAlignment.middle,
      child: Padding(
        padding: const EdgeInsets.symmetric(vertical: 4),
        child: ZiMarkdownImageView(
          src: src,
          alt: m.group(1)!.trim(),
          palette: palette,
          fontScale: fontScale,
          block: false,
          loadBytes: loadImageBytes,
          onTapImage: onTapImage,
        ),
      ),
    ));
  });

  s = s.replaceAllMapped(_inlineFootnoteRe, (m) {
    final fid = m.group(1)!;
    final note = footnotes[fid];
    TapGestureRecognizer? rec;
    if (note != null && onCopyToast != null) {
      rec = TapGestureRecognizer()..onTap = () => onCopyToast('[$fid] $note');
      recognizers.add(rec);
    }
    return hold(TextSpan(
      text: '[$fid]',
      recognizer: rec,
      mouseCursor: rec != null ? SystemMouseCursors.click : MouseCursor.defer,
      style: base.copyWith(
        fontSize: (base.fontSize ?? 14) * 0.76,
        fontWeight: FontWeight.w700,
        color: palette.brand,
      ),
    ));
  });

  InlineSpan makeMathSpan(String tex) {
    return WidgetSpan(
      alignment: PlaceholderAlignment.middle,
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 2),
        child: ZiLatexView(
          tex: tex,
          displayMode: false,
          palette: palette,
          fontSize: (base.fontSize ?? 14) * 1.04,
        ),
      ),
    );
  }

  s = s.replaceAllMapped(_inlineParenMathRe, (m) => hold(makeMathSpan(m.group(1)!)));
  s = s.replaceAllMapped(_inlineDollarMathRe, (m) {
    final prefix = m.group(1)!;
    final inner = m.group(2)!;
    if (_currencyGuardRe.hasMatch(inner.trim())) return m.group(0)!;
    return '$prefix${hold(makeMathSpan(inner))}';
  });

  List<InlineSpan> linkifyBarePaths(String text, TextStyle style) {
    final openPath = onOpenLocalPath;
    if (openPath == null || text.isEmpty) return [TextSpan(text: text)];
    final pathRe = RegExp(r'(?:[A-Za-z]:[\\/]|\\\\[^\s\\/]+[\\/][^\s\\/]+[\\/]|/(?:[^\s\\/]+/)+[^\s\\/]*)[^\s<>"，。；：！？、【】「」『』（）]*');
    final segRe = RegExp(r'^[^\s\\/:*?"<>|，。；：！？、]+(?:[\\/][^\s\\/:*?"<>|，。；：！？、]+)*');
    final wordRe = RegExp(r'[A-Za-z0-9_/:.]');
    // 误判防线：日期链（2026/12/17）、纯中文短语斜杠链（输入/输出/吞吐）不是路径；
    // 已知根目录或含 ASCII 路径字符才算候选，再由注入的存在性核验（桌面端）否决不存在者。
    bool heuristicPath(String raw) {
      if (RegExp(r'^[A-Za-z]:[\\/]$').hasMatch(raw)) return true;
      final segs = raw.split(RegExp(r'[\\/]')).where((s) => s.isNotEmpty).toList();
      if (segs.length < 2) return false;
      if (segs.every((s) => RegExp(r'^\d+$').hasMatch(s))) return false;
      final rooted = raw.startsWith('/') &&
          const {'home', 'tmp', 'var', 'usr', 'etc', 'opt', 'mnt', 'data', 'root', 'Volumes', 'Users'}.contains(segs.first);
      final hasAscii = segs.any((s) => RegExp(r'[A-Za-z0-9.]').hasMatch(s));
      return rooted || hasAscii;
    }

    bool acceptable(String raw) {
      if (!heuristicPath(raw)) return false;
      final exists = localPathExists;
      if (exists == null) return true;
      try {
        return exists(raw);
      } catch (_) {
        return false;
      }
    }

    String trimTrail(String s) {
      var e = s.length;
      while (e > 0 && '.,;:!?，。；：！？、)】」》'.contains(s[e - 1])) {
        e--;
      }
      return s.substring(0, e);
    }

    final out = <InlineSpan>[];
    var cur = 0;
    for (final m in pathRe.allMatches(text)) {
      if (m.start > 0 && wordRe.hasMatch(text[m.start - 1])) continue;
      var end = m.end;
      while (end < text.length && text[end] == ' ') {
        final segMatch = segRe.firstMatch(text.substring(end + 1));
        if (segMatch == null) break;
        final seg = segMatch.group(0)!;
        if (!seg.contains('/') && !seg.contains('\\') && !RegExp(r'\.[A-Za-z0-9]{1,10}$').hasMatch(seg)) break;
        end = end + 1 + seg.length;
      }
      final extended = trimTrail(text.substring(m.start, end));
      final base = trimTrail(text.substring(m.start, m.end));
      String? raw;
      var rawEnd = m.start;
      if (extended.length > base.length && acceptable(extended)) {
        raw = extended;
        rawEnd = m.start + extended.length;
      } else if (acceptable(base)) {
        raw = base;
        rawEnd = m.start + base.length;
      } else {
        continue;
      }
      final path = raw;
      if (!path.contains('/') && !path.contains('\\')) continue;
      if (m.start > cur) out.add(TextSpan(text: text.substring(cur, m.start)));
      // 两层呈现：正文只显示简短标注名（叶子名）+ 蓝色跳转标记，悬停看完整路径，点击跳转。
      final leaf = path.split(RegExp(r'[\\/]')).last;
      final label = leaf.isEmpty ? path : leaf;
      out.add(WidgetSpan(
        alignment: PlaceholderAlignment.baseline,
        baseline: TextBaseline.alphabetic,
        child: _PathAnnotationChip(
          rawPath: path,
          label: label,
          style: style,
          palette: palette,
          onTap: () => openPath(path),
        ),
      ));
      cur = rawEnd;
    }
    if (out.isEmpty) return [TextSpan(text: text)];
    if (cur < text.length) out.add(TextSpan(text: text.substring(cur)));
    return out;
  }

  List<InlineSpan> parseFormatted(String seg, TextStyle curStyle) {
    final spans = <InlineSpan>[];
    var cursor = 0;
    for (final m in _inlineFmtRe.allMatches(seg)) {
      if (m.start > cursor) {
        spans.addAll(linkifyBarePaths(seg.substring(cursor, m.start), curStyle));
      }
      if (m.group(1) != null) {
        final idx = int.tryParse(m.group(1)!) ?? -1;
        if (idx >= 0 && idx < slots.length) spans.add(slots[idx]);
      } else if (m.group(2) != null && m.group(3) != null) {
        final label = m.group(2)!;
        final url = m.group(3)!;
        final uri = Uri.tryParse(url);
        final isWeb = uri != null && (uri.scheme == 'http' || uri.scheme == 'https' || uri.scheme == 'mailto');
        final isAnchor = url.startsWith('#') && url.length > 1;
        final isLocal = !isWeb && !isAnchor && url.trim().isNotEmpty;
        TapGestureRecognizer? rec;
        if (isWeb && onOpenUrl != null) {
          rec = TapGestureRecognizer()..onTap = () => onOpenUrl(url);
          recognizers.add(rec);
        } else if (isAnchor && onOpenAnchor != null) {
          rec = TapGestureRecognizer()..onTap = () => onOpenAnchor(url.substring(1));
          recognizers.add(rec);
        } else if (isLocal && onOpenLocalPath != null) {
          rec = TapGestureRecognizer()..onTap = () => onOpenLocalPath(url);
          recognizers.add(rec);
        }
        final canOpen = rec != null;
        spans.add(TextSpan(
          text: label,
          mouseCursor: canOpen ? SystemMouseCursors.click : MouseCursor.defer,
          recognizer: rec,
          style: curStyle.copyWith(
            color: palette.brand,
            decoration: TextDecoration.underline,
            decorationColor: palette.brand.withValues(alpha: 0.52),
          ),
        ));
      } else if (m.group(4) != null || m.group(5) != null) {
        final inner = (m.group(4) ?? m.group(5))!;
        final boldStyle = curStyle.copyWith(fontWeight: FontWeight.w700);
        spans.add(TextSpan(style: boldStyle, children: parseFormatted(inner, boldStyle)));
      } else if (m.group(6) != null) {
        final strikeStyle = curStyle.copyWith(
          decoration: TextDecoration.lineThrough,
          color: palette.fgMuted,
        );
        spans.add(TextSpan(style: strikeStyle, children: parseFormatted(m.group(6)!, strikeStyle)));
      } else if (m.group(7) != null) {
        final emStyle = curStyle.copyWith(fontStyle: FontStyle.italic);
        spans.add(TextSpan(style: emStyle, children: parseFormatted(m.group(7)!, emStyle)));
      }
      cursor = m.end;
    }
    if (cursor < seg.length) {
      spans.addAll(linkifyBarePaths(seg.substring(cursor), curStyle));
    }
    return spans;
  }

  return parseFormatted(s, base);
}

// ── 多语言代码语法高亮 ───────────────────────────────────────────────────────

final _jsonTokenRe = RegExp(
  r'(//[^\n]*|/\*[\s\S]*?\*/)'
  r'|("(?:\\.|[^"\\])*")(?=\s*:)'
  r'|("(?:\\.|[^"\\])*")'
  r'|\b(true|false|null)\b'
  r'|(-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)',
);

final _codeTokenRe = RegExp(
  r'(//[^\n]*|#[^\n]*|/\*[\s\S]*?\*/)'
  r'|("(?:\\.|[^"\\])*"|'
  "'(?:\\\\.|[^'\\\\])*')"
  r'|\b(fn|let|mut|pub|struct|enum|impl|trait|match|if|else|for|while|loop|return|async|await|use|mod|crate|const|static|class|final|void|import|export|from|def|try|catch|except|finally|true|false|null|None|Some|Ok|Err|Result|Option|String|int|double|bool|var|type|interface|function|switch|case|break|continue|override|extends|implements|with|yield)\b'
  r'|\b([A-Z][A-Za-z0-9_]+)\b'
  r'|\b(\d+(?:\.\d+)?)\b',
);

List<TextSpan> ziHighlightCodeSpans(
  String code,
  String lang, {
  bool isDark = true,
  bool pureBlack = false,
}) {
  final normLang = lang.trim().toLowerCase();
  if (normLang.isEmpty || _matchesPlainFenceLang(normLang)) {
    return List<TextSpan>.unmodifiable([TextSpan(text: code)]);
  }
  final isJson = _matchesJsonFenceLang(normLang);
  final canCache = code.length <= 24000;
  final cacheKey = canCache ? '${isDark ? 1 : 0}${pureBlack ? 1 : 0}:$normLang:$code' : null;
  if (cacheKey != null) {
    final hit = _codeHighlightCache.remove(cacheKey);
    if (hit != null) {
      _codeHighlightCache[cacheKey] = hit;
      return hit;
    }
  }
  final styles = isJson
      ? (isDark
          ? [
              TextStyle(
                color: pureBlack ? const Color(0xFF9E9E9E) : const Color(0xFF94A3B8),
                fontStyle: FontStyle.italic,
              ),
              const TextStyle(color: Color(0xFF7DD3FC)),
              const TextStyle(color: Color(0xFF86EFAC)),
              const TextStyle(color: Color(0xFFFDBA74), fontWeight: FontWeight.w500),
              const TextStyle(color: Color(0xFFC4B5FD)),
            ]
          : const [
              TextStyle(color: Color(0xFF64748B), fontStyle: FontStyle.italic),
              TextStyle(color: Color(0xFF0369A1)),
              TextStyle(color: Color(0xFF15803D)),
              TextStyle(color: Color(0xFFB45309), fontWeight: FontWeight.w500),
              TextStyle(color: Color(0xFF6D28D9)),
            ])
      : (isDark
          ? [
              TextStyle(
                color: pureBlack ? const Color(0xFF9E9E9E) : const Color(0xFF94A3B8),
                fontStyle: FontStyle.italic,
              ),
              const TextStyle(color: Color(0xFF86EFAC)),
              const TextStyle(color: Color(0xFFFDBA74), fontWeight: FontWeight.w600),
              const TextStyle(color: Color(0xFFFDE68A)),
              const TextStyle(color: Color(0xFF93C5FD)),
            ]
          : const [
              TextStyle(color: Color(0xFF64748B), fontStyle: FontStyle.italic),
              TextStyle(color: Color(0xFF15803D)),
              TextStyle(color: Color(0xFFC2410C), fontWeight: FontWeight.w600),
              TextStyle(color: Color(0xFFB45309)),
              TextStyle(color: Color(0xFF1D4ED8)),
            ]);
  final re = isJson ? _jsonTokenRe : _codeTokenRe;
  final out = <TextSpan>[];
  var cursor = 0;
  for (final m in re.allMatches(code)) {
    if (m.start > cursor) out.add(TextSpan(text: code.substring(cursor, m.start)));
    for (var g = 1; g <= 5; g++) {
      final seg = m.group(g);
      if (seg != null) {
        out.add(TextSpan(text: seg, style: styles[g - 1]));
        break;
      }
    }
    cursor = m.end;
  }
  if (cursor < code.length) out.add(TextSpan(text: code.substring(cursor)));
  final result = List<TextSpan>.unmodifiable(out);
  if (cacheKey != null) {
    if (_codeHighlightCache.length >= 28) {
      _codeHighlightCache.remove(_codeHighlightCache.keys.first);
    }
    _codeHighlightCache[cacheKey] = result;
  }
  return result;
}

bool _matchesPlainFenceLang(String norm) =>
    norm == 'txt' ||
    norm == 'text' ||
    norm == 'plaintext' ||
    norm == 'plain' ||
    norm == 'ascii' ||
    norm == 'log';

bool _matchesJsonFenceLang(String norm) =>
    norm == 'json' || norm == 'jsonc' || norm == 'json5' || norm == 'jsonl';
