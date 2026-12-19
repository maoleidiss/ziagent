import 'dart:async';
import 'dart:math' as math;
import 'dart:typed_data';

import 'package:flutter/widgets.dart';

import '../theme/design_tokens.g.dart';
import '../theme/zi_theme.dart';
import 'rich_markdown.dart';
import 'selectable_area.dart';
import 'zi_controls.dart';

class ZiMarkdownHeading {
  const ZiMarkdownHeading({
    required this.level,
    required this.title,
    required this.lineFraction,
  });

  final int level;
  final String title;
  final double lineFraction;
}

/// 从 Markdown 文本提取目录标题（忽略围栏代码块中的 `#` 注释）。
List<ZiMarkdownHeading> ziExtractMarkdownHeadings(String markdown) {
  final lines = markdown.split('\n');
  if (lines.isEmpty) return const [];
  final headings = <ZiMarkdownHeading>[];
  var inFence = false;
  String fenceChar = '';
  for (var i = 0; i < lines.length; i++) {
    final trimmed = lines[i].trimLeft();
    if (trimmed.startsWith('```') || trimmed.startsWith('~~~')) {
      final ch = trimmed.substring(0, 3);
      if (!inFence) {
        inFence = true;
        fenceChar = ch;
      } else if (trimmed.startsWith(fenceChar)) {
        inFence = false;
      }
      continue;
    }
    if (inFence) continue;
    final m = RegExp(r'^(#{1,4})\s+(.+?)\s*#*\s*$').firstMatch(trimmed);
    if (m != null) {
      final level = m.group(1)!.length;
      final title = m.group(2)!.replaceAll(RegExp(r'[*_`\[\]]'), '').trim();
      if (title.isNotEmpty) {
        headings.add(
          ZiMarkdownHeading(
            level: level,
            title: title,
            lineFraction: lines.length <= 1 ? 0.0 : (i / (lines.length - 1)).clamp(0.0, 1.0),
          ),
        );
      }
    }
  }
  return headings;
}

/// 仿 Winc 侧边浮动目录指示条：
/// - 平时为极窄 22px 刻度条，显示各层级标题指示线及当前活跃章节高亮
/// - 悬停或点击 Pin 图钉自动展开为浮动液态玻璃目录面板
/// - 点击章节平滑定位并带轻高亮提示
class ZiMarkdownWithToc extends StatefulWidget {
  const ZiMarkdownWithToc({
    super.key,
    required this.data,
    required this.palette,
    required this.prefs,
    this.workspace,
    this.initialScrollOffset = 0.0,
    this.onScrollChanged,
    this.externalScrollController,
    this.onTapImage,
    this.onOpenLocalPath,
    this.onToggleTask,
    this.onCopyToast,
  });

  final String data;
  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final String? workspace;
  final double initialScrollOffset;
  final ValueChanged<double>? onScrollChanged;
  final ScrollController? externalScrollController;
  final void Function(String src, String alt, Uint8List? bytes)? onTapImage;
  final ValueChanged<String>? onOpenLocalPath;
  final void Function(int taskIndex, bool nextChecked)? onToggleTask;
  final ValueChanged<String>? onCopyToast;

  @override
  State<ZiMarkdownWithToc> createState() => _ZiMarkdownWithTocState();
}

class _ZiMarkdownWithTocState extends State<ZiMarkdownWithToc> {
  late final ScrollController _ownScrollCtrl = ScrollController();
  ScrollController get _scrollCtrl => widget.externalScrollController ?? _ownScrollCtrl;
  List<ZiMarkdownHeading> _headings = const [];
  int _activeIdx = 0;
  int? _flashIdx;
  bool _hovered = false;
  bool _pinned = false;
  bool _restoredInitial = false;
  Timer? _flashTimer;

