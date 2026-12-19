import 'dart:async';
import 'dart:collection';
import 'dart:io';
import 'dart:math' as math;

import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:url_launcher/url_launcher.dart';

import '../l10n/strings.g.dart';
import '../platform/window_bridge.dart';
import '../protocol/ipc_client.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'preview_find_bar.dart';
import 'preview_views.dart';
import 'rich_markdown.dart';
import 'selectable_area.dart';
import 'zi_controls.dart';

enum _PdfSidebarTab { thumbs, outline }

class _PdfRenderRequest {
  _PdfRenderRequest(this.key, this.page, this.width, this.isThumb);
  final String key;
  final int page;
  final int width;
  final bool isThumb;
}

/// 高保真连续滚动 PDF 阅读器：
/// - WinRT 内存流无锁加载（零 `ERROR_USER_MAPPED_FILE` 文件锁）
/// - 精确页尺寸占位 + 视口优先渲染队列 + 10 页 / 40 缩略图 LRU 缓存
/// - 50%–200% 缩放 + Ctrl+滚轮缩放 + 页码直跳 + 缩略图/书签目录抽屉 + 文本提取模式
class ZiPdfPreviewView extends ConsumerStatefulWidget {
  const ZiPdfPreviewView({
    super.key,
    required this.preview,
    required this.palette,
    this.sessionId,
    this.onPickDocument,
  });

  final PreviewState preview;
  final ZiDesignPalette palette;
  final String? sessionId;
  final VoidCallback? onPickDocument;

  @override
  ConsumerState<ZiPdfPreviewView> createState() => _ZiPdfPreviewViewState();
}

class _ZiPdfPreviewViewState extends ConsumerState<ZiPdfPreviewView> {
  static const int _maxPageCache = 10;
  static const int _maxThumbCache = 40;
  static const double _pageGap = 14.0;
  static const double _padV = 14.0;
  static const double _padH = 14.0;

  final ScrollController _scrollCtrl = ScrollController();
  final ScrollController _hScrollCtrl = ScrollController();
  final TextEditingController _pageCtrl = TextEditingController(text: '1');
  final FocusNode _pageFocus = FocusNode();
  final TextEditingController _findCtrl = TextEditingController();
  final FocusNode _findFocus = FocusNode();

  final LinkedHashMap<String, Uint8List> _pageCache = LinkedHashMap<String, Uint8List>();
  final LinkedHashMap<int, Uint8List> _thumbCache = LinkedHashMap<int, Uint8List>();
  final Set<String> _inFlight = <String>{};
  final List<_PdfRenderRequest> _queue = <_PdfRenderRequest>[];
  // 已确认失败的光栅请求（按 key，避免同一请求被反复重入队导致永久转圈）
  // 与失败页集合（按页码，供占位显示错误文本）；任一页成功后即清除该页失败记录。
  final Set<String> _failedRenderKeys = <String>{};
  final Set<int> _failedPages = <int>{};
  bool _renderFallbackTriggered = false;

  String _loadedPath = '';
  String _winPdfPath = '';
  bool _loadingInfo = false;
  bool _pumpActive = false;
  bool _textMode = false;
  bool _sidebarOpen = false;
  bool _fitWidth = true;
  bool _outlineLoaded = false;
  bool _findOpen = false;
  bool _findCase = false;
  int _findMatchIdx = 0;
  List<int> _findMatchPages = const [];
  _PdfSidebarTab _sidebarTab = _PdfSidebarTab.thumbs;

  String? _pdfError;
  List<({double widthPt, double heightPt})> _pages = const [];
  List<({String title, int level, int page})> _outline = const [];

  int _currentPage = 0;
  double _zoom = 1.0;
  double _lastViewportW = 520.0;
  double _lastViewportH = 680.0;
  double _lastDpr = 1.5;
  Timer? _viewportDebounce;
  Timer? _placeSaveTimer;

  @override
  void initState() {
    super.initState();
    _scrollCtrl.addListener(_onScroll);
    _syncDocument();
  }

  @override
  void didUpdateWidget(covariant ZiPdfPreviewView oldWidget) {
    super.didUpdateWidget(oldWidget);
    final nextPath = widget.preview.filePath ?? '';
    if (nextPath != _loadedPath) {
      _syncDocument();
    } else if (widget.preview.officePage != oldWidget.preview.officePage &&
        widget.preview.officePage >= 0 &&
        widget.preview.officePage < _pages.length &&
        widget.preview.officePage != _currentPage) {
      _jumpToPage(widget.preview.officePage);
    }
  }

  @override
  void dispose() {
    _viewportDebounce?.cancel();
    _placeSaveTimer?.cancel();
    _scrollCtrl.removeListener(_onScroll);
    _scrollCtrl.dispose();
    _hScrollCtrl.dispose();
    _pageCtrl.dispose();
    _pageFocus.dispose();
    _findCtrl.dispose();
    _findFocus.dispose();
    if (_winPdfPath.isNotEmpty) {
      unawaited(ZiWindowBridge.closePdfCache(_winPdfPath));
    }
    _pageCache.clear();
    _thumbCache.clear();
    super.dispose();
  }

  void _schedulePlaceSave() {
    if (_loadedPath.isEmpty) return;
    _placeSaveTimer?.cancel();
    _placeSaveTimer = Timer(const Duration(milliseconds: 400), () {
      if (mounted && _loadedPath.isNotEmpty) {
        ref.read(workbenchProvider.notifier).savePreviewPlace(
              _loadedPath,
              page: _currentPage,
              zoom: _zoom,
            );
      }
    });
  }

