import 'dart:async';
import 'dart:math' as math;
import 'dart:typed_data';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/zi_theme.dart';
import 'zi_controls.dart';

/// 基于 `read_file_chunk` IPC 的大文件十六进制 / ASCII 对照检视器：
/// - 每页仅拉取 64 KB 字节块，十亿字节文件零内存膨胀
/// - 支持 16 字节/行虚拟化滚动、偏移直跳 (`0x...`)、选中字节解析 (`U8 / I16 / U32 / F32`) 与复制 Hex
class ZiHexPreviewView extends ConsumerStatefulWidget {
  const ZiHexPreviewView({
    super.key,
    required this.filePath,
    required this.palette,
    this.fallbackBytes,
  });

  final String filePath;
  final ZiDesignPalette palette;
  final Uint8List? fallbackBytes;

  @override
  ConsumerState<ZiHexPreviewView> createState() => _ZiHexPreviewViewState();
}

class _ZiHexPreviewViewState extends ConsumerState<ZiHexPreviewView> {
  static const int _chunkSize = 64 * 1024;
  static const int _bytesPerRow = 16;

  final ScrollController _scrollCtrl = ScrollController();
  final TextEditingController _jumpCtrl = TextEditingController(text: '0x0');
  final FocusNode _jumpFocus = FocusNode();

  int _totalBytes = 0;
  int _windowOffset = 0;
  Uint8List _bytes = Uint8List(0);
  int? _selectedAbsOffset;
  bool _loading = false;
  String? _error;
  String _loadedPath = '';

  @override
  void initState() {
    super.initState();
    _syncLoad(reset: true);
  }

