import 'dart:async';
import 'dart:convert';
import 'dart:io' show File;
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:file_selector/file_selector.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_svg/flutter_svg.dart';
import 'package:url_launcher/url_launcher.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart' show ZiImageMediaCodec;

import '../l10n/strings.g.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'drag_out_attachment.dart';
import 'preview_table_view.dart';
import 'preview_views.dart';
import 'selectable_area.dart';
import 'zi_controls.dart';

enum _ImageBgMode { checker, paper, dark }

/// 高精度图片与矢量 SVG 预览组件：
/// - 支持 SVG 矢量无损缩放与「预览 / 分栏 / 源码」实时编辑（XML 报错时保留最后一次合法渲染）
/// - 8px 透明棋盘格 / 纸白 / 深黑背景三态切换
/// - 适应画布 / 100% 原寸 / +/- 缩放 (10%–1600%) + Ctrl+滚轮缩放
/// - 放大 ≥ 800% 时启用像素网格与无插值最近邻渲染 (`FilterQuality.none`)
class ZiImagePreviewView extends ConsumerStatefulWidget {
  const ZiImagePreviewView({
    super.key,
    required this.preview,
    required this.palette,
    this.sessionId,
  });

  final PreviewState preview;
  final ZiDesignPalette palette;
  final String? sessionId;

  @override
  ConsumerState<ZiImagePreviewView> createState() => _ZiImagePreviewViewState();
}

class _ZiImagePreviewViewState extends ConsumerState<ZiImagePreviewView> {
  final TransformationController _transformCtrl = TransformationController();
  final TextEditingController _svgCtrl = TextEditingController();
  final FocusNode _svgFocus = FocusNode();

  _ImageBgMode _bgMode = _ImageBgMode.checker;
  double _scale = 1.0;
  bool _fitToView = true;
  bool _svgDirty = false;
  bool _svgHasError = false;
  String _lastValidSvg = '';
  String _loadedKey = '';
  int? _imgWidth, _imgHeight, _fileBytes;
  Uint8List? _rasterBytes;
  // 非 SVG 预览持有的压缩源字节（与既有行为一致，常驻上限受 12 MB 读取上限约束）；
  // 持久位图大小由 Image.memory 的 cacheWidth/Height 按显示尺寸约束（见 _cacheDimension）。
  Size? _canvasLogicalSize;
  bool _biggerDecodeScheduled = false;
  bool _loading = false;
  bool _failed = false;
  // readRemoteOrLocalBytes 默认上限为 12 MB：超过时本地读返回 null、远程读
  // 返回截断字节，解码失败必须明确提示「过大」而非误报「格式不支持」。
  static const int _previewFileCapBytes = 12 * 1024 * 1024;
  // 显示尺寸降采样：解码目标 = 画布逻辑尺寸 × DPR × headroom，最长边封顶 4096 物理像素；
  // headroom=2 保证适应视图下 200% 缩放内仍锐利，超过部分按封顶解码呈现（不再整图全分辨率常驻）。
  static const int _maxDecodeDimension = 4096;
  static const double _decodeHeadroom = 2.0;
  bool _tooLarge = false;
  int? _tooLargeBytes;
  // 同一 _loadedKey 的失败只允许自动强制重试一次（手动重试不限），
  // 防止父级频繁 rebuild 时反复重试；加载代次用于丢弃过期异步结果。
  bool _autoRetryUsed = false;
  int _loadGeneration = 0;

  @override
  void initState() {
    super.initState();
    _transformCtrl.addListener(_onMatrixChanged);
    _svgCtrl.addListener(_onSvgEdited);
    _syncSource();
  }

  @override
  void didUpdateWidget(covariant ZiImagePreviewView oldWidget) {
    super.didUpdateWidget(oldWidget);
    final nextKey = _computeKey(widget.preview);
    if (nextKey != _loadedKey) {
      _syncSource();
    } else if (_failed && !_loading) {
      // 同一图片瞬时读取失败后 key 不变，普通更新也必须能强制重试，
      // 否则文件事后就绪仍永久停留在失败态（sticky failure）。
      _retryAfterFailure(manual: false);
    }
  }

  @override
  void activate() {
    super.activate();
    // widget 重新进入树/重新可见时同样给失败一次强制重试机会。
    if (_failed && !_loading) _retryAfterFailure(manual: false);
  }

  void _retryAfterFailure({required bool manual}) {
    if (_loading || !_failed) return;
    if (!manual && (_tooLarge || _autoRetryUsed)) return;
    if (!manual) _autoRetryUsed = true;
    _loadGeneration++;
    setState(() {
      _failed = false;
      _tooLarge = false;
      _tooLargeBytes = null;
      _loading = true;
    });
    unawaited(_loadMedia());
  }

