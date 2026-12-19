import 'dart:math' as math;

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'ui_palette.dart';

enum ZiMermaidKind { flowchart, sequence, pie, mindmap, state, unknown }

/// 纯 Skia 原生 Mermaid 图表解析与渲染组件（零 WebView、跨 Desktop / Mobile 共享）：
/// - 支持 Flowchart/Graph (TB/TD/BT/LR/RL + 子图 + 多形状节点 + 箭头标签)
/// - 支持 SequenceDiagram (Participant/Actor + 实/虚/异步/销毁消息 + Note + Loop/Alt 框)
/// - 支持 Pie 图 (标题 + 扇区 + 图例数值/百分比)
/// - 支持 Mindmap (缩进树 + 彩色分支弧线)
/// - 支持 StateDiagram-v2 (状态节点 + 转换边)
/// - 内置源码切换、复制源码、以及点击弹窗全屏缩放查看器 (`InteractiveViewer`)
class ZiMermaidView extends StatefulWidget {
  const ZiMermaidView({
    super.key,
    required this.source,
    required this.palette,
    this.fontScale = 1.0,
    this.streaming = false,
    this.onCopyToast,
    this.codeFallbackBuilder,
    this.copyBadgeBuilder,
  });

  final String source;
  final ZiUiPalette palette;
  final double fontScale;
  final bool streaming;
  final ValueChanged<String>? onCopyToast;
  final Widget Function(String code)? codeFallbackBuilder;
  final Widget Function({
    required String text,
    required String toast,
    required String idleLabel,
    required double fontSize,
    required bool darkSlate,
    required bool showIcon,
  })? copyBadgeBuilder;

  @override
  State<ZiMermaidView> createState() => _ZiMermaidViewState();
}

class _ZiMermaidViewState extends State<ZiMermaidView> {
  bool _showSource = false;
  late _MermaidParsed _parsed;

  @override
  void initState() {
    super.initState();
    _parsed = _parseMermaid(widget.source);
  }

  @override
  void didUpdateWidget(covariant ZiMermaidView oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.source != widget.source) {
      _parsed = _parseMermaid(widget.source);
    }
  }

  void _openFullscreen(BuildContext context) {
    final overlay = Overlay.maybeOf(context, rootOverlay: true);
    if (overlay == null) return;
    late OverlayEntry entry;
    entry = OverlayEntry(
      builder: (_) => _MermaidFullscreenModal(
        parsed: _parsed,
        source: widget.source,
        palette: widget.palette,
        onCopyToast: widget.onCopyToast,
        onClose: () => entry.remove(),
      ),
    );
    overlay.insert(entry);
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final pureBlack = p.presetId == 'pureBlack';
    final cardBg = p.isDark
        ? (pureBlack
            ? const Color(0xCC111113)
            : Color.alphaBlend(p.fg.withValues(alpha: 0.032), p.surface.withValues(alpha: 0.78)))
        : Color.alphaBlend(p.fg.withValues(alpha: 0.020), p.surface.withValues(alpha: 0.90));
    final headerBg = p.fg.withValues(alpha: p.isDark ? 0.045 : 0.030);
    final headerLine = p.resolvedLine.withValues(alpha: p.isDark ? 0.72 : 0.65);

    if (_showSource) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          _buildHeader(p, headerBg, headerLine, canFullscreen: _parsed.hasContent),
          if (widget.codeFallbackBuilder != null)
            widget.codeFallbackBuilder!(widget.source)
          else
            Container(
              padding: const EdgeInsets.all(12),
              decoration: BoxDecoration(
                color: cardBg,
                borderRadius: const BorderRadius.vertical(bottom: Radius.circular(10)),
                border: Border.all(color: p.borderSoft),
              ),
              child: Text(
                widget.source,
                style: TextStyle(
                  fontFamily: 'monospace',
                  fontSize: 12.0 * widget.fontScale,
                  height: 1.55,
                  color: p.fg,
                ),
              ),
            ),
        ],
      );
    }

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
            _buildHeader(p, headerBg, headerLine, canFullscreen: _parsed.hasContent),
            if (!_parsed.hasContent)
              Padding(
                padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 16),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      widget.streaming ? '正在生成 Mermaid 图表…' : 'Mermaid 源码（暂未识别到可绘制节点）',
                      style: TextStyle(
                        fontSize: 12.0 * widget.fontScale,
                        fontWeight: FontWeight.w500,
                        color: p.fgMuted,
                      ),
                    ),
                    if (!widget.streaming && widget.source.trim().isNotEmpty) ...[
                      const SizedBox(height: 8),
                      Text(
                        widget.source.trim(),
                        style: TextStyle(
                          fontFamily: 'monospace',
                          fontSize: 11.4 * widget.fontScale,
                          height: 1.5,
                          color: p.fgSecondary,
                        ),
                      ),
                    ],
                  ],
                ),
              )
            else
              _MermaidCanvasBody(
                parsed: _parsed,
                palette: p,
                fontScale: widget.fontScale,
              ),
          ],
        ),
      ),
    );
  }

  Widget _buildHeader(
    ZiUiPalette p,
    Color headerBg,
    Color headerLine, {
    required bool canFullscreen,
  }) {
    final kindLabel = switch (_parsed.kind) {
      ZiMermaidKind.flowchart => 'FLOWCHART',
      ZiMermaidKind.sequence => 'SEQUENCE',
      ZiMermaidKind.pie => 'PIE CHART',
      ZiMermaidKind.mindmap => 'MINDMAP',
      ZiMermaidKind.state => 'STATE',
      ZiMermaidKind.unknown => 'MERMAID',
    };
    Widget pillBtn(String label, VoidCallback onTap, {bool active = false}) => GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: onTap,
          child: MouseRegion(
            cursor: SystemMouseCursors.click,
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
              decoration: BoxDecoration(
                color: active ? p.brandSoft : p.fg.withValues(alpha: p.isDark ? 0.06 : 0.045),
                borderRadius: BorderRadius.circular(5),
                border: Border.all(
                  color: active ? p.brand.withValues(alpha: 0.45) : p.resolvedLine.withValues(alpha: 0.6),
                  width: 0.6,
                ),
              ),
              child: Text(
                label,
                style: TextStyle(
                  fontSize: 10.2 * widget.fontScale,
                  fontWeight: FontWeight.w600,
                  color: active ? p.brand : p.fgSecondary,
                ),
              ),
            ),
          ),
        );

    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 6),
      decoration: BoxDecoration(
        color: headerBg,
        border: Border(bottom: BorderSide(color: headerLine)),
      ),
      child: Row(
        children: [
          Container(
            width: 6,
            height: 6,
            decoration: BoxDecoration(color: p.brand, shape: BoxShape.circle),
          ),
          const SizedBox(width: 6),
          Text(
            'Mermaid · $kindLabel',
            style: TextStyle(
              fontFamily: 'monospace',
              fontSize: 10.6 * widget.fontScale,
              fontWeight: FontWeight.w600,
              color: p.fgMuted,
            ),
          ),
          const Spacer(),
          pillBtn(_showSource ? '图表' : '源码', () => setState(() => _showSource = !_showSource), active: _showSource),
          if (canFullscreen) ...[
            const SizedBox(width: 5),
            pillBtn('放大', () => _openFullscreen(context)),
          ],
          const SizedBox(width: 5),
          widget.copyBadgeBuilder?.call(
                text: widget.source,
                toast: '已复制 Mermaid 源码',
                idleLabel: 'Copy',
                fontSize: 10.2 * widget.fontScale,
                darkSlate: p.isDark,
                showIcon: true,
              ) ??
              pillBtn('Copy', () {
                Clipboard.setData(ClipboardData(text: widget.source));
                widget.onCopyToast?.call('已复制 Mermaid 源码');
              }),
        ],
      ),
    );
  }
}

