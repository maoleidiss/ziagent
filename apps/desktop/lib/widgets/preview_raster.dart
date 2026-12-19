import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:ziagent_ui_core/ziagent_ui_core.dart' show ZiImageMediaCodec;

/// 只读图片头；预览不需要为模型上传做 PNG 转码，也不为探测尺寸解码首帧。
class ZiPreviewRaster {
  const ZiPreviewRaster._(this.bytes, this.width, this.height);

  final Uint8List bytes;
  final int width;
  final int height;

  static Future<ZiPreviewRaster> read(Uint8List raw) async {
    final bytes = ZiImageMediaCodec.maybeDecodeBase64Image(raw);
    final buffer = await ui.ImmutableBuffer.fromUint8List(bytes);
    ui.ImageDescriptor? descriptor;
    try {
      descriptor = await ui.ImageDescriptor.encoded(buffer);
      return ZiPreviewRaster._(bytes, descriptor.width, descriptor.height);
    } finally {
      descriptor?.dispose();
      buffer.dispose();
    }
  }

  /// 保留 2 倍缩放余量，按 256 物理像素分档；两轴共用缩放比，不放大小图。
  ({int width, int height}) cacheSize(ui.Size canvas, double dpr) {
    int limit(double extent) {
      final pixels = (extent * dpr * 2).clamp(1, 4096);
      return (pixels / 256).ceil() * 256;
    }

    final scale = math.min(
      1.0,
      math.min(limit(canvas.width) / width, limit(canvas.height) / height),
    );
    return (
      width: math.max(1, (width * scale).round()),
      height: math.max(1, (height * scale).round()),
    );
  }
}