  Future<int?> _localFileSize(String path) async {
    try {
      final f = File(path);
      return await f.exists() ? await f.length() : null;
    } catch (_) {
      return null;
    }
  }

  @override
  void dispose() {
    _transformCtrl.removeListener(_onMatrixChanged);
    _transformCtrl.dispose();
    _svgCtrl.removeListener(_onSvgEdited);
    _svgCtrl.dispose();
    _svgFocus.dispose();
    super.dispose();
  }

  String _computeKey(PreviewState pr) =>
      '${pr.imagePath ?? ''}|${pr.imageBytes?.length ?? 0}|${pr.textContent.length}';

  bool get _isSvg {
    final p = (widget.preview.imagePath ?? '').trim().toLowerCase();
    if (p.endsWith('.svg')) return true;
    final txt = widget.preview.textContent.trimLeft();
    if (txt.startsWith('<svg') || (txt.startsWith('<?xml') && txt.contains('<svg'))) return true;
    final bytes = widget.preview.imageBytes;
    if (bytes != null && bytes.length >= 4) {
      final head = utf8.decode(bytes.sublist(0, math.min(128, bytes.length)), allowMalformed: true).trimLeft().toLowerCase();
      if (head.startsWith('<svg') || (head.startsWith('<?xml') && head.contains('<svg'))) return true;
    }
    return false;
  }

  void _onMatrixChanged() {
    final s = _transformCtrl.value.getMaxScaleOnAxis().clamp(0.10, 16.0);
    if ((s - _scale).abs() > 0.01 && mounted) {
      setState(() => _scale = s);
    }
  }

  void _onSvgEdited() {
    if (!_isSvg) return;
    final txt = _svgCtrl.text;
    final dirty = txt != _loadedSvgOriginal;
    final valid = _looksLikeValidSvg(txt);
    setState(() {
      _svgDirty = dirty;
      _svgHasError = !valid;
      if (valid) _lastValidSvg = txt;
    });
  }

  String _loadedSvgOriginal = '';

  static bool _looksLikeValidSvg(String xml) {
    final t = xml.trim();
    if (t.isEmpty) return false;
    final low = t.toLowerCase();
    return low.contains('<svg') && low.contains('</svg>') && !t.endsWith('<');
  }

  void _syncSource() {
    _loadedKey = _computeKey(widget.preview);
    _rasterBytes = null;
    _imgWidth = null;
    _imgHeight = null;
    _fileBytes = null;
    _failed = false;
    _tooLarge = false;
    _tooLargeBytes = null;
    _autoRetryUsed = false;
    // 直接置位不走 setState：initState 阶段元素未挂载、didUpdateWidget 阶段随即会 build，
    // 同步 setState 在布局期 inflation 时会扰乱调度（见 _loadMedia 处注释）。
    _loading = true;
    _loadGeneration++;
    _fitToView = true;
    _scale = 1.0;
    _transformCtrl.value = Matrix4.identity();
    unawaited(_loadMedia());
  }

  double get _devicePixelRatio {
    try {
      final dpr = View.of(context).devicePixelRatio;
      if (dpr.isFinite && dpr > 0) return dpr;
    } catch (_) {}
    return 1.0;
  }

  /// 探针解码的目标物理尺寸盒：优先当前画布逻辑尺寸，首帧布局前以窗口逻辑尺寸兜底。
  ({int width, int height}) _decodeTargetBox() {
    var box = _canvasLogicalSize;
    if (box == null || !box.width.isFinite || !box.height.isFinite || box.width <= 0 || box.height <= 0) {
      Size? windowBox;
      try {
        final view = View.of(context);
        final physical = view.physicalSize;
        if (physical.width > 0 && physical.height > 0) {
          windowBox = Size(physical.width / view.devicePixelRatio, physical.height / view.devicePixelRatio);
        }
      } catch (_) {}
      box = windowBox ?? const Size(1600, 1000);
    }
    final dpr = _devicePixelRatio;
    int targetDim(double logical) {
      final raw = (logical * dpr * _decodeHeadroom).ceil();
      return raw.clamp(1, _maxDecodeDimension).toInt();
    }

    return (width: targetDim(box.width), height: targetDim(box.height));
  }