class _MermaidFullscreenModal extends StatefulWidget {
  const _MermaidFullscreenModal({
    required this.parsed,
    required this.source,
    required this.palette,
    required this.onClose,
    this.onCopyToast,
  });

  final _MermaidParsed parsed;
  final String source;
  final ZiUiPalette palette;
  final VoidCallback onClose;
  final ValueChanged<String>? onCopyToast;

  @override
  State<_MermaidFullscreenModal> createState() => _MermaidFullscreenModalState();
}

class _MermaidFullscreenModalState extends State<_MermaidFullscreenModal> {
  final TransformationController _ctrl = TransformationController();
  double _scale = 1.0;

  @override
  void initState() {
    super.initState();
    _ctrl.addListener(() {
      final next = _ctrl.value.getMaxScaleOnAxis();
      if ((next - _scale).abs() > 0.01 && mounted) setState(() => _scale = next);
    });
  }

  @override
  void dispose() {
    _ctrl.dispose();
    super.dispose();
  }

  void _zoom(double s) {
    final target = s.clamp(0.35, 5.0);
    setState(() {
      _scale = target;
      _ctrl.value = Matrix4.diagonal3Values(target, target, 1.0);
    });
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final layout = _layoutMermaid(widget.parsed, maxWidth: 1120);
    Widget chip(String text, VoidCallback onTap) => GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: onTap,
          child: MouseRegion(
            cursor: SystemMouseCursors.click,
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 4),
              decoration: BoxDecoration(
                color: p.surfaceElevated,
                borderRadius: BorderRadius.circular(7),
                border: Border.all(color: p.borderSubtle),
              ),
              child: Text(text, style: TextStyle(fontSize: 11.6, fontWeight: FontWeight.w600, color: p.fg)),
            ),
          ),
        );

    return Focus(
      autofocus: true,
      onKeyEvent: (_, ev) {
        if (ev is KeyDownEvent && ev.logicalKey == LogicalKeyboardKey.escape) {
          widget.onClose();
          return KeyEventResult.handled;
        }
        return KeyEventResult.ignored;
      },
      child: GestureDetector(
        onTap: widget.onClose,
        child: ColoredBox(
          color: const Color(0xB8090B10),
          child: Center(
            child: GestureDetector(
              onTap: () {},
              child: Container(
                width: math.min(MediaQuery.sizeOf(context).width * 0.88, 1180),
                height: math.min(MediaQuery.sizeOf(context).height * 0.86, 820),
                decoration: BoxDecoration(
                  color: p.isDark ? const Color(0xFF13161E) : const Color(0xFFFAFBFD),
                  borderRadius: BorderRadius.circular(14),
                  border: Border.all(color: p.borderSubtle),
                  
                ),
                clipBehavior: Clip.antiAlias,
                child: Column(
                  children: [
                    Container(
                      padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 9),
                      decoration: BoxDecoration(
                        color: p.surface,
                        border: Border(bottom: BorderSide(color: p.resolvedLine)),
                      ),
                      child: Row(
                        children: [
                          Text('Mermaid 图表全屏预览', style: TextStyle(fontSize: 13.0, fontWeight: FontWeight.w600, color: p.fg)),
                          const Spacer(),
                          chip('−', () => _zoom(_scale / 1.2)),
                          const SizedBox(width: 6),
                          chip('${(_scale * 100).round()}%', () => _zoom(1.0)),
                          const SizedBox(width: 6),
                          chip('+', () => _zoom(_scale * 1.2)),
                          const SizedBox(width: 10),
                          chip('复制源码', () {
                            Clipboard.setData(ClipboardData(text: widget.source));
                            widget.onCopyToast?.call('已复制 Mermaid 源码');
                          }),
                          const SizedBox(width: 8),
                          chip('关闭 (Esc)', widget.onClose),
                        ],
                      ),
                    ),
                    Expanded(
                      child: InteractiveViewer(
                        transformationController: _ctrl,
                        minScale: 0.35,
                        maxScale: 5.0,
                        boundaryMargin: const EdgeInsets.all(140),
                        child: Center(
                          child: Padding(
                            padding: const EdgeInsets.all(24),
                            child: CustomPaint(
                              size: layout.size,
                              painter: _MermaidPainter(layout: layout, palette: p),
                            ),
                          ),
                        ),
                      ),
                    ),
                  ],
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _MermaidCanvasBody extends StatelessWidget {
  const _MermaidCanvasBody({
    required this.parsed,
    required this.palette,
    required this.fontScale,
  });

  final _MermaidParsed parsed;
  final ZiUiPalette palette;
  final double fontScale;

  @override
  Widget build(BuildContext context) {
    return LayoutBuilder(
      builder: (context, box) {
        final availW = box.maxWidth.isFinite ? math.max(240.0, box.maxWidth) : 640.0;
        final layout = _layoutMermaid(parsed, maxWidth: availW, fontScale: fontScale);
        final needsHoriz = layout.size.width > availW + 2;
        final paint = CustomPaint(
          size: layout.size,
          painter: _MermaidPainter(layout: layout, palette: palette),
        );
        if (!needsHoriz) {
          return Center(
            child: Padding(
              padding: const EdgeInsets.symmetric(vertical: 10, horizontal: 8),
              child: paint,
            ),
          );
        }
        return SingleChildScrollView(
          scrollDirection: Axis.horizontal,
          padding: const EdgeInsets.symmetric(vertical: 10, horizontal: 10),
          child: paint,
        );
      },
    );
  }
}

// ── AST 模型 ─────────────────────────────────────────────────────────────────

enum _NodeShape { rect, round, stadium, circle, diamond, hexagon, database }

enum _EdgeStyle { solid, dotted, thick }

class _FlowNode {
  _FlowNode(this.id, {required this.label, this.shape = _NodeShape.round, this.subgraph});
  final String id;
  String label;
  _NodeShape shape;
  String? subgraph;
}

class _FlowEdge {
  const _FlowEdge(this.from, this.to, {this.label = '', this.style = _EdgeStyle.solid, this.bidirectional = false});
  final String from;
  final String to;
  final String label;
  final _EdgeStyle style;
  final bool bidirectional;
}

class _SeqParticipant {
  _SeqParticipant(this.id, this.alias, {this.isActor = false});
  final String id;
  String alias;
  final bool isActor;
}

class _SeqStep {
  const _SeqStep({
    required this.kind,
    this.from = '',
    this.to = '',
    this.text = '',
    this.dashed = false,
    this.arrowHead = true,
    this.groupLabel = '',
  });
  final String kind; // msg | note_left | note_right | note_over | frame_start | frame_else | frame_end
  final String from, to, text, groupLabel;
  final bool dashed, arrowHead;
}

class _PieSlice {
  const _PieSlice(this.label, this.value);
  final String label;
  final double value;
}

class _MindNode {
  _MindNode(this.text, this.indent);
  final String text;
  final int indent;
  final List<_MindNode> children = [];
}

class _MermaidParsed {
  _MermaidParsed({
    required this.kind,
    this.direction = 'TD',
    this.title = '',
    this.nodes = const [],
    this.edges = const [],
    this.participants = const [],
    this.seqSteps = const [],
    this.pieSlices = const [],
    this.mindRoot,
  });

  final ZiMermaidKind kind;
  final String direction;
  final String title;
  final List<_FlowNode> nodes;
  final List<_FlowEdge> edges;
  final List<_SeqParticipant> participants;
  final List<_SeqStep> seqSteps;
  final List<_PieSlice> pieSlices;
  final _MindNode? mindRoot;

  bool get hasContent =>
      nodes.isNotEmpty || participants.isNotEmpty || pieSlices.isNotEmpty || mindRoot != null;
}

// ── 解析器 ───────────────────────────────────────────────────────────────────

_MermaidParsed _parseMermaid(String raw) {
  final lines = raw
      .replaceAll('\r\n', '\n')
      .split('\n')
      .map((l) => l.trimRight())
      .where((l) {
        final t = l.trim();
        return t.isNotEmpty && !t.startsWith('%%');
      })
      .toList();
  if (lines.isEmpty) return _MermaidParsed(kind: ZiMermaidKind.unknown);

  var first = lines.first.trim();
  // 跳过 frontmatter `---`
  var startIdx = 0;
  if (first == '---') {
    for (var k = 1; k < lines.length; k++) {
      if (lines[k].trim() == '---') {
        startIdx = k + 1;
        break;
      }
    }
    if (startIdx >= lines.length) return _MermaidParsed(kind: ZiMermaidKind.unknown);
    first = lines[startIdx].trim();
  }
  final low = first.toLowerCase();

  if (low.startsWith('flowchart') || low.startsWith('graph')) {
    final parts = first.split(RegExp(r'\s+'));
    final dir = parts.length > 1 ? parts[1].toUpperCase() : 'TD';
    return _parseFlowchart(lines.sublist(startIdx + 1), dir);
  }
  if (low.startsWith('sequencediagram')) {
    return _parseSequence(lines.sublist(startIdx + 1));
  }
  if (low.startsWith('pie')) {
    return _parsePie(first, lines.sublist(startIdx + 1));
  }
  if (low.startsWith('mindmap')) {
    return _parseMindmap(lines.sublist(startIdx + 1));
  }
  if (low.startsWith('statediagram')) {
    return _parseStateAsFlow(lines.sublist(startIdx + 1));
  }
  // 启发式猜测流程图
  if (lines.any((l) => l.contains('-->') || l.contains('-.->') || l.contains('==>'))) {
    return _parseFlowchart(lines, 'TD');
  }
  return _MermaidParsed(kind: ZiMermaidKind.unknown);
}

({String id, String label, _NodeShape shape}) _parseNodeToken(String raw) {
  final t = raw.trim();
  final patterns = <(RegExp, _NodeShape)>[
    (RegExp(r'^([A-Za-z0-9_.-]+)\(\((.+)\)\)$'), _NodeShape.circle),
    (RegExp(r'^([A-Za-z0-9_.-]+)\(\[(.+)\]\)$'), _NodeShape.stadium),
    (RegExp(r'^([A-Za-z0-9_.-]+)\[\((.+)\)\]$'), _NodeShape.database),
    (RegExp(r'^([A-Za-z0-9_.-]+)\{\{(.+)\}\}$'), _NodeShape.hexagon),
    (RegExp(r'^([A-Za-z0-9_.-]+)\{(.+)\}$'), _NodeShape.diamond),
    (RegExp(r'^([A-Za-z0-9_.-]+)\[(.+)\]$'), _NodeShape.rect),
    (RegExp(r'^([A-Za-z0-9_.-]+)\((.+)\)$'), _NodeShape.round),
  ];
  for (final (re, shape) in patterns) {
    final m = re.firstMatch(t);
    if (m != null) {
      var lbl = m.group(2)!.trim();
      if ((lbl.startsWith('"') && lbl.endsWith('"')) || (lbl.startsWith("'") && lbl.endsWith("'"))) {
        lbl = lbl.substring(1, lbl.length - 1);
      }
      return (id: m.group(1)!, label: lbl.replaceAll('<br/>', '\n').replaceAll('<br>', '\n'), shape: shape);
    }
  }
  return (id: t.replaceAll(RegExp(r'[^A-Za-z0-9_.-]'), '_'), label: t, shape: _NodeShape.round);
}

_MermaidParsed _parseFlowchart(List<String> body, String direction) {
  final nodes = <String, _FlowNode>{};
  final edges = <_FlowEdge>[];
  String? curSubgraph;

  _FlowNode ensureNode(String token) {
    final parsed = _parseNodeToken(token);
    final existing = nodes[parsed.id];
    if (existing != null) {
      if (parsed.label != parsed.id && existing.label == existing.id) {
        existing.label = parsed.label;
        existing.shape = parsed.shape;
      }
      if (existing.subgraph == null && curSubgraph != null) existing.subgraph = curSubgraph;
      return existing;
    }
    final node = _FlowNode(parsed.id, label: parsed.label, shape: parsed.shape, subgraph: curSubgraph);
    nodes[parsed.id] = node;
    return node;
  }

  final edgeOpRe = RegExp(
    r'(<-->|<==>|<-.->|-->|==>|-.->|---|===|-\.-)'
    r'(?:\|([^|]+)\|)?',
  );
  final labeledArrowRe = RegExp(r'^(.+?)\s+--\s+([^>-]+?)\s+-->\s+(.+)$');
  final dottedLabelRe = RegExp(r'^(.+?)\s+-\.\s+([^.]+?)\s+\.->\s+(.+)$');

  for (final rawLine in body) {
    var line = rawLine.trim();
    if (line.isEmpty ||
        line.startsWith('classDef') ||
        line.startsWith('class ') ||
        line.startsWith('style ') ||
        line.startsWith('linkStyle') ||
        line.startsWith('click ')) {
      continue;
    }
    if (line.endsWith(';')) line = line.substring(0, line.length - 1).trim();
    if (line.startsWith('subgraph ')) {
      final rest = line.substring(9).trim();
      final bracket = RegExp(r'^[A-Za-z0-9_-]+\s*\[(.+)\]$').firstMatch(rest);
      curSubgraph = bracket != null ? bracket.group(1)!.trim() : rest;
      continue;
    }
    if (line == 'end') {
      curSubgraph = null;
      continue;
    }

    final lm = labeledArrowRe.firstMatch(line);
    if (lm != null) {
      final a = ensureNode(lm.group(1)!);
      final b = ensureNode(lm.group(3)!);
      edges.add(_FlowEdge(a.id, b.id, label: lm.group(2)!.trim()));
      continue;
    }
    final dm = dottedLabelRe.firstMatch(line);
    if (dm != null) {
      final a = ensureNode(dm.group(1)!);
      final b = ensureNode(dm.group(3)!);
      edges.add(_FlowEdge(a.id, b.id, label: dm.group(2)!.trim(), style: _EdgeStyle.dotted));
      continue;
    }

    final matches = edgeOpRe.allMatches(line).toList();
    if (matches.isNotEmpty) {
      var prevEnd = 0;
      _FlowNode? prevNode;
      for (var i = 0; i < matches.length; i++) {
        final m = matches[i];
        final leftTok = line.substring(prevEnd, m.start).trim();
        final leftNode = leftTok.isNotEmpty ? ensureNode(leftTok) : prevNode;
        final nextStart = m.end;
        final rightEnd = i + 1 < matches.length ? matches[i + 1].start : line.length;
        final rightTok = line.substring(nextStart, rightEnd).trim();
        if (leftNode != null && rightTok.isNotEmpty) {
          // 支持 A & B --> C 多目标拆分
          final leftParts = leftTok.isNotEmpty ? leftTok.split('&') : [leftNode.id];
          final rightParts = rightTok.split('&');
          final op = m.group(1)!;
          final style = op.contains('.')
              ? _EdgeStyle.dotted
              : (op.contains('=') ? _EdgeStyle.thick : _EdgeStyle.solid);
          final lbl = (m.group(2) ?? '').trim();
          final bidir = op.startsWith('<');
          for (final lp in leftParts) {
            final ln = ensureNode(lp);
            for (final rp in rightParts) {
              final rn = ensureNode(rp);
              edges.add(_FlowEdge(ln.id, rn.id, label: lbl, style: style, bidirectional: bidir));
              prevNode = rn;
            }
          }
        }
        prevEnd = rightEnd;
      }
      continue;
    }

    // 单节点声明
    ensureNode(line);
  }

  return _MermaidParsed(
    kind: ZiMermaidKind.flowchart,
    direction: const {'TB', 'TD', 'BT', 'LR', 'RL'}.contains(direction) ? direction : 'TD',
    nodes: nodes.values.toList(),
    edges: edges,
  );
}

_MermaidParsed _parseStateAsFlow(List<String> body) {
  final converted = <String>[];
  var startCount = 0;
  for (final l in body) {
    var t = l.trim();
    if (t.startsWith('direction ')) continue;
    if (t.contains('[*]')) {
      startCount++;
      t = t.replaceAll('[*]', t.startsWith('[*]') ? '_start_$startCount(( ))' : '_end_$startCount(( ))');
    }
    final colonIdx = t.indexOf(':');
    if (t.contains('-->') && colonIdx > 0) {
      final lhs = t.substring(0, colonIdx).trim();
      final lbl = t.substring(colonIdx + 1).trim();
      t = '$lhs|$lbl|';
      final arrowSplit = lhs.split('-->');
      if (arrowSplit.length == 2) {
        t = '${arrowSplit[0].trim()} -->|$lbl| ${arrowSplit[1].trim()}';
      }
    }
    converted.add(t);
  }
  final parsed = _parseFlowchart(converted, 'TD');
  return _MermaidParsed(
    kind: ZiMermaidKind.state,
    direction: parsed.direction,
    nodes: parsed.nodes,
    edges: parsed.edges,
  );
}

_MermaidParsed _parseSequence(List<String> body) {
  final parts = <String, _SeqParticipant>{};
  final steps = <_SeqStep>[];

  _SeqParticipant ensurePart(String id, {String? alias, bool actor = false}) {
    final cleanId = id.trim();
    return parts.putIfAbsent(cleanId, () => _SeqParticipant(cleanId, alias ?? cleanId, isActor: actor));
  }

  final partRe = RegExp(r'^(participant|actor)\s+([A-Za-z0-9_.-]+)(?:\s+as\s+(.+))?$');
  final msgRe = RegExp(r'^([A-Za-z0-9_.-]+)\s*(-->>|->>|-->|->|--x|-x|--\)|-\))\s*([A-Za-z0-9_.-]+)\s*:\s*(.*)$');
  final noteRe = RegExp(r'^Note\s+(left of|right of|over)\s+([^:]+):\s*(.*)$', caseSensitive: false);

  for (final raw in body) {
    final t = raw.trim();
    if (t.isEmpty || t.startsWith('autonumber') || t.startsWith('activate ') || t.startsWith('deactivate ')) {
      continue;
    }
    final pm = partRe.firstMatch(t);
    if (pm != null) {
      ensurePart(pm.group(2)!, alias: pm.group(3)?.trim(), actor: pm.group(1) == 'actor');
      continue;
    }
    final mm = msgRe.firstMatch(t);
    if (mm != null) {
      final from = mm.group(1)!.trim();
      final op = mm.group(2)!;
      final to = mm.group(3)!.trim();
      ensurePart(from);
      ensurePart(to);
      steps.add(_SeqStep(
        kind: 'msg',
        from: from,
        to: to,
        text: mm.group(4)!.trim(),
        dashed: op.startsWith('--'),
        arrowHead: op.contains('>') || op.contains(')'),
      ));
      continue;
    }
    final nm = noteRe.firstMatch(t);
    if (nm != null) {
      final pos = nm.group(1)!.toLowerCase();
      final targets = nm.group(2)!.split(',').map((s) => s.trim()).where((s) => s.isNotEmpty).toList();
      if (targets.isNotEmpty) {
        for (final tg in targets) {
          ensurePart(tg);
        }
        steps.add(_SeqStep(
          kind: pos.contains('left')
              ? 'note_left'
              : (pos.contains('right') ? 'note_right' : 'note_over'),
          from: targets.first,
          to: targets.last,
          text: nm.group(3)!.trim(),
        ));
      }
      continue;
    }
    if (t.startsWith('loop ') || t.startsWith('alt ') || t.startsWith('opt ') || t.startsWith('par ')) {
      steps.add(_SeqStep(kind: 'frame_start', groupLabel: t));
    } else if (t.startsWith('else')) {
      steps.add(_SeqStep(kind: 'frame_else', groupLabel: t));
    } else if (t == 'end') {
      steps.add(const _SeqStep(kind: 'frame_end'));
    }
  }

  return _MermaidParsed(
    kind: ZiMermaidKind.sequence,
    participants: parts.values.toList(),
    seqSteps: steps,
  );
}

_MermaidParsed _parsePie(String header, List<String> body) {
  var title = '';
  final inlineTitle = RegExp(r'title\s+(.+)$', caseSensitive: false).firstMatch(header);
  if (inlineTitle != null) title = inlineTitle.group(1)!.trim();
  final slices = <_PieSlice>[];
  final sliceRe = RegExp(r'^"([^"]+)"\s*:\s*([0-9]+(?:\.[0-9]+)?)$');

  for (final raw in body) {
    final t = raw.trim();
    if (t.toLowerCase().startsWith('title ')) {
      title = t.substring(6).trim();
      continue;
    }
    final m = sliceRe.firstMatch(t);
    if (m != null) {
      final val = double.tryParse(m.group(2)!) ?? 0;
      if (val > 0) slices.add(_PieSlice(m.group(1)!, val));
    }
  }
  return _MermaidParsed(kind: ZiMermaidKind.pie, title: title, pieSlices: slices);
}

_MermaidParsed _parseMindmap(List<String> body) {
  if (body.isEmpty) return _MermaidParsed(kind: ZiMermaidKind.mindmap);
  final stack = <_MindNode>[];
  _MindNode? root;

  String cleanNode(String raw) {
    var t = raw.trim();
    if (t.startsWith('root')) t = t.substring(4).trim();
    for (final (l, r) in const [('((', '))'), ('([', '])'), ('(', ')'), ('[', ']'), ('{', '}')]) {
      if (t.startsWith(l) && t.endsWith(r) && t.length > l.length + r.length) {
        return t.substring(l.length, t.length - r.length).trim();
      }
    }
    return t;
  }

  for (final raw in body) {
    if (raw.trim().isEmpty) continue;
    final indent = raw.length - raw.trimLeft().length;
    final label = cleanNode(raw);
    if (label.isEmpty) continue;
    final node = _MindNode(label, indent);
    if (root == null) {
      root = node;
      stack.add(node);
      continue;
    }
    while (stack.length > 1 && stack.last.indent >= indent) {
      stack.removeLast();
    }
    stack.last.children.add(node);
    stack.add(node);
  }

  return _MermaidParsed(kind: ZiMermaidKind.mindmap, mindRoot: root);
}

// ── 几何布局引擎 ─────────────────────────────────────────────────────────────

class _PositionedNode {
  const _PositionedNode(this.node, this.rect);
  final _FlowNode node;
  final Rect rect;
}

class _PositionedSubgraph {
  const _PositionedSubgraph(this.title, this.rect);
  final String title;
  final Rect rect;
}

class _MermaidLayout {
  const _MermaidLayout({
    required this.parsed,
    required this.size,
    required this.fontScale,
    this.flowNodes = const {},
    this.subgraphs = const [],
    this.seqPartX = const {},
    this.seqStepY = const [],
  });

  final _MermaidParsed parsed;
  final Size size;
  final double fontScale;
  final Map<String, _PositionedNode> flowNodes;
  final List<_PositionedSubgraph> subgraphs;
  final Map<String, double> seqPartX;
  final List<double> seqStepY;
}

_MermaidLayout _layoutMermaid(_MermaidParsed parsed, {required double maxWidth, double fontScale = 1.0}) {
  switch (parsed.kind) {
    case ZiMermaidKind.sequence:
      return _layoutSequence(parsed, maxWidth, fontScale);
    case ZiMermaidKind.pie:
      return _layoutPie(parsed, maxWidth, fontScale);
    case ZiMermaidKind.mindmap:
      return _layoutMindmap(parsed, maxWidth, fontScale);
    case ZiMermaidKind.flowchart:
    case ZiMermaidKind.state:
      return _layoutFlowchart(parsed, maxWidth, fontScale);
    case ZiMermaidKind.unknown:
      return _MermaidLayout(parsed: parsed, size: const Size(200, 60), fontScale: fontScale);
  }
}

Size _measureTextSize(String text, double fontSize, FontWeight weight, {double maxW = 190}) {
  final tp = TextPainter(
    text: TextSpan(
      text: text,
      style: TextStyle(fontSize: fontSize, fontWeight: weight, height: 1.3),
    ),
    textDirection: TextDirection.ltr,
    textAlign: TextAlign.center,
  )..layout(maxWidth: maxW);
  return tp.size;
}

_MermaidLayout _layoutFlowchart(_MermaidParsed parsed, double maxWidth, double fontScale) {
  final nodes = parsed.nodes;
  if (nodes.isEmpty) {
    return _MermaidLayout(parsed: parsed, size: const Size(200, 80), fontScale: fontScale);
  }
  final horizontal = parsed.direction == 'LR' || parsed.direction == 'RL';
  final reversed = parsed.direction == 'BT' || parsed.direction == 'RL';

  final inDeg = <String, int>{for (final n in nodes) n.id: 0};
  final adj = <String, List<String>>{for (final n in nodes) n.id: []};
  for (final e in parsed.edges) {
    if (e.from == e.to) continue;
    adj[e.from]?.add(e.to);
    inDeg[e.to] = (inDeg[e.to] ?? 0) + 1;
  }

  // 拓扑分层（带环路安全限深）
  final layerOf = <String, int>{for (final n in nodes) n.id: 0};
  final queue = <String>[for (final n in nodes) if ((inDeg[n.id] ?? 0) == 0) n.id];
  if (queue.isEmpty) queue.add(nodes.first.id);
  final visitedEdgeCount = <String, int>{};
  var head = 0;
  while (head < queue.length && head < nodes.length * 8) {
    final u = queue[head++];
    final lu = layerOf[u] ?? 0;
    for (final v in adj[u] ?? const <String>[]) {
      final edgeKey = '$u->$v';
      final hits = (visitedEdgeCount[edgeKey] ?? 0) + 1;
      if (hits > 2) continue;
      visitedEdgeCount[edgeKey] = hits;
      if ((layerOf[v] ?? 0) <= lu) {
        layerOf[v] = lu + 1;
        queue.add(v);
      }
    }
  }
  final maxLayer = layerOf.values.fold<int>(0, math.max);
  if (reversed) {
    for (final id in layerOf.keys.toList()) {
      layerOf[id] = maxLayer - layerOf[id]!;
    }
  }

  final layers = <int, List<_FlowNode>>{};
  for (final n in nodes) {
    layers.putIfAbsent(layerOf[n.id] ?? 0, () => []).add(n);
  }

  final nodeSizes = <String, Size>{};
  for (final n in nodes) {
    final ts = _measureTextSize(n.label, 12.0 * fontScale, FontWeight.w500, maxW: 180);
    final padW = n.shape == _NodeShape.diamond ? 42.0 : (n.shape == _NodeShape.circle ? 24.0 : 28.0);
    final padH = n.shape == _NodeShape.diamond ? 26.0 : 18.0;
    var w = (ts.width + padW).clamp(64.0, 220.0);
    var h = (ts.height + padH).clamp(36.0, 120.0);
    if (n.shape == _NodeShape.circle) {
      final d = math.max(w, h).clamp(38.0, 96.0);
      w = d;
      h = d;
    }
    nodeSizes[n.id] = Size(w, h);
  }

  const gapMain = 50.0;
  const gapCross = 28.0;
  const pad = 24.0;

  final sortedLayerKeys = layers.keys.toList()..sort();
  final layerDepth = <int, double>{};
  final layerSpan = <int, double>{};
  for (final l in sortedLayerKeys) {
    final list = layers[l]!;
    var maxD = 0.0;
    var totalC = 0.0;
    for (var i = 0; i < list.length; i++) {
      final sz = nodeSizes[list[i].id]!;
      maxD = math.max(maxD, horizontal ? sz.width : sz.height);
      totalC += (horizontal ? sz.height : sz.width) + (i > 0 ? gapCross : 0);
    }
    layerDepth[l] = maxD;
    layerSpan[l] = totalC;
  }

  final maxCrossSpan = layerSpan.values.fold<double>(0.0, math.max);
  final totalMainSpan = layerDepth.values.fold<double>(0.0, (a, b) => a + b) +
      math.max(0, sortedLayerKeys.length - 1) * gapMain;

  final totalW = math.max(horizontal ? totalMainSpan + pad * 2 : maxCrossSpan + pad * 2, 220.0);
  final totalH = math.max(horizontal ? maxCrossSpan + pad * 2 : totalMainSpan + pad * 2, 120.0);

  final posNodes = <String, _PositionedNode>{};
  var mainCursor = pad;
  for (final l in sortedLayerKeys) {
    final list = layers[l]!;
    final depth = layerDepth[l]!;
    final span = layerSpan[l]!;
    var crossCursor = ((horizontal ? totalH : totalW) - span) / 2;
    for (final n in list) {
      final sz = nodeSizes[n.id]!;
      final x = horizontal ? mainCursor + (depth - sz.width) / 2 : crossCursor;
      final y = horizontal ? crossCursor : mainCursor + (depth - sz.height) / 2;
      posNodes[n.id] = _PositionedNode(n, Rect.fromLTWH(x, y, sz.width, sz.height));
      crossCursor += (horizontal ? sz.height : sz.width) + gapCross;
    }
    mainCursor += depth + gapMain;
  }

  // 计算 Subgraph 包围盒
  final subMap = <String, Rect>{};
  for (final pn in posNodes.values) {
    final sg = pn.node.subgraph;
    if (sg == null) continue;
    final expanded = pn.rect.inflate(14);
    subMap[sg] = subMap.containsKey(sg) ? subMap[sg]!.expandToInclude(expanded) : expanded;
  }
  final subgraphs = [
    for (final e in subMap.entries) _PositionedSubgraph(e.key, Rect.fromLTRB(e.value.left, e.value.top - 14, e.value.right, e.value.bottom)),
  ];

  final finalW = math.max(totalW, math.min(maxWidth, totalW));
  return _MermaidLayout(
    parsed: parsed,
    size: Size(finalW, totalH + (subgraphs.isNotEmpty ? 12 : 0)),
    fontScale: fontScale,
    flowNodes: posNodes,
    subgraphs: subgraphs,
  );
}

_MermaidLayout _layoutSequence(_MermaidParsed parsed, double maxWidth, double fontScale) {
  final parts = parsed.participants;
  final steps = parsed.seqSteps;
  if (parts.isEmpty) {
    return _MermaidLayout(parsed: parsed, size: const Size(240, 120), fontScale: fontScale);
  }
  final colW = math.max(120.0, (maxWidth - 40.0) / parts.length).clamp(112.0, 210.0);
  final totalW = math.max(280.0, colW * parts.length + 32.0);
  final partX = <String, double>{};
  for (var i = 0; i < parts.length; i++) {
    partX[parts[i].id] = 16.0 + colW * (i + 0.5);
  }
  const topHeaderH = 56.0;
  const stepGap = 42.0;
  final stepY = <double>[];
  var y = topHeaderH + 22.0;
  for (final s in steps) {
    stepY.add(y);
    y += s.kind == 'msg' && s.from == s.to ? 52.0 : (s.kind.startsWith('frame') ? 28.0 : stepGap);
  }
  final totalH = y + 54.0;
  return _MermaidLayout(
    parsed: parsed,
    size: Size(totalW, totalH),
    fontScale: fontScale,
    seqPartX: partX,
    seqStepY: stepY,
  );
}

_MermaidLayout _layoutPie(_MermaidParsed parsed, double maxWidth, double fontScale) {
  final legendRows = parsed.pieSlices.length;
  final h = math.max(220.0, 46.0 + math.max(170.0, legendRows * 24.0 + 30.0));
  final w = math.max(320.0, math.min(maxWidth, 560.0));
  return _MermaidLayout(parsed: parsed, size: Size(w, h), fontScale: fontScale);
}

_MermaidLayout _layoutMindmap(_MermaidParsed parsed, double maxWidth, double fontScale) {
  final root = parsed.mindRoot;
  if (root == null) return _MermaidLayout(parsed: parsed, size: const Size(220, 100), fontScale: fontScale);

  int countLeaves(_MindNode n) => n.children.isEmpty ? 1 : n.children.fold<int>(0, (s, c) => s + countLeaves(c));
  int maxDepth(_MindNode n) => n.children.isEmpty ? 1 : 1 + n.children.map(maxDepth).fold<int>(0, math.max);

  final leaves = countLeaves(root);
  final depth = maxDepth(root);
  final w = math.max(320.0, depth * 170.0 + 40.0);
  final h = math.max(160.0, leaves * 38.0 + 36.0);
  return _MermaidLayout(parsed: parsed, size: Size(w, h), fontScale: fontScale);
}

// ── Skia CustomPainter 绘制引擎 ──────────────────────────────────────────────

class _MermaidPainter extends CustomPainter {
  const _MermaidPainter({required this.layout, required this.palette});

  final _MermaidLayout layout;
  final ZiUiPalette palette;

  static const List<Color> _seriesColors = [
    Color(0xFF3B82F6),
    Color(0xFF10B981),
    Color(0xFFF59E0B),
    Color(0xFF8B5CF6),
    Color(0xFFEC4899),
    Color(0xFF06B6D4),
    Color(0xFFEF4444),
    Color(0xFF6366F1),
  ];

  @override
  void paint(Canvas canvas, Size size) {
    switch (layout.parsed.kind) {
      case ZiMermaidKind.flowchart:
      case ZiMermaidKind.state:
        _paintFlowchart(canvas, size);
      case ZiMermaidKind.sequence:
        _paintSequence(canvas, size);
      case ZiMermaidKind.pie:
        _paintPie(canvas, size);
      case ZiMermaidKind.mindmap:
        _paintMindmap(canvas, size);
      case ZiMermaidKind.unknown:
        break;
    }
  }

  void _paintFlowchart(Canvas canvas, Size size) {
    final p = palette;
    final subFill = Paint()..color = p.fg.withValues(alpha: p.isDark ? 0.04 : 0.03);
    final subStroke = Paint()
      ..color = p.borderSubtle
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.0;

    for (final sg in layout.subgraphs) {
      final rr = RRect.fromRectAndRadius(sg.rect, const Radius.circular(10));
      canvas.drawRRect(rr, subFill);
      canvas.drawRRect(rr, subStroke);
      _drawText(canvas, sg.title, Offset(sg.rect.left + 10, sg.rect.top + 6), 10.5 * layout.fontScale, FontWeight.w600, p.fgMuted, maxWidth: sg.rect.width - 20);
    }

    // 边
    for (final edge in layout.parsed.edges) {
      final fromN = layout.flowNodes[edge.from];
      final toN = layout.flowNodes[edge.to];
      if (fromN == null || toN == null) continue;
      final horizontal = layout.parsed.direction == 'LR' || layout.parsed.direction == 'RL';

      if (edge.from == edge.to) {
        // 自环
        final r = fromN.rect;
        final path = Path()
          ..moveTo(r.right, r.center.dy - 6)
          ..cubicTo(r.right + 34, r.center.dy - 26, r.right + 34, r.center.dy + 26, r.right, r.center.dy + 6);
        _strokeStyledPath(canvas, path, edge.style, p.fgMuted);
        _drawArrowHead(canvas, Offset(r.right + 14, r.center.dy + 12), Offset(r.right, r.center.dy + 6), p.fgMuted);
        continue;
      }

      final (start, end) = _anchorPair(fromN.rect, toN.rect, horizontal);
      final path = Path()..moveTo(start.dx, start.dy);
      if (horizontal) {
        final midX = (start.dx + end.dx) / 2;
        path.cubicTo(midX, start.dy, midX, end.dy, end.dx, end.dy);
      } else {
        final midY = (start.dy + end.dy) / 2;
        path.cubicTo(start.dx, midY, end.dx, midY, end.dx, end.dy);
      }
      final lineColor = edge.style == _EdgeStyle.thick ? p.brand : p.fgMuted.withValues(alpha: 0.85);
      _strokeStyledPath(canvas, path, edge.style, lineColor);
      final tangentStart = horizontal ? Offset((start.dx + end.dx) / 2, end.dy) : Offset(end.dx, (start.dy + end.dy) / 2);
      _drawArrowHead(canvas, tangentStart, end, lineColor);
      if (edge.bidirectional) {
        final revTangent = horizontal ? Offset((start.dx + end.dx) / 2, start.dy) : Offset(start.dx, (start.dy + end.dy) / 2);
        _drawArrowHead(canvas, revTangent, start, lineColor);
      }

      if (edge.label.isNotEmpty) {
        final mid = Offset((start.dx + end.dx) / 2, (start.dy + end.dy) / 2);
        final ts = _measureTextSize(edge.label, 10.2 * layout.fontScale, FontWeight.w500, maxW: 130);
        final pill = Rect.fromCenter(center: mid, width: ts.width + 12, height: ts.height + 6);
        canvas.drawRRect(
          RRect.fromRectAndRadius(pill, const Radius.circular(6)),
          Paint()..color = p.isDark ? const Color(0xFF1A1E29) : const Color(0xFFF4F6FA),
        );
        canvas.drawRRect(
          RRect.fromRectAndRadius(pill, const Radius.circular(6)),
          Paint()
            ..color = p.resolvedLine
            ..style = PaintingStyle.stroke
            ..strokeWidth = 0.7,
        );
        _drawText(canvas, edge.label, pill.topLeft + const Offset(6, 3), 10.2 * layout.fontScale, FontWeight.w500, p.fgSecondary, maxWidth: 130, align: TextAlign.center);
      }
    }

    // 节点
    final nodeFill = Paint()..color = p.isDark ? const Color(0xFF1D2230) : const Color(0xFFFFFFFF);
    final nodeStroke = Paint()
      ..color = p.brand.withValues(alpha: p.isDark ? 0.65 : 0.55)
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.3;

    for (final pn in layout.flowNodes.values) {
      final r = pn.rect;
      switch (pn.node.shape) {
        case _NodeShape.diamond:
          final path = Path()
            ..moveTo(r.center.dx, r.top)
            ..lineTo(r.right, r.center.dy)
            ..lineTo(r.center.dx, r.bottom)
            ..lineTo(r.left, r.center.dy)
            ..close();
          canvas.drawPath(path, nodeFill);
          canvas.drawPath(path, nodeStroke);
        case _NodeShape.circle:
          final radius = math.min(r.width, r.height) / 2;
          canvas.drawCircle(r.center, radius, nodeFill);
          canvas.drawCircle(r.center, radius, nodeStroke);
        case _NodeShape.stadium:
          final rr = RRect.fromRectAndRadius(r, Radius.circular(r.height / 2));
          canvas.drawRRect(rr, nodeFill);
          canvas.drawRRect(rr, nodeStroke);
        case _NodeShape.hexagon:
          final inset = math.min(12.0, r.width * 0.18);
          final path = Path()
            ..moveTo(r.left + inset, r.top)
            ..lineTo(r.right - inset, r.top)
            ..lineTo(r.right, r.center.dy)
            ..lineTo(r.right - inset, r.bottom)
            ..lineTo(r.left + inset, r.bottom)
            ..lineTo(r.left, r.center.dy)
            ..close();
          canvas.drawPath(path, nodeFill);
          canvas.drawPath(path, nodeStroke);
        case _NodeShape.database:
          final rr = RRect.fromRectAndRadius(r, const Radius.circular(8));
          canvas.drawRRect(rr, nodeFill);
          canvas.drawRRect(rr, nodeStroke);
          canvas.drawArc(Rect.fromLTWH(r.left, r.top - 4, r.width, 12), 0, math.pi, false, nodeStroke);
        case _NodeShape.rect:
          final rr = RRect.fromRectAndRadius(r, const Radius.circular(4));
          canvas.drawRRect(rr, nodeFill);
          canvas.drawRRect(rr, nodeStroke);
        case _NodeShape.round:
          final rr = RRect.fromRectAndRadius(r, const Radius.circular(9));
          canvas.drawRRect(rr, nodeFill);
          canvas.drawRRect(rr, nodeStroke);
      }

      if (pn.node.label.trim().isNotEmpty) {
        final tp = TextPainter(
          text: TextSpan(
            text: pn.node.label,
            style: TextStyle(fontSize: 12.0 * layout.fontScale, fontWeight: FontWeight.w500, height: 1.28, color: p.fg),
          ),
          textDirection: TextDirection.ltr,
          textAlign: TextAlign.center,
        )..layout(maxWidth: math.max(32.0, r.width - 14));
        tp.paint(canvas, Offset(r.center.dx - tp.width / 2, r.center.dy - tp.height / 2));
      }
    }
  }

  void _paintSequence(Canvas canvas, Size size) {
    final p = palette;
    final parts = layout.parsed.participants;
    final steps = layout.parsed.seqSteps;
    final topY = 14.0;
    final botY = size.height - 44.0;
    final boxFill = Paint()..color = p.isDark ? const Color(0xFF1D2230) : const Color(0xFFFFFFFF);
    final boxStroke = Paint()
      ..color = p.brand.withValues(alpha: 0.65)
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.2;
    final lifelinePaint = Paint()
      ..color = p.borderSubtle
      ..strokeWidth = 1.0;

    for (final pt in parts) {
      final cx = layout.seqPartX[pt.id]!;
      _drawDashedLine(canvas, Offset(cx, topY + 32), Offset(cx, botY), lifelinePaint, dash: 5, gap: 4);
      for (final y in [topY, botY]) {
        final rect = Rect.fromCenter(center: Offset(cx, y + 16), width: 100, height: 30);
        final rr = RRect.fromRectAndRadius(rect, const Radius.circular(7));
        canvas.drawRRect(rr, boxFill);
        canvas.drawRRect(rr, boxStroke);
        final tp = TextPainter(
          text: TextSpan(
            text: pt.alias,
            style: TextStyle(fontSize: 11.4 * layout.fontScale, fontWeight: FontWeight.w600, color: p.fg),
          ),
          textDirection: TextDirection.ltr,
          textAlign: TextAlign.center,
          maxLines: 1,
          ellipsis: '…',
        )..layout(maxWidth: 92);
        tp.paint(canvas, Offset(rect.center.dx - tp.width / 2, rect.center.dy - tp.height / 2));
      }
    }

    final frameStack = <(double, String)>[];
    for (var i = 0; i < steps.length; i++) {
      final s = steps[i];
      final y = layout.seqStepY[i];
      if (s.kind == 'frame_start') {
        frameStack.add((y - 8, s.groupLabel));
        continue;
      }
      if (s.kind == 'frame_end' && frameStack.isNotEmpty) {
        final (sy, lbl) = frameStack.removeLast();
        final frameRect = Rect.fromLTRB(12, sy, size.width - 12, y + 8);
        canvas.drawRRect(
          RRect.fromRectAndRadius(frameRect, const Radius.circular(6)),
          Paint()
            ..color = p.brand.withValues(alpha: 0.4)
            ..style = PaintingStyle.stroke
            ..strokeWidth = 1.0,
        );
        _drawText(canvas, lbl, Offset(18, sy + 4), 10.2 * layout.fontScale, FontWeight.w700, p.brand, maxWidth: size.width - 40);
        continue;
      }
      if (s.kind == 'frame_else') {
        _drawDashedLine(canvas, Offset(16, y), Offset(size.width - 16, y), Paint()..color = p.brand.withValues(alpha: 0.35), dash: 4, gap: 4);
        _drawText(canvas, s.groupLabel, Offset(20, y + 3), 10.0 * layout.fontScale, FontWeight.w600, p.fgMuted);
        continue;
      }

      if (s.kind == 'msg') {
        final x1 = layout.seqPartX[s.from] ?? 60;
        final x2 = layout.seqPartX[s.to] ?? 180;
        final lineColor = p.fg.withValues(alpha: 0.78);
        final lp = Paint()
          ..color = lineColor
          ..style = PaintingStyle.stroke
          ..strokeWidth = 1.3;
        if (s.from == s.to) {
          final path = Path()
            ..moveTo(x1, y)
            ..lineTo(x1 + 42, y)
            ..lineTo(x1 + 42, y + 22)
            ..lineTo(x1, y + 22);
          canvas.drawPath(path, lp);
          _drawArrowHead(canvas, Offset(x1 + 12, y + 22), Offset(x1, y + 22), lineColor);
          _drawText(canvas, s.text, Offset(x1 + 48, y + 3), 11.0 * layout.fontScale, FontWeight.w500, p.fg, maxWidth: 160);
        } else {
          if (s.dashed) {
            _drawDashedLine(canvas, Offset(x1, y), Offset(x2, y), lp);
          } else {
            canvas.drawLine(Offset(x1, y), Offset(x2, y), lp);
          }
          if (s.arrowHead) _drawArrowHead(canvas, Offset(x1, y), Offset(x2, y), lineColor);
          final tp = TextPainter(
            text: TextSpan(
              text: s.text,
              style: TextStyle(fontSize: 11.2 * layout.fontScale, fontWeight: FontWeight.w500, color: p.fg),
            ),
            textDirection: TextDirection.ltr,
            textAlign: TextAlign.center,
            maxLines: 1,
            ellipsis: '…',
          )..layout(maxWidth: math.max(80.0, (x2 - x1).abs() - 12));
          tp.paint(canvas, Offset((x1 + x2) / 2 - tp.width / 2, y - tp.height - 3));
        }
      } else if (s.kind.startsWith('note_')) {
        final x1 = layout.seqPartX[s.from] ?? 80;
        final x2 = layout.seqPartX[s.to] ?? x1;
        final cx = s.kind == 'note_left' ? x1 - 74 : (s.kind == 'note_right' ? x1 + 74 : (x1 + x2) / 2);
        final rect = Rect.fromCenter(center: Offset(cx, y), width: 118, height: 24);
        canvas.drawRRect(RRect.fromRectAndRadius(rect, const Radius.circular(5)), Paint()..color = p.warnAmber.withValues(alpha: p.isDark ? 0.22 : 0.16));
        canvas.drawRRect(
          RRect.fromRectAndRadius(rect, const Radius.circular(5)),
          Paint()
            ..color = p.warnAmber.withValues(alpha: 0.65)
            ..style = PaintingStyle.stroke
            ..strokeWidth = 0.8,
        );
        _drawText(canvas, s.text, rect.topLeft + const Offset(6, 4), 10.4 * layout.fontScale, FontWeight.w500, p.fg, maxWidth: 106, align: TextAlign.center);
      }
    }
  }

  void _paintPie(Canvas canvas, Size size) {
    final p = palette;
    final slices = layout.parsed.pieSlices;
    final total = slices.fold<double>(0.0, (s, e) => s + e.value);
    if (total <= 0) return;

    var topOff = 14.0;
    if (layout.parsed.title.isNotEmpty) {
      _drawText(canvas, layout.parsed.title, Offset(18, topOff), 13.0 * layout.fontScale, FontWeight.w700, p.fg, maxWidth: size.width - 36);
      topOff += 28.0;
    }

    final radius = math.min((size.height - topOff - 16) / 2, (size.width * 0.42) / 2).clamp(48.0, 96.0);
    final center = Offset(24 + radius, topOff + radius + 8);
    var startAngle = -math.pi / 2;

    for (var i = 0; i < slices.length; i++) {
      final sweep = (slices[i].value / total) * math.pi * 2;
      final paint = Paint()
        ..color = _seriesColors[i % _seriesColors.length]
        ..style = PaintingStyle.fill;
      canvas.drawArc(Rect.fromCircle(center: center, radius: radius), startAngle, sweep, true, paint);
      canvas.drawArc(
        Rect.fromCircle(center: center, radius: radius),
        startAngle,
        sweep,
        true,
        Paint()
          ..color = p.surface
          ..style = PaintingStyle.stroke
          ..strokeWidth = 1.5,
      );
      startAngle += sweep;
    }

    // 右侧图例
    final lx = center.dx + radius + 24;
    var ly = topOff + 10;
    for (var i = 0; i < slices.length; i++) {
      final col = _seriesColors[i % _seriesColors.length];
      final pct = (slices[i].value / total * 100).toStringAsFixed(1);
      canvas.drawRRect(RRect.fromRectAndRadius(Rect.fromLTWH(lx, ly + 3, 10, 10), const Radius.circular(3)), Paint()..color = col);
      _drawText(
        canvas,
        '${slices[i].label} ($pct%)',
        Offset(lx + 16, ly),
        11.4 * layout.fontScale,
        FontWeight.w500,
        p.fg,
        maxWidth: math.max(80.0, size.width - lx - 24),
      );
      ly += 22.0;
    }
  }

  void _paintMindmap(Canvas canvas, Size size) {
    final root = layout.parsed.mindRoot;
    if (root == null) return;
    final p = palette;
    const colGap = 165.0;

    int leafCount(_MindNode n) => n.children.isEmpty ? 1 : n.children.fold<int>(0, (s, c) => s + leafCount(c));

    void drawSubtree(_MindNode node, int depth, double yTop, double yBottom, Color branchColor, Offset? parentRight) {
      final cy = (yTop + yBottom) / 2;
      final cx = 24.0 + depth * colGap;
      final ts = _measureTextSize(node.text, (depth == 0 ? 13.0 : 11.6) * layout.fontScale, depth == 0 ? FontWeight.w700 : FontWeight.w500, maxW: 138);
      final rect = Rect.fromLTWH(cx, cy - (ts.height + 12) / 2, ts.width + 20, ts.height + 12);

      if (parentRight != null) {
        final path = Path()
          ..moveTo(parentRight.dx, parentRight.dy)
          ..cubicTo((parentRight.dx + rect.left) / 2, parentRight.dy, (parentRight.dx + rect.left) / 2, rect.center.dy, rect.left, rect.center.dy);
        canvas.drawPath(
          path,
          Paint()
            ..color = branchColor.withValues(alpha: 0.72)
            ..style = PaintingStyle.stroke
            ..strokeWidth = 1.6,
        );
      }

      final rr = RRect.fromRectAndRadius(rect, Radius.circular(depth == 0 ? 10 : 8));
      canvas.drawRRect(
        rr,
        Paint()..color = depth == 0 ? p.brandSoft : (p.isDark ? const Color(0xFF1D2230) : const Color(0xFFFFFFFF)),
      );
      canvas.drawRRect(
        rr,
        Paint()
          ..color = (depth == 0 ? p.brand : branchColor).withValues(alpha: 0.7)
          ..style = PaintingStyle.stroke
          ..strokeWidth = depth == 0 ? 1.5 : 1.1,
      );
      _drawText(canvas, node.text, rect.topLeft + const Offset(10, 6), (depth == 0 ? 13.0 : 11.6) * layout.fontScale, depth == 0 ? FontWeight.w700 : FontWeight.w500, p.fg, maxWidth: 138);

      if (node.children.isEmpty) return;
      final totalLeaves = leafCount(node);
      var curY = yTop;
      for (var i = 0; i < node.children.length; i++) {
        final child = node.children[i];
        final childFrac = leafCount(child) / totalLeaves;
        final childH = (yBottom - yTop) * childFrac;
        final nextColor = depth == 0 ? _seriesColors[i % _seriesColors.length] : branchColor;
        drawSubtree(child, depth + 1, curY, curY + childH, nextColor, Offset(rect.right, rect.center.dy));
        curY += childH;
      }
    }

    drawSubtree(root, 0, 12.0, size.height - 12.0, p.brand, null);
  }

  (Offset, Offset) _anchorPair(Rect a, Rect b, bool horizontal) {
    if (horizontal) {
      return a.center.dx <= b.center.dx
          ? (Offset(a.right, a.center.dy), Offset(b.left, b.center.dy))
          : (Offset(a.left, a.center.dy), Offset(b.right, b.center.dy));
    }
    return a.center.dy <= b.center.dy
        ? (Offset(a.center.dx, a.bottom), Offset(b.center.dx, b.top))
        : (Offset(a.center.dx, a.top), Offset(b.center.dx, b.bottom));
  }

  void _strokeStyledPath(Canvas canvas, Path path, _EdgeStyle style, Color color) {
    final paint = Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = style == _EdgeStyle.thick ? 2.2 : 1.3;
    if (style != _EdgeStyle.dotted) {
      canvas.drawPath(path, paint);
      return;
    }
    for (final metric in path.computeMetrics()) {
      var d = 0.0;
      while (d < metric.length) {
        final next = math.min(d + 5.0, metric.length);
        canvas.drawPath(metric.extractPath(d, next), paint);
        d += 9.0;
      }
    }
  }

  void _drawDashedLine(Canvas canvas, Offset a, Offset b, Paint paint, {double dash = 5, double gap = 4}) {
    final dx = b.dx - a.dx;
    final dy = b.dy - a.dy;
    final dist = math.sqrt(dx * dx + dy * dy);
    if (dist <= 0.5) return;
    final ux = dx / dist;
    final uy = dy / dist;
    var cur = 0.0;
    while (cur < dist) {
      final next = math.min(cur + dash, dist);
      canvas.drawLine(Offset(a.dx + ux * cur, a.dy + uy * cur), Offset(a.dx + ux * next, a.dy + uy * next), paint);
      cur += dash + gap;
    }
  }

  void _drawArrowHead(Canvas canvas, Offset from, Offset tip, Color color) {
    final angle = math.atan2(tip.dy - from.dy, tip.dx - from.dx);
    const len = 8.0;
    const spread = 0.42;
    final p1 = Offset(tip.dx - len * math.cos(angle - spread), tip.dy - len * math.sin(angle - spread));
    final p2 = Offset(tip.dx - len * math.cos(angle + spread), tip.dy - len * math.sin(angle + spread));
    final path = Path()
      ..moveTo(tip.dx, tip.dy)
      ..lineTo(p1.dx, p1.dy)
      ..lineTo(p2.dx, p2.dy)
      ..close();
    canvas.drawPath(path, Paint()..color = color..style = PaintingStyle.fill);
  }

  void _drawText(
    Canvas canvas,
    String text,
    Offset offset,
    double fontSize,
    FontWeight weight,
    Color color, {
    double maxWidth = 200,
    TextAlign align = TextAlign.left,
  }) {
    final tp = TextPainter(
      text: TextSpan(text: text, style: TextStyle(fontSize: fontSize, fontWeight: weight, height: 1.28, color: color)),
      textDirection: TextDirection.ltr,
      textAlign: align,
    )..layout(maxWidth: math.max(10.0, maxWidth));
    tp.paint(canvas, offset);
  }

  @override
  bool shouldRepaint(covariant _MermaidPainter old) =>
      old.layout.parsed.kind != layout.parsed.kind ||
      old.layout.size != layout.size ||
      old.palette.presetId != palette.presetId ||
      old.palette.fg != palette.fg ||
      old.layout.parsed.nodes.length != layout.parsed.nodes.length ||
      old.layout.parsed.edges.length != layout.parsed.edges.length ||
      old.layout.parsed.seqSteps.length != layout.parsed.seqSteps.length;
}
