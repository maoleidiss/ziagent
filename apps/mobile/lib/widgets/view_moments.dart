import 'dart:async';
import 'dart:io';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart' show ZiImageMediaCodec, ziClassifyFileAttachment;

import '../net/android_shell_channel.dart';
import '../state/mobile_state.dart';
import '../state/personal_store.dart';
import '../theme/mobile_theme.dart';
import 'mobile_composer.dart';
import 'mobile_glass_motion.dart';
import 'mobile_icon.dart';

part 'moments_compose_media.dart';
part 'moments_overlays.dart';
part 'moments_post_card.dart';

/// 第 4 页：动态（Posts）⇄ 笔记（Notes）双切换工作区。
class ZiViewMoments extends ConsumerStatefulWidget {
  const ZiViewMoments({super.key, required this.responsive});
  final ZiMobileResponsive responsive;

  @override
  ConsumerState<ZiViewMoments> createState() => _ZiViewMomentsState();
}

class _ZiViewMomentsState extends ConsumerState<ZiViewMoments> with SingleTickerProviderStateMixin {
  void _mutate(VoidCallback fn) => setState(fn);

  bool _composeOpen = false, _searchOpen = false, _classifyingCompose = false;
  String _composeMode = 'posts', _composeCategory = 'auto', _lastSyncedSubTab = 'posts';
  String? _editingNoteId, _replyingPostId, _menuPostId, _editingTagKey, _classifyingCardKey;
  PersonalNoteView? _detailNote;
  final Set<String> _expandedTextIds = {}, _expandedNoteIds = {}, _expandedThreadIds = {};
  final List<MomentMediaView> _editingExistingMedia = [];
  List<MomentMediaView>? _lightboxMedia;
  int _lightboxIndex = 0;

  late final AnimationController _pagerCtrl = AnimationController(vsync: this, duration: const Duration(milliseconds: 330), value: 0.0);
  final _titleCtrl = TextEditingController(), _bodyCtrl = TextEditingController(), _tagCtrl = TextEditingController(),
      _inlineTagCtrl = TextEditingController(), _searchCtrl = TextEditingController(), _replyCtrl = TextEditingController();
  final _titleFocus = FocusNode(), _bodyFocus = FocusNode(), _tagFocus = FocusNode(),
      _inlineTagFocus = FocusNode(), _searchFocus = FocusNode(), _replyFocus = FocusNode();
  final List<String> _composeTags = [];
  final List<({Uint8List bytes, String kind, String mime, String name, int width, int height})> _stagedMedia = [];

  VoidCallback? _unregBack;
  ZiMobileBackRegistry? _boundBackRegistry;

  static const _postFilters = <(String id, String label)>[('all', '全部动态'), ('media', '含附件'), ('text', '纯文字'), ('liked', '已点赞')];
  static const List<String> _noteCategories = ['硬件与参数', '待办提醒', '灵感规则', '生活备忘'];

  static String _displayNoteCategory(String raw) => switch (raw.trim()) {
        'tech' => '硬件与参数',
        'work' => '待办提醒',
        'idea' => '灵感规则',
        'life' || '' => '生活备忘',
        'reading' => '影音阅读',
        final v => v,
      };

  static String _inferNoteCategory(String title, String body, List<String> tags, String selected) {
    if (_noteCategories.contains(selected)) return selected;
    final corpus = '$title $body ${tags.join(' ')}'.toLowerCase();
    if (RegExp(r'usb|512b|波特|串口|屏幕|rgb|硬件|参数|电压|cnc|芯片|电路').hasMatch(corpus)) return '硬件与参数';
    if (RegExp(r'清单|采买|待办|记得|明天|周末|预约|检查').hasMatch(corpus)) return '待办提醒';
    if (RegExp(r'ziagent|交互|设计|规范|规则|思路|方案|笔记').hasMatch(corpus)) return '灵感规则';
    return '生活备忘';
  }

  void _syncNavDockHidden() {
    if (!mounted) return;
    ref.read(mobileProvider.notifier).setHideNavDock(_composeOpen || _detailNote != null || _lightboxMedia != null);
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final reg = ZiBackScope.maybeOf(context);
    if (!identical(reg, _boundBackRegistry)) {
      _unregBack?.call();
      _boundBackRegistry = reg;
      _unregBack = reg?.register(_handleBack, priority: 60);
    }
  }