  /// 以目标宽度解码探针帧并返回实际解码尺寸：只给 targetWidth 时引擎按原图宽高比等比缩放；
  /// 若缩放后高度仍超过目标高度盒，再按比例收窄目标宽度重解一次，避免双轴拉伸变形。
  /// 原图不大于目标时返回原尺寸（不放大）。探针帧随即释放，仅保留尺寸供 cacheWidth 使用。
  Future<({int width, int height})> _probeDecodedSize(Uint8List bytes, {required int targetWidth, required int targetHeight}) async {
    final codec = await ui.instantiateImageCodec(bytes, targetWidth: targetWidth);
    try {
      final frame = await codec.getNextFrame();
      var w = frame.image.width;
      var h = frame.image.height;
      frame.image.dispose();
      if (h > targetHeight && w > 0) {
        final narrower = math.max(1, (w * targetHeight) ~/ h);
        final codec2 = await ui.instantiateImageCodec(bytes, targetWidth: narrower);
        try {
          final frame2 = await codec2.getNextFrame();
          w = frame2.image.width;
          h = frame2.image.height;
          frame2.image.dispose();
        } finally {
          codec2.dispose();
        }
      }
      return (width: w, height: h);
    } finally {
      codec.dispose();
    }
  }

  /// Image.memory 的 cacheWidth/Height：按当前画布实时计算并量化到 256 网格（减少 resize 拖动时的反复解码），
  /// 封顶 4096 且不超过已探针的解码尺寸（防止放大超过源图浪费内存）。画布未知时退回探针尺寸。
  int? _cacheDimension(double logicalExtent, int? decodedExtent) {
    if (decodedExtent == null || decodedExtent <= 0) return null;
    if (!logicalExtent.isFinite || logicalExtent <= 0) return decodedExtent;
    final raw = logicalExtent * _devicePixelRatio * _decodeHeadroom;
    final capped = math.min(raw, _maxDecodeDimension.toDouble());
    final quantized = ((capped / 256).ceil() * 256).toInt();
    return math.min(quantized, decodedExtent);
  }

