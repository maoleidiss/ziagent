part of 'view_moments.dart';

extension _MomentsOverlaysExt on _ZiViewMomentsState {
  Widget _emptyBox(String msg, ZiMobilePalette p, {String? actionLabel, VoidCallback? onAction}) => Padding(
        padding: const EdgeInsets.symmetric(vertical: 48, horizontal: 20),
        child: Column(mainAxisSize: MainAxisSize.min, children: [
          Text(msg, textAlign: TextAlign.center, style: TextStyle(fontSize: 13.5, height: 1.55, color: p.fgMuted)),
          if (actionLabel != null && onAction != null) ...[
            const SizedBox(height: 10),
            ZiSpringTap(
              onTap: onAction,
              child: Container(
                padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
                decoration: BoxDecoration(color: p.surfaceElevated, borderRadius: BorderRadius.circular(999), border: Border.all(color: p.borderSoft, width: 0.7)),
                child: Text(actionLabel, style: TextStyle(fontSize: 11.8, fontWeight: FontWeight.w600, color: p.fgSecondary)),
              ),
            ),
          ],
        ]),
      );

  Widget _buildModeSwitch({
    required String active,
    required ZiMobilePalette p,
    required ValueNotifier<double?>? swipeListenable,
    required ValueChanged<String> onSelect,
  }) =>
      Container(
        width: 128,
        height: 34,
        padding: const EdgeInsets.all(3),
        decoration: BoxDecoration(color: p.surfaceSubtle, borderRadius: BorderRadius.circular(999), border: Border.all(color: p.borderSubtle, width: 0.6)),
        child: Stack(children: [
          AnimatedBuilder(
            animation: swipeListenable != null ? Listenable.merge([_pagerCtrl, swipeListenable]) : _pagerCtrl,
            builder: (_, _) {
              final frac = (swipeListenable?.value ?? _pagerCtrl.value).clamp(0.0, 1.0);
              return Align(
                alignment: Alignment(-1.0 + frac * 2.0, 0),
                child: Container(
                  width: 60,
                  height: 28,
                  decoration: BoxDecoration(
                    color: p.surfaceElevated,
                    borderRadius: BorderRadius.circular(999),
                    
                  ),
                ),
              );
            },
          ),
          Row(children: [
            for (final item in const [('posts', '发帖'), ('notes', '笔记')])
              Expanded(
                child: GestureDetector(
                  behavior: HitTestBehavior.opaque,
                  onTap: () => onSelect(item.$1),
                  child: Center(
                    child: Text(
                      item.$2,
                      style: TextStyle(fontSize: 13, fontWeight: active == item.$1 ? FontWeight.w700 : FontWeight.w500, color: active == item.$1 ? p.fg : p.fgMuted),
                    ),
                  ),
                ),
              ),
          ]),
        ]),
      );

  Widget _filterChip({required String label, required bool selected, required ZiMobilePalette p, required VoidCallback onTap}) => ZiSpringTap(
        onTap: onTap,
        pressDelta: 0.04,
        child: Container(
          height: 29,
          padding: const EdgeInsets.symmetric(horizontal: 11),
          alignment: Alignment.center,
          decoration: BoxDecoration(color: selected ? p.fg : p.surface, borderRadius: BorderRadius.circular(999), border: Border.all(color: selected ? p.fg : p.borderSoft, width: 0.7)),
          child: Text(label, style: TextStyle(fontSize: 11.8, fontWeight: selected ? FontWeight.w600 : FontWeight.w500, color: selected ? p.bg : p.fgSecondary)),
        ),
      );

