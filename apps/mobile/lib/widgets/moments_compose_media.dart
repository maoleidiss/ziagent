part of 'view_moments.dart';

extension _MomentsComposeExt on _ZiViewMomentsState {
  Widget _buildComposePage(MobileAppState st, ZiMobilePalette p) {
    final padTop = MediaQuery.paddingOf(context).top;
    final padBot = MediaQuery.paddingOf(context).bottom;
    final kb = MediaQuery.viewInsetsOf(context).bottom;
    final isNotes = _composeMode == 'notes';
    final isEditing = _editingNoteId != null;
    final quickPool = _collectTags(st, mode: _composeMode)
        .map((e) => e.name)
        .where((t) => !_composeTags.any((c) => c.toLowerCase() == t.toLowerCase()))
        .take(6)
        .toList();

    return _buildMomentsSubPageScaffold(
      p: p,
      padTop: padTop,
      bodyPadding: const EdgeInsets.fromLTRB(20, 16, 20, 20),
      footerPadding: EdgeInsets.fromLTRB(16, 8, 16, kb > 0 ? kb + 8 : padBot + 10),
      header: Row(children: [
        ZiSpringTap(
          onTap: _closeCompose,
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 6),
            child: Text('取消', style: TextStyle(fontSize: 14.5, fontWeight: FontWeight.w500, color: p.fgSecondary)),
          ),
        ),
        const Spacer(),
        if (!isEditing)
          _buildModeSwitch(active: _composeMode, p: p, swipeListenable: null, onSelect: (m) => _mutate(() => _composeMode = m))
        else
          Text('编辑笔记', style: TextStyle(fontSize: 14.5, fontWeight: FontWeight.w700, color: p.fg)),
        const Spacer(),
        AnimatedBuilder(
          animation: Listenable.merge([_titleCtrl, _bodyCtrl]),
          builder: (_, _) {
            final canSubmit = _bodyCtrl.text.trim().isNotEmpty || _titleCtrl.text.trim().isNotEmpty || _stagedMedia.isNotEmpty || _editingExistingMedia.isNotEmpty;
            return ZiSpringTap(
              onTap: canSubmit ? () => unawaited(_submitCompose()) : null,
              child: Opacity(
                opacity: canSubmit ? 1.0 : 0.34,
                child: Container(
                  height: 32,
                  padding: const EdgeInsets.symmetric(horizontal: 15),
                  alignment: Alignment.center,
                  decoration: BoxDecoration(color: p.fg, borderRadius: BorderRadius.circular(999)),
                  child: Text(isEditing ? '保存' : (isNotes ? '存笔记' : '发布'), style: TextStyle(fontSize: 13.2, fontWeight: FontWeight.w600, color: p.bg)),
                ),
              ),
            );
          },
        ),
      ]),
      bodyChildren: [
        if (isNotes) ...[
          ZiMobileEditableField(
            palette: p,
            controller: _titleCtrl,
            focusNode: _titleFocus,
            placeholder: '标题（可选）',
            placeholderStyle: TextStyle(fontSize: 19.5, fontWeight: FontWeight.w600, color: p.fgSubtle),
            style: TextStyle(fontSize: 19.5, fontWeight: FontWeight.w700, height: 1.35, color: p.fg),
          ),
          const SizedBox(height: 10),
        ],
        ConstrainedBox(
          constraints: const BoxConstraints(minHeight: 150),
          child: ZiMobileEditableField(
            palette: p,
            controller: _bodyCtrl,
            focusNode: _bodyFocus,
            maxLines: null,
            alignment: Alignment.topLeft,
            placeholder: isNotes ? '写下想记住的参数、待办或灵感… 原文将完整保存' : '想记录点什么… 原文将完整保存',
            placeholderStyle: TextStyle(fontSize: 16.2, color: p.fgMuted),
            style: TextStyle(fontSize: 16.2, height: 1.68, color: p.fg),
          ),
        ),
        if (_editingExistingMedia.isNotEmpty || _stagedMedia.isNotEmpty) ...[
          const SizedBox(height: 12),
          Wrap(spacing: 8, runSpacing: 8, children: [
            for (var i = 0; i < _editingExistingMedia.length; i++) _composePreviewExisting(_editingExistingMedia[i], i, p),
            for (var i = 0; i < _stagedMedia.length; i++) _composePreviewStaged(i, p),
          ]),
        ],
        const SizedBox(height: 14),
        Container(
          padding: const EdgeInsets.only(top: 10),
          decoration: BoxDecoration(border: Border(top: BorderSide(color: p.borderSubtle, width: 0.5))),
          child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
            Row(children: [
              Expanded(child: Text('标签分类（留空由 AI 自动打标，也可手动添加）', style: TextStyle(fontSize: 11.6, fontWeight: FontWeight.w600, color: p.fgMuted))),
              const SizedBox(width: 8),
              ZiSpringTap(
                onTap: _classifyingCompose ? null : () => unawaited(_autoTagCompose()),
                enabled: !_classifyingCompose,
                child: Container(
                  height: 24,
                  padding: const EdgeInsets.symmetric(horizontal: 8),
                  decoration: BoxDecoration(color: p.brandSoft, borderRadius: BorderRadius.circular(999), border: Border.all(color: p.brandRing)),
                  child: Row(mainAxisSize: MainAxisSize.min, children: [
                    ZiMobileIcon('sparkle', size: 11, color: p.brand),
                    const SizedBox(width: 4),
                    Text(_classifyingCompose ? '识别中…' : 'AI 生成标签', style: TextStyle(fontSize: 11, fontWeight: FontWeight.w600, color: p.brand)),
                  ]),
                ),
              ),
            ]),
            if (isNotes) ...[
              const SizedBox(height: 8),
              Wrap(spacing: 5, runSpacing: 5, crossAxisAlignment: WrapCrossAlignment.center, children: [
                Text('分类：', style: TextStyle(fontSize: 11.6, fontWeight: FontWeight.w600, color: p.fgMuted)),
                for (final cat in [('auto', '自动分类'), for (final c in _ZiViewMomentsState._noteCategories) (c, c)])
                  ZiSpringTap(
                    onTap: () => _mutate(() => _composeCategory = cat.$1),
                    child: Container(
                      height: 26,
                      padding: const EdgeInsets.symmetric(horizontal: 9),
                      alignment: Alignment.center,
                      decoration: BoxDecoration(
                        color: _composeCategory == cat.$1 ? p.brandSoft : p.surfaceElevated,
                        borderRadius: BorderRadius.circular(999),
                        border: Border.all(color: _composeCategory == cat.$1 ? p.brandRing : p.borderSoft, width: 0.6),
                      ),
                      child: Text(cat.$2, style: TextStyle(fontSize: 11.3, fontWeight: _composeCategory == cat.$1 ? FontWeight.w600 : FontWeight.w500, color: _composeCategory == cat.$1 ? p.effortHighText : p.fgSecondary)),
                    ),
                  ),
              ]),
            ],
            if (_composeTags.isNotEmpty) ...[
              const SizedBox(height: 8),
              Wrap(spacing: 5, runSpacing: 5, children: [
                for (var i = 0; i < _composeTags.length; i++)
                  _buildMomentsRemovableTagChip(_composeTags[i], p, onRemove: () => _mutate(() => _composeTags.removeAt(i))),
              ]),
            ],
            const SizedBox(height: 8),
            _buildMomentsTagInputBar(
              p: p,
              controller: _tagCtrl,
              focusNode: _tagFocus,
              placeholder: '输入标签名（如 硬件打样），回车添加...',
              onSubmit: _addManualTag,
              onSubmitted: (_) => _addManualTag(),
            ),
            if (quickPool.isNotEmpty) ...[
              const SizedBox(height: 8),
              Wrap(spacing: 5, runSpacing: 5, children: [
                for (final t in quickPool)
                  ZiSpringTap(
                    onTap: () => _mutate(() { if (!_composeTags.any((c) => c.toLowerCase() == t.toLowerCase())) _composeTags.add(t); }),
                    child: Container(
                      padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
                      decoration: BoxDecoration(borderRadius: BorderRadius.circular(999), border: Border.all(color: p.borderStrong, width: 0.75)),
                      child: Text('+ #$t', style: TextStyle(fontSize: 11, fontWeight: FontWeight.w500, color: p.fgMuted)),
                    ),
                  ),
              ]),
            ],
          ]),
        ),
      ],
      footer: Row(children: [
        _buildComposeToolbarIcon('camera', p, onTap: () => unawaited(_pickMedia('camera'))),
        const SizedBox(width: 2),
        _buildComposeToolbarIcon('photo', p, onTap: () => unawaited(_pickMedia('image'))),
        const SizedBox(width: 2),
        _buildComposeToolbarIcon('video', p, onTap: () => unawaited(_pickMedia('video'))),
        const SizedBox(width: 2),
        ZiSpringTap(
          onTap: () => unawaited(_pickMedia('gif')),
          child: Container(
            height: 32,
            padding: const EdgeInsets.symmetric(horizontal: 6),
            alignment: Alignment.center,
            child: Text('GIF', style: TextStyle(fontSize: 11.5, fontWeight: FontWeight.w700, color: p.fgSecondary)),
          ),
        ),
        const SizedBox(width: 2),
        _buildComposeToolbarIcon('live', p, onTap: () => unawaited(_pickMedia('live'))),
        const SizedBox(width: 2),
        _buildComposeToolbarIcon('tag', p, size: 17, onTap: () => _tagFocus.requestFocus()),
        const SizedBox(width: 8),
        Expanded(
          child: Align(
            alignment: Alignment.centerRight,
            child: Text('原文完整保存 · 自动分类打标', maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.2, color: p.fgMuted)),
          ),
        ),
      ]),
    );
  }

  Widget _buildComposeToolbarIcon(String icon, ZiMobilePalette p, {double size = 18, required VoidCallback onTap}) =>
      ZiSpringTap(onTap: onTap, child: SizedBox(width: 32, height: 32, child: Center(child: ZiMobileIcon(icon, size: size, color: p.fgSecondary))));

  String _composeKindBadge(String kind) => switch (kind) { 'video' => '视频', 'gif' => 'GIF', 'live' || 'live_photo' => 'LIVE', _ => '图片' };

  Widget _composePreviewStaged(int index, ZiMobilePalette p) {
    final item = _stagedMedia[index];
    final cachePx = (84 * MediaQuery.devicePixelRatioOf(context)).round().clamp(84, 256);
    return Container(
      width: 84,
      height: 84,
      decoration: BoxDecoration(color: p.surfaceSubtle, borderRadius: BorderRadius.circular(14), border: Border.all(color: p.borderSoft, width: 0.75)),
      clipBehavior: Clip.antiAlias,
      child: Stack(fit: StackFit.expand, children: [
        if (item.kind != 'video')
          Image.memory(item.bytes, cacheWidth: cachePx, fit: BoxFit.cover)
        else
          Container(color: const Color(0xFF191D28), child: const Center(child: ZiMobileIcon('video', size: 24, color: Color(0xFFF3F4F6)))),
        Positioned(
          left: 5,
          bottom: 5,
          child: Container(
            padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 1),
            decoration: BoxDecoration(color: const Color(0xC2111215), borderRadius: BorderRadius.circular(5)),
            child: Text(_composeKindBadge(item.kind), style: const TextStyle(fontSize: 9.5, fontWeight: FontWeight.w700, color: Color(0xFFFFFFFF))),
          ),
        ),
        _mediaCloseBadge(() => _mutate(() => _stagedMedia.removeAt(index))),
      ]),
    );
  }

  Widget _mediaCloseBadge(VoidCallback onTap) => Positioned(
        top: 4,
        right: 4,
        child: ZiSpringTap(
          onTap: onTap,
          child: Container(
            width: 18,
            height: 18,
            decoration: const BoxDecoration(color: Color(0xC2111215), shape: BoxShape.circle),
            child: const Center(child: ZiMobileIcon('close', size: 10, color: Color(0xFFFFFFFF))),
          ),
        ),
      );

  Widget _composePreviewExisting(MomentMediaView media, int index, ZiMobilePalette p) => SizedBox(
        width: 84,
        height: 84,
        child: Stack(fit: StackFit.expand, children: [
          ClipRRect(borderRadius: BorderRadius.circular(14), child: _MomentMediaTile(media: media, p: p)),
          _mediaCloseBadge(() => _mutate(() => _editingExistingMedia.removeAt(index))),
        ]),
      );

  Widget _lightboxCircleBtn(String icon, VoidCallback onTap, {double size = 34, int bgAlpha = 0x24}) => ZiSpringTap(
        onTap: onTap,
        child: Container(
          width: size,
          height: size,
          decoration: BoxDecoration(
            shape: BoxShape.circle,
            color: Color((bgAlpha << 24) | 0xFFFFFF),
            border: Border.all(color: const Color(0x38FFFFFF), width: 0.75),
          ),
          child: Center(child: ZiMobileIcon(icon, size: 16, color: const Color(0xFFFFFFFF))),
        ),
      );

  Widget _buildLightbox(ZiMobilePalette p) {
    final list = _lightboxMedia!;
    final idx = _lightboxIndex.clamp(0, list.length - 1);
    final padTop = MediaQuery.paddingOf(context).top;
    return Positioned.fill(
      child: GestureDetector(
        onTap: _closeLightbox,
        child: BackdropFilter(
          filter: ui.ImageFilter.blur(sigmaX: 16, sigmaY: 16),
          child: Container(
            color: const Color(0xE60C0D11),
            padding: EdgeInsets.fromLTRB(18, padTop + 48, 18, 28),
            child: Stack(children: [
              Center(child: GestureDetector(onTap: () {}, child: _MomentMediaTile(media: list[idx], p: p, large: true))),
              if (list.length > 1)
                Positioned(
                  bottom: 8,
                  left: 0,
                  right: 0,
                  child: Center(child: Text('${idx + 1} / ${list.length}', style: const TextStyle(fontSize: 12.2, color: Color(0xCCFFFFFF)))),
                ),
              Positioned(top: 0, right: 0, child: _lightboxCircleBtn('close', _closeLightbox, size: 36, bgAlpha: 0x1F)),
              if (list.length > 1) ...[
                Positioned(left: 4, top: 0, bottom: 0, child: Center(child: _lightboxCircleBtn('chev-l', () => _mutate(() => _lightboxIndex = (_lightboxIndex - 1 + list.length) % list.length)))),
                Positioned(right: 4, top: 0, bottom: 0, child: Center(child: _lightboxCircleBtn('chev-r', () => _mutate(() => _lightboxIndex = (_lightboxIndex + 1) % list.length)))),
              ],
            ]),
          ),
        ),
      ),
    );
  }
}