  /// 画布显著放大（如从小分屏切到全屏）后，已探针的解码尺寸可能远小于新的显示目标：
  /// 目标最长边超过已解码最长边 1.5 倍且未达封顶时，推迟到帧末按新画布尺寸重探针重解码一次
  /// （旧位图在重解完成前继续显示，不闪烁；加载中/失败/SVG 不触发，动画作为普通源字节重探针、
  /// 显示仍由 cacheWidth 适配）。连续 resize 拖动期间以 _loading 与 _biggerDecodeScheduled 去重。
  void _maybeReloadForLargerCanvas(double logicalWidth, double logicalHeight) {
    if (_biggerDecodeScheduled || _loading || _failed || _rasterBytes == null || _imgWidth == null || _imgHeight == null) return;
    final probedLongest = math.max(_imgWidth!, _imgHeight!);
    if (probedLongest >= _maxDecodeDimension) return;
    final desired = (math.max(logicalWidth, logicalHeight) * _devicePixelRatio * _decodeHeadroom).ceil().clamp(1, _maxDecodeDimension).toInt();
    if (desired <= (probedLongest * 3) ~/ 2) return;
    _biggerDecodeScheduled = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _biggerDecodeScheduled = false;
      if (!mounted || _loading || _failed || _rasterBytes == null || _isSvg) return;
      _loadGeneration++;
      _loading = true;
      unawaited(_loadMedia());
    });
  }

  Future<void> _loadMedia() async {
    final gen = _loadGeneration;
    final pr = widget.preview;
    final path = (pr.imagePath ?? '').trim();
    if (_isSvg) {
      var xml = pr.textContent;
      if (xml.isEmpty && pr.imageBytes != null && pr.imageBytes!.isNotEmpty) {
        xml = utf8.decode(pr.imageBytes!, allowMalformed: true);
      } else if (xml.isEmpty && path.isNotEmpty) {
        final raw = await ref.read(workbenchProvider.notifier).readRemoteOrLocalBytes(path);
        if (raw != null && raw.isNotEmpty) {
          _fileBytes = raw.length;
          xml = utf8.decode(raw, allowMalformed: true);
        }
      }
      if (!mounted || gen != _loadGeneration) return;
      _loadedSvgOriginal = xml;
      _svgCtrl.text = xml;
      setState(() {
        _svgDirty = false;
        _svgHasError = !_looksLikeValidSvg(xml);
        if (!_svgHasError) _lastValidSvg = xml;
      });
      return;
    }

    // 本地 _loading 初值已由 _syncSource/_retryAfterFailure 置位，此处同步 setState 纯属多余，
    // 且在 LayoutBuilder 布局期 inflation 的 initState 中同步 setState 会在调试模式触发
    // scheduleBuildFor 时机断言。
    Uint8List? raw;
    var fromFile = false;
    try {
      raw = pr.imageBytes;
      if ((raw == null || raw.isEmpty) && path.isNotEmpty) {
        // 先 probe 本地文件真实大小：超过预览读取上限直接明确提示过大，
        // 避免拿被截断的字节去解码后误报「格式不支持」。
        final localSize = await _localFileSize(path);
        if (!mounted || gen != _loadGeneration) return;
        if (localSize != null && localSize > _previewFileCapBytes) {
          if (mounted) {
            setState(() {
              _loading = false;
              _failed = true;
              _tooLarge = true;
              _tooLargeBytes = localSize;
              _fileBytes = localSize;
            });
          }
          return;
        }
        fromFile = true;
        raw = await ref.read(workbenchProvider.notifier).readRemoteOrLocalBytes(path);
      }
      if (!mounted || gen != _loadGeneration) return;
      if (raw == null || raw.isEmpty) {
        if (mounted) setState(() { _loading = false; _failed = true; });
        return;
      }
      _fileBytes = raw.length;
      final norm = await ZiImageMediaCodec.normalize(
        raw,
        fileName: pr.title.isNotEmpty ? pr.title : (path.isNotEmpty ? ziPathLeaf(path) : 'image.png'),
        maxBytes: ZiImageMediaCodec.maxFallbackBytes,
      );
      final display = (norm != null && norm.bytes.isNotEmpty) ? norm.bytes : raw;
      final target = _decodeTargetBox();
      final probed = await _probeDecodedSize(display, targetWidth: target.width, targetHeight: target.height);
      final w = probed.width;
      final h = probed.height;
      if (!mounted || gen != _loadGeneration) return;
      setState(() {
        _rasterBytes = display;
        _tooLarge = false;
        _tooLargeBytes = null;
        _imgWidth = w;
        _imgHeight = h;
        _loading = false;
      });
    } catch (_) {
      if (!mounted || gen != _loadGeneration) return;
      // 远程/UNC 路径 probe 不到本地大小时，读取会被截断到恰好 12 MB，
      // 解码失败且字节数达到上限即判定为过大，而非格式不支持。
      final observed = raw?.length;
      final tooLarge = observed != null && observed >= _previewFileCapBytes && (fromFile || observed > _previewFileCapBytes);
      setState(() {
        _loading = false;
        _failed = true;
        if (tooLarge) {
          _tooLarge = true;
          _tooLargeBytes = observed;
        }
      });
    }
  }

  void _applyScale(double next) {
    final target = next.clamp(0.10, 16.0);
    setState(() {
      _fitToView = false;
      _scale = target;
      _transformCtrl.value = Matrix4.diagonal3Values(target, target, 1.0);
    });
  }

  void _resetFit() {
    setState(() {
      _fitToView = true;
      _scale = 1.0;
      _transformCtrl.value = Matrix4.identity();
    });
  }

  Future<void> _saveSvg() async {
    final path = (widget.preview.imagePath ?? '').trim();
    if (path.isEmpty) return;
    final ok = await ref.read(workbenchProvider.notifier).savePreviewCodeFile(
          path,
          _svgCtrl.text,
          force: true,
          sessionId: widget.sessionId,
          tabId: widget.preview.activeTabId,
        );
    if (ok && mounted) {
      _loadedSvgOriginal = _svgCtrl.text;
      setState(() => _svgDirty = false);
    }
  }

  String _fmtBytes(int bytes) {
    if (bytes < 1024) return '$bytes B';
    if (bytes < 1024 * 1024) return '${(bytes / 1024).toStringAsFixed(1)} KB';
    return '${(bytes / (1024 * 1024)).toStringAsFixed(2)} MB';
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final pr = widget.preview;
    final lang = ref.watch(themePrefsProvider.select((x) => x.language));
    final en = lang == 'en';
    final notifier = ref.read(workbenchProvider.notifier);
    final path = (pr.imagePath ?? '').trim();
    final hasAny = _isSvg
        ? (_lastValidSvg.isNotEmpty || _svgCtrl.text.isNotEmpty || path.isNotEmpty)
        : ((pr.imageBytes != null && pr.imageBytes!.isNotEmpty) || path.isNotEmpty);

    if (!hasAny) {
      return ziEmptyPanel(
        palette: p,
        leading: ZiIcon('image', size: 30, color: p.muted),
        title: path.isNotEmpty
            ? (en ? 'Image not found:\n$path' : '未找到图片文件：\n$path')
            : (en ? 'Select a local image or SVG file' : '请选择本地图片文件，或在对话中点击图片产物预览'),
        buttonLabel: en ? 'Open Image' : '打开本地图片',
        onAction: () => unawaited(
          ziPickAndOpenLocalFile(
            ref,
            widget.sessionId,
            group: const XTypeGroup(label: 'Images', extensions: ['png', 'jpg', 'jpeg', 'webp', 'gif', 'bmp', 'ico', 'svg']),
          ),
        ),
      );
    }

    final isSvg = _isSvg;
    final mode = isSvg ? pr.viewMode : PreviewViewMode.preview;

    return Focus(
      onKeyEvent: (_, ev) {
        if (isSvg && mode != PreviewViewMode.preview && ev is KeyDownEvent && ev.logicalKey == LogicalKeyboardKey.keyS && HardwareKeyboard.instance.isControlPressed) {
          unawaited(_saveSvg());
          return KeyEventResult.handled;
        }
        return KeyEventResult.ignored;
      },
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          _buildToolbar(p, pr, lang, en, notifier, path, isSvg, mode),
          Expanded(
            child: switch (mode) {
              PreviewViewMode.source => _buildSvgEditor(p),
              PreviewViewMode.split => ZiSplitResizableView(
                  ratio: pr.splitRatio,
                  palette: p,
                  onRatioChanged: (r) => notifier.updatePreview(
                    (x) => x.copyWith(splitRatio: r),
                    sessionId: widget.sessionId,
                    tabId: pr.activeTabId,
                  ),
                  first: _buildCanvasStage(p, en, isSvg),
                  second: _buildSvgEditor(p),
                ),
              _ => _buildCanvasStage(p, en, isSvg),
            },
          ),
          _buildStatusFooter(p, en, isSvg, path),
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
    bool isSvg,
    PreviewViewMode mode,
  ) {
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
      decoration: ziBottomLineDeco(p),
      child: Row(
        children: [
          ZiBadge(
            label: isSvg ? 'SVG' : (path.contains('.') ? path.split('.').last.toUpperCase() : 'IMG'),
            color: p.brand,
            backgroundColor: p.brandSoft,
            fontSize: 10.5,
            fontWeight: FontWeight.w700,
            padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
          ),
          const SizedBox(width: 8),
          Expanded(
            child: Text(
              path.isNotEmpty ? path : pr.title,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: ZiTypography.mono(fontSize: 11.2, color: p.muted),
            ),
          ),
          if (isSvg) ...[
            if (_svgDirty) ...[
              ZiBadge(label: en ? 'Modified' : '未保存', color: p.brand, backgroundColor: p.brandSoft, fontSize: 10.5),
              const SizedBox(width: 4),
            ],
            ZiIconButton(
              icon: 'eye',
              palette: p,
              size: 25,
              iconSize: 13.5,
              radius: 7,
              active: mode == PreviewViewMode.preview,
              tooltip: ZiStrings.tr(lang, 'preview.action.preview'),
              tooltipBelow: true,
              onTap: () => notifier.updatePreview((x) => x.copyWith(viewMode: PreviewViewMode.preview), sessionId: widget.sessionId, tabId: pr.activeTabId),
            ),
            ZiIconButton(
              icon: 'split-pane',
              palette: p,
              size: 25,
              iconSize: 13.5,
              radius: 7,
              active: mode == PreviewViewMode.split,
              tooltip: en ? 'Split Vector & XML' : '实时分栏预览',
              tooltipBelow: true,
              onTap: () => notifier.updatePreview((x) => x.copyWith(viewMode: PreviewViewMode.split), sessionId: widget.sessionId, tabId: pr.activeTabId),
            ),
            ZiIconButton(
              icon: 'edit',
              palette: p,
              size: 25,
              iconSize: 13.5,
              radius: 7,
              active: mode == PreviewViewMode.source,
              tooltip: ZiStrings.tr(lang, 'preview.action.edit'),
              tooltipBelow: true,
              onTap: () => notifier.updatePreview((x) => x.copyWith(viewMode: PreviewViewMode.source), sessionId: widget.sessionId, tabId: pr.activeTabId),
            ),
            if (mode != PreviewViewMode.preview && path.isNotEmpty)
              ZiIconButton(
                icon: 'save',
                palette: p,
                size: 25,
                iconSize: 13.5,
                radius: 7,
                active: _svgDirty,
                enabled: _svgDirty,
                tooltip: ZiStrings.tr(lang, 'preview.action.save'),
                tooltipBelow: true,
                onTap: _svgDirty ? () => unawaited(_saveSvg()) : null,
              ),
            Container(width: 1, height: 14, margin: const EdgeInsets.symmetric(horizontal: 4), color: p.line),
          ],
          ZiIconButton(
            icon: 'grid-bg',
            palette: p,
            size: 25,
            iconSize: 13.5,
            radius: 7,
            active: _bgMode == _ImageBgMode.checker,
            tooltip: switch (_bgMode) {
              _ImageBgMode.checker => en ? 'Background: Checkerboard (click to cycle)' : '背景：棋盘格（点击切换浅色/深色）',
              _ImageBgMode.paper => en ? 'Background: Light Paper' : '背景：浅色画布',
              _ImageBgMode.dark => en ? 'Background: Dark Canvas' : '背景：深色画布',
            },
            tooltipBelow: true,
            onTap: () => setState(() {
              _bgMode = _ImageBgMode.values[(_bgMode.index + 1) % _ImageBgMode.values.length];
            }),
          ),
          const SizedBox(width: 2),
          ZiIconButton(
            icon: 'zoom-out',
            palette: p,
            size: 25,
            iconSize: 13.2,
            radius: 7,
            tooltip: en ? 'Zoom out' : '缩小',
            tooltipBelow: true,
            onTap: () => _applyScale(_scale / 1.25),
          ),
          ZiHoverTap(
            onTap: () => _fitToView ? _applyScale(1.0) : _resetFit(),
            builder: (_, hovered, _) => Container(
              padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 3),
              decoration: BoxDecoration(
                color: hovered ? p.hover : p.brandSoft.withValues(alpha: 0.55),
                borderRadius: BorderRadius.circular(6),
              ),
              child: Text(
                _fitToView ? (en ? 'Fit' : '适应') : '${(_scale * 100).round()}%',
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
            tooltip: en ? 'Zoom in' : '放大',
            tooltipBelow: true,
            onTap: () => _applyScale(_scale * 1.25),
          ),
          const SizedBox(width: 2),
          ZiIconButton(
            icon: 'copy',
            palette: p,
            size: 25,
            iconSize: 13.5,
            radius: 7,
            tooltip: isSvg ? (en ? 'Copy SVG code' : '复制 SVG 源码') : (en ? 'Copy file path' : '复制文件路径'),
            tooltipBelow: true,
            onTap: () {
              final target = isSvg ? _svgCtrl.text : (path.isNotEmpty ? path : pr.title);
              Clipboard.setData(ClipboardData(text: target));
              notifier.showToast(isSvg ? (en ? 'Copied SVG XML' : '已复制 SVG 源码') : (en ? 'Copied path' : '已复制路径'));
            },
          ),
          if (path.isNotEmpty && !isSvg) ...[
            const SizedBox(width: 2),
            ZiDragOutSource(
              fileName: path.split(RegExp(r'[\\/]')).last,
              filePath: path,
              isImage: true,
              child: ZiIconButton(
                icon: 'expand',
                palette: p,
                size: 25,
                iconSize: 13.5,
                radius: 7,
                tooltip: en ? 'Drag out to desktop or other apps' : '拖出到桌面或其他应用',
                tooltipBelow: true,
                onTap: () => notifier.showToast(en ? 'Drag this button onto the desktop or another app' : '将此按钮拖到桌面或其他应用'),
              ),
            ),
          ],
          if (path.isNotEmpty) ...[
            const SizedBox(width: 2),
            ZiIconButton(
              icon: 'folder-locate',
              palette: p,
              size: 25,
              iconSize: 13.5,
              radius: 7,
              tooltip: ZiStrings.tr(lang, 'preview.action.revealFolder'),
              tooltipBelow: true,
              onTap: () => unawaited(ziRevealPreviewInFolder(ref, path)),
            ),
            const SizedBox(width: 2),
            ZiIconButton(
              icon: 'up-right',
              palette: p,
              size: 25,
              iconSize: 13.5,
              radius: 7,
              tooltip: ZiStrings.tr(lang, 'preview.action.openExternal'),
              tooltipBelow: true,
              tooltipAlignEnd: true,
              onTap: () => launchUrl(Uri.file(path)),
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildSvgEditor(ZiDesignPalette p) {
    final lineCount = math.max(1, '\n'.allMatches(_svgCtrl.text).length + 1);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (_svgHasError)
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
            color: p.warn.withValues(alpha: p.isDark ? 0.16 : 0.12),
            child: Text('SVG 标签未闭合，已保留最近一次有效矢量渲染', style: TextStyle(fontSize: 11.2, color: p.ink)),
          ),
        Expanded(
          child: SingleChildScrollView(
            padding: const EdgeInsets.symmetric(vertical: 10),
            child: Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Container(
                  width: 40,
                  padding: const EdgeInsets.only(right: 8),
                  decoration: BoxDecoration(border: Border(right: BorderSide(color: p.line))),
                  child: Text(
                    List.generate(lineCount, (i) => '${i + 1}').join('\n'),
                    textAlign: TextAlign.right,
                    style: ZiTypography.mono(fontSize: 11.2, height: 1.56, color: p.muted.withValues(alpha: 0.55)),
                  ),
                ),
                Expanded(
                  child: Padding(
                    padding: const EdgeInsets.symmetric(horizontal: 12),
                    child: ZiInteractiveEditableText(
                      controller: _svgCtrl,
                      focusNode: _svgFocus,
                      maxLines: null,
                      keyboardType: TextInputType.multiline,
                      style: ZiTypography.mono(fontSize: 12.0, height: 1.56, color: p.ink),
                      cursorColor: p.brand,
                      backgroundCursorColor: p.brandSoft,
                    ),
                  ),
                ),
              ],
            ),
          ),
        ),
      ],
    );
  }

  Widget _buildCanvasStage(ZiDesignPalette p, bool en, bool isSvg) {
    // 记录画布逻辑尺寸供解码目标/cacheWidth 计算（布局期内仅赋值字段、不 setState）。
    return LayoutBuilder(
      builder: (context, constraints) {
        if (constraints.maxWidth.isFinite && constraints.maxHeight.isFinite && constraints.maxWidth > 0 && constraints.maxHeight > 0) {
          _canvasLogicalSize = Size(constraints.maxWidth, constraints.maxHeight);
          _maybeReloadForLargerCanvas(constraints.maxWidth, constraints.maxHeight);
        }
        return _buildCanvasStageContent(p, en, isSvg);
      },
    );
  }

  Widget _buildCanvasStageContent(ZiDesignPalette p, bool en, bool isSvg) {
    Widget bgLayer;
    switch (_bgMode) {
      case _ImageBgMode.checker:
        bgLayer = CustomPaint(painter: _CheckerboardPainter(dark: p.isDark));
      case _ImageBgMode.paper:
        bgLayer = const ColoredBox(color: Color(0xFFF8FAFC));
      case _ImageBgMode.dark:
        bgLayer = const ColoredBox(color: Color(0xFF101218));
    }

    Widget artwork;
    if (isSvg) {
      final xml = _lastValidSvg.isNotEmpty ? _lastValidSvg : _svgCtrl.text;
      artwork = _looksLikeValidSvg(xml)
          ? SvgPicture.string(xml, fit: BoxFit.contain)
          : Text(en ? 'Invalid SVG markup' : '暂无法解析该 SVG 标记', style: TextStyle(color: p.muted));
    } else if (_loading && _rasterBytes == null) {
      artwork = ZiSpinIcon(size: 20, color: p.muted);
    } else if (_failed || _rasterBytes == null) {
      artwork = Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          ZiIcon('image', size: 28, color: p.muted),
          const SizedBox(height: 8),
          Text(
            _tooLarge
                ? (en ? 'Image too large to preview' : '图片过大，无法预览')
                : (en ? 'Unsupported image format' : '图片格式暂不支持预览'),
            style: TextStyle(fontSize: 12.5, color: p.muted),
          ),
          if (_tooLarge) ...[
            const SizedBox(height: 6),
            Text(
              en
                  ? 'File is ${_fmtBytes(_tooLargeBytes ?? _previewFileCapBytes)}, over the 12 MB preview limit. Use "Open externally" (top-right) to view it.'
                  : '文件大小 ${_fmtBytes(_tooLargeBytes ?? _previewFileCapBytes)}，超过 12 MB 预览上限，请用右上角「外部打开」查看',
              textAlign: TextAlign.center,
              style: TextStyle(fontSize: 11.5, color: p.muted),
            ),
          ],
          const SizedBox(height: 10),
          ZiHoverTap(
            onTap: () => _retryAfterFailure(manual: true),
            builder: (_, hovered, _) => Container(
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
              decoration: BoxDecoration(
                color: hovered ? p.hover : p.brandSoft.withValues(alpha: 0.55),
                borderRadius: BorderRadius.circular(6),
              ),
              child: Text(
                en ? 'Retry' : '重试',
                style: ZiTypography.mono(fontSize: 11, fontWeight: FontWeight.w600, color: p.ink),
              ),
            ),
          ),
        ],
      );
    } else {
      final showPixelGrid = !_fitToView && _scale >= 8.0 && _imgWidth != null && _imgHeight != null;
      artwork = Image.memory(
        _rasterBytes!,
        // 持久解码按当前显示尺寸降采样（含 DPR 与 headroom，封顶 4096），动画图片同样走该路径；
        // 画布尺寸变化时 Image 按新 cacheWidth/Height 重解（量化后至多 256 一档）。
        cacheWidth: _cacheDimension(_canvasLogicalSize?.width ?? double.infinity, _imgWidth),
        cacheHeight: _cacheDimension(_canvasLogicalSize?.height ?? double.infinity, _imgHeight),
        fit: BoxFit.contain,
        gaplessPlayback: true,
        filterQuality: showPixelGrid ? FilterQuality.none : FilterQuality.medium,
      );
      if (showPixelGrid) {
        artwork = Stack(
          alignment: Alignment.center,
          children: [
            artwork,
            Positioned.fill(
              child: IgnorePointer(
                child: CustomPaint(painter: _PixelGridPainter(cols: _imgWidth!, rows: _imgHeight!)),
              ),
            ),
          ],
        );
      }
    }

    return Stack(
      fit: StackFit.expand,
      children: [
        bgLayer,
        Listener(
          onPointerSignal: (ev) {
            if (ev is PointerScrollEvent && HardwareKeyboard.instance.isControlPressed && ev.scrollDelta.dy != 0) {
              _applyScale(_scale * (ev.scrollDelta.dy < 0 ? 1.18 : (1.0 / 1.18)));
            }
          },
          child: InteractiveViewer(
            transformationController: _transformCtrl,
            minScale: 0.10,
            maxScale: 16.0,
            boundaryMargin: const EdgeInsets.all(120),
            onInteractionStart: (_) {
              if (_fitToView) setState(() => _fitToView = false);
            },
            child: Center(
              child: Padding(
                padding: const EdgeInsets.all(16),
                child: artwork,
              ),
            ),
          ),
        ),
      ],
    );
  }

  Widget _buildStatusFooter(ZiDesignPalette p, bool en, bool isSvg, String path) {
    final parts = <String>[
      if (!isSvg && _imgWidth != null && _imgHeight != null) '${_imgWidth!} × ${_imgHeight!} px',
      if (_fileBytes != null) _fmtBytes(_fileBytes!),
      if (_tooLarge) en ? 'Too large (>12 MB)' : '图片过大 (>12 MB)',
      if (!_fitToView && _scale >= 8.0 && !isSvg) en ? 'Pixel grid active' : '像素网格视图 (8x+)',
      switch (_bgMode) {
        _ImageBgMode.checker => en ? 'Checker' : '棋盘格',
        _ImageBgMode.paper => en ? 'Light' : '浅色底',
        _ImageBgMode.dark => en ? 'Dark' : '深色底',
      },
    ];
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
      decoration: ziTopLineDeco(p, color: p.surface.withValues(alpha: p.isDark ? 0.50 : 0.84)),
      child: Row(
        children: [
          Expanded(
            child: Text(
              parts.join('  ·  '),
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
              style: ZiTypography.mono(fontSize: 10.6, color: p.muted),
            ),
          ),
          Text(
            en ? 'Ctrl+Wheel to zoom' : 'Ctrl+滚轮缩放',
            style: ZiTypography.mono(fontSize: 10.4, color: p.muted.withValues(alpha: 0.78)),
          ),
        ],
      ),
    );
  }
}

