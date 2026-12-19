import 'dart:async';
import 'dart:convert' show base64Decode;
import 'dart:typed_data';

import 'package:flutter/widgets.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';

import 'ui_palette.dart';

typedef ZiAttachmentSpec = ({
  String tag,
  String? icon,
  String sub,
  List<Color> colors,
});

String ziFormatBytesShort(int? bytes) {
  if (bytes == null || bytes <= 0) return '';
  if (bytes >= 1024 * 1024) return '${(bytes / (1024 * 1024)).toStringAsFixed(1)} MB';
  if (bytes >= 1024) return '${(bytes / 1024).ceil()} KB';
  return '$bytes B';
}

ZiAttachmentSpec ziClassifyAttachmentSpec({
  required String kind,
  required String title,
  String? mediaType,
  int? sizeBytes,
  bool isPureBlack = false,
  String lang = 'zh-CN',
}) {
  final en = lang == 'en';
  final sizePart = ziFormatBytesShort(sizeBytes);
  String joinSub(String base) => sizePart.isEmpty ? base : '$base · $sizePart';
  if (kind == 'folder') {
    return (
      tag: 'DIR',
      icon: 'folder',
      sub: en ? 'Folder' : '文件夹',
      colors: const [Color(0xFFF59E0B), Color(0xFFD97706)],
    );
  }
  if (kind == 'skill') {
    return (
      tag: 'SKL',
      icon: 'skill',
      sub: en ? 'Skill' : '技能',
      colors: const [Color(0xFFEC4899), Color(0xFFBE185D)],
    );
  }
  final ext = title.contains('.') ? title.split('.').last.toLowerCase() : '';
  const sky = [Color(0xFF0EA5E9), Color(0xFF0369A1)];
  const blue = [Color(0xFF3B82F6), Color(0xFF1D4ED8)];
  const green = [Color(0xFF10B981), Color(0xFF047857)];
  const orange = [Color(0xFFF97316), Color(0xFFC2410C)];
  const amber = [Color(0xFFEAB308), Color(0xFFA16207)];
  const codeExts = {'rs', 'dart', 'ts', 'tsx', 'js', 'jsx', 'py', 'go', 'cpp', 'c', 'h', 'java', 'kt', 'sh', 'ps1', 'sql', 'css', 'html'};

  if (ext == 'pdf' || mediaType == 'application/pdf') {
    return (tag: 'PDF', icon: null, sub: joinSub(en ? 'PDF' : 'PDF 文档'), colors: const [Color(0xFFEF4444), Color(0xFFB91C1C)]);
  }
  if (ext == 'txt' || ext == 'log') {
    return (tag: 'TXT', icon: null, sub: joinSub(en ? 'Text' : '文本文件'), colors: sky);
  }
  if (ext == 'doc' || ext == 'docx') {
    return (tag: 'DOC', icon: null, sub: joinSub(en ? 'Document' : 'Word 文档'), colors: blue);
  }
  if (ext == 'xls' || ext == 'xlsx' || ext == 'csv' || ext == 'tsv') {
    return (tag: ext == 'csv' || ext == 'tsv' ? ext.toUpperCase() : 'XLS', icon: null, sub: joinSub(en ? 'Sheet' : '表格数据'), colors: green);
  }
  if (ext == 'ppt' || ext == 'pptx') {
    return (tag: 'PPT', icon: null, sub: joinSub(en ? 'Slides' : '演示文稿'), colors: orange);
  }
  if (ext == 'md' || ext == 'markdown') {
    return (tag: 'MD', icon: null, sub: joinSub('Markdown'), colors: const [Color(0xFF8B5CF6), Color(0xFF6D28D9)]);
  }
  if (ext == 'json' || ext == 'yaml' || ext == 'yml' || ext == 'toml' || ext == 'xml') {
    return (tag: ext.toUpperCase(), icon: null, sub: joinSub(en ? 'Config' : '配置数据'), colors: amber);
  }
  if (kind == 'audio' || const {'mp3', 'wav', 'm4a', 'aac', 'ogg', 'opus', 'flac', 'aiff', 'aif'}.contains(ext)) {
    return (tag: ext.isEmpty ? 'AUD' : ext.toUpperCase(), icon: null, sub: joinSub(en ? 'Audio' : '音频文件'), colors: const [Color(0xFFA855F7), Color(0xFF7E22CE)]);
  }
  if (kind == 'video' || const {'mp4', 'm4v', 'mov', 'webm', 'avi', 'mkv', 'mpeg', 'mpg'}.contains(ext)) {
    return (tag: ext.isEmpty ? 'VID' : ext.toUpperCase(), icon: null, sub: joinSub(en ? 'Video' : '视频文件'), colors: const [Color(0xFF6366F1), Color(0xFF4338CA)]);
  }
  if (kind == 'image') {
    return (tag: ext.isEmpty ? 'IMG' : ext.toUpperCase(), icon: 'image', sub: joinSub(en ? 'Image' : '图片'), colors: sky);
  }
  if (codeExts.contains(ext)) {
    return (
      tag: ext.toUpperCase(),
      icon: null,
      sub: joinSub(en ? 'Source' : '源码文件'),
      colors: isPureBlack ? const [Color(0xFF525252), Color(0xFF262626)] : const [Color(0xFF475569), Color(0xFF1E293B)],
    );
  }
  if (kind == 'text') {
    return (tag: ext.isNotEmpty && ext.length <= 4 ? ext.toUpperCase() : 'TXT', icon: null, sub: joinSub(en ? 'Text' : '文本文件'), colors: sky);
  }
  if (kind == 'document') {
    return (tag: ext.isNotEmpty && ext.length <= 4 ? ext.toUpperCase() : 'DOC', icon: null, sub: joinSub(en ? 'Document' : '文档附件'), colors: blue);
  }
  return (
    tag: ext.isNotEmpty && ext.length <= 4 ? ext.toUpperCase() : 'FILE',
    icon: ext.isEmpty ? 'file' : null,
    sub: joinSub(en ? 'File' : '文件附件'),
    colors: isPureBlack ? const [Color(0xFF737373), Color(0xFF525252)] : const [Color(0xFF64748B), Color(0xFF475569)],
  );
}

