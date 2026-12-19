import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';

import 'diff_hunk_view.dart';
import 'motion_widgets.dart';
import 'ui_palette.dart';

/// 跨端共享文件改动摘要卡片（默认展示最多 4 条，其余折叠按需展开 + 逐文件点击预览）。
class ZiDiffSummaryCard extends StatefulWidget {
  const ZiDiffSummaryCard({
    super.key,
    required this.files,
    required this.palette,
    required this.onOpenDiff,
    this.leadingIcon,
    this.fileIconBuilder,
    this.rowWrapper,
    this.cardWrapper,
    this.monoFontFamily = 'monospace',
    this.margin = const EdgeInsets.only(top: 8, bottom: 8),
    this.initialVisibleCount = 4,
    this.lang = 'zh-CN',
    this.hoverPreview = true,
  });

  final List<FileDiffView> files;
  final ZiUiPalette palette;
  final ValueChanged<FileDiffView> onOpenDiff;
  final Widget? leadingIcon;
  final Widget Function(FileDiffView file, Color color)? fileIconBuilder;
  final Widget Function(BuildContext context, VoidCallback onTap, Widget child)?
      rowWrapper;
  final Widget Function(Widget child)? cardWrapper;
  final String monoFontFamily;
  final EdgeInsetsGeometry margin;
  final int initialVisibleCount;
  final String lang;
  final bool hoverPreview;

  static ({List<FileDiffView> visible, int hiddenCount}) partitionVisible(
    List<FileDiffView> files, {
    int limit = 4,
    bool expanded = false,
  }) {
    if (expanded || files.length <= limit) return (visible: files, hiddenCount: 0);
    return (visible: files.sublist(0, limit), hiddenCount: files.length - limit);
  }

  @override
  State<ZiDiffSummaryCard> createState() => _ZiDiffSummaryCardState();
}

class _ZiDiffSummaryCardState extends State<ZiDiffSummaryCard> {
  bool _expanded = false;

  @override
  void didUpdateWidget(covariant ZiDiffSummaryCard oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.files.length <= widget.initialVisibleCount && _expanded) {
      _expanded = false;
    }
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final files = widget.files;
    final part = ZiDiffSummaryCard.partitionVisible(files, limit: widget.initialVisibleCount, expanded: _expanded);
    final hasOverflow = files.length > widget.initialVisibleCount;
    final visibleFiles = part.visible;
    final hiddenCount = part.hiddenCount;
    var totalAdd = 0;
    var totalDel = 0;
    for (final f in files) {
      totalAdd += f.added;
      totalDel += f.removed;
    }

