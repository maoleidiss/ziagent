import 'dart:io';
import 'dart:async';
import 'dart:typed_data';

import 'package:flutter/widgets.dart';
import 'package:super_drag_and_drop/super_drag_and_drop.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';

import '../services/desktop_logger.dart';

final Map<String, String> _dragOutTempCache = {};

/// 拖出到 OS 时把内存字节落临时文件并缓存（同 key 复用）：桌面/微信等目标
/// 拿到真实文件路径才能保存与发送，网页目标另走 PNG 数据格式。
Future<String?> ziDragOutTempPath(String key, Uint8List bytes, String fileName) async {
  final cached = _dragOutTempCache[key];
  if (cached != null && File(cached).existsSync()) return cached;
  try {
    final dir = Directory('${Directory.systemTemp.path}${Platform.pathSeparator}ziagent-dragout');
    await dir.create(recursive: true);
    final safeName = fileName.replaceAll(RegExp(r'[\\/:*?"<>|]'), '_');
    final path = '${dir.path}${Platform.pathSeparator}$key-$safeName';
    final file = File(path);
    if (!await file.exists()) await file.writeAsBytes(bytes, flush: true);
    _dragOutTempCache[key] = path;
    return path;
  } catch (_) {
    return null;
  }
}

String ziDragOutCacheKey(String fileName, Uint8List bytes) {
  final mid = bytes.isEmpty ? 0 : bytes[bytes.length >> 1];
  final last = bytes.isEmpty ? 0 : bytes[bytes.length - 1];
  return Object.hash(fileName, bytes.length, mid, last).toRadixString(16);
}

/// 附件 uri 若是本机文件路径/file URI 则直接用作拖出源路径（无需落临时文件）。
String? ziAttachmentLocalPath(DisplayAttachment att) {
  final uri = att.uri?.trim();
  if (uri == null || uri.isEmpty) return null;
  if (uri.startsWith('file:')) {
    try {
      return Uri.parse(uri).toFilePath();
    } catch (_) {
      return null;
    }
  }
  if (uri.contains('\\') || uri.startsWith('/')) return uri;
  return null;
}

/// 内容区图片/文件拖出源：拖到桌面保存、拖到其他应用（微信/网页等）预览上传、
/// 拖回本应用输入栏再次附加（经 DropRegion 的 localData 回传同一临时路径）。
class ZiDragOutSource extends StatelessWidget {
  const ZiDragOutSource({
    super.key,
    required this.child,
    required this.fileName,
    this.isImage = false,
    this.filePath,
    this.loadBytes,
    this.resolveBytesSync,
  });

  final Widget child;
  final String fileName;
  final bool isImage;
  final String? filePath;
  final Future<Uint8List?> Function()? loadBytes;
  final Uint8List? Function()? resolveBytesSync;

  @override
  Widget build(BuildContext context) {
    if (filePath == null && loadBytes == null && resolveBytesSync == null) return child;
    return DragItemWidget(
      allowedOperations: () => [DropOperation.copy],
      dragItemProvider: (request) async {
        Uint8List? bytes = resolveBytesSync?.call();
        bytes ??= loadBytes != null ? await loadBytes!() : null;
        var path = filePath;
        path ??= bytes != null ? await ziDragOutTempPath(ziDragOutCacheKey(fileName, bytes), bytes, fileName) : null;
        if (path == null && bytes == null) {
          DesktopLogger.warn('dragout', 'no source data for $fileName (bytes=null, path=null)');
          return null;
        }
        DesktopLogger.info('dragout', 'start $fileName bytes=${bytes?.length} path=$path');
        final item = DragItem(localData: path, suggestedName: fileName);
        if (path != null && path.isNotEmpty) item.add(Formats.fileUri(Uri.file(path)));
        if (isImage && bytes != null) item.add(Formats.png(bytes));
        return item;
      },
      // DragItemWidget 只登记数据；真正发起系统拖拽的是内层 DraggableWidget（漏套则完全无反应）。
      child: DraggableWidget(
        child: MouseRegion(cursor: SystemMouseCursors.grab, child: child),
      ),
    );
  }
}

/// 从落点条目提取本地文件路径（双向拖拽共用）：
/// 本应用拖出源拖回走同步 localData；外部文件（资源管理器等）走 fileUri 异步读取；
/// 浏览器图片走 png 字节落临时文件。任一读取失败/超时即跳过该条目。
Future<List<String>> ziExtractDroppedFilePaths(List<DropItem> items) async {
  final paths = <String>[];
  for (final item in items) {
    final local = item.localData;
    if (local is String && local.isNotEmpty) {
      paths.add(local);
      continue;
    }
    final reader = item.dataReader;
    if (reader == null) continue;
    final uriCompleter = Completer<Uri?>();
    void completeUri(Uri? v) {
      if (!uriCompleter.isCompleted) uriCompleter.complete(v);
    }

    try {
      final progress = reader.getValue<Uri>(Formats.fileUri, completeUri, onError: (_) => completeUri(null));
      if (progress == null) completeUri(null);
    } catch (_) {
      completeUri(null);
    }
    final uri = await uriCompleter.future.timeout(const Duration(seconds: 5), onTimeout: () => null);
    if (uri != null) {
      final path = uri.toFilePath();
      if (path.isNotEmpty) paths.add(path);
      continue;
    }
    final pngCompleter = Completer<String?>();
    void completePng(String? v) {
      if (!pngCompleter.isCompleted) pngCompleter.complete(v);
    }

    try {
      final progress = reader.getFile(Formats.png, (file) async {
        try {
          final bytes = await file.readAll();
          completePng(bytes.isEmpty ? null : await ziDragOutTempPath(ziDragOutCacheKey('dropped.png', bytes), bytes, 'dropped.png'));
        } catch (_) {
          completePng(null);
        }
      }, onError: (_) => completePng(null));
      if (progress == null) completePng(null);
    } catch (_) {
      completePng(null);
    }
    final pngPath = await pngCompleter.future.timeout(const Duration(seconds: 5), onTimeout: () => null);
    if (pngPath != null && pngPath.isNotEmpty) paths.add(pngPath);
  }
  return paths;
}