  @override
  void initState() {
    super.initState();
    _headings = ziExtractMarkdownHeadings(widget.data);
    _scrollCtrl.addListener(_onScroll);
    if (widget.initialScrollOffset > 0) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && !_restoredInitial && _scrollCtrl.hasClients) {
          _restoredInitial = true;
          final maxE = _scrollCtrl.position.maxScrollExtent;
          if (maxE > 0) _scrollCtrl.jumpTo(widget.initialScrollOffset.clamp(0.0, maxE));
        }
      });
    }
  }

  @override
  void didUpdateWidget(covariant ZiMarkdownWithToc oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.data != oldWidget.data) {
      _headings = ziExtractMarkdownHeadings(widget.data);
      if (_activeIdx >= _headings.length) _activeIdx = 0;
    }
  }

  @override
  void dispose() {
    _flashTimer?.cancel();
    _scrollCtrl.removeListener(_onScroll);
    _ownScrollCtrl.dispose();
    super.dispose();
  }

  void _onScroll() {
    if (!_scrollCtrl.hasClients) return;
    widget.onScrollChanged?.call(_scrollCtrl.offset);
    if (_headings.length < 2) return;
    final maxExt = _scrollCtrl.position.maxScrollExtent;
    final frac = maxExt <= 0 ? 0.0 : (_scrollCtrl.offset / maxExt).clamp(0.0, 1.0);
    var active = 0;
    for (var i = 0; i < _headings.length; i++) {
      if (_headings[i].lineFraction <= frac + 0.035) {
        active = i;
      } else {
        break;
      }
    }
    if (active != _activeIdx && mounted) {
      setState(() => _activeIdx = active);
    }
  }

  void _jumpToHeading(int idx) {
    if (idx < 0 || idx >= _headings.length) return;
    setState(() {
      _activeIdx = idx;
      _flashIdx = idx;
    });
    _flashTimer?.cancel();
    _flashTimer = Timer(const Duration(milliseconds: 700), () {
      if (mounted) setState(() => _flashIdx = null);
    });
    if (_scrollCtrl.hasClients) {
      final target = _scrollCtrl.position.maxScrollExtent * _headings[idx].lineFraction;
      unawaited(
        _scrollCtrl.animateTo(
          target.clamp(0.0, _scrollCtrl.position.maxScrollExtent),
          duration: const Duration(milliseconds: 210),
          curve: Curves.easeOutCubic,
        ),
      );
    }
  }

  void _jumpToAnchor(String slug) {
    final norm = slug.trim().toLowerCase().replaceAll(RegExp(r'\s+'), '-');
    if (norm.isEmpty) return;
    for (var i = 0; i < _headings.length; i++) {
      final hNorm = _headings[i].title.trim().toLowerCase().replaceAll(RegExp(r'\s+'), '-');
      if (hNorm == norm || _headings[i].title.trim().toLowerCase() == slug.trim().toLowerCase()) {
        _jumpToHeading(i);
        return;
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final showRail = _headings.length >= 2;
    final expanded = showRail && (_pinned || _hovered);
    final en = widget.prefs.language == 'en';

    return Stack(
      children: [
        SingleChildScrollView(
          controller: _scrollCtrl,
          padding: EdgeInsets.fromLTRB(16, 16, showRail ? 34 : 16, 20),
          child: ZiSelectableArea(
            child: ZiRichMarkdown(
              data: widget.data.isEmpty ? '*(空文档)*' : widget.data,
              palette: p,
              workspace: widget.workspace,
              onTapImage: widget.onTapImage,
              onOpenAnchor: _jumpToAnchor,
              onOpenLocalPath: widget.onOpenLocalPath,
              onToggleTask: widget.onToggleTask,
              onCopyToast: widget.onCopyToast,
            ),
          ),
        ),
        if (showRail)
          Positioned(
            top: 12,
            right: 8,
            bottom: 12,
            child: MouseRegion(
              onEnter: (_) => setState(() => _hovered = true),
              onExit: (_) => setState(() => _hovered = false),
              child: Align(
                alignment: Alignment.topRight,
                child: expanded
                    ? ZiGlassPanel.fromPrefs(
                        palette: p,
                        prefs: widget.prefs,
                        layer: ZiGlassLayer.popover,
                        radius: 12,
                        elevated: true,
                        padding: const EdgeInsets.fromLTRB(8, 8, 8, 8),
                        child: ConstrainedBox(
                          constraints: const BoxConstraints(maxWidth: 214, maxHeight: 380),
                          child: Column(
                            mainAxisSize: MainAxisSize.min,
                            crossAxisAlignment: CrossAxisAlignment.stretch,
                            children: [
                              Row(
                                children: [
                                  const SizedBox(width: 4),
                                  Text(
                                    en ? 'Outline (${_headings.length})' : '目录 (${_headings.length})',
                                    style: TextStyle(fontSize: 11.2, fontWeight: FontWeight.w600, color: p.muted),
                                  ),
                                  const Spacer(),
                                  ZiIconButton(
                                    icon: 'pin',
                                    palette: p,
                                    size: 22,
                                    iconSize: 12.2,
                                    radius: 6,
                                    active: _pinned,
                                    tooltip: _pinned ? (en ? 'Unpin outline' : '取消固定目录') : (en ? 'Pin outline' : '固定目录面板'),
                                    onTap: () => setState(() => _pinned = !_pinned),
                                  ),
                                ],
                              ),
                              const SizedBox(height: 4),
                              Flexible(
                                child: ListView.builder(
                                  shrinkWrap: true,
                                  itemCount: _headings.length,
                                  itemBuilder: (_, idx) {
                                    final h = _headings[idx];
                                    final active = idx == _activeIdx;
                                    final flashed = idx == _flashIdx;
                                    final indent = ((h.level - 1) * 9.0 + 6.0).clamp(6.0, 36.0);
                                    return ZiHoverTap(
                                      onTap: () => _jumpToHeading(idx),
                                      builder: (_, hvr, _) => AnimatedContainer(
                                        duration: const Duration(milliseconds: 140),
                                        margin: const EdgeInsets.only(bottom: 1.5),
                                        padding: EdgeInsets.fromLTRB(indent, 4, 6, 4),
                                        decoration: BoxDecoration(
                                          color: flashed
                                              ? p.brand.withValues(alpha: 0.22)
                                              : (active ? p.brandSoft : (hvr ? p.hover : null)),
                                          borderRadius: BorderRadius.circular(6),
                                        ),
                                        child: Text(
                                          h.title,
                                          maxLines: 1,
                                          overflow: TextOverflow.ellipsis,
                                          style: TextStyle(
                                            fontSize: h.level <= 2 ? 11.5 : 11.0,
                                            fontWeight: active ? FontWeight.w600 : FontWeight.w400,
                                            color: active ? p.brand : p.ink,
                                          ),
                                        ),
                                      ),
                                    );
                                  },
                                ),
                              ),
                            ],
                          ),
                        ),
                      )
                    : Container(
                        width: 22,
                        padding: const EdgeInsets.symmetric(vertical: 8, horizontal: 4),
                        decoration: BoxDecoration(
                          color: p.surface.withValues(alpha: p.isDark ? 0.55 : 0.78),
                          borderRadius: BorderRadius.circular(10),
                          border: Border.all(color: p.line, width: 0.6),
                        ),
                        child: Column(
                          mainAxisSize: MainAxisSize.min,
                          crossAxisAlignment: CrossAxisAlignment.end,
                          children: [
                            for (var i = 0; i < math.min(_headings.length, 24); i++)
                              Container(
                                margin: const EdgeInsets.symmetric(vertical: 2.2),
                                width: i == _activeIdx ? 13.0 : (13.0 - (_headings[i].level - 1) * 2.2).clamp(5.0, 13.0),
                                height: 2.0,
                                decoration: BoxDecoration(
                                  color: i == _activeIdx ? p.brand : p.muted.withValues(alpha: 0.45),
                                  borderRadius: BorderRadius.circular(1),
                                ),
                              ),
                          ],
                        ),
                      ),
              ),
            ),
          ),
      ],
    );
  }
}