  Widget _tagPillChip({required String label, required int count, required bool selected, required ZiMobilePalette p, required VoidCallback onTap}) => ZiSpringTap(
        onTap: onTap,
        pressDelta: 0.04,
        child: Container(
          height: 26,
          padding: const EdgeInsets.symmetric(horizontal: 9),
          decoration: BoxDecoration(
            color: selected ? p.brandSoft : p.surfaceElevated,
            borderRadius: BorderRadius.circular(999),
            border: Border.all(color: selected ? p.brandRing : p.borderSoft, width: 0.7),
          ),
          child: Row(mainAxisSize: MainAxisSize.min, children: [
            Text(label, style: TextStyle(fontSize: 11.3, fontWeight: selected ? FontWeight.w600 : FontWeight.w500, color: selected ? p.effortHighText : p.fgSecondary)),
            const SizedBox(width: 4),
            Text('$count', style: TextStyle(fontSize: 10.5, color: (selected ? p.effortHighText : p.fgSecondary).withValues(alpha: 0.72))),
          ]),
        ),
      );

  Widget _buildCardTagsRow({
    required String ownerKind,
    required String itemId,
    required String corpusText,
    required List<String> tags,
    String? noteCategory,
    required MobileAppState st,
    required MobileNotifier notifier,
    required ZiMobilePalette p,
  }) {
    final editorKey = '$ownerKind:$itemId';
    final isEditing = _editingTagKey == editorKey;
    Future<void> saveTags(List<String> next) => ownerKind == 'note'
        ? notifier.updateNoteTags(itemId, tags: next, category: noteCategory)
        : notifier.updatePostTags(itemId, next);

    void submitInput(String raw) {
      final clean = PersonalLocalStore.normalizeTagName(raw);
      if (clean.isEmpty) { _mutate(() => _editingTagKey = null); return; }
      _inlineTagCtrl.clear();
      if (!tags.any((t) => t.toLowerCase() == clean.toLowerCase())) unawaited(saveTags([...tags, clean]));
    }

    return Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
      Wrap(spacing: 5, runSpacing: 5, crossAxisAlignment: WrapCrossAlignment.center, children: [
        for (final t in tags)
          ZiSpringTap(
            onTap: () => notifier.setMomentsTag(st.momentsTag == t ? null : t),
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 3),
              decoration: BoxDecoration(
                color: st.momentsTag == t ? p.brandSoft : p.surfaceSubtle,
                borderRadius: BorderRadius.circular(999),
                border: Border.all(color: st.momentsTag == t ? p.brandRing : p.borderSoft, width: 0.6),
              ),
              child: Text('#$t', style: TextStyle(fontSize: 11.2, fontWeight: st.momentsTag == t ? FontWeight.w600 : FontWeight.w500, color: st.momentsTag == t ? p.effortHighText : p.fgSecondary)),
            ),
          ),
        ZiSpringTap(
          onTap: () {
            _inlineTagCtrl.clear();
            _mutate(() => _editingTagKey = isEditing ? null : editorKey);
            if (!isEditing) WidgetsBinding.instance.addPostFrameCallback((_) { if (mounted) _inlineTagFocus.requestFocus(); });
          },
          child: Container(
            padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
            decoration: BoxDecoration(color: isEditing ? p.surfaceSubtle : const Color(0x00000000), borderRadius: BorderRadius.circular(999), border: Border.all(color: p.borderStrong, width: 0.75)),
            child: Row(mainAxisSize: MainAxisSize.min, children: [
              ZiMobileIcon('plus', size: 10, color: p.fgMuted),
              const SizedBox(width: 3),
              Text(isEditing ? '收起标签' : '标签', style: TextStyle(fontSize: 11, fontWeight: FontWeight.w500, color: p.fgMuted)),
            ]),
          ),
        ),
      ]),
      if (isEditing) ...[
        const SizedBox(height: 7),
        Container(
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 9),
          decoration: BoxDecoration(color: p.surfaceSubtle, borderRadius: BorderRadius.circular(12), border: Border.all(color: p.borderSoft, width: 0.6)),
          child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
            if (tags.isNotEmpty) ...[
              Wrap(spacing: 5, runSpacing: 5, children: [
                for (final t in tags) _buildMomentsRemovableTagChip(t, p, onRemove: () => unawaited(saveTags(tags.where((x) => x != t).toList()))),
              ]),
              const SizedBox(height: 7),
            ],
            _buildMomentsTagInputBar(
              p: p,
              controller: _inlineTagCtrl,
              focusNode: _inlineTagFocus,
              placeholder: '输入标签后回车添加...',
              onSubmit: () => submitInput(_inlineTagCtrl.text),
              onSubmitted: submitInput,
              middle: _buildMomentsActionPill(
                icon: 'sparkle',
                label: _classifyingCardKey == editorKey ? '识别中…' : 'AI 打标',
                p: p,
                padH: 8,
                fontWeight: FontWeight.w500,
                onTap: _classifyingCardKey == editorKey
                    ? null
                    : () {
                        _mutate(() => _classifyingCardKey = editorKey);
                        unawaited(() async {
                          final res = await notifier.classifyPersonalEntry(kind: ownerKind, text: corpusText, existingTags: tags);
                          final merged = <String>[...tags];
                          for (final s in res.tags) {
                            final clean = PersonalLocalStore.normalizeTagName(s);
                            if (clean.isNotEmpty && !merged.any((x) => x.toLowerCase() == clean.toLowerCase())) merged.add(clean);
                          }
                          await saveTags(merged.take(6).toList());
                          if (mounted) {
                            _mutate(() => _classifyingCardKey = null);
                            notifier.showToast(res.fromLlm ? '已由 AI 智能生成标签' : '已自动生成分类标签');
                          }
                        }());
                      },
              ),
            ),
          ]),
        ),
      ],
    ]);
  }

  Widget _buildMediaGallery(List<MomentMediaView> media, ZiMobilePalette p) {
    if (media.isEmpty) return const SizedBox.shrink();
    if (media.length == 1) {
      return GestureDetector(onTap: () => _openLightbox(media, 0), child: _MomentMediaTile(media: media.first, p: p, singleWide: true));
    }
    final cols = (media.length == 3 || media.length >= 5) ? 3 : 2;
    return LayoutBuilder(builder: (_, constraints) {
      final maxW = constraints.maxWidth > 0 ? constraints.maxWidth : 320.0;
      final tileW = (maxW - (cols - 1) * 6.0) / cols;
      return Wrap(spacing: 6, runSpacing: 6, children: [
        for (var idx = 0; idx < media.length; idx++)
          GestureDetector(
            onTap: () => _openLightbox(media, idx),
            child: SizedBox(width: tileW, height: tileW * 0.75, child: _MomentMediaTile(media: media[idx], p: p)),
          ),
      ]);
    });
  }

  Widget _buildMomentsActionPill({
    required String icon,
    required String label,
    required ZiMobilePalette p,
    required VoidCallback? onTap,
    double height = 26,
    double padH = 9,
    double iconSize = 11,
    double fontSize = 11.2,
    FontWeight fontWeight = FontWeight.w600,
    double iconGap = 4,
  }) =>
      ZiSpringTap(
        onTap: onTap,
        child: Container(
          height: height,
          padding: EdgeInsets.symmetric(horizontal: padH),
          decoration: BoxDecoration(color: p.surfaceElevated, borderRadius: BorderRadius.circular(999), border: Border.all(color: p.borderSoft, width: 0.6)),
          child: Row(mainAxisSize: MainAxisSize.min, children: [
            ZiMobileIcon(icon, size: iconSize, color: p.fgSecondary),
            SizedBox(width: iconGap),
            Text(label, style: TextStyle(fontSize: fontSize, fontWeight: fontWeight, color: p.fgSecondary)),
          ]),
        ),
      );

  Widget _buildNoteMetaStrip(PersonalNoteView note, String catLabel, ZiMobilePalette p, {bool showPinIcon = false}) => Wrap(
        spacing: 6,
        runSpacing: 4,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: [
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
            decoration: BoxDecoration(color: p.surfaceSubtle, borderRadius: BorderRadius.circular(999)),
            child: Text(catLabel, style: TextStyle(fontSize: 10.5, fontWeight: FontWeight.w600, color: p.fgSecondary)),
          ),
          if (note.pinned)
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
              decoration: BoxDecoration(color: p.brandSoft, borderRadius: BorderRadius.circular(999)),
              child: Row(mainAxisSize: MainAxisSize.min, children: [
                if (showPinIcon) ...[ZiMobileIcon('pin', size: 10.5, color: p.effortHighText), const SizedBox(width: 3)],
                Text('置顶', style: TextStyle(fontSize: 10.4, fontWeight: FontWeight.w600, color: p.effortHighText)),
              ]),
            ),
          Text(ziRelativeTimeLabel(note.updatedAtMs, hourStyle: true), style: TextStyle(fontSize: 11.2, color: p.fgMuted)),
        ],
      );

  List<Widget> _buildNoteActionButtons(
    PersonalNoteView note,
    MobileNotifier notifier,
    ZiMobilePalette p, {
    required double iconSize,
    required bool compactBox,
    bool closeDetailFirst = false,
  }) {
    Widget btn(String icon, Color color, VoidCallback onTap) {
      final glyph = ZiMobileIcon(icon, size: iconSize, color: color);
      return ZiSpringTap(
        onTap: onTap,
        child: compactBox ? SizedBox(width: 28, height: 28, child: Center(child: glyph)) : Padding(padding: const EdgeInsets.all(8), child: glyph),
      );
    }
    return [
      btn('pin', note.pinned ? p.effortHighText : p.fgMuted, () => unawaited(notifier.toggleNotePin(note.id))),
      btn('edit', p.fgMuted, () { if (closeDetailFirst) _closeNoteDetail(); _openCompose(mode: 'notes', editNote: note); }),
      btn('trash', p.fgMuted, () { unawaited(notifier.deleteNote(note.id)); if (closeDetailFirst) _closeNoteDetail(); notifier.showToast('已删除笔记'); }),
    ];
  }

  Widget _buildNoteCard(PersonalNoteView note, MobileAppState st, MobileNotifier notifier, ZiMobilePalette p) {
    final expanded = _expandedNoteIds.contains(note.id);
    final isLong = note.body.length > 180;
    final catLabel = _ZiViewMomentsState._displayNoteCategory(note.category);
    return ZiSpringTap(
      onTap: () => _openNoteDetail(note),
      pressDelta: 0.012,
      child: Container(
        margin: const EdgeInsets.only(bottom: 12),
        padding: const EdgeInsets.fromLTRB(16, 15, 16, 15),
        decoration: BoxDecoration(
          color: p.surfaceElevated,
          borderRadius: BorderRadius.circular(18),
          border: Border.all(color: note.pinned ? p.brandRing : p.borderSoft, width: 0.75),
          
        ),
        child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
          Row(crossAxisAlignment: CrossAxisAlignment.start, children: [
            Expanded(
              child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                if (note.title.isNotEmpty) ...[
                  Text(note.title, maxLines: 2, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 15, fontWeight: FontWeight.w700, height: 1.35, color: p.fg)),
                  const SizedBox(height: 5),
                ],
                _buildNoteMetaStrip(note, catLabel, p, showPinIcon: true),
              ]),
            ),
            Row(mainAxisSize: MainAxisSize.min, children: _buildNoteActionButtons(note, notifier, p, iconSize: 14, compactBox: true)),
          ]),
          if (note.body.isNotEmpty) ...[
            const SizedBox(height: 10),
            Text(note.body, maxLines: (isLong && !expanded) ? 5 : null, overflow: (isLong && !expanded) ? TextOverflow.ellipsis : TextOverflow.visible, style: TextStyle(fontSize: 14.2, height: 1.65, color: p.fg)),
            if (isLong)
              GestureDetector(
                onTap: () => _mutate(() => expanded ? _expandedNoteIds.remove(note.id) : _expandedNoteIds.add(note.id)),
                child: Padding(padding: const EdgeInsets.only(top: 5), child: Text(expanded ? '收起' : '展开全文', style: TextStyle(fontSize: 12, fontWeight: FontWeight.w600, color: p.effortHighText))),
              ),
          ],
          if (note.media.isNotEmpty) ...[const SizedBox(height: 10), _buildMediaGallery(note.media, p)],
          const SizedBox(height: 10),
          Container(
            padding: const EdgeInsets.only(top: 8),
            decoration: BoxDecoration(border: Border(top: BorderSide(color: p.borderSubtle, width: 0.5))),
            child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
              _buildCardTagsRow(ownerKind: 'note', itemId: note.id, corpusText: '${note.title} ${note.body}', tags: note.allTags, noteCategory: catLabel, st: st, notifier: notifier, p: p),
              const SizedBox(height: 7),
              Row(children: [
                Text('原文完整保存', style: TextStyle(fontSize: 11, color: p.fgMuted)),
                const Spacer(),
                _buildMomentsActionPill(
                  icon: 'arrow-ur',
                  label: '深聊',
                  p: p,
                  onTap: () => notifier.deepChatFromItem(sourceKind: 'note', title: note.title, body: note.body, tags: note.allTags),
                ),
              ]),
            ]),
          ),
        ]),
      ),
    );
  }

  Widget _buildNoteDetailPage(PersonalNoteView note, MobileAppState st, MobileNotifier notifier, ZiMobilePalette p) {
    final padTop = MediaQuery.paddingOf(context).top;
    final padBot = MediaQuery.paddingOf(context).bottom;
    final catLabel = _ZiViewMomentsState._displayNoteCategory(note.category);
    return _buildMomentsSubPageScaffold(
      p: p,
      padTop: padTop,
      footerPadding: EdgeInsets.fromLTRB(16, 10, 16, padBot + 10),
      bodyPadding: const EdgeInsets.fromLTRB(20, 18, 20, 28),
      header: Row(children: [
        ZiSpringTap(
          onTap: _closeNoteDetail,
          child: Row(children: [
            ZiMobileIcon('arrow-l', size: 19, color: p.fg),
            const SizedBox(width: 6),
            Text('笔记', style: TextStyle(fontSize: 15, fontWeight: FontWeight.w600, color: p.fg)),
          ]),
        ),
        const Spacer(),
        ..._buildNoteActionButtons(note, notifier, p, iconSize: 16, compactBox: false, closeDetailFirst: true),
      ]),
      bodyChildren: [
        _buildNoteMetaStrip(note, catLabel, p),
        if (note.title.isNotEmpty) ...[const SizedBox(height: 12), Text(note.title, style: TextStyle(fontSize: 21.5, fontWeight: FontWeight.w700, height: 1.34, color: p.fg))],
        if (note.body.isNotEmpty) ...[const SizedBox(height: 12), Text(note.body, style: TextStyle(fontSize: 15.6, height: 1.78, color: p.fg))],
        if (note.media.isNotEmpty) ...[const SizedBox(height: 14), _buildMediaGallery(note.media, p)],
        const SizedBox(height: 14),
        _buildCardTagsRow(ownerKind: 'note', itemId: note.id, corpusText: '${note.title} ${note.body}', tags: note.allTags, noteCategory: catLabel, st: st, notifier: notifier, p: p),
      ],
      footer: Row(children: [
        _buildMomentsActionPill(
          icon: 'copy', label: '复制正文', p: p, height: 28, padH: 10, iconSize: 12, fontSize: 11.4, iconGap: 5,
          onTap: () { Clipboard.setData(ClipboardData(text: note.body)); notifier.showToast('已复制正文'); },
        ),
        const Spacer(),
        _buildMomentsActionPill(
          icon: 'arrow-ur', label: '深聊', p: p, height: 28, padH: 11, iconSize: 12, fontSize: 11.4, iconGap: 5,
          onTap: () { _closeNoteDetail(); notifier.deepChatFromItem(sourceKind: 'note', title: note.title, body: note.body, tags: note.allTags); },
        ),
      ]),
    );
  }

  Widget _buildMomentsSubPageScaffold({
    required ZiMobilePalette p,
    required double padTop,
    required EdgeInsets footerPadding,
    required EdgeInsets bodyPadding,
    required Widget header,
    required List<Widget> bodyChildren,
    required Widget footer,
  }) =>
      Container(
        color: p.bg,
        child: Column(children: [
          Container(
            padding: EdgeInsets.fromLTRB(16, padTop + 8, 16, 8),
            decoration: BoxDecoration(color: p.bg, border: Border(bottom: BorderSide(color: p.borderSubtle, width: 0.5))),
            child: SizedBox(height: 44, child: header),
          ),
          Expanded(
            child: Center(child: ConstrainedBox(constraints: const BoxConstraints(maxWidth: 680), child: ListView(padding: bodyPadding, children: bodyChildren))),
          ),
          Container(
            padding: footerPadding,
            decoration: BoxDecoration(color: p.bg, border: Border(top: BorderSide(color: p.borderSubtle, width: 0.5))),
            child: Center(child: ConstrainedBox(constraints: const BoxConstraints(maxWidth: 680), child: footer)),
          ),
        ]),
      );

  Widget _buildMomentsRemovableTagChip(String tag, ZiMobilePalette p, {required VoidCallback onRemove}) => ZiSpringTap(
        onTap: onRemove,
        child: Container(
          padding: const EdgeInsets.fromLTRB(9, 3, 6, 3),
          decoration: BoxDecoration(color: p.surfaceElevated, borderRadius: BorderRadius.circular(999), border: Border.all(color: p.borderSoft, width: 0.6)),
          child: Row(mainAxisSize: MainAxisSize.min, children: [
            Text('#$tag', style: TextStyle(fontSize: 11.2, fontWeight: FontWeight.w500, color: p.fg)),
            const SizedBox(width: 4),
            ZiMobileIcon('close', size: 9, color: p.fgMuted),
          ]),
        ),
      );

  Widget _buildMomentsTagInputBar({
    required ZiMobilePalette p,
    required TextEditingController controller,
    required FocusNode focusNode,
    required String placeholder,
    required VoidCallback onSubmit,
    required ValueChanged<String> onSubmitted,
    Widget? middle,
  }) =>
      Row(children: [
        Expanded(
          child: Container(
            height: 30,
            alignment: Alignment.centerLeft,
            decoration: BoxDecoration(color: p.surfaceElevated, borderRadius: BorderRadius.circular(999), border: Border.all(color: p.borderSoft, width: 0.6)),
            child: ZiMobileEditableField(
              palette: p,
              controller: controller,
              focusNode: focusNode,
              placeholder: placeholder,
              placeholderStyle: TextStyle(fontSize: 11.8, color: p.fgMuted),
              style: TextStyle(fontSize: 12, color: p.fg),
              padding: const EdgeInsets.symmetric(horizontal: 10),
              onSubmitted: onSubmitted,
            ),
          ),
        ),
        if (middle != null) ...[const SizedBox(width: 6), middle],
        const SizedBox(width: 6),
        ZiSpringTap(
          onTap: onSubmit,
          child: Container(
            height: 30,
            padding: const EdgeInsets.symmetric(horizontal: 11),
            alignment: Alignment.center,
            decoration: BoxDecoration(color: p.fg, borderRadius: BorderRadius.circular(999)),
            child: Text('添加', style: TextStyle(fontSize: 11.5, fontWeight: FontWeight.w600, color: p.bg)),
          ),
        ),
      ]);
}