  Future<void> _openPdfFind() async {
    setState(() => _findOpen = true);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _findFocus.requestFocus();
    });
    if (_loadedPath.isNotEmpty) {
      await _ensureExtractedText(_loadedPath);
      if (mounted) _recomputePdfFind();
    }
  }

  void _recomputePdfFind() {
    final q = _findCtrl.text;
    final raw = widget.preview.textContent;
    if (q.isEmpty || raw.isEmpty) {
      setState(() {
        _findMatchPages = const [];
        _findMatchIdx = 0;
      });
      return;
    }
    final needle = _findCase ? q : q.toLowerCase();
    final hits = <int>[];
    var curPage = 0;
    final pageMarker = RegExp(r'^---\s*Page\s+(\d+)\s*---$');
    for (final line in raw.split('\n')) {
      final m = pageMarker.firstMatch(line.trim());
      if (m != null) {
        curPage = ((int.tryParse(m.group(1)!) ?? 1) - 1).clamp(0, math.max(0, _pages.length - 1));
        continue;
      }
      final hay = _findCase ? line : line.toLowerCase();
      if (hay.contains(needle) && (hits.isEmpty || hits.last != curPage)) {
        hits.add(curPage);
      }
    }
    setState(() {
      _findMatchPages = hits;
      _findMatchIdx = hits.isEmpty ? 0 : _findMatchIdx.clamp(0, hits.length - 1);
    });
    if (hits.isNotEmpty && !_textMode) {
      _jumpToPage(hits[_findMatchIdx]);
    }
  }

  void _stepPdfFind(int delta) {
    if (_findMatchPages.isEmpty) return;
    setState(() {
      _findMatchIdx = (_findMatchIdx + delta) % _findMatchPages.length;
    });
    if (!_textMode) _jumpToPage(_findMatchPages[_findMatchIdx]);
  }

  void _syncDocument() {
    final path = (widget.preview.filePath ?? '').trim();
    if (path == _loadedPath) return;
    if (_winPdfPath.isNotEmpty) {
      unawaited(ZiWindowBridge.closePdfCache(_winPdfPath));
    }
    _loadedPath = path;
    _winPdfPath = '';
    _pageCache.clear();
    _thumbCache.clear();
    _inFlight.clear();
    _queue.clear();
    _failedRenderKeys.clear();
    _failedPages.clear();
    _renderFallbackTriggered = false;
    _pages = const [];
    _outline = const [];
    _outlineLoaded = false;
    _pdfError = null;
    _textMode = false;
    _findMatchPages = const [];
    final savedPlace = ref.read(workbenchProvider.notifier).getPreviewPlace(path);
    _zoom = (savedPlace?.zoom ?? 1.0).clamp(0.50, 2.00);
    _currentPage = (savedPlace != null && savedPlace.page > 0 ? savedPlace.page : widget.preview.officePage).clamp(0, 999999);
    _pageCtrl.text = '${_currentPage + 1}';
    if (path.isNotEmpty) {
      unawaited(_loadPdfMetadata(path));
    }
  }

  /// 原生桥调用统一超时:桥挂住时走回退(单页探测→文本提取),不无限转圈。
  /// 新窗口启动期 isolate 被会话同步占满时原生结果要等数十秒才送达(实测),
  /// 窗口级超时必须长于桥级 60 秒,否则每次开 PDF 都误走文本回退。
  Future<T?> _withPdfTimeout<T>(Future<T?> f) => f.timeout(const Duration(seconds: 65), onTimeout: () => null);

  Future<void> _loadPdfMetadata(String path) async {
    setState(() {
      _loadingInfo = true;
      _pdfError = null;
    });
    try {
    final distro = ref.read(workbenchProvider).activeWslDistro;
    var targetWinPath = ZiBackendPath.toWindowsUnc(path, wslDistro: distro) ?? path;
    var info = await _withPdfTimeout(ZiWindowBridge.getPdfInfo(targetWinPath));
    if ((info == null || info.pages.isEmpty) && ZiBackendPath.isPosixAbs(path)) {
      final bytes = await ref.read(workbenchProvider.notifier).readRemoteOrLocalBytes(path, maxBytes: 64 * 1024 * 1024);
      if (bytes != null && bytes.isNotEmpty) {
        try {
          final tmp = File(
            '${Directory.systemTemp.path}${Platform.pathSeparator}ziagent_pdf_${path.hashCode.toUnsigned(32)}.pdf',
          );
          await tmp.writeAsBytes(bytes, flush: true);
          targetWinPath = tmp.path;
          info = await _withPdfTimeout(ZiWindowBridge.getPdfInfo(targetWinPath));
        } catch (_) {}
      }
    }
    if (!mounted || path != _loadedPath) return;
    _winPdfPath = targetWinPath;

    final resolvedInfo = info;
    if (resolvedInfo == null || resolvedInfo.pages.isEmpty) {
      // 回退至单页探测以兼容旧路径或加密/非 Windows 环境
      final fallback = await _withPdfTimeout(ZiWindowBridge.renderPdfPage(targetWinPath, page: 0, width: 1200));
      if (!mounted || path != _loadedPath) return;
      if (fallback != null && fallback.pageCount > 0) {
        final count = fallback.pageCount;
        final pages = List.generate(count, (_) => (widthPt: 595.0, heightPt: 842.0));
        _putPageCache('0@1200', fallback.png);
        setState(() {
          _pages = pages;
          _loadingInfo = false;
          _currentPage = _currentPage.clamp(0, count - 1);
          _pageCtrl.text = '${_currentPage + 1}';
        });
        unawaited(_loadOutline(path));
        _scheduleVisibleRender();
      } else {
        setState(() {
          _loadingInfo = false;
          _pdfError = Platform.isWindows
              ? '无法以原生渲染器打开此 PDF（可能受密码保护或格式异常），已切换结构化文本提取'
              : '当前平台暂不支持原生 PDF 光栅，已切换结构化文本视图';
          _textMode = true;
        });
        await _ensureExtractedText(path);
      }
      return;
    }

    setState(() {
      _pages = resolvedInfo.pages;
      _loadingInfo = false;
      _currentPage = _currentPage.clamp(0, resolvedInfo.pages.length - 1);
      _pageCtrl.text = '${_currentPage + 1}';
    });
    unawaited(_loadOutline(path));
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || path != _loadedPath) return;
      if (_currentPage > 0) _jumpToPage(_currentPage, animate: false);
      _scheduleVisibleRender();
    });
    } catch (_) {
      if (mounted && path == _loadedPath) {
        setState(() {
          _loadingInfo = false;
          _pdfError = '无法以原生渲染器打开此 PDF，已切换结构化文本提取';
          _textMode = true;
        });
        await _ensureExtractedText(path);
      }
    } finally {
      if (mounted && path == _loadedPath && _loadingInfo) {
        setState(() => _loadingInfo = false);
      }
    }
  }

  Future<void> _loadOutline(String path) async {
    if (_outlineLoaded) return;
    _outlineLoaded = true;
    try {
      final items = await ref.read(workbenchProvider.notifier).readPdfOutline(path);
      if (!mounted || path != _loadedPath) return;
      setState(() {
        _outline = items;
        if (items.isNotEmpty && !_sidebarOpen && _pages.length > 2) {
          // 保持默认简洁，但在有书签时可随时点开
        }
      });
    } catch (_) {}
  }

  Future<void> _ensureExtractedText(String path) async {
    if (path.isEmpty || widget.preview.textContent.isNotEmpty) return;
    try {
      final parsed = await ref.read(workbenchProvider.notifier).readDocumentPreview(path);
      if (!mounted || path != _loadedPath) return;
      ref.read(workbenchProvider.notifier).updatePreview(
            (x) => x.copyWith(textContent: parsed.text),
            sessionId: widget.sessionId,
            tabId: widget.preview.activeTabId,
          );
    } catch (_) {}
  }

  // ── 页面布局与几何计算 ───────────────────────────────────────────────────

  ({double width, double height}) _displaySizeFor(int index, double viewportW) {
    final pt = _pages[index];
    final availW = math.max(180.0, viewportW - _padH * 2);
    final baseW = _fitWidth ? availW : (pt.widthPt * (96.0 / 72.0)).clamp(180.0, 2200.0);
    final w = (baseW * _zoom).clamp(120.0, 3200.0);
    final aspect = pt.heightPt / math.max(1.0, pt.widthPt);
    return (width: w, height: w * aspect);
  }

  List<double> _computeOffsets(double viewportW) {
    final offs = <double>[];
    var y = _padV;
    for (var i = 0; i < _pages.length; i++) {
      offs.add(y);
      y += _displaySizeFor(i, viewportW).height + _pageGap;
    }
    return offs;
  }

  int _bucketWidth(double logicalW) {
    final px = (logicalW * _lastDpr).round();
    final bucket = ((px + 119) ~/ 120) * 120;
    return bucket.clamp(240, 3000);
  }

  void _onScroll() {
    if (_pages.isEmpty || !_scrollCtrl.hasClients) return;
    final off = _scrollCtrl.offset;
    final mid = off + _lastViewportH * 0.42;
    final offs = _computeOffsets(_lastViewportW);
    var active = 0;
    for (var i = 0; i < offs.length; i++) {
      final h = _displaySizeFor(i, _lastViewportW).height;
      if (mid >= offs[i] && mid <= offs[i] + h + _pageGap) {
        active = i;
        break;
      }
      if (offs[i] <= mid) active = i;
    }
    if (active != _currentPage) {
      setState(() {
        _currentPage = active;
        if (!_pageFocus.hasFocus) _pageCtrl.text = '${active + 1}';
      });
      _schedulePlaceSave();
    }
    _scheduleVisibleRender();
  }

  void _jumpToPage(int page, {bool animate = true}) {
    if (_pages.isEmpty) return;
    final target = page.clamp(0, _pages.length - 1);
    final offs = _computeOffsets(_lastViewportW);
    final y = (offs[target] - _padV * 0.6).clamp(
      0.0,
      _scrollCtrl.hasClients ? _scrollCtrl.position.maxScrollExtent : double.infinity,
    );
    setState(() {
      _currentPage = target;
      _pageCtrl.text = '${target + 1}';
    });
    _schedulePlaceSave();
    if (_scrollCtrl.hasClients) {
      if (animate) {
        unawaited(_scrollCtrl.animateTo(y, duration: const Duration(milliseconds: 180), curve: Curves.easeOutCubic));
      } else {
        _scrollCtrl.jumpTo(y);
      }
    }
    _scheduleVisibleRender();
  }

  void _setZoom(double next, {bool fitWidth = false}) {
    final clamped = next.clamp(0.50, 2.00);
    if ((clamped - _zoom).abs() < 0.005 && fitWidth == _fitWidth) return;
    final prevRatio = (_scrollCtrl.hasClients && _scrollCtrl.position.maxScrollExtent > 0)
        ? (_scrollCtrl.offset / _scrollCtrl.position.maxScrollExtent).clamp(0.0, 1.0)
        : 0.0;
    setState(() {
      _fitWidth = fitWidth;
      _zoom = clamped;
    });
    _schedulePlaceSave();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || !_scrollCtrl.hasClients) return;
      final maxExt = _scrollCtrl.position.maxScrollExtent;
      if (maxExt > 0) _scrollCtrl.jumpTo((maxExt * prevRatio).clamp(0.0, maxExt));
      _scheduleVisibleRender();
    });
  }

  void _scheduleVisibleRender() {
    _viewportDebounce?.cancel();
    _viewportDebounce = Timer(const Duration(milliseconds: 45), _enqueueVisiblePages);
  }

  void _enqueueVisiblePages() {
    if (!mounted || _loadedPath.isEmpty || _pages.isEmpty || _textMode) return;
    final off = _scrollCtrl.hasClients ? _scrollCtrl.offset : 0.0;
    final top = math.max(0.0, off - 220.0);
    final bottom = off + _lastViewportH + 260.0;
    final offs = _computeOffsets(_lastViewportW);

    final visible = <int>[];
    for (var i = 0; i < offs.length; i++) {
      final h = _displaySizeFor(i, _lastViewportW).height;
      if (offs[i] + h >= top && offs[i] <= bottom) {
        visible.add(i);
      }
    }
    if (visible.isEmpty) visible.add(_currentPage.clamp(0, _pages.length - 1));

    // 相邻缓冲页置于低优先级队列末尾
    final order = <int>[
      ...visible,
      if (visible.first > 0) visible.first - 1,
      if (visible.last + 1 < _pages.length) visible.last + 1,
    ];

    // 先取消尚未开始的离屏页请求，保证当前视口优先
    final activeSet = order.toSet();
    _queue.removeWhere((r) => !r.isThumb && !activeSet.contains(r.page));

    for (final pg in order.reversed) {
      final size = _displaySizeFor(pg, _lastViewportW);
      final reqW = _bucketWidth(size.width);
      final key = '$pg@$reqW';
      if (_pageCache.containsKey(key) || _inFlight.contains(key) || _failedRenderKeys.contains(key)) continue;
      _queue.removeWhere((r) => r.key == key);
      _queue.insert(0, _PdfRenderRequest(key, pg, reqW, false));
    }

    if (_sidebarOpen && _sidebarTab == _PdfSidebarTab.thumbs) {
      final thumbEnd = math.min(_pages.length, _currentPage + 12);
      final thumbStart = math.max(0, _currentPage - 4);
      for (var pg = thumbStart; pg < thumbEnd; pg++) {
        if (_thumbCache.containsKey(pg) || _failedRenderKeys.contains('thumb@$pg')) continue;
        final key = 'thumb@$pg';
        if (_inFlight.contains(key)) continue;
        if (!_queue.any((r) => r.key == key)) {
          _queue.add(_PdfRenderRequest(key, pg, 180, true));
        }
      }
    }

    _pumpQueue();
  }

  void _pumpQueue() {
    if (_pumpActive || _queue.isEmpty || _loadedPath.isEmpty || !mounted) return;
    _pumpActive = true;
    final req = _queue.removeAt(0);
    final path = _loadedPath;
    final winPath = _winPdfPath.isNotEmpty ? _winPdfPath : path;
    _inFlight.add(req.key);

    unawaited(() async {
      var failed = false;
      try {
        try {
          final res = await ZiWindowBridge.renderPdfPage(winPath, page: req.page, width: req.width);
          if (!mounted || path != _loadedPath) return;
          if (res != null && res.png.isNotEmpty) {
            setState(() {
              _failedRenderKeys.remove(req.key);
              if (!req.isThumb) _failedPages.remove(req.page);
              if (req.isThumb) {
                _putThumbCache(req.page, res.png);
              } else {
                _putPageCache(req.key, res.png);
              }
            });
          } else {
            failed = true;
          }
        } catch (_) {
          if (!mounted || path != _loadedPath) return;
          failed = true;
        }
        if (failed) {
          // 记录失败并阻止同 key 重入队（否则占位会永久转圈）；当已尝试的可见/缓冲
          // 主页面全部失败、无成功缓存且队列再无待处理主页面渲染时，判定整册光栅
          // 不可用：置错误标记并复用文本提取回退（只触发一次，避免来回切换）。
          final hasPendingPageRender = _queue.any((r) => !r.isThumb);
          final attemptedFailedCount =
              _failedPages.length + (!req.isThumb && !_failedPages.contains(req.page) ? 1 : 0);
          final shouldFallbackToText = !req.isThumb &&
              !_renderFallbackTriggered &&
              !_textMode &&
              _pageCache.isEmpty &&
              !hasPendingPageRender &&
              attemptedFailedCount > 0;
          setState(() {
            _failedRenderKeys.add(req.key);
            if (!req.isThumb) _failedPages.add(req.page);
            if (shouldFallbackToText) {
              _renderFallbackTriggered = true;
              _pdfError = '页面光栅渲染失败，已切换结构化文本提取';
              _textMode = true;
            }
          });
          if (shouldFallbackToText) {
            _queue.clear();
            await _ensureExtractedText(path);
          }
        }
      } finally {
        _inFlight.remove(req.key);
        _pumpActive = false;
        if (mounted && _queue.isNotEmpty) {
          _pumpQueue();
        }
      }
    }());
  }

  void _putPageCache(String key, Uint8List png) {
    _pageCache.remove(key);
    _pageCache[key] = png;
    while (_pageCache.length > _maxPageCache) {
      _pageCache.remove(_pageCache.keys.first);
    }
  }

  void _putThumbCache(int page, Uint8List png) {
    _thumbCache.remove(page);
    _thumbCache[page] = png;
    while (_thumbCache.length > _maxThumbCache) {
      _thumbCache.remove(_thumbCache.keys.first);
    }
  }

  Uint8List? _bestPageBytes(int page, int targetW) {
    final exactKey = '$page@$targetW';
    final exact = _pageCache.remove(exactKey);
    if (exact != null) {
      _pageCache[exactKey] = exact;
      return exact;
    }
    // 允许以已缓存的其它分辨率作为平滑占位，避免缩放时闪烁空白
    final prefix = '$page@';
    for (final k in _pageCache.keys.toList().reversed) {
      if (k.startsWith(prefix)) return _pageCache[k];
    }
    return null;
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final pr = widget.preview;
    final lang = ref.watch(themePrefsProvider.select((x) => x.language));
    final en = lang == 'en';
    final notifier = ref.read(workbenchProvider.notifier);
    final path = pr.filePath ?? '';
    _lastDpr = MediaQuery.devicePixelRatioOf(context).clamp(1.0, 2.5);

    return Focus(
      onKeyEvent: (_, ev) {
        if (ev is KeyDownEvent &&
            HardwareKeyboard.instance.isControlPressed &&
            ev.logicalKey == LogicalKeyboardKey.keyF &&
            path.isNotEmpty) {
          unawaited(_openPdfFind());
          return KeyEventResult.handled;
        }
        return KeyEventResult.ignored;
      },
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          _buildToolbar(p, pr, lang, en, notifier, path),
          if (_findOpen && path.isNotEmpty)
            ZiPreviewFindBar(
              palette: p,
              language: lang,
              controller: _findCtrl,
              focusNode: _findFocus,
              matchIndex: _findMatchIdx,
              matchCount: _findMatchPages.length,
              caseSensitive: _findCase,
              onToggleCase: () {
                setState(() => _findCase = !_findCase);
                _recomputePdfFind();
              },
              onChanged: (_) => _recomputePdfFind(),
              onPrev: () => _stepPdfFind(-1),
              onNext: () => _stepPdfFind(1),
              onClose: () => setState(() => _findOpen = false),
            ),
          Expanded(
            child: path.isEmpty && pr.textContent.isEmpty
                ? _emptyFallback(p, en)
                : (_textMode ? _buildTextBody(p, pr, notifier) : _buildPdfSplitBody(p, en)),
          ),
        ],
      ),
    );
  }

  Widget _buildToolbar(
    ZiDesignPalette p,
    PreviewState pr,
    String lang,
    bool en,
    WorkbenchNotifier notifier,
    String path,
  ) {
    final total = _pages.length;
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
      decoration: ziBottomLineDeco(p),
      child: Row(
        children: [
          if (!_textMode && total > 0) ...[
            ZiIconButton(
              icon: 'sidebar',
              palette: p,
              size: 26,
              iconSize: 13.8,
              radius: 7,
              active: _sidebarOpen,
              tooltip: en ? 'Thumbnails & Bookmarks' : '缩略图与目录',
              tooltipBelow: true,
              onTap: () {
                setState(() => _sidebarOpen = !_sidebarOpen);
                if (_sidebarOpen) _scheduleVisibleRender();
              },
            ),
            const SizedBox(width: 4),
          ],
          ZiBadge(
            label: 'PDF',
            color: p.brand,
            backgroundColor: p.brandSoft,
            fontSize: 10.5,
            fontWeight: FontWeight.w700,
            padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
          ),
          const SizedBox(width: 8),
          Expanded(
            child: Text(
              pr.title.isNotEmpty ? pr.title : (en ? 'PDF Document' : 'PDF 文档预览'),
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: TextStyle(fontSize: 12.2, fontWeight: FontWeight.w600, color: p.ink),
            ),
          ),
          if (!_textMode && total > 0) ...[
            ZiIconButton(
              icon: 'left',
              palette: p,
              size: 25,
              iconSize: 13.0,
              radius: 7,
              enabled: _currentPage > 0,
              tooltip: ZiStrings.tr(lang, 'preview.action.prevPage'),
              tooltipBelow: true,
              onTap: _currentPage > 0 ? () => _jumpToPage(_currentPage - 1) : null,
            ),
            SizedBox(
              width: 38,
              child: ZiTextFieldBox(
                controller: _pageCtrl,
                focusNode: _pageFocus,
                palette: p,
                radius: 6,
                padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 2),
                backgroundColor: p.surface.withValues(alpha: 0.72),
                style: ZiTypography.mono(fontSize: 11.0, color: p.ink),
                onSubmitted: (raw) {
                  final n = int.tryParse(raw.trim());
                  if (n != null && n >= 1 && n <= total) {
                    _jumpToPage(n - 1);
                  } else {
                    _pageCtrl.text = '${_currentPage + 1}';
                  }
                },
              ),
            ),
            Padding(
              padding: const EdgeInsets.only(left: 4, right: 2),
              child: Text('/ $total', style: ZiTypography.mono(fontSize: 11.0, color: p.muted)),
            ),
            ZiIconButton(
              icon: 'right',
              palette: p,
              size: 25,
              iconSize: 13.0,
              radius: 7,
              enabled: _currentPage + 1 < total,
              tooltip: ZiStrings.tr(lang, 'preview.action.nextPage'),
              tooltipBelow: true,
              onTap: _currentPage + 1 < total ? () => _jumpToPage(_currentPage + 1) : null,
            ),
            Container(width: 1, height: 14, margin: const EdgeInsets.symmetric(horizontal: 4), color: p.line),
            ZiIconButton(
              icon: 'zoom-out',
              palette: p,
              size: 25,
              iconSize: 13.2,
              radius: 7,
              enabled: _zoom > 0.51,
              tooltip: en ? 'Zoom out' : '缩小',
              tooltipBelow: true,
              onTap: _zoom > 0.51 ? () => _setZoom(_zoom - 0.15, fitWidth: _fitWidth) : null,
            ),
            ZiHoverTap(
              onTap: () => _setZoom(1.0, fitWidth: !_fitWidth),
              builder: (context, hovered, _) => Container(
                padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 3),
                decoration: BoxDecoration(
                  color: hovered ? p.hover : p.brandSoft.withValues(alpha: 0.6),
                  borderRadius: BorderRadius.circular(6),
                ),
                child: Text(
                  '${(_zoom * 100).round()}%${_fitWidth ? (en ? ' Fit' : ' 适宽') : ''}',
                  style: ZiTypography.mono(fontSize: 10.6, fontWeight: FontWeight.w600, color: p.ink),
                ),
              ),
            ),
            ZiIconButton(
              icon: 'zoom-in',
              palette: p,
              size: 25,
              iconSize: 13.2,
              radius: 7,
              enabled: _zoom < 1.99,
              tooltip: en ? 'Zoom in' : '放大',
              tooltipBelow: true,
              onTap: _zoom < 1.99 ? () => _setZoom(_zoom + 0.15, fitWidth: _fitWidth) : null,
            ),
            Container(width: 1, height: 14, margin: const EdgeInsets.symmetric(horizontal: 4), color: p.line),
          ],
          ZiIconButton(
            icon: 'search',
            palette: p,
            size: 26,
            iconSize: 13.8,
            radius: 7,
            active: _findOpen,
            enabled: path.isNotEmpty,
            tooltip: en ? 'Find in PDF (Ctrl+F)' : '在 PDF 中查找 (Ctrl+F)',
            tooltipBelow: true,
            onTap: path.isNotEmpty ? () => (_findOpen ? setState(() => _findOpen = false) : unawaited(_openPdfFind())) : null,
          ),
          const SizedBox(width: 2),
          ZiIconButton(
            icon: _textMode ? 'image' : 'doc',
            palette: p,
            size: 26,
            iconSize: 13.8,
            radius: 7,
            active: _textMode,
            tooltip: ZiStrings.tr(lang, _textMode ? 'preview.action.pdfPage' : 'preview.action.pdfText'),
            tooltipBelow: true,
            onTap: () async {
              setState(() => _textMode = !_textMode);
              if (_textMode) {
                await _ensureExtractedText(path);
              } else {
                _scheduleVisibleRender();
              }
            },
          ),
          const SizedBox(width: 2),
          ZiIconButton(
            icon: 'folder-locate',
            palette: p,
            size: 26,
            iconSize: 13.8,
            radius: 7,
            enabled: path.isNotEmpty,
            tooltip: ZiStrings.tr(lang, 'preview.action.revealFolder'),
            tooltipBelow: true,
            onTap: path.isNotEmpty ? () => unawaited(ziRevealPreviewInFolder(ref, path)) : null,
          ),
          const SizedBox(width: 2),
          ZiIconButton(
            icon: 'copy',
            palette: p,
            size: 26,
            iconSize: 13.8,
            radius: 7,
            enabled: path.isNotEmpty,
            tooltip: en ? 'Copy text / path' : '复制全文或路径',
            tooltipBelow: true,
            onTap: path.isNotEmpty
                ? () async {
                    await _ensureExtractedText(path);
                    final txt = widget.preview.textContent;
                    Clipboard.setData(ClipboardData(text: txt.isNotEmpty ? txt : path));
                    notifier.showToast(
                      txt.isNotEmpty
                          ? (en ? 'Copied PDF text' : '已复制 PDF 提取文本')
                          : (en ? 'Copied file path' : '已复制 PDF 路径'),
                    );
                  }
                : null,
          ),
          const SizedBox(width: 2),
          ZiIconButton(
            icon: 'up-right',
            palette: p,
            size: 26,
            iconSize: 13.8,
            radius: 7,
            enabled: path.isNotEmpty,
            tooltip: ZiStrings.tr(lang, 'preview.action.openExternal'),
            tooltipBelow: true,
            tooltipAlignEnd: true,
            onTap: path.isNotEmpty ? () => launchUrl(Uri.file(path)) : null,
          ),
        ],
      ),
    );
  }

  Widget _emptyFallback(ZiDesignPalette p, bool en) => ziEmptyPanel(
        palette: p,
        leading: ZiIcon('doc', size: 30, color: p.muted),
        title: en ? 'Choose a local PDF to view with continuous scroll & bookmarks' : '选择本地 PDF 文档，支持连续滚动、缩放与书签目录',
        buttonLabel: en ? 'Open PDF' : '选择本地 PDF',
        onAction: widget.onPickDocument,
      );

  Widget _buildTextBody(ZiDesignPalette p, PreviewState pr, WorkbenchNotifier notifier) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (_pdfError != null)
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 7),
            decoration: BoxDecoration(
              color: p.warn.withValues(alpha: p.isDark ? 0.14 : 0.10),
              border: Border(bottom: BorderSide(color: p.warn.withValues(alpha: 0.35))),
            ),
            child: Row(
              children: [
                ZiIcon('alert', size: 13, color: p.warn),
                const SizedBox(width: 6),
                Expanded(child: Text(_pdfError!, style: TextStyle(fontSize: 11.4, color: p.ink))),
              ],
            ),
          ),
        Expanded(
          child: SingleChildScrollView(
            padding: const EdgeInsets.all(16),
            child: ZiSelectableArea(
              child: ZiRichMarkdown(
                data: pr.textContent.isEmpty ? '*(正在提取 PDF 文本内容…)*' : pr.textContent,
                palette: p,
                onCopyToast: notifier.showToast,
              ),
            ),
          ),
        ),
      ],
    );
  }

  Widget _buildPdfSplitBody(ZiDesignPalette p, bool en) {
    if (_loadingInfo && _pages.isEmpty) {
      return Center(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            ZiSpinIcon(size: 20, color: p.muted),
            const SizedBox(height: 10),
            Text(en ? 'Loading PDF document…' : '正在解析 PDF 文档几何与页面…', style: TextStyle(fontSize: 12.2, color: p.muted)),
          ],
        ),
      );
    }
    if (_pages.isEmpty) {
      return Center(child: Text(_pdfError ?? (en ? 'No pages' : '未检测到 PDF 页面'), style: TextStyle(color: p.muted)));
    }

    return Row(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (_sidebarOpen) _buildSidebar(p, en),
        Expanded(
          child: LayoutBuilder(
            builder: (context, constraints) {
              final nextW = constraints.maxWidth;
              final nextH = constraints.maxHeight;
              if ((nextW - _lastViewportW).abs() > 2 || (nextH - _lastViewportH).abs() > 2) {
                _lastViewportW = nextW;
                _lastViewportH = nextH;
                _scheduleVisibleRender();
              }

              final maxPageW = List<double>.generate(
                _pages.length,
                (i) => _displaySizeFor(i, nextW).width,
              ).fold<double>(0.0, math.max);
              final needsHoriz = maxPageW + _padH * 2 > nextW + 1.0;

              Widget list = ListView.builder(
                controller: _scrollCtrl,
                padding: const EdgeInsets.symmetric(vertical: _padV, horizontal: _padH),
                itemCount: _pages.length,
                itemBuilder: (context, index) {
                  final sz = _displaySizeFor(index, nextW);
                  final reqW = _bucketWidth(sz.width);
                  final png = _bestPageBytes(index, reqW);
                  return Padding(
                    padding: EdgeInsets.only(bottom: index + 1 < _pages.length ? _pageGap : 0),
                    child: Center(
                      child: Container(
                        width: sz.width,
                        height: sz.height,
                        decoration: BoxDecoration(
                          color: p.isDark ? const Color(0xFF1F2128) : const Color(0xFFFFFFFF),
                          borderRadius: BorderRadius.circular(6),
                          border: Border.all(color: p.line, width: 0.7),
                          boxShadow: [
                            BoxShadow(
                              color: p.isDark ? const Color(0x40000000) : const Color(0x14000000),
                              blurRadius: 10,
                              offset: const Offset(0, 3),
                            ),
                          ],
                        ),
                        clipBehavior: Clip.antiAlias,
                        child: Stack(
                          fit: StackFit.expand,
                          children: [
                            if (png != null)
                              Image.memory(
                                png,
                                fit: BoxFit.fill,
                                gaplessPlayback: true,
                                filterQuality: FilterQuality.medium,
                              )
                            else if (_failedPages.contains(index))
                              Center(
                                child: Padding(
                                  padding: const EdgeInsets.symmetric(horizontal: 16),
                                  child: Column(
                                    mainAxisSize: MainAxisSize.min,
                                    children: [
                                      ZiIcon('alert', size: 16, color: p.warn),
                                      const SizedBox(height: 6),
                                      Text(
                                        en ? 'Page render failed' : '本页渲染失败',
                                        textAlign: TextAlign.center,
                                        style: TextStyle(fontSize: 12, color: p.muted),
                                      ),
                                      const SizedBox(height: 4),
                                      Text('${index + 1}', style: ZiTypography.mono(fontSize: 11, color: p.muted)),
                                    ],
                                  ),
                                ),
                              )
                            else
                              Center(
                                child: Column(
                                  mainAxisSize: MainAxisSize.min,
                                  children: [
                                    ZiSpinIcon(size: 16, color: p.muted),
                                    const SizedBox(height: 6),
                                    Text('${index + 1}', style: ZiTypography.mono(fontSize: 11, color: p.muted)),
                                  ],
                                ),
                              ),
                            Positioned(
                              right: 8,
                              bottom: 6,
                              child: Container(
                                padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
                                decoration: BoxDecoration(
                                  color: const Color(0x99111318),
                                  borderRadius: BorderRadius.circular(4),
                                ),
                                child: Text(
                                  '${index + 1}',
                                  style: ZiTypography.mono(fontSize: 10.0, color: const Color(0xFFE5E7EB)),
                                ),
                              ),
                            ),
                          ],
                        ),
                      ),
                    ),
                  );
                },
              );

              if (needsHoriz) {
                list = RawScrollbar(
                  controller: _hScrollCtrl,
                  thumbVisibility: true,
                  thumbColor: p.muted.withValues(alpha: 0.35),
                  radius: const Radius.circular(4),
                  thickness: 6,
                  child: SingleChildScrollView(
                    controller: _hScrollCtrl,
                    scrollDirection: Axis.horizontal,
                    child: SizedBox(width: maxPageW + _padH * 2, height: nextH, child: list),
                  ),
                );
              }

              return Listener(
                onPointerSignal: (ev) {
                  if (ev is PointerScrollEvent && HardwareKeyboard.instance.isControlPressed) {
                    final delta = ev.scrollDelta.dy;
                    if (delta != 0) {
                      final factor = delta < 0 ? 1.12 : (1.0 / 1.12);
                      _setZoom(_zoom * factor, fitWidth: _fitWidth);
                    }
                  }
                },
                child: ColoredBox(
                  color: p.isDark ? p.shell.withValues(alpha: 0.45) : p.shell.withValues(alpha: 0.8),
                  child: list,
                ),
              );
            },
          ),
        ),
      ],
    );
  }

  Widget _buildSidebar(ZiDesignPalette p, bool en) {
    return Container(
      width: 196,
      decoration: BoxDecoration(
        color: p.surface.withValues(alpha: p.isDark ? 0.45 : 0.72),
        border: Border(right: BorderSide(color: p.line)),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(
            padding: const EdgeInsets.fromLTRB(8, 8, 8, 6),
            child: Row(
              children: [
                Expanded(
                  child: ZiButton(
                    label: en ? 'Pages' : '缩略图',
                    variant: ZiButtonVariant.chip,
                    selected: _sidebarTab == _PdfSidebarTab.thumbs,
                    center: true,
                    fontSize: 11,
                    padding: const EdgeInsets.symmetric(vertical: 4),
                    palette: p,
                    onTap: () {
                      setState(() => _sidebarTab = _PdfSidebarTab.thumbs);
                      _scheduleVisibleRender();
                    },
                  ),
                ),
                const SizedBox(width: 5),
                Expanded(
                  child: ZiButton(
                    label: en ? 'Outline' : '目录',
                    variant: ZiButtonVariant.chip,
                    selected: _sidebarTab == _PdfSidebarTab.outline,
                    center: true,
                    fontSize: 11,
                    padding: const EdgeInsets.symmetric(vertical: 4),
                    palette: p,
                    onTap: () => setState(() => _sidebarTab = _PdfSidebarTab.outline),
                  ),
                ),
              ],
            ),
          ),
          ziDivider(p),
          Expanded(
            child: _sidebarTab == _PdfSidebarTab.thumbs ? _buildThumbsList(p) : _buildOutlineList(p, en),
          ),
        ],
      ),
    );
  }

  Widget _buildThumbsList(ZiDesignPalette p) {
    return ListView.builder(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
      itemCount: _pages.length,
      itemBuilder: (context, idx) {
        final active = idx == _currentPage;
        final png = _thumbCache[idx];
        final pt = _pages[idx];
        final aspect = pt.heightPt / math.max(1.0, pt.widthPt);
        final thumbW = 148.0;
        final thumbH = (thumbW * aspect).clamp(60.0, 240.0);
        if (png == null && !_failedRenderKeys.contains('thumb@$idx') && !_inFlight.contains('thumb@$idx')) {
          WidgetsBinding.instance.addPostFrameCallback((_) {
            if (mounted && !_thumbCache.containsKey(idx) && !_failedRenderKeys.contains('thumb@$idx') && !_queue.any((r) => r.key == 'thumb@$idx')) {
              _queue.add(_PdfRenderRequest('thumb@$idx', idx, 180, true));
              _pumpQueue();
            }
          });
        }
        return Padding(
          padding: const EdgeInsets.only(bottom: 10),
          child: ZiHoverTap(
            onTap: () => _jumpToPage(idx),
            builder: (context, hovered, _) => Column(
              children: [
                Container(
                  width: thumbW,
                  height: thumbH,
                  decoration: BoxDecoration(
                    color: p.paper,
                    borderRadius: BorderRadius.circular(5),
                    border: Border.all(
                      color: active ? p.brand : (hovered ? p.muted : p.line),
                      width: active ? 2.0 : 0.8,
                    ),
                  ),
                  clipBehavior: Clip.antiAlias,
                  child: png != null
                      ? Image.memory(png, fit: BoxFit.contain, gaplessPlayback: true)
                      : Center(child: Text('${idx + 1}', style: ZiTypography.mono(fontSize: 10.5, color: p.muted))),
                ),
                const SizedBox(height: 3),
                Text(
                  '${idx + 1}',
                  style: ZiTypography.mono(
                    fontSize: 10.5,
                    fontWeight: active ? FontWeight.w700 : FontWeight.w400,
                    color: active ? p.brand : p.muted,
                  ),
                ),
              ],
            ),
          ),
        );
      },
    );
  }

  Widget _buildOutlineList(ZiDesignPalette p, bool en) {
    if (_outline.isEmpty) {
      return Center(
        child: Padding(
          padding: const EdgeInsets.all(14),
          child: Text(
            en ? 'No embedded bookmarks' : '此 PDF 未嵌入书签目录',
            textAlign: TextAlign.center,
            style: TextStyle(fontSize: 11.6, color: p.muted),
          ),
        ),
      );
    }
    return ListView.builder(
      padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 6),
      itemCount: _outline.length,
      itemBuilder: (context, idx) {
        final item = _outline[idx];
        final active = item.page == _currentPage;
        final indent = (item.level.clamp(0, 5) * 10.0) + 6.0;
        return Padding(
          padding: const EdgeInsets.only(bottom: 2),
          child: ZiHoverTap(
            onTap: () => _jumpToPage(item.page),
            builder: (context, hovered, _) => Container(
              padding: EdgeInsets.fromLTRB(indent, 5, 6, 5),
              decoration: BoxDecoration(
                color: active ? p.brandSoft : (hovered ? p.hover : null),
                borderRadius: BorderRadius.circular(6),
              ),
              child: Row(
                children: [
                  Expanded(
                    child: Text(
                      item.title,
                      maxLines: 2,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(
                        fontSize: 11.4,
                        fontWeight: active ? FontWeight.w600 : FontWeight.w400,
                        color: active ? p.brand : p.ink,
                      ),
                    ),
                  ),
                  const SizedBox(width: 4),
                  Text(
                    '${item.page + 1}',
                    style: ZiTypography.mono(fontSize: 10.0, color: p.muted),
                  ),
                ],
              ),
            ),
          ),
        );
      },
    );
  }
}