/// 心形弹性回弹 + 扩散圆环 + 6 颗星火粒子迸发。
class _HeartBurstButton extends StatefulWidget {
  const _HeartBurstButton({required this.liked, required this.palette, required this.onTap});
  final bool liked;
  final ZiMobilePalette palette;
  final VoidCallback onTap;

  @override
  State<_HeartBurstButton> createState() => _HeartBurstButtonState();
}

class _HeartBurstButtonState extends State<_HeartBurstButton> with SingleTickerProviderStateMixin {
  late final AnimationController _ctrl = AnimationController(vsync: this, duration: const Duration(milliseconds: 460));

  @override
  void didUpdateWidget(covariant _HeartBurstButton oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.liked && !oldWidget.liked) _ctrl.forward(from: 0.0);
  }

  @override
  void dispose() {
    _ctrl.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    const heartRed = Color(0xFFEF4444);
    final color = widget.liked ? heartRed : widget.palette.fgMuted;
    return GestureDetector(
      behavior: HitTestBehavior.opaque,
      onTap: widget.onTap,
      child: Row(mainAxisSize: MainAxisSize.min, children: [
        SizedBox(
          width: 24,
          height: 24,
          child: AnimatedBuilder(
            animation: _ctrl,
            builder: (_, _) {
              final t = _ctrl.value;
              final sc = !_ctrl.isAnimating
                  ? 1.0
                  : t < 0.22
                      ? 1.0 - 0.28 * (t / 0.22)
                      : t < 0.52
                          ? 0.72 + 0.64 * ((t - 0.22) / 0.30)
                          : t < 0.78
                              ? 1.36 - 0.44 * ((t - 0.52) / 0.26)
                              : 0.92 + 0.08 * ((t - 0.78) / 0.22);
              return Stack(clipBehavior: Clip.none, alignment: Alignment.center, children: [
                if (_ctrl.isAnimating) CustomPaint(size: const Size(24, 24), painter: _HeartBurstPainter(t: t)),
                Transform.scale(scale: sc, child: ZiMobileIcon(widget.liked ? 'heart-fill' : 'heart', size: 16, color: color)),
              ]);
            },
          ),
        ),
        const SizedBox(width: 3),
        Text(widget.liked ? '已赞' : '赞', style: TextStyle(fontSize: 12, color: color)),
      ]),
    );
  }
}