  bool _handleBack() {
    if (!mounted || ref.read(mobileProvider).tab != MobileTab.moments) return false;
    if (_lightboxMedia != null) { setState(() => _lightboxMedia = null); _syncNavDockHidden(); return true; }
    if (_menuPostId != null) { setState(() => _menuPostId = null); return true; }
    if (_editingTagKey != null) { setState(() => _editingTagKey = null); return true; }
    if (_replyingPostId != null) { setState(() => _replyingPostId = null); return true; }
    if (_searchOpen) { FocusManager.instance.primaryFocus?.unfocus(); setState(() => _searchOpen = false); return true; }
    if (_composeOpen) { setState(() => _composeOpen = false); _syncNavDockHidden(); return true; }
    if (_detailNote != null) { setState(() => _detailNote = null); _syncNavDockHidden(); return true; }
    return false;
  }

  @override
  void dispose() {
    _unregBack?.call();
    _pagerCtrl.dispose();
    for (final c in [_titleCtrl, _bodyCtrl, _tagCtrl, _inlineTagCtrl, _searchCtrl, _replyCtrl]) {
      c.dispose();
    }
    for (final f in [_titleFocus, _bodyFocus, _tagFocus, _inlineTagFocus, _searchFocus, _replyFocus]) {
      f.dispose();
    }
    super.dispose();
  }

  void _openCompose({String? mode, PersonalNoteView? editNote, String? initialBody}) {
    setState(() {
      _menuPostId = null;
      _searchOpen = false;
      _composeMode = mode ?? ref.read(mobileProvider).momentsSubTab;
      _editingNoteId = editNote?.id;
      final editCat = editNote != null ? _displayNoteCategory(editNote.category) : 'auto';
      _composeCategory = editNote != null && _noteCategories.contains(editCat) ? editCat : 'auto';
      _titleCtrl.text = editNote?.title ?? '';
      _bodyCtrl.text = editNote?.body ?? initialBody ?? '';
      _tagCtrl.clear();
      _composeTags..clear()..addAll(editNote?.tags ?? const []);
      _editingExistingMedia..clear()..addAll(editNote?.media ?? const []);
      _stagedMedia.clear();
      _composeOpen = true;
    });
    _syncNavDockHidden();
  }

  void _closeCompose() {
    FocusManager.instance.primaryFocus?.unfocus();
    setState(() { _composeOpen = false; _editingNoteId = null; _editingExistingMedia.clear(); });
    _syncNavDockHidden();
  }

  void _openNoteDetail(PersonalNoteView note) {
    setState(() { _menuPostId = null; _searchOpen = false; _detailNote = note; });
    _syncNavDockHidden();
  }

  void _closeNoteDetail() { setState(() => _detailNote = null); _syncNavDockHidden(); }

  void _openLightbox(List<MomentMediaView> media, int index) {
    setState(() { _lightboxMedia = media; _lightboxIndex = index.clamp(0, media.length - 1); });
    _syncNavDockHidden();
  }

  void _closeLightbox() { setState(() => _lightboxMedia = null); _syncNavDockHidden(); }

  void _addManualTag() {
    final raw = PersonalLocalStore.normalizeTagName(_tagCtrl.text);
    if (raw.isEmpty) return;
    _tagCtrl.clear();
    if (!_composeTags.any((t) => t.toLowerCase() == raw.toLowerCase())) setState(() => _composeTags.add(raw));
  }

  static String _mimeForPicked(String kind, String fileName) {
    final ext = fileName.split('.').last.toLowerCase();
    if (kind == 'video') return ext == 'webm' ? 'video/webm' : (ext == 'mov' ? 'video/quicktime' : 'video/mp4');
    if (ext == 'gif' || kind == 'gif') return 'image/gif';
    if (ext == 'png') return 'image/png';
    if (ext == 'webp') return 'image/webp';
    return 'image/jpeg';
  }

  Future<({int width, int height})> _probeImageDimensions(Uint8List bytes) async {
    ui.ImmutableBuffer? buf;
    ui.ImageDescriptor? desc;
    try {
      buf = await ui.ImmutableBuffer.fromUint8List(bytes);
      desc = await ui.ImageDescriptor.encoded(buf);
      return (width: desc.width, height: desc.height);
    } catch (_) {
      return (width: 0, height: 0);
    } finally {
      desc?.dispose();
      buf?.dispose();
    }
  }