class _CheckerboardPainter extends CustomPainter {
  const _CheckerboardPainter({required this.dark});
  final bool dark;

  @override
  void paint(Canvas canvas, Size size) {
    const cell = 8.0;
    final p1 = Paint()..color = dark ? const Color(0xFF1A1C22) : const Color(0xFFF3F4F6);
    final p2 = Paint()..color = dark ? const Color(0xFF23262F) : const Color(0xFFE5E7EB);
    canvas.drawRect(Offset.zero & size, p1);
    final cols = (size.width / cell).ceil();
    final rows = (size.height / cell).ceil();
    for (var r = 0; r < rows; r++) {
      for (var c = (r.isOdd ? 0 : 1); c < cols; c += 2) {
        canvas.drawRect(Rect.fromLTWH(c * cell, r * cell, cell, cell), p2);
      }
    }
  }

  @override
  bool shouldRepaint(covariant _CheckerboardPainter old) => old.dark != dark;
}

class _PixelGridPainter extends CustomPainter {
  const _PixelGridPainter({required this.cols, required this.rows});
  final int cols, rows;

  @override
  void paint(Canvas canvas, Size size) {
    if (cols <= 0 || rows <= 0) return;
    final dx = size.width / cols;
    final dy = size.height / rows;
    if (dx < 5.0 || dy < 5.0) return;
    final paint = Paint()
      ..color = const Color(0x33808898)
      ..strokeWidth = 0.5;
    for (var c = 1; c < cols; c++) {
      final x = c * dx;
      canvas.drawLine(Offset(x, 0), Offset(x, size.height), paint);
    }
    for (var r = 1; r < rows; r++) {
      final y = r * dy;
      canvas.drawLine(Offset(0, y), Offset(size.width, y), paint);
    }
  }

  @override
  bool shouldRepaint(covariant _PixelGridPainter old) => old.cols != cols || old.rows != rows;
}