class _HeartBurstPainter extends CustomPainter {
  const _HeartBurstPainter({required this.t});
  final double t;

  @override
  void paint(Canvas canvas, Size size) {
    final c = Offset(size.width / 2, size.height / 2);
    if (t < 0.95) {
      canvas.drawCircle(
        c,
        4.0 + 13.0 * Curves.easeOut.transform(t),
        Paint()..style = PaintingStyle.stroke..strokeWidth = (2.5 - 2.0 * t).clamp(0.5, 2.5)..color = const Color(0xFFEF4444).withValues(alpha: (1.0 - t) * 0.72),
      );
    }
    const cols = [Color(0xFFEF4444), Color(0xFFF97316), Color(0xFFF43F5E), Color(0xFFFB7185), Color(0xFFF59E0B), Color(0xFFEF4444)];
    final dist = 16.0 * Curves.easeOut.transform(t), pr = 2.2 * (1.0 - t * 0.75), pop = (1.0 - t).clamp(0.0, 1.0);
    final sparkPaint = Paint();
    for (var i = 0; i < 6; i++) {
      final ang = i * 60.0 * math.pi / 180.0;
      sparkPaint.color = cols[i].withValues(alpha: pop);
      canvas.drawCircle(Offset(c.dx + math.cos(ang) * dist, c.dy + math.sin(ang) * dist), pr, sparkPaint);
    }
  }