  Future<void> _pickMedia(String kind) async {
    try {
      String? pickedPath, pickedName;
      final notifier = ref.read(mobileProvider.notifier);
      if (AndroidShellChannel.isAndroid) {
        final res = kind == 'camera'
            ? await AndroidShellChannel.capturePhoto()
            : await AndroidShellChannel.pickMedia(mode: kind == 'video' ? 'video' : (kind == 'gif' ? 'gif' : 'photo'));
        if (res.status == MediaPickStatus.permissionDenied) { notifier.showToast('需要相机权限才能拍照，请授权后重试'); return; }
        if (res.status == MediaPickStatus.permissionPermanentlyDenied) { notifier.showToast('相机权限已被拒绝，请在系统设置中开启'); return; }
        if (res.status == MediaPickStatus.error) { notifier.showToast(res.message ?? '选择媒体失败'); return; }
        if (res.status != MediaPickStatus.ok || res.files.isEmpty) return;
        pickedPath = res.files.first.path;
        pickedName = res.files.first.name;
      } else {
        if (kind == 'camera') { notifier.showToast('当前设备不支持系统相机拍照'); return; }
        final xf = await openFile(acceptedTypeGroups: [
          XTypeGroup(
            label: kind == 'video' ? 'video' : 'image',
            extensions: kind == 'video' ? const ['mp4', 'mov', 'webm'] : ZiImageMediaCodec.candidateImageExtensions.toList(),
          ),
        ]);
        if (xf == null) return;
        pickedPath = xf.path;
        pickedName = xf.name;
      }
      final f = File(pickedPath);
      if (!await f.exists()) return;
      final size = await f.length();
      final raf = await f.open();
      final head = await raf.read(8192);
      await raf.close();
      final cls = ziClassifyFileAttachment(pickedName, headBytes: head);
      if (kind == 'video' && cls.kind != 'video') { if (mounted) notifier.showToast('请选择有效视频文件'); return; }
      if (kind != 'video' && cls.kind != 'image') { if (mounted) notifier.showToast('请选择有效图片文件'); return; }
      if (kind == 'video' && size > 64 * 1024 * 1024) { if (mounted) notifier.showToast('视频超过 64 MB 上限'); return; }
      var bytes = await f.readAsBytes(), name = pickedName, mime = cls.mediaType ?? _mimeForPicked(kind, name);
      if (kind != 'video') {
        final norm = await ZiImageMediaCodec.normalize(bytes, fileName: name);
        if (norm == null) { if (mounted) notifier.showToast('无法读取所选图片'); return; }
        bytes = norm.bytes;
        name = norm.fileName;
        mime = norm.mediaType;
      }
      final dims = kind == 'video' ? (width: 0, height: 0) : await _probeImageDimensions(bytes);
      if (!mounted) return;
      setState(() => _stagedMedia.add((bytes: bytes, kind: kind == 'camera' ? 'image' : kind, mime: mime, name: name, width: dims.width, height: dims.height)));
    } catch (_) {}
  }

  Future<void> _autoTagCompose() async {
    if (_classifyingCompose) return;
    final body = _bodyCtrl.text.trim(), title = _titleCtrl.text.trim();
    final notifier = ref.read(mobileProvider.notifier);
    if (body.isEmpty && title.isEmpty) { notifier.showToast('请先写一点正文再生成标签'); return; }
    setState(() => _classifyingCompose = true);
    final res = await notifier.classifyPersonalEntry(kind: _composeMode == 'notes' ? 'note' : 'post', title: title, text: body.isNotEmpty ? body : title, existingTags: _composeTags);
    if (!mounted) return;
    setState(() {
      _classifyingCompose = false;
      for (final t in res.tags) {
        final clean = PersonalLocalStore.normalizeTagName(t);
        if (clean.isNotEmpty && !_composeTags.any((c) => c.toLowerCase() == clean.toLowerCase())) _composeTags.add(clean);
      }
      if (_composeMode == 'notes' && _composeCategory == 'auto' && _noteCategories.contains(res.category)) _composeCategory = res.category;
    });
    notifier.showToast(res.fromLlm ? '已由 AI 智能分类并生成标签' : '已自动提取标签与分类');
  }

  Future<void> _submitCompose() async {
    final body = _bodyCtrl.text.trimRight(), title = _titleCtrl.text.trim();
    if (body.trim().isEmpty && title.isEmpty && _stagedMedia.isEmpty && _editingExistingMedia.isEmpty) return;
    final notifier = ref.read(mobileProvider.notifier);
    final mediaPayload = [for (final m in _stagedMedia) (bytes: m.bytes, kind: m.kind, mime: m.mime, width: m.width, height: m.height)];
    if (_composeMode == 'notes') {
      await notifier.saveNote(
        id: _editingNoteId,
        title: title,
        body: body.isNotEmpty ? body : title,
        category: _inferNoteCategory(title, body, _composeTags, _composeCategory),
        tags: _composeTags.isNotEmpty ? List<String>.of(_composeTags) : PersonalLocalStore.autoExtractTagsFromText('$title $body'),
        existingMedia: List.of(_editingExistingMedia),
        mediaBytes: mediaPayload,
        replaceMedia: _editingNoteId != null,
      );
      notifier.setMomentsSubTab('notes');
      notifier.showToast(_editingNoteId != null ? '已更新笔记' : '笔记已原样保存并分类');
    } else {
      final preservedText = body.isNotEmpty ? body : '分享了一段内容';
      await notifier.createMomentPost(
        text: preservedText,
        tags: _composeTags.isNotEmpty ? List<String>.of(_composeTags) : PersonalLocalStore.autoExtractTagsFromText(preservedText),
        mediaBytes: mediaPayload,
      );
      notifier.setMomentsSubTab('posts');
      notifier.setMomentsPostFilter('all');
      notifier.setMomentsTag(null);
      notifier.showToast('动态已原样保存并打标分类');
    }
    if (mounted) {
      setState(() {
        _composeOpen = false;
        _editingNoteId = null;
        _editingExistingMedia.clear();
        _stagedMedia.clear();
        _composeTags.clear();
        _composeCategory = 'auto';
        _titleCtrl.clear();
        _bodyCtrl.clear();
        _tagCtrl.clear();
      });
      _syncNavDockHidden();
    }
  }