/// 跨端共享的用户消息附件可视化条（图片显示真实缩略图，TXT/文档/代码/音视频/文件夹显示徽章卡片）。
class ZiUserAttachmentStrip extends StatelessWidget {
  const ZiUserAttachmentStrip({
    super.key,
    required this.attachments,
    required this.palette,
    this.lang = 'zh-CN',
    this.alignEnd = true,
    this.compact = false,
    this.resolveBytesSync,
    this.loadBytes,
    this.onTapAttachment,
    this.iconBuilder,
    this.dragWrapper,
  });

  final List<DisplayAttachment> attachments;
  final ZiUiPalette palette;
  final String lang;
  final bool alignEnd, compact;
  final Uint8List? Function(DisplayAttachment att)? resolveBytesSync;
  final Future<Uint8List?> Function(DisplayAttachment att)? loadBytes;
  final void Function(DisplayAttachment att, Uint8List? bytes)? onTapAttachment;
  final Widget Function(String icon, double size, Color color)? iconBuilder;
  /// 桌面端拖出钩子：按附件包裹子件（拖到桌面/其他应用）；空则不包裹。
  final Widget Function(BuildContext context, DisplayAttachment att, Widget child)? dragWrapper;

  Widget _wrapDrag(BuildContext context, DisplayAttachment att, Widget child) => dragWrapper?.call(context, att, child) ?? child;