  @override
  bool shouldRepaint(covariant _HeartBurstPainter old) => old.t != t;
}

class _MomentMediaTile extends ConsumerStatefulWidget {
  const _MomentMediaTile({required this.media, required this.p, this.large = false, this.singleWide = false});
  final MomentMediaView media;
  final ZiMobilePalette p;
  final bool large, singleWide;

  @override
  ConsumerState<_MomentMediaTile> createState() => _MomentMediaTileState();
}

class _MomentMediaTileState extends ConsumerState<_MomentMediaTile> with SingleTickerProviderStateMixin {
  static final Map<String, Future<File?>> _inFlightDownloads = {};
  File? _file;
  bool _livePlaying = false;
  late final AnimationController _liveCtrl = AnimationController(vsync: this, duration: const Duration(milliseconds: 1500))
    ..addStatusListener((status) {
      if (status == AnimationStatus.completed && mounted) {
        setState(() => _livePlaying = false);
        _liveCtrl.reset();
      }
    });

  @override
  void initState() {
    super.initState();
    unawaited(_resolveFile());
  }

  @override
  void didUpdateWidget(covariant _MomentMediaTile oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.media.sha256 != widget.media.sha256) {
      _file = null;
      unawaited(_resolveFile());
    }
  }

  @override
  void dispose() {
    _liveCtrl.dispose();
    super.dispose();
  }

  Future<void> _resolveFile() async {
    final sha = widget.media.sha256;
    if (widget.media.kind == 'video' || sha.isEmpty) return;
    final store = ref.read(mobileStoreProvider);
    var f = await store.localBlobFile(sha);
    if (f == null && ref.read(mobileProvider).isPaired) {
      f = await _inFlightDownloads.putIfAbsent(sha, () async {
        try {
          final bytes = await ref.read(mobileTransportProvider).downloadBlobChunked(sha);
          await store.stageLocalMedia(bytes: bytes, kind: widget.media.kind, mime: widget.media.mime);
          return await store.localBlobFile(sha);
        } catch (_) {
          return null;
        } finally {
          _inFlightDownloads.remove(sha);
        }
      });
    }
    if (mounted && f != null && widget.media.sha256 == sha) setState(() => _file = f);
  }

  void _triggerLive() {
    setState(() => _livePlaying = true);
    _liveCtrl.forward(from: 0.0);
  }

  Widget _playCircle(double size) => Container(
        width: size,
        height: size,
        decoration: const BoxDecoration(color: Color(0xC2111215), shape: BoxShape.circle),
        child: const Center(child: ZiMobileIcon('play', size: 18, color: Color(0xFFFFFFFF))),
      );

  @override
  Widget build(BuildContext context) {
    final kind = widget.media.kind;
    final isLive = kind == 'live' || kind == 'live_photo', isGif = kind == 'gif', isVideo = kind == 'video';
    final radius = widget.large ? 14.0 : (widget.singleWide ? 13.0 : 11.0);
    Widget content;
    if (_file != null) {
      final dpr = MediaQuery.devicePixelRatioOf(context);
      final thumbPx = (160 * dpr).round().clamp(160, 480);
      final singlePx = (360 * dpr).round().clamp(360, 1080);
      final largePx = (560 * dpr).round().clamp(560, 1200);
      final img = widget.large
          ? ConstrainedBox(constraints: const BoxConstraints(maxWidth: 560, maxHeight: 560), child: Image.file(_file!, cacheWidth: largePx, filterQuality: FilterQuality.high, fit: BoxFit.contain))
          : (widget.singleWide && widget.media.width > 0 && widget.media.height > 0)
              ? ConstrainedBox(
                  constraints: const BoxConstraints(maxHeight: 280),
                  child: AspectRatio(
                    aspectRatio: (widget.media.width / widget.media.height).clamp(0.7, 2.2),
                    child: Image.file(_file!, width: double.infinity, cacheWidth: singlePx, filterQuality: FilterQuality.medium, fit: BoxFit.cover),
                  ),
                )
              : Image.file(_file!, width: double.infinity, height: widget.singleWide ? 220 : double.infinity, cacheWidth: widget.singleWide ? largePx : thumbPx, filterQuality: FilterQuality.medium, fit: BoxFit.cover);
      content = isLive
          ? AnimatedBuilder(
              animation: _liveCtrl,
              builder: (_, child) => Transform.scale(scale: _livePlaying ? (1.0 + 0.075 * math.sin(_liveCtrl.value * math.pi)) : 1.0, child: child),
              child: img,
            )
          : img;
    } else {
      content = Container(
        width: double.infinity,
        height: widget.singleWide ? 150 : null,
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 14),
        color: isVideo ? const Color(0xFF12141C) : widget.p.surfaceSubtle,
        child: Center(
          child: Column(mainAxisSize: MainAxisSize.min, children: [
            if (isVideo) ...[_playCircle(40), const SizedBox(height: 6)],
            Text('${kind.toUpperCase()} · ${(widget.media.bytes / 1024).toStringAsFixed(0)} KB', style: TextStyle(fontSize: 11.5, color: isVideo ? const Color(0xFFE5E7EB) : widget.p.fgSecondary)),
          ]),
        ),
      );
    }

    return ClipRRect(
      borderRadius: BorderRadius.circular(radius),
      child: Container(
        decoration: BoxDecoration(color: widget.p.surfaceSubtle, borderRadius: BorderRadius.circular(radius), border: Border.all(color: widget.p.borderSubtle, width: 0.5)),
        child: Stack(fit: widget.large ? StackFit.loose : StackFit.expand, children: [
          content,
          if (isVideo && _file != null) Center(child: _playCircle(42)),
          if (isLive || isGif || isVideo)
            Positioned(
              top: 8,
              left: 8,
              child: GestureDetector(
                onTap: isLive ? _triggerLive : null,
                child: Container(
                  height: 22,
                  padding: const EdgeInsets.symmetric(horizontal: 8),
                  decoration: BoxDecoration(color: (isLive && _livePlaying) ? const Color(0xE0EF4444) : const Color(0xB8111215), borderRadius: BorderRadius.circular(999)),
                  child: Row(mainAxisSize: MainAxisSize.min, children: [
                    if (isLive || isVideo) ...[ZiMobileIcon(isVideo ? 'video' : 'live', size: 11, color: const Color(0xFFFFFFFF)), const SizedBox(width: 4)],
                    Text(isVideo ? '视频' : (isGif ? 'GIF' : 'LIVE'), style: const TextStyle(fontSize: 10.2, fontWeight: FontWeight.w700, color: Color(0xFFFFFFFF))),
                  ]),
                ),
              ),
            ),
        ]),
      ),
    );
  }
}