  @override
  void didUpdateWidget(covariant ZiHexPreviewView oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.filePath != _loadedPath || widget.fallbackBytes != oldWidget.fallbackBytes) {
      _syncLoad(reset: true);
    }
  }

  @override
  void dispose() {
    _scrollCtrl.dispose();
    _jumpCtrl.dispose();
    _jumpFocus.dispose();
    super.dispose();
  }

  void _syncLoad({bool reset = false}) {
    _loadedPath = widget.filePath;
    if (reset) {
      _windowOffset = 0;
      _selectedAbsOffset = null;
      _jumpCtrl.text = '0x0';
    }
    if (widget.fallbackBytes != null && widget.filePath.isEmpty) {
      setState(() {
        _bytes = widget.fallbackBytes!;
        _totalBytes = _bytes.length;
        _error = null;
      });
      return;
    }
    if (widget.filePath.isNotEmpty) {
      unawaited(_fetchChunk(_windowOffset));
    }
  }

  Future<void> _fetchChunk(int offset) async {
    final path = widget.filePath;
    if (path.isEmpty) return;
    setState(() {
      _loading = true;
      _error = null;
    });
    try {
      final res = await ref.read(workbenchProvider.notifier).readFileChunk(
            path,
            offset: offset,
            length: _chunkSize,
          );
      if (!mounted || path != _loadedPath) return;
      if (res == null) {
        setState(() {
          _loading = false;
          _error = '读取文件块失败（IPC 未就绪）';
        });
        return;
      }
      setState(() {
        _totalBytes = res.totalBytes;
        _windowOffset = res.offset;
        _bytes = res.bytes;
        _loading = false;
      });
      if (_scrollCtrl.hasClients) _scrollCtrl.jumpTo(0);
    } catch (e) {
      if (mounted && path == _loadedPath) {
        setState(() {
          _loading = false;
          _error = '$e';
        });
      }
    }
  }

  void _jumpToHexOffset(String raw) {
    final s = raw.trim().toLowerCase();
    int? target;
    if (s.startsWith('0x')) {
      target = int.tryParse(s.substring(2), radix: 16);
    } else {
      target = int.tryParse(s);
    }
    if (target == null || target < 0) return;
    final int aligned = ((target ~/ _chunkSize) * _chunkSize).clamp(0, math.max(0, _totalBytes - 1)).toInt();
    _selectedAbsOffset = target.clamp(0, math.max(0, _totalBytes - 1)).toInt();
    if (aligned != _windowOffset && widget.filePath.isNotEmpty) {
      unawaited(_fetchChunk(aligned));
    } else {
      setState(() {});
    }
  }

  String _inspectSelected(bool en) {
    final sel = _selectedAbsOffset;
    if (sel == null) return en ? 'Click any byte to inspect values' : '点击任意字节查看 U8 / I16 / U32 / F32 解码';
    final local = sel - _windowOffset;
    if (local < 0 || local >= _bytes.length) return '0x${sel.toRadixString(16).toUpperCase()}';
    final bd = ByteData.sublistView(_bytes, local);
    final u8 = bd.getUint8(0);
    final parts = <String>[
      '0x${sel.toRadixString(16).toUpperCase().padLeft(8, '0')}',
      'U8:$u8',
      if (local + 2 <= _bytes.length) 'I16:${bd.getInt16(0, Endian.little)}',
      if (local + 4 <= _bytes.length) 'U32:${bd.getUint32(0, Endian.little)}',
      if (local + 4 <= _bytes.length) 'F32:${bd.getFloat32(0, Endian.little).toStringAsPrecision(4)}',
    ];
    return parts.join('  ·  ');
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final lang = ref.watch(themePrefsProvider.select((x) => x.language));
    final en = lang == 'en';
    final rowCount = (_bytes.length + _bytesPerRow - 1) ~/ _bytesPerRow;
    final hasPrev = _windowOffset > 0;
    final hasNext = _windowOffset + _bytes.length < _totalBytes;

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Container(
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
          decoration: BoxDecoration(
            color: p.surface.withValues(alpha: p.isDark ? 0.45 : 0.80),
            border: Border(bottom: BorderSide(color: p.line)),
          ),
          child: Row(
            children: [
              ZiBadge(label: 'HEX', color: p.brand, backgroundColor: p.brandSoft, fontSize: 10.5),
              const SizedBox(width: 8),
              Text(
                en ? 'Offset:' : '跳转偏移:',
                style: TextStyle(fontSize: 11.2, color: p.muted),
              ),
              const SizedBox(width: 6),
              SizedBox(
                width: 98,
                child: ZiTextFieldBox(
                  controller: _jumpCtrl,
                  focusNode: _jumpFocus,
                  palette: p,
                  radius: 6,
                  padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 3),
                  backgroundColor: p.shell.withValues(alpha: 0.75),
                  style: ZiTypography.mono(fontSize: 11.0, color: p.ink),
                  onSubmitted: _jumpToHexOffset,
                ),
              ),
              const Spacer(),
              Text(
                '$_windowOffset–${_windowOffset + _bytes.length} / $_totalBytes B',
                style: ZiTypography.mono(fontSize: 10.8, color: p.muted),
              ),
              const SizedBox(width: 6),
              ZiIconButton(
                icon: 'left',
                palette: p,
                size: 24,
                iconSize: 12.5,
                enabled: hasPrev && !_loading,
                onTap: hasPrev && !_loading ? () => unawaited(_fetchChunk(math.max(0, _windowOffset - _chunkSize))) : null,
              ),
              ZiIconButton(
                icon: 'right',
                palette: p,
                size: 24,
                iconSize: 12.5,
                enabled: hasNext && !_loading,
                onTap: hasNext && !_loading ? () => unawaited(_fetchChunk(_windowOffset + _chunkSize)) : null,
              ),
              ZiIconButton(
                icon: 'copy',
                palette: p,
                size: 24,
                iconSize: 12.5,
                enabled: _bytes.isNotEmpty,
                tooltip: en ? 'Copy chunk hex' : '复制当前页 Hex',
                onTap: _bytes.isNotEmpty
                    ? () {
                        final hex = _bytes.take(4096).map((b) => b.toRadixString(16).padLeft(2, '0').toUpperCase()).join(' ');
                        Clipboard.setData(ClipboardData(text: hex));
                        ref.read(workbenchProvider.notifier).showToast(en ? 'Copied hex' : '已复制十六进制字节');
                      }
                    : null,
              ),
            ],
          ),
        ),
        Expanded(
          child: _loading && _bytes.isEmpty
              ? Center(child: ZiSpinIcon(size: 18, color: p.muted))
              : (_error != null
                  ? Center(child: Text(_error!, style: TextStyle(color: p.danger, fontSize: 12.2)))
                  : ListView.builder(
                      controller: _scrollCtrl,
                      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
                      itemExtent: 22.0,
                      itemCount: rowCount,
                      itemBuilder: (_, rowIdx) {
                        final localStart = rowIdx * _bytesPerRow;
                        final absStart = _windowOffset + localStart;
                        final count = math.min(_bytesPerRow, _bytes.length - localStart);
                        final addr = absStart.toRadixString(16).toUpperCase().padLeft(8, '0');
                        final asciiBuf = StringBuffer();
                        for (var k = 0; k < count; k++) {
                          final b = _bytes[localStart + k];
                          asciiBuf.write((b >= 0x20 && b <= 0x7E) ? String.fromCharCode(b) : '.');
                        }
                        return Row(
                          children: [
                            SizedBox(
                              width: 78,
                              child: Text(addr, style: ZiTypography.mono(fontSize: 11.4, color: p.muted)),
                            ),
                            for (var k = 0; k < _bytesPerRow; k++) ...[
                              if (k == 8) const SizedBox(width: 8),
                              if (k < count)
                                GestureDetector(
                                  behavior: HitTestBehavior.opaque,
                                  onTap: () => setState(() => _selectedAbsOffset = absStart + k),
                                  child: Container(
                                    width: 22,
                                    alignment: Alignment.center,
                                    decoration: _selectedAbsOffset == absStart + k
                                        ? BoxDecoration(color: p.brandSoft, borderRadius: BorderRadius.circular(3))
                                        : null,
                                    child: Text(
                                      _bytes[localStart + k].toRadixString(16).padLeft(2, '0').toUpperCase(),
                                      style: ZiTypography.mono(
                                        fontSize: 11.4,
                                        fontWeight: _selectedAbsOffset == absStart + k ? FontWeight.w700 : FontWeight.w400,
                                        color: _selectedAbsOffset == absStart + k
                                            ? p.brand
                                            : (_bytes[localStart + k] == 0 ? p.muted.withValues(alpha: 0.45) : p.ink),
                                      ),
                                    ),
                                  ),
                                )
                              else
                                const SizedBox(width: 22),
                            ],
                            const SizedBox(width: 12),
                            Expanded(
                              child: Text(
                                asciiBuf.toString(),
                                maxLines: 1,
                                overflow: TextOverflow.clip,
                                style: ZiTypography.mono(fontSize: 11.4, color: p.muted),
                              ),
                            ),
                          ],
                        );
                      },
                    )),
        ),
        Container(
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
          decoration: ziTopLineDeco(p, color: p.surface.withValues(alpha: p.isDark ? 0.50 : 0.85)),
          child: Text(
            _inspectSelected(en),
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: ZiTypography.mono(fontSize: 10.6, color: _selectedAbsOffset != null ? p.brand : p.muted),
          ),
        ),
      ],
    );
  }
}