  @override
  Widget build(BuildContext context) {
    if (attachments.isEmpty) return const SizedBox.shrink();
    final images = <DisplayAttachment>[for (final a in attachments) if (a.kind == 'image') a];
    final files = <DisplayAttachment>[for (final a in attachments) if (a.kind != 'image') a];
    final singleImg = images.length == 1 && files.isEmpty;

    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: alignEnd ? CrossAxisAlignment.end : CrossAxisAlignment.start,
      children: [
        if (images.isNotEmpty)
          Wrap(
            spacing: 7,
            runSpacing: 7,
            alignment: alignEnd ? WrapAlignment.end : WrapAlignment.start,
            children: [
              for (var i = 0; i < images.length; i++)
                _wrapDrag(
                  context,
                  images[i],
                  _ZiUserImageThumb(
                    att: images[i],
                    palette: palette,
                    lang: lang,
                    orderIndex: i + 1,
                    totalImages: images.length,
                    size: compact ? 74 : (singleImg ? 132 : 92),
                    resolveBytesSync: resolveBytesSync,
                    loadBytes: loadBytes,
                    onTap: onTapAttachment,
                    iconBuilder: iconBuilder,
                  ),
                ),
            ],
          ),
        if (images.isNotEmpty && files.isNotEmpty) const SizedBox(height: 6),
        if (files.isNotEmpty)
          Wrap(
            spacing: 7,
            runSpacing: 6,
            alignment: alignEnd ? WrapAlignment.end : WrapAlignment.start,
            children: [
              for (final att in files)
                _wrapDrag(
                  context,
                  att,
                  _ZiUserFileCard(
                    att: att,
                    palette: palette,
                    lang: lang,
                    compact: compact,
                    onTap: onTapAttachment == null ? null : () => onTapAttachment!(att, null),
                    iconBuilder: iconBuilder,
                  ),
                ),
            ],
          ),
      ],
    );
  }
}

class _ZiUserImageThumb extends StatefulWidget {
  const _ZiUserImageThumb({
    required this.att,
    required this.palette,
    required this.lang,
    required this.orderIndex,
    required this.totalImages,
    required this.size,
    this.resolveBytesSync,
    this.loadBytes,
    this.onTap,
    this.iconBuilder,
  });

  final DisplayAttachment att;
  final ZiUiPalette palette;
  final String lang;
  final int orderIndex, totalImages;
  final double size;
  final Uint8List? Function(DisplayAttachment att)? resolveBytesSync;
  final Future<Uint8List?> Function(DisplayAttachment att)? loadBytes;
  final void Function(DisplayAttachment att, Uint8List? bytes)? onTap;
  final Widget Function(String icon, double size, Color color)? iconBuilder;

  @override
  State<_ZiUserImageThumb> createState() => _ZiUserImageThumbState();
}

class _ZiUserImageThumbState extends State<_ZiUserImageThumb> {
  Uint8List? _bytes;
  bool _loading = false;
  bool _hovered = false;
  int _loadRetries = 0;

  String get _cacheKey {
    final sha = widget.att.artifact?.sha256 ?? '';
    final artUri = widget.att.artifact?.uri ?? '';
    final uri = widget.att.uri ?? '';
    final title = widget.att.title ?? '';
    final sz = widget.att.sizeBytes ?? 0;
    final disambig = (sha.isEmpty && artUri.isEmpty && uri.isEmpty) ? '#${widget.orderIndex}' : '';
    return '$sha|$artUri|$uri|$title|$sz|$disambig';
  }

  @override
  void initState() {
    super.initState();
    _syncBytes();
  }

  @override
  void didUpdateWidget(covariant _ZiUserImageThumb oldWidget) {
    super.didUpdateWidget(oldWidget);
    final oldAtt = oldWidget.att;
    final oldSha = oldAtt.artifact?.sha256 ?? '';
    final oldArtUri = oldAtt.artifact?.uri ?? '';
    final oldUri = oldAtt.uri ?? '';
    final oldDisambig = (oldSha.isEmpty && oldArtUri.isEmpty && oldUri.isEmpty) ? '#${oldWidget.orderIndex}' : '';
    final oldKey = '$oldSha|$oldArtUri|$oldUri|${oldAtt.title ?? ''}|${oldAtt.sizeBytes ?? 0}|$oldDisambig';
    if (_cacheKey != oldKey) {
      _bytes = null;
      _loading = false;
      _loadRetries = 0;
      _syncBytes();
    } else if (_bytes == null || _bytes!.isEmpty) {
      _syncBytes();
    }
  }