    Widget counter(int add, int del, double fontSize) => Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            if (add > 0)
              ZiHopNumber(
                prefix: '+',
                text: '$add',
                style: TextStyle(
                  fontFamily: widget.monoFontFamily,
                  fontSize: fontSize,
                  fontWeight: FontWeight.w600,
                  color: p.accentGreen,
                ),
              ),
            if (add > 0 && del > 0) const SizedBox(width: 5),
            if (del > 0)
              ZiHopNumber(
                prefix: '-',
                text: '$del',
                style: TextStyle(
                  fontFamily: widget.monoFontFamily,
                  fontSize: fontSize,
                  fontWeight: FontWeight.w600,
                  color: p.dangerRed,
                ),
              ),
          ],
        );

    Widget wrapTap(VoidCallback onTap, Widget child) => widget.rowWrapper != null
        ? widget.rowWrapper!(context, onTap, child)
        : GestureDetector(behavior: HitTestBehavior.opaque, onTap: onTap, child: child);

    final en = widget.lang == 'en';
    final toggleLabel = _expanded
        ? (en ? 'Collapse file list' : '收起文件列表')
        : (en ? 'Show $hiddenCount more files' : '展开其余 $hiddenCount 个文件');

    final content = Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 8),
          child: Row(
            children: [
              if (widget.leadingIcon != null) ...[
                widget.leadingIcon!,
                const SizedBox(width: 6),
              ],
              ZiHopNumber(
                prefix: en ? 'Changed · ' : '改动文件 · ',
                text: '${files.length}',
                suffix: en ? (files.length == 1 ? ' file' : ' files') : ' 个文件',
                style: TextStyle(
                  fontSize: 12,
                  fontWeight: FontWeight.w600,
                  color: p.fg,
                ),
              ),
              const Spacer(),
              counter(totalAdd, totalDel, 11),
            ],
          ),
        ),
        for (final f in visibleFiles) _buildRow(context, f, p, counter),
        if (hasOverflow)
          wrapTap(
            () => setState(() => _expanded = !_expanded),
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 6.5),
              decoration: BoxDecoration(
                border: Border(top: BorderSide(color: p.resolvedLine, width: 0.7)),
              ),
              child: Row(
                mainAxisAlignment: MainAxisAlignment.center,
                children: [
                  Text(
                    toggleLabel,
                    style: TextStyle(
                      fontSize: 11.2,
                      fontWeight: FontWeight.w500,
                      color: p.fgMuted,
                    ),
                  ),
                ],
              ),
            ),
          ),
      ],
    );

    if (widget.cardWrapper != null) return widget.cardWrapper!(content);
    return Container(
      margin: widget.margin,
      decoration: BoxDecoration(
        color: p.surfaceElevated,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: p.borderSubtle),
      ),
      child: content,
    );
  }

  Widget _buildRow(
    BuildContext context,
    FileDiffView f,
    ZiUiPalette p,
    Widget Function(int add, int del, double fontSize) counter,
  ) {
    final col = switch (f.kind) {
      'created' => p.accentGreen,
      'deleted' => p.dangerRed,
      _ => p.warnAmber,
    };
    final total = (f.added + f.removed).clamp(1, 100000);
    final addFlex = ((f.added / total) * 100).round().clamp(f.added > 0 ? 18 : 0, 100);
    final delFlex = ((f.removed / total) * 100).round().clamp(f.removed > 0 ? 18 : 0, 100);
    final inner = Container(
      padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 7),
      decoration: BoxDecoration(
        border: Border(top: BorderSide(color: p.resolvedLine, width: 0.7)),
      ),
      child: Row(
        children: [
          widget.fileIconBuilder?.call(f, col) ??
              Container(
                width: 6,
                height: 6,
                decoration: BoxDecoration(shape: BoxShape.circle, color: col),
              ),
          const SizedBox(width: 7),
          Expanded(
            child: Text(
              f.path,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: TextStyle(
                fontFamily: widget.monoFontFamily,
                fontSize: 11.4,
                color: p.fg,
              ),
            ),
          ),
          const SizedBox(width: 8),
          if (f.added > 0 || f.removed > 0) ...[
            ClipRRect(
              borderRadius: BorderRadius.circular(999),
              child: SizedBox(
                width: 34,
                height: 4,
                child: Row(
                  children: [
                    if (addFlex > 0) Expanded(flex: addFlex, child: Container(color: p.accentGreen)),
                    if (delFlex > 0) Expanded(flex: delFlex, child: Container(color: p.dangerRed)),
                  ],
                ),
              ),
            ),
            const SizedBox(width: 7),
          ],
          counter(f.added, f.removed, 10.6),
        ],
      ),
    );
    final hoverChild = (widget.hoverPreview && f.hunks.isNotEmpty)
        ? ZiHoverDiffPreview(file: f, palette: p, child: inner)
        : inner;
    if (widget.rowWrapper != null) return widget.rowWrapper!(context, () => widget.onOpenDiff(f), hoverChild);
    return GestureDetector(
      behavior: HitTestBehavior.opaque,
      onTap: () => widget.onOpenDiff(f),
      child: hoverChild,
    );
  }
}

/// 文件条悬停差异卡：停留约 420ms 后浮出截断红绿差异，移开即收；仅预览、不接管点击。
class ZiHoverDiffPreview extends StatefulWidget {
  const ZiHoverDiffPreview({super.key, required this.file, required this.palette, required this.child});
  final FileDiffView file;
  final ZiUiPalette palette;
  final Widget child;
  @override
  State<ZiHoverDiffPreview> createState() => ZiHoverDiffPreviewState();
}

class ZiHoverDiffPreviewState extends State<ZiHoverDiffPreview> {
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
    _timer = Timer(const Duration(milliseconds: 420), () {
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
    final f = widget.file;
    final card = Container(
      width: 440,
      constraints: const BoxConstraints(maxHeight: 280),
      decoration: BoxDecoration(
        color: p.surfaceElevated,
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: p.borderSubtle),
        boxShadow: const [BoxShadow(color: Color(0x33000000), blurRadius: 14, offset: Offset(0, 6))],
      ),
      child: ClipRRect(
        borderRadius: BorderRadius.circular(10),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 7),
              child: Row(
                children: [
                  Expanded(child: Text(f.path, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11, fontWeight: FontWeight.w600, color: p.fg))),
                  const SizedBox(width: 8),
                  Text('+${f.added}', style: TextStyle(fontSize: 11, fontWeight: FontWeight.w600, color: p.accentGreen)),
                  const SizedBox(width: 5),
                  Text('-${f.removed}', style: TextStyle(fontSize: 11, fontWeight: FontWeight.w600, color: p.dangerRed)),
                ],
              ),
            ),
            Flexible(child: ZiLineDiffView(files: [f], palette: p, compact: true, maxHeight: 220, showFileHeaders: false)),
          ],
        ),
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
        child: MouseRegion(onEnter: (_) => _schedule(), onExit: (_) => _cancel(), child: widget.child),
      ),
    );
  }
}