  void _selectMomentsSubTab(String nextTab, MobileAppState st, MobileNotifier notifier) {
    if (nextTab == st.momentsSubTab) return;
    notifier.setMomentsSubTab(nextTab);
    _lastSyncedSubTab = nextTab;
    final nextQ = nextTab == 'notes' ? st.notesSearchQuery : st.postsSearchQuery;
    _searchCtrl.value = TextEditingValue(text: nextQ, selection: TextSelection.collapsed(offset: nextQ.length));
    if (_searchOpen && nextQ.isEmpty) { _searchFocus.unfocus(); setState(() => _searchOpen = false); }
  }

  @override
  Widget build(BuildContext context) {
    ref.watch(mobileProvider.select((s) => (
      s.auraIntensity, s.isPaired, s.localAvatarPreset, s.profile, s.momentsPosts, s.momentsNotes,
      s.momentsSubTab, s.momentsCategory, s.momentsPostFilter, s.momentsTag, s.postsSearchQuery, s.notesSearchQuery,
      s.openMomentComposeRequested, s.deepChatDraft,
    )));
    final st = ref.read(mobileProvider), notifier = ref.read(mobileProvider.notifier), p = st.palette, r = widget.responsive;
    final targetVal = st.momentsSubTab == 'notes' ? 1.0 : 0.0;
    if (!_pagerCtrl.isAnimating && (_pagerCtrl.value - targetVal).abs() > 0.01) _pagerCtrl.animateTo(targetVal, curve: ZiMobileMotion.tactile);
    if (_lastSyncedSubTab != st.momentsSubTab) {
      _lastSyncedSubTab = st.momentsSubTab;
      final q = st.momentsSubTab == 'notes' ? st.notesSearchQuery : st.postsSearchQuery;
      if (_searchCtrl.text != q) _searchCtrl.value = TextEditingValue(text: q, selection: TextSelection.collapsed(offset: q.length));
    }
    if (st.openMomentComposeRequested) {
      final shared = st.deepChatDraft;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted) return;
        notifier.clearMomentComposeRequest();
        if (shared != null) notifier.consumeDeepChatDraft();
        _openCompose(mode: st.momentsSubTab, initialBody: shared);
      });
    }
    if (_composeOpen) return Stack(children: [_buildComposePage(st, p), if (_lightboxMedia != null) _buildLightbox(p)]);
    if (_detailNote != null) {
      final latest = st.momentsNotes.cast<PersonalNoteView?>().firstWhere((n) => n!.id == _detailNote!.id, orElse: () => null);
      if (latest == null) {
        WidgetsBinding.instance.addPostFrameCallback((_) { if (mounted) _closeNoteDetail(); });
      } else {
        return Stack(children: [_buildNoteDetailPage(latest, st, notifier, p), if (_lightboxMedia != null) _buildLightbox(p)]);
      }
    }

    final swipeListenable = ZiFanStageScope.maybeOf(context)?.momentsSwipeFraction;
    final allTags = _collectTags(st), noteCats = _collectNoteCategories(st);
    final padBot = MediaQuery.paddingOf(context).bottom;

    return GestureDetector(
      behavior: HitTestBehavior.translucent,
      onTap: () { FocusManager.instance.primaryFocus?.unfocus(); if (_menuPostId != null) setState(() => _menuPostId = null); },
      child: Stack(children: [
        if (r.isSplit)
          Row(children: [
            SizedBox(width: r.sidePaneWidth, child: _buildSidebar(st, notifier, p, noteCats, allTags, swipeListenable)),
            Expanded(child: _buildFeedPane(st, notifier, p, r, noteCats, showMobileTop: false, swipeListenable: swipeListenable)),
          ])
        else
          _buildFeedPane(st, notifier, p, r, noteCats, showMobileTop: true, swipeListenable: swipeListenable),
        Positioned(
          right: r.isSplit ? 26 : 18,
          bottom: padBot + 20,
          child: ZiSpringTap(
            onTap: () => _openCompose(mode: st.momentsSubTab),
            auraIntensity: st.auraIntensity,
            child: ZiLiquidGlass(palette: p, borderRadius: BorderRadius.circular(999), scope: GlassScope.panel, child: SizedBox(width: 52, height: 52, child: Center(child: ZiMobileIcon('plus', size: 22, color: p.fg)))),
          ),
        ),
        if (_lightboxMedia != null) _buildLightbox(p),
      ]),
    );
  }

  List<({String name, int count})> _collectNoteCategories(MobileAppState st) {
    if (st.momentsNotes.isEmpty) return const [];
    final counts = <String, int>{};
    for (final n in st.momentsNotes) {
      final cat = _displayNoteCategory(n.category);
      counts[cat] = (counts[cat] ?? 0) + 1;
    }
    return [for (final e in counts.entries) (name: e.key, count: e.value)];
  }

  List<({String name, int count})> _collectTags(MobileAppState st, {String? mode}) {
    final counts = <String, int>{};
    final iterable = (mode ?? st.momentsSubTab) == 'notes' ? st.momentsNotes.map((n) => n.allTags) : st.momentsPosts.map((p) => p.allTags);
    for (final tags in iterable) {
      final seen = <String>{};
      for (final t in tags) {
        if (seen.add(t)) counts[t] = (counts[t] ?? 0) + 1;
      }
    }
    return [for (final e in counts.entries) (name: e.key, count: e.value)]
      ..sort((a, b) { final c = b.count.compareTo(a.count); return c != 0 ? c : a.name.compareTo(b.name); });
  }

  Widget _buildSidebar(
    MobileAppState st,
    MobileNotifier notifier,
    ZiMobilePalette p,
    List<({String name, int count})> noteCats,
    List<({String name, int count})> tags,
    ValueNotifier<double?>? swipeListenable,
  ) {
    final padTop = MediaQuery.paddingOf(context).top, isNotes = st.momentsSubTab == 'notes';
    final hasItems = isNotes ? st.momentsNotes.isNotEmpty : st.momentsPosts.isNotEmpty;
    return Container(
      decoration: BoxDecoration(color: p.bg, border: Border(right: BorderSide(color: p.borderSoft, width: 0.5))),
      child: ListView(padding: EdgeInsets.fromLTRB(16, padTop + 16, 16, 24), children: [
        Row(children: [_buildModeSwitch(active: st.momentsSubTab, p: p, swipeListenable: swipeListenable, onSelect: (m) => _selectMomentsSubTab(m, st, notifier))]),
        const SizedBox(height: 12),
        Text(isNotes ? '笔记' : '动态', style: TextStyle(fontSize: 22, fontWeight: FontWeight.w800, color: p.fg)),
        const SizedBox(height: 4),
        Text(isNotes ? '原文完整留存 · 分类与标签检索' : '原文完整留存 · 自动与手动打标', style: TextStyle(fontSize: 12, color: p.fgMuted)),
        if (hasItems) ...[
          if (!isNotes)
            ..._buildSidebarChipGroup('查看范围', p, [
              for (final f in _postFilters) _filterChip(label: f.$2, selected: st.momentsPostFilter == f.$1, p: p, onTap: () => notifier.setMomentsPostFilter(f.$1)),
            ])
          else if (noteCats.isNotEmpty)
            ..._buildSidebarChipGroup('笔记分类', p, [
              _filterChip(label: '全部', selected: st.momentsCategory == 'all', p: p, onTap: () => notifier.setMomentsCategory('all')),
              for (final c in noteCats) _filterChip(label: c.name, selected: st.momentsCategory == c.name, p: p, onTap: () => notifier.setMomentsCategory(st.momentsCategory == c.name ? 'all' : c.name)),
            ]),
          if (tags.isNotEmpty)
            ..._buildSidebarChipGroup('标签分类', p, [
              _filterChip(label: '全部标签 ${isNotes ? st.momentsNotes.length : st.momentsPosts.length}', selected: st.momentsTag == null, p: p, onTap: () => notifier.setMomentsTag(null)),
              for (final t in tags) _filterChip(label: '#${t.name} ${t.count}', selected: st.momentsTag == t.name, p: p, onTap: () => notifier.setMomentsTag(st.momentsTag == t.name ? null : t.name)),
            ]),
        ],
      ]),
    );
  }

  List<Widget> _buildSidebarChipGroup(String title, ZiMobilePalette p, List<Widget> chips) => [
        const SizedBox(height: 16),
        Text(title, style: TextStyle(fontSize: 11.5, fontWeight: FontWeight.w700, color: p.fgMuted)),
        const SizedBox(height: 8),
        Wrap(spacing: 6, runSpacing: 6, children: chips),
      ];

  Widget _buildFeedPane(
    MobileAppState st,
    MobileNotifier notifier,
    ZiMobilePalette p,
    ZiMobileResponsive r,
    List<({String name, int count})> noteCats, {
    required bool showMobileTop,
    required ValueNotifier<double?>? swipeListenable,
  }) {
    final padTop = MediaQuery.paddingOf(context).top, isNotes = st.momentsSubTab == 'notes';
    final pq = st.postsSearchQuery.trim().toLowerCase(), nq = st.notesSearchQuery.trim().toLowerCase();
    final filteredPosts = st.momentsPosts.where((post) {
      if (st.momentsPostFilter == 'media' && post.media.isEmpty) return false;
      if (st.momentsPostFilter == 'text' && post.media.isNotEmpty) return false;
      if (st.momentsPostFilter == 'liked' && !post.liked) return false;
      if (st.momentsTag != null && !post.allTags.contains(st.momentsTag)) return false;
      if (pq.isNotEmpty && !'${post.text}\n${post.allTags.join(' ')}\n${post.replies.map((e) => e.text).join(' ')}'.toLowerCase().contains(pq)) return false;
      return true;
    }).toList();
    final filteredNotes = st.momentsNotes.where((n) {
      final catName = _displayNoteCategory(n.category);
      if (st.momentsCategory != 'all' && catName != st.momentsCategory && n.category != st.momentsCategory) return false;
      if (st.momentsTag != null && !n.allTags.contains(st.momentsTag)) return false;
      if (nq.isNotEmpty && !'${n.title}\n${n.body}\n$catName\n${n.allTags.join(' ')}'.toLowerCase().contains(nq)) return false;
      return true;
    }).toList();

    final postsPage = _buildPostsList(filteredPosts, st, notifier, p, r, _collectTags(st, mode: 'posts'), showRails: showMobileTop);
    final notesPage = _buildNotesList(filteredNotes, st, notifier, p, r, noteCats, _collectTags(st, mode: 'notes'), showRails: showMobileTop);
    final activeQuery = isNotes ? st.notesSearchQuery : st.postsSearchQuery;
    final setActiveQuery = isNotes ? notifier.setNotesSearchQuery : notifier.setPostsSearchQuery;
    final statusTitle = isNotes
        ? (st.momentsNotes.isEmpty ? '笔记' : (st.momentsCategory == 'all' ? '全部笔记 (${filteredNotes.length})' : st.momentsCategory))
        : (st.momentsPosts.isEmpty ? '动态' : (_postFilters.cast<(String, String)?>().firstWhere((f) => f!.$1 == st.momentsPostFilter, orElse: () => null)?.$2 ?? '全部动态'));

    return Column(children: [
      Container(
        padding: EdgeInsets.fromLTRB(r.momentsPaddingH, padTop + 8, 66, 8),
        decoration: BoxDecoration(color: p.bgFade92, border: Border(bottom: BorderSide(color: p.borderSubtle, width: 0.5))),
        child: SizedBox(
          height: 44,
          child: Row(crossAxisAlignment: CrossAxisAlignment.center, children: [
            if (!_searchOpen) ...[
              if (showMobileTop)
                _buildModeSwitch(active: st.momentsSubTab, p: p, swipeListenable: swipeListenable, onSelect: (m) => _selectMomentsSubTab(m, st, notifier))
              else
                Text(st.momentsTag != null ? '$statusTitle · #${st.momentsTag}' : statusTitle, style: TextStyle(fontSize: 14, fontWeight: FontWeight.w700, color: p.fg)),
              const Spacer(),
              ZiSpringTap(
                onTap: () {
                  _searchCtrl.value = TextEditingValue(text: activeQuery, selection: TextSelection.collapsed(offset: activeQuery.length));
                  setState(() => _searchOpen = true);
                  WidgetsBinding.instance.addPostFrameCallback((_) { if (mounted) _searchFocus.requestFocus(); });
                },
                auraIntensity: st.auraIntensity,
                child: ZiLiquidGlass(
                  palette: p,
                  borderRadius: BorderRadius.circular(999),
                  scope: GlassScope.chip,
                  backgroundOverride: activeQuery.isNotEmpty ? p.brandSoft : null,
                  edgeColorOverride: activeQuery.isNotEmpty ? p.brandRing : null,
                  child: SizedBox(width: 44, height: 44, child: Center(child: ZiMobileIcon('search', size: 17, color: activeQuery.isNotEmpty ? p.brand : p.fg))),
                ),
              ),
            ] else ...[
              if (!showMobileTop) ...[
                Text(statusTitle, style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w700, color: p.fg)),
                const SizedBox(width: 12),
              ],
              Expanded(
                child: ZiBlockShellSwipe(
                  child: ZiLiquidGlass(
                    palette: p,
                    borderRadius: BorderRadius.circular(22),
                    scope: GlassScope.panel,
                    child: SizedBox(
                      height: 44,
                      child: Padding(
                        padding: const EdgeInsets.symmetric(horizontal: 13),
                        child: Row(children: [
                          ZiMobileIcon('search', size: 15, color: p.fgMuted),
                          const SizedBox(width: 8),
                          Expanded(
                            child: ZiMobileEditableField(
                              palette: p,
                              controller: _searchCtrl,
                              focusNode: _searchFocus,
                              placeholder: isNotes ? '搜索笔记标题、正文或标签…' : '搜索动态正文或标签…',
                              placeholderStyle: TextStyle(fontSize: 13, color: p.fgMuted),
                              style: TextStyle(fontSize: 13.5, color: p.fg),
                              onChanged: setActiveQuery,
                              onSubmitted: (_) { _searchFocus.unfocus(); setState(() => _searchOpen = false); },
                            ),
                          ),
                          if (activeQuery.isNotEmpty) ...[
                            const SizedBox(width: 4),
                            ZiSpringTap(
                              onTap: () { _searchCtrl.clear(); setActiveQuery(''); },
                              child: Container(width: 22, height: 22, decoration: BoxDecoration(shape: BoxShape.circle, color: p.surfaceSubtle), child: Center(child: ZiMobileIcon('close', size: 11, color: p.fgMuted))),
                            ),
                          ],
                        ]),
                      ),
                    ),
                  ),
                ),
              ),
              const SizedBox(width: 8),
              ZiSpringTap(
                onTap: () { _searchFocus.unfocus(); _searchCtrl.clear(); setActiveQuery(''); setState(() => _searchOpen = false); },
                child: Container(height: 44, padding: const EdgeInsets.symmetric(horizontal: 10), alignment: Alignment.center, child: Text('取消', style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w600, color: p.fgSecondary))),
              ),
            ],
          ]),
        ),
      ),
      Expanded(
        child: LayoutBuilder(builder: (_, constraints) {
          final w = constraints.maxWidth > 0 ? constraints.maxWidth : 390.0;
          return AnimatedBuilder(
            animation: swipeListenable != null ? Listenable.merge([_pagerCtrl, swipeListenable]) : _pagerCtrl,
            builder: (_, _) {
              final frac = (swipeListenable?.value ?? _pagerCtrl.value).clamp(0.0, 1.0);
              final showPosts = frac < 0.995, showNotes = frac > 0.005, parentTicker = TickerMode.valuesOf(context).enabled;
              return Stack(children: [
                Positioned.fill(child: TickerMode(enabled: parentTicker && showPosts, child: Offstage(offstage: !showPosts, child: Transform.translate(offset: Offset(-w * frac, 0), child: postsPage)))),
                Positioned.fill(child: TickerMode(enabled: parentTicker && showNotes, child: Offstage(offstage: !showNotes, child: Transform.translate(offset: Offset(w * (1.0 - frac), 0), child: notesPage)))),
              ]);
            },
          );
        }),
      ),
    ]);
  }

  Widget _buildFilterRail(ZiMobileResponsive r, List<Widget> chips) => ZiBlockShellSwipe(
        child: SizedBox(
          height: 40,
          child: ListView(scrollDirection: Axis.horizontal, padding: EdgeInsets.symmetric(horizontal: r.momentsPaddingH, vertical: 5.5), children: chips),
        ),
      );

  Widget _buildPostsList(List<MomentPostView> filteredPosts, MobileAppState st, MobileNotifier notifier, ZiMobilePalette p, ZiMobileResponsive r, List<({String name, int count})> tags, {required bool showRails}) {
    final kb = MediaQuery.viewInsetsOf(context).bottom, hasAnyPosts = st.momentsPosts.isNotEmpty;
    return Column(children: [
      if (showRails && hasAnyPosts) ...[
        _buildFilterRail(r, [
          for (final f in _postFilters) ...[_filterChip(label: f.$2, selected: st.momentsPostFilter == f.$1, p: p, onTap: () => notifier.setMomentsPostFilter(f.$1)), const SizedBox(width: 7)],
        ]),
        if (tags.isNotEmpty) _buildTagRail(tags: tags, totalCount: st.momentsPosts.length, selectedTag: st.momentsTag, p: p, r: r, onSelect: notifier.setMomentsTag),
      ],
      Expanded(
        child: _buildCenteredFeedBody(
          count: filteredPosts.length,
          kb: kb,
          r: r,
          emptyChild: _emptyBox(
            hasAnyPosts ? '当前筛选下暂无动态' : '发条动态吧，一会个人智能会来看你。',
            p,
            actionLabel: hasAnyPosts ? '查看全部动态' : null,
            onAction: hasAnyPosts ? () { notifier.setMomentsPostFilter('all'); notifier.setMomentsTag(null); notifier.setPostsSearchQuery(''); _searchCtrl.clear(); } : null,
          ),
          itemBuilder: (idx) => _buildPostCard(filteredPosts[idx], st, notifier, p),
        ),
      ),
    ]);
  }

  Widget _buildNotesList(List<PersonalNoteView> filteredNotes, MobileAppState st, MobileNotifier notifier, ZiMobilePalette p, ZiMobileResponsive r, List<({String name, int count})> noteCats, List<({String name, int count})> tags, {required bool showRails}) {
    final kb = MediaQuery.viewInsetsOf(context).bottom, hasAnyNotes = st.momentsNotes.isNotEmpty;
    return Column(children: [
      if (showRails && hasAnyNotes) ...[
        if (noteCats.isNotEmpty)
          _buildFilterRail(r, [
            _filterChip(label: '全部笔记', selected: st.momentsCategory == 'all', p: p, onTap: () => notifier.setMomentsCategory('all')),
            const SizedBox(width: 7),
            for (final c in noteCats) ...[_filterChip(label: '${c.name} (${c.count})', selected: st.momentsCategory == c.name, p: p, onTap: () => notifier.setMomentsCategory(st.momentsCategory == c.name ? 'all' : c.name)), const SizedBox(width: 7)],
          ]),
        if (tags.isNotEmpty) _buildTagRail(tags: tags, totalCount: st.momentsNotes.length, selectedTag: st.momentsTag, p: p, r: r, onSelect: notifier.setMomentsTag),
      ],
      Expanded(
        child: _buildCenteredFeedBody(
          count: filteredNotes.length,
          kb: kb,
          r: r,
          emptyChild: _emptyBox(
            hasAnyNotes ? '暂无匹配的笔记' : '记下闪念、长文或灵感片段，只本地整理不刷屏打扰。',
            p,
            actionLabel: hasAnyNotes ? '查看全部笔记' : null,
            onAction: hasAnyNotes ? () { notifier.setMomentsCategory('all'); notifier.setMomentsTag(null); notifier.setNotesSearchQuery(''); _searchCtrl.clear(); } : null,
          ),
          itemBuilder: (idx) => _buildNoteCard(filteredNotes[idx], st, notifier, p),
        ),
      ),
    ]);
  }

  Widget _buildTagRail({required List<({String name, int count})> tags, required int totalCount, required String? selectedTag, required ZiMobilePalette p, required ZiMobileResponsive r, required ValueChanged<String?> onSelect}) => ZiBlockShellSwipe(
        child: SizedBox(
          height: 34,
          child: ListView(scrollDirection: Axis.horizontal, padding: EdgeInsets.fromLTRB(r.momentsPaddingH, 0, r.momentsPaddingH, 6), children: [
            _tagPillChip(label: '全部标签', count: totalCount, selected: selectedTag == null, p: p, onTap: () => onSelect(null)),
            const SizedBox(width: 6),
            for (final t in tags) ...[_tagPillChip(label: '#${t.name}', count: t.count, selected: selectedTag == t.name, p: p, onTap: () => onSelect(selectedTag == t.name ? null : t.name)), const SizedBox(width: 6)],
          ]),
        ),
      );

  Widget _buildCenteredFeedBody({required int count, required double kb, required ZiMobileResponsive r, required Widget emptyChild, required Widget Function(int idx) itemBuilder}) =>
      count == 0
          ? ListView(padding: EdgeInsets.fromLTRB(r.momentsPaddingH, 8, r.momentsPaddingH, 92 + kb), children: [Center(child: ConstrainedBox(constraints: BoxConstraints(maxWidth: r.contentMaxWidth), child: emptyChild))])
          : ListView.builder(
              padding: EdgeInsets.fromLTRB(r.momentsPaddingH, 10, r.momentsPaddingH, 92 + kb),
              itemCount: count,
              itemBuilder: (_, idx) => Center(child: ConstrainedBox(constraints: BoxConstraints(maxWidth: r.contentMaxWidth), child: SizedBox(width: double.infinity, child: itemBuilder(idx)))),
            );
}