  void _syncBytes() {
    final syncBytes = widget.resolveBytesSync?.call(widget.att);
    if (syncBytes != null && syncBytes.isNotEmpty) {
      _bytes = syncBytes;
      _loading = false;
      return;
    }
    if (_loading || widget.loadBytes == null) return;
    _loading = true;
    final key = _cacheKey;
    unawaited(
      widget.loadBytes!(widget.att).then((loaded) {
        if (!mounted) return;
        if (_cacheKey != key) {
          _loading = false;
          return;
        }
        setState(() {
          _loading = false;
          if (loaded != null && loaded.isNotEmpty) {
            _bytes = loaded;
            _loadRetries = 0;
          }
        });
        if ((loaded == null || loaded.isEmpty) && _cacheKey == key) _scheduleRetry(key);
      }).catchError((_) {
        if (mounted && _cacheKey == key) {
          setState(() => _loading = false);
          _scheduleRetry(key);
        }
      }),
    );
  }

  void _scheduleRetry(String key) {
    if (_loadRetries >= 3) return;
    _loadRetries++;
    unawaited(
      Future.delayed(const Duration(milliseconds: 900)).then((_) {
        if (mounted && _cacheKey == key && (_bytes == null || _bytes!.isEmpty)) {
          _loading = false;
          _syncBytes();
        }
      }),
    );
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final dpr = MediaQuery.devicePixelRatioOf(context);
    final cachePx = (widget.size * dpr).round().clamp(96, 512);
    final syncNow = widget.resolveBytesSync?.call(widget.att);
    final imgBytes = (syncNow != null && syncNow.isNotEmpty) ? syncNow : _bytes;
    final canTap = widget.onTap != null;
    final fallbackIcon = widget.iconBuilder?.call('image', 22, p.fgMuted) ?? Text('IMG', style: TextStyle(fontSize: 11, fontWeight: FontWeight.w700, color: p.fgMuted));

    return MouseRegion(
      cursor: canTap ? SystemMouseCursors.click : SystemMouseCursors.basic,
      onEnter: (_) => setState(() => _hovered = true),
      onExit: (_) => setState(() => _hovered = false),
      child: GestureDetector(
        onTap: canTap ? () => widget.onTap!(widget.att, imgBytes) : null,
        child: AnimatedContainer(
          duration: const Duration(milliseconds: 160),
          width: widget.size,
          height: widget.size,
          padding: const EdgeInsets.all(2.5),
          decoration: BoxDecoration(
            color: p.surface.withValues(alpha: p.isDark ? 0.72 : 0.90),
            borderRadius: BorderRadius.circular(15),
            border: Border.all(color: _hovered && canTap ? p.resolvedBrandRing : p.borderSoft, width: _hovered && canTap ? 1.2 : 1.0),
            
          ),
          child: ClipRRect(
            borderRadius: BorderRadius.circular(12.5),
            child: Stack(
              fit: StackFit.expand,
              children: [
                if (imgBytes != null && imgBytes.isNotEmpty)
                  Image.memory(
                    imgBytes,
                    fit: BoxFit.cover,
                    cacheWidth: cachePx,
                    gaplessPlayback: true,
                    errorBuilder: (_, _, _) => ColoredBox(color: p.surfaceSubtle, child: Center(child: fallbackIcon)),
                  )
                else
                  ColoredBox(color: p.surfaceSubtle, child: Center(child: fallbackIcon)),
                if (widget.totalImages >= 2)
                  Positioned(
                    left: 5,
                    top: 5,
                    child: Container(
                      padding: const EdgeInsets.symmetric(horizontal: 5.5, vertical: 1.5),
                      decoration: BoxDecoration(color: const Color(0xC8141210), borderRadius: BorderRadius.circular(6)),
                      child: Text(
                        widget.lang == 'en' ? '#${widget.orderIndex}' : '图${widget.orderIndex}',
                        style: const TextStyle(fontSize: 9.8, fontWeight: FontWeight.w700, color: Color(0xFFFFFFFF), height: 1.15),
                      ),
                    ),
                  ),
                if (widget.att.title != null && widget.att.title!.trim().isNotEmpty)
                  Positioned(
                    left: 4,
                    right: 4,
                    bottom: 4,
                    child: AnimatedOpacity(
                      duration: const Duration(milliseconds: 140),
                      opacity: _hovered ? 1.0 : 0.0,
                      child: Container(
                        padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
                        decoration: BoxDecoration(color: const Color(0xB8141210), borderRadius: BorderRadius.circular(6)),
                        child: Text(
                          widget.att.title!,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: const TextStyle(fontSize: 9.8, color: Color(0xFFFFFFFF), fontWeight: FontWeight.w500),
                        ),
                      ),
                    ),
                  ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

class _ZiUserFileCard extends StatefulWidget {
  const _ZiUserFileCard({
    required this.att,
    required this.palette,
    required this.lang,
    required this.compact,
    this.onTap,
    this.iconBuilder,
  });

  final DisplayAttachment att;
  final ZiUiPalette palette;
  final String lang;
  final bool compact;
  final VoidCallback? onTap;
  final Widget Function(String icon, double size, Color color)? iconBuilder;

  @override
  State<_ZiUserFileCard> createState() => _ZiUserFileCardState();
}

class _ZiUserFileCardState extends State<_ZiUserFileCard> {
  bool _hovered = false;

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final title = (widget.att.title ?? '').trim().isNotEmpty
        ? widget.att.title!.trim()
        : ((widget.att.uri ?? '').trim().isNotEmpty ? ziPathLeaf(widget.att.uri!) : widget.att.kind);
    final spec = ziClassifyAttachmentSpec(
      kind: widget.att.kind,
      title: title,
      mediaType: widget.att.mediaType,
      sizeBytes: widget.att.sizeBytes,
      isPureBlack: p.presetId == 'pureBlack',
      lang: widget.lang,
    );
    final canTap = widget.onTap != null;
    final badgeSize = widget.compact ? 26.0 : 30.0;

    return MouseRegion(
      cursor: canTap ? SystemMouseCursors.click : SystemMouseCursors.basic,
      onEnter: (_) => setState(() => _hovered = true),
      onExit: (_) => setState(() => _hovered = false),
      child: GestureDetector(
        onTap: widget.onTap,
        child: AnimatedContainer(
          duration: const Duration(milliseconds: 150),
          constraints: BoxConstraints(maxWidth: widget.compact ? 210 : 250),
          padding: EdgeInsets.fromLTRB(6, widget.compact ? 4 : 5, 9, widget.compact ? 4 : 5),
          decoration: BoxDecoration(
            color: p.surface.withValues(alpha: p.isDark ? (_hovered ? 0.82 : 0.68) : (_hovered ? 0.98 : 0.92)),
            borderRadius: BorderRadius.circular(12),
            border: Border.all(color: _hovered && canTap ? p.resolvedBrandRing : p.borderSoft),
            
          ),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              Container(
                width: badgeSize,
                height: badgeSize,
                decoration: BoxDecoration(
                  borderRadius: BorderRadius.circular(8),
                  gradient: LinearGradient(begin: Alignment.topLeft, end: Alignment.bottomRight, colors: spec.colors),
                  
                ),
                alignment: Alignment.center,
                child: spec.icon != null && widget.iconBuilder != null
                    ? widget.iconBuilder!(spec.icon!, 14, const Color(0xFFFFFFFF))
                    : Text(
                        spec.tag,
                        style: const TextStyle(fontFamily: 'monospace', fontSize: 9.2, fontWeight: FontWeight.w700, color: Color(0xFFFFFFFF)),
                      ),
              ),
              const SizedBox(width: 8),
              Flexible(
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: widget.compact ? 11.4 : 12.0, fontWeight: FontWeight.w600, color: p.fg)),
                    Text(spec.sub, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 10.2, color: p.fgMuted)),
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

final Map<String, Uint8List> _mdInlineImageCache = <String, Uint8List>{};

void ziTrimMarkdownImageCache({bool soft = false}) {
  if (!soft) {
    _mdInlineImageCache.clear();
    return;
  }
  while (_mdInlineImageCache.length > 4) {
    _mdInlineImageCache.remove(_mdInlineImageCache.keys.first);
  }
}

Uint8List? ziDecodeDataImageUri(String? raw) {
  if (raw == null || !raw.startsWith('data:image/')) return null;
  final idx = raw.indexOf(';base64,');
  if (idx < 0) return null;
  try {
    return base64Decode(raw.substring(idx + 8));
  } catch (_) {
    return null;
  }
}

List<DisplayAttachment> ziCollectImageAttachments(Iterable<DisplayItem> items) {
  final out = <DisplayAttachment>[];
  final seen = <String>{};
  for (final item in items) {
    for (final att in item.attachments) {
      if (att.kind != 'image') continue;
      final key = att.artifact?.sha256.isNotEmpty == true
          ? 'sha:${att.artifact!.sha256}'
          : 'uri:${att.uri ?? ''}|${att.title ?? ''}|${out.length}';
      if (seen.add(key)) out.add(att);
    }
  }
  return out;
}

class ZiChatImageGallery extends StatelessWidget {
  const ZiChatImageGallery({
    super.key,
    required this.attachments,
    required this.palette,
    this.maxSingleWidth = 280,
    this.maxSingleHeight = 200,
    this.multiTileSize = 168,
    this.resolveBytesSync,
    this.loadBytes,
    this.onTapImage,
    this.iconBuilder,
    this.dragWrapper,
  });

  final List<DisplayAttachment> attachments;
  final ZiUiPalette palette;
  final double maxSingleWidth, maxSingleHeight, multiTileSize;
  final Uint8List? Function(DisplayAttachment att)? resolveBytesSync;
  final Future<Uint8List?> Function(DisplayAttachment att)? loadBytes;
  final void Function(DisplayAttachment att, Uint8List? bytes)? onTapImage;
  final Widget Function(String icon, double size, Color color)? iconBuilder;
  /// 桌面端拖出钩子：按附件包裹图片块（拖到桌面/其他应用）；空则不包裹。
  final Widget Function(BuildContext context, DisplayAttachment att, Widget child)? dragWrapper;

  Widget _tile(BuildContext context, DisplayAttachment att, {double? size, required BoxFit fit, required double radius}) {
    final tile = _ZiInlineChatImageCard(
      att: att, palette: palette, width: size, height: size,
      maxWidth: size == null ? maxSingleWidth : null, maxHeight: size == null ? maxSingleHeight : null,
      fit: fit, radius: radius, resolveBytesSync: resolveBytesSync, loadBytes: loadBytes,
      onTap: onTapImage, iconBuilder: iconBuilder,
    );
    return dragWrapper?.call(context, att, tile) ?? tile;
  }

  @override
  Widget build(BuildContext context) {
    final images = <DisplayAttachment>[for (final a in attachments) if (a.kind == 'image') a];
    if (images.isEmpty) return const SizedBox.shrink();
    if (images.length == 1) {
      return Padding(padding: const EdgeInsets.only(top: 6, bottom: 8), child: Align(alignment: Alignment.center, child: _tile(context, images.first, fit: BoxFit.contain, radius: 14)));
    }
    return Padding(
      padding: const EdgeInsets.only(top: 6, bottom: 8),
      child: Wrap(spacing: 8, runSpacing: 8, alignment: WrapAlignment.center, children: [for (final att in images) _tile(context, att, size: multiTileSize, fit: BoxFit.cover, radius: 12)]),
    );
  }
}

class _ZiInlineChatImageCard extends StatefulWidget {
  const _ZiInlineChatImageCard({
    required this.att, required this.palette, this.width, this.height, this.maxWidth, this.maxHeight,
    required this.fit, required this.radius, this.resolveBytesSync, this.loadBytes, this.onTap, this.iconBuilder,
  });
  final DisplayAttachment att;
  final ZiUiPalette palette;
  final double? width, height, maxWidth, maxHeight;
  final BoxFit fit;
  final double radius;
  final Uint8List? Function(DisplayAttachment att)? resolveBytesSync;
  final Future<Uint8List?> Function(DisplayAttachment att)? loadBytes;
  final void Function(DisplayAttachment att, Uint8List? bytes)? onTap;
  final Widget Function(String icon, double size, Color color)? iconBuilder;
  @override
  State<_ZiInlineChatImageCard> createState() => _ZiInlineChatImageCardState();
}

class _ZiInlineChatImageCardState extends State<_ZiInlineChatImageCard> {
  Uint8List? _bytes;
  bool _loading = false, _hovered = false;

  String get _cacheKey => '${widget.att.artifact?.sha256 ?? ''}|${widget.att.uri ?? ''}|${widget.att.title ?? ''}';

  @override
  void initState() { super.initState(); _syncBytes(); }

  @override
  void didUpdateWidget(covariant _ZiInlineChatImageCard oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (_cacheKey != '${oldWidget.att.artifact?.sha256 ?? ''}|${oldWidget.att.uri ?? ''}|${oldWidget.att.title ?? ''}') {
      _bytes = null; _loading = false; _syncBytes();
    } else if (_bytes == null) { _syncBytes(); }
  }

  void _syncBytes() {
    final inline = ziDecodeDataImageUri(widget.att.uri) ?? widget.resolveBytesSync?.call(widget.att);
    if (inline != null && inline.isNotEmpty) { _bytes = inline; _loading = false; return; }
    if (_loading || widget.loadBytes == null) return;
    _loading = true;
    final key = _cacheKey;
    unawaited(widget.loadBytes!(widget.att).then((loaded) {
      if (!mounted) return;
      if (_cacheKey != key) { _loading = false; return; }
      setState(() { _loading = false; if (loaded != null && loaded.isNotEmpty) _bytes = loaded; });
    }).catchError((_) { if (mounted && _cacheKey == key) setState(() => _loading = false); }));
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette, uri = widget.att.uri?.trim() ?? '', isHttp = uri.startsWith('http://') || uri.startsWith('https://');
    final fallback = Padding(
      padding: const EdgeInsets.all(24),
      child: widget.iconBuilder?.call('image', 24, p.fgMuted) ?? Text(_loading ? '加载图片…' : '图片', style: TextStyle(fontSize: 11.5, color: p.fgMuted)),
    );
    final Widget img = (_bytes != null && _bytes!.isNotEmpty)
        ? Image.memory(_bytes!, fit: widget.fit, gaplessPlayback: true, errorBuilder: (_, _, _) => fallback)
        : (isHttp
            ? Image.network(uri, fit: widget.fit, errorBuilder: (_, _, _) => fallback)
            : SizedBox(width: widget.width ?? widget.maxWidth ?? 280, height: widget.height ?? widget.maxHeight ?? 200, child: Center(child: fallback)));
    final canTap = widget.onTap != null;
    return MouseRegion(
      cursor: canTap ? SystemMouseCursors.click : MouseCursor.defer,
      onEnter: (_) => setState(() => _hovered = true),
      onExit: (_) => setState(() => _hovered = false),
      child: GestureDetector(
        onTap: canTap ? () => widget.onTap!(widget.att, _bytes) : null,
        child: AnimatedContainer(
          duration: const Duration(milliseconds: 140),
          width: widget.width, height: widget.height,
          constraints: (widget.maxWidth != null || widget.maxHeight != null)
              ? BoxConstraints(maxWidth: widget.maxWidth ?? double.infinity, maxHeight: widget.maxHeight ?? double.infinity)
              : null,
          decoration: BoxDecoration(
            color: p.surfaceSubtle, borderRadius: BorderRadius.circular(widget.radius),
            border: Border.all(color: _hovered && canTap ? p.resolvedBrandRing : p.borderSoft),
            
          ),
          child: ClipRRect(borderRadius: BorderRadius.circular(widget.radius - 1), child: img),
        ),
      ),
    );
  }
}

/// Markdown 内 `![alt](src)` 图片块/行内图视图（支持 data URI、HTTP(S) 与注入本地加载器）。
class ZiMarkdownImageView extends StatefulWidget {
  const ZiMarkdownImageView({
    super.key, required this.src, required this.alt, required this.palette,
    this.fontScale = 1.0, this.block = true, this.loadBytes, this.onTapImage,
  });
  final String src, alt;
  final ZiUiPalette palette;
  final double fontScale;
  final bool block;
  final Future<Uint8List?> Function(String src)? loadBytes;
  final void Function(String src, String alt, Uint8List? bytes)? onTapImage;
  @override
  State<ZiMarkdownImageView> createState() => _ZiMarkdownImageViewState();
}

class _ZiMarkdownImageViewState extends State<ZiMarkdownImageView> {
  Uint8List? _bytes;
  bool _loading = false;

  @override
  void initState() { super.initState(); _resolve(); }

  @override
  void didUpdateWidget(covariant ZiMarkdownImageView oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.src != widget.src) { _bytes = null; _loading = false; _resolve(); }
  }

  void _resolve() {
    final s = widget.src.trim();
    if (s.isEmpty) return;
    final dataBytes = ziDecodeDataImageUri(s);
    if (dataBytes != null && dataBytes.isNotEmpty) { _bytes = dataBytes; return; }
    if (s.startsWith('http://') || s.startsWith('https://')) return;
    final cached = _mdInlineImageCache.remove(s);
    if (cached != null) { _mdInlineImageCache[s] = cached; _bytes = cached; return; }
    if (widget.loadBytes == null || _loading) return;
    _loading = true;
    unawaited(widget.loadBytes!(s).then((loaded) {
      if (!mounted || widget.src.trim() != s) return;
      if (loaded != null && loaded.isNotEmpty) {
        if (_mdInlineImageCache.length >= 10) _mdInlineImageCache.remove(_mdInlineImageCache.keys.first);
        _mdInlineImageCache[s] = loaded;
        setState(() { _loading = false; _bytes = loaded; });
      } else { setState(() => _loading = false); }
    }).catchError((_) { if (mounted && widget.src.trim() == s) setState(() => _loading = false); }));
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette, s = widget.src.trim(), isHttp = s.startsWith('http://') || s.startsWith('https://');
    final Widget inner;
    if (_bytes != null && _bytes!.isNotEmpty) {
      inner = Image.memory(_bytes!, fit: BoxFit.contain, gaplessPlayback: true, errorBuilder: (_, _, _) => const SizedBox.shrink());
    } else if (isHttp) {
      inner = Image.network(s, fit: BoxFit.contain, errorBuilder: (_, _, _) => Text(widget.alt.isNotEmpty ? widget.alt : s, style: TextStyle(fontSize: 12 * widget.fontScale, color: p.fgMuted)));
    } else if (_loading) {
      inner = Padding(padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 12), child: Text('加载图片…', style: TextStyle(fontSize: 11.5 * widget.fontScale, color: p.fgMuted)));
    } else {
      final label = widget.alt.trim().isNotEmpty ? '${widget.alt} ($s)' : s;
      return Container(
        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
        decoration: BoxDecoration(color: p.surfaceSubtle, borderRadius: BorderRadius.circular(8), border: Border.all(color: p.borderSoft)),
        child: Text(label, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.5 * widget.fontScale, color: p.fgMuted)),
      );
    }
    final card = MouseRegion(
      cursor: widget.onTapImage != null ? SystemMouseCursors.click : MouseCursor.defer,
      child: GestureDetector(
        onTap: widget.onTapImage == null ? null : () => widget.onTapImage!(s, widget.alt, _bytes),
        child: Container(
          constraints: BoxConstraints(maxWidth: widget.block ? 280.0 : 200.0, maxHeight: widget.block ? 200.0 : 120.0),
          decoration: BoxDecoration(color: p.surfaceSubtle, borderRadius: BorderRadius.circular(widget.block ? 12 : 8), border: Border.all(color: p.borderSoft)),
          child: ClipRRect(borderRadius: BorderRadius.circular(widget.block ? 11 : 7), child: inner),
        ),
      ),
    );
    if (!widget.block || widget.alt.trim().isEmpty) return card;
    return Align(
      alignment: Alignment.center,
      child: Column(
      mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.center,
      children: [card, const SizedBox(height: 4), Text(widget.alt.trim(), style: TextStyle(fontSize: 11.2 * widget.fontScale, color: p.fgMuted))],
      ),
    );
  }
}
