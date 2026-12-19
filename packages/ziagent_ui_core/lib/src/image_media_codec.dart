import 'dart:convert';
import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui' as ui;

typedef ZiNormalizedImage = ({
  Uint8List bytes,
  String mediaType,
  String fileName,
});

typedef ZiAttachmentClassification = ({
  String kind,
  String? mediaType,
  bool inlineText,
});

/// 跨端图片魔数嗅探与标准格式转码器（将 BMP/DIB/ICO/HEIC/超大截图统一归一为 PNG/JPEG/WebP/GIF）。
abstract final class ZiImageMediaCodec {
  static const int defaultMaxBytes = 3800 * 1024;
  static const int maxFallbackBytes = 16 * 1024 * 1024;

  /// 注：刻意排除 `.svg`（XML 文本由文件附件路径直读，避免当成位图送入多模态接口被拒）。
  static const Set<String> candidateImageExtensions = {
    'png',
    'jpg',
    'jpeg',
    'webp',
    'gif',
    'bmp',
    'dib',
    'ico',
    'wbmp',
    'heic',
    'heif',
    'avif',
    'tif',
    'tiff',
  };

  static const Set<String> _llmNativeMimes = {
    'image/png',
    'image/jpeg',
    'image/webp',
    'image/gif',
  };

  static bool isCandidateImageName(String name) {
    final dot = name.lastIndexOf('.');
    if (dot < 0 || dot + 1 >= name.length) return false;
    return candidateImageExtensions.contains(name.substring(dot + 1).toLowerCase());
  }

  static String pngFileName(String name) {
    final trimmed = name.trim();
    if (trimmed.isEmpty) return 'image.png';
    final dot = trimmed.lastIndexOf('.');
    if (dot <= 0) return '$trimmed.png';
    final ext = trimmed.substring(dot + 1).toLowerCase();
    if (ext == 'png') return trimmed;
    return '${trimmed.substring(0, dot)}.png';
  }

  static String? sniffMime(Uint8List b) {
    if (b.length >= 8 &&
        b[0] == 0x89 &&
        b[1] == 0x50 &&
        b[2] == 0x4E &&
        b[3] == 0x47 &&
        b[4] == 0x0D &&
        b[5] == 0x0A &&
        b[6] == 0x1A &&
        b[7] == 0x0A) {
      return 'image/png';
    }
    if (b.length >= 3 && b[0] == 0xFF && b[1] == 0xD8 && b[2] == 0xFF) {
      return 'image/jpeg';
    }
    if (b.length >= 6 &&
        b[0] == 0x47 &&
        b[1] == 0x49 &&
        b[2] == 0x46 &&
        b[3] == 0x38 &&
        (b[4] == 0x37 || b[4] == 0x39) &&
        b[5] == 0x61) {
      return 'image/gif';
    }
    if (b.length >= 12 &&
        b[0] == 0x52 &&
        b[1] == 0x49 &&
        b[2] == 0x46 &&
        b[3] == 0x46 &&
        b[8] == 0x57 &&
        b[9] == 0x45 &&
        b[10] == 0x42 &&
        b[11] == 0x50) {
      return 'image/webp';
    }
    if (b.length >= 26 && b[0] == 0x42 && b[1] == 0x4D) {
      return 'image/bmp';
    }
    if (b.length >= 6 && b[0] == 0x00 && b[1] == 0x00 && b[2] == 0x01 && b[3] == 0x00) {
      return 'image/x-icon';
    }
    if (b.length >= 8 &&
        ((b[0] == 0x49 && b[1] == 0x49 && b[2] == 0x2A && b[3] == 0x00) ||
            (b[0] == 0x4D && b[1] == 0x4D && b[2] == 0x00 && b[3] == 0x2A))) {
      return 'image/tiff';
    }
    if (b.length >= 12 && b[4] == 0x66 && b[5] == 0x74 && b[6] == 0x79 && b[7] == 0x70) {
      final brand = String.fromCharCodes(b.sublist(8, 12)).toLowerCase();
      if (const {'heic', 'heix', 'hevc', 'hevx'}.contains(brand)) return 'image/heic';
      if (const {'mif1', 'msf1', 'heif'}.contains(brand)) return 'image/heif';
      if (const {'avif', 'avis'}.contains(brand)) return 'image/avif';
    }
    return null;
  }

  /// 历史冷卸载曾把 Base64 文本本身当图片原始字节落盘(产物内容以 iVBOR 等文本开头):
  /// 字节嗅探不出图片、且整体是合法 Base64 文本、解码后能嗅探出图片时还原原始字节;
  /// 原始图片字节(任何已知魔数)经前 4KiB 快筛后原样返回,普通文本解码不出图片亦原样返回。
  static Uint8List maybeDecodeBase64Image(Uint8List raw) {
    if (raw.isEmpty || sniffMime(raw) != null) return raw;
    final probeLen = raw.length < 4096 ? raw.length : 4096;
    for (var i = 0; i < probeLen; i++) {
      final b = raw[i];
      final ok = (b >= 0x41 && b <= 0x5A) ||
          (b >= 0x61 && b <= 0x7A) ||
          (b >= 0x30 && b <= 0x39) ||
          b == 0x2B ||
          b == 0x2F ||
          b == 0x3D ||
          b == 0x20 ||
          b == 0x0A ||
          b == 0x0D;
      if (!ok) return raw;
    }
    try {
      final decoded = base64Decode(utf8.decode(raw).trim());
      return sniffMime(decoded) != null ? decoded : raw;
    } catch (_) {
      return raw;
    }
  }

  static Future<ZiNormalizedImage?> normalize(
    Uint8List rawBytes, {
    required String fileName,
    int maxBytes = defaultMaxBytes,
  }) async {
    if (rawBytes.isEmpty) return null;
    rawBytes = maybeDecodeBase64Image(rawBytes);
    final sniffed = sniffMime(rawBytes);
    if (sniffed != null && _llmNativeMimes.contains(sniffed) && rawBytes.length <= maxBytes) {
      return (bytes: rawBytes, mediaType: sniffed, fileName: fileName);
    }

    try {
      final (w, h, firstPng) = await _decodeToPng(rawBytes);
      if (firstPng != null && firstPng.length <= maxBytes && w <= 2560 && h <= 2560) {
        return (bytes: firstPng, mediaType: 'image/png', fileName: pngFileName(fileName));
      }
      var targetW = math.min(w, 2048);
      Uint8List? best = firstPng;
      while (targetW >= 512) {
        final (_, _, scaled) = await _decodeToPng(rawBytes, targetWidth: targetW);
        if (scaled != null) {
          best = scaled;
          if (scaled.length <= maxBytes) {
            return (bytes: scaled, mediaType: 'image/png', fileName: pngFileName(fileName));
          }
        }
        if (targetW <= 512) break;
        targetW = (targetW * 3) ~/ 4;
      }
      if (best != null && best.length <= maxFallbackBytes) {
        return (bytes: best, mediaType: 'image/png', fileName: pngFileName(fileName));
      }
    } catch (_) {
      // 编解码器不可用（如特定平台缺少 HEIC/TIFF 解码器或纯字节测试夹具）时按嗅探结果兜底。
    }

    if (sniffed == 'image/bmp' && rawBytes.length <= maxFallbackBytes) {
      return (bytes: rawBytes, mediaType: 'image/bmp', fileName: fileName);
    }
    if (sniffed != null &&
        _llmNativeMimes.contains(sniffed) &&
        rawBytes.length <= maxFallbackBytes) {
      return (bytes: rawBytes, mediaType: sniffed, fileName: fileName);
    }
    return null;
  }

  /// 缩略图字节：宽度压到 [maxDimension]，失败返回 null（调用方回退原图）。
  static Future<Uint8List?> thumbnail(Uint8List rawBytes, {int maxDimension = 512}) async {
    try {
      final (_, _, png) = await _decodeToPng(rawBytes, targetWidth: maxDimension);
      return png;
    } catch (_) {
      return null;
    }
  }

  static Future<(int, int, Uint8List?)> _decodeToPng(Uint8List rawBytes, {int? targetWidth}) async {
    ui.Codec? codec;
    ui.Image? image;
    try {
      codec = await ui.instantiateImageCodec(rawBytes, targetWidth: targetWidth);
      final frame = await codec.getNextFrame();
      image = frame.image;
      final w = image.width;
      final h = image.height;
      final byteData = await image.toByteData(format: ui.ImageByteFormat.png);
      return (w, h, byteData?.buffer.asUint8List());
    } finally {
      image?.dispose();
      codec?.dispose();
    }
  }
}

const Map<String, String> _kImageMimes = {
  'png': 'image/png', 'jpg': 'image/jpeg', 'jpeg': 'image/jpeg', 'webp': 'image/webp', 'gif': 'image/gif',
  'bmp': 'image/bmp', 'dib': 'image/bmp', 'ico': 'image/x-icon', 'wbmp': 'image/vnd.wap.wbmp',
  'heic': 'image/heic', 'heif': 'image/heif', 'avif': 'image/avif', 'tif': 'image/tiff', 'tiff': 'image/tiff',
};
const Map<String, String> _kAudioMimes = {
  'mp3': 'audio/mpeg', 'wav': 'audio/wav', 'm4a': 'audio/mp4', 'aac': 'audio/aac',
  'ogg': 'audio/ogg', 'opus': 'audio/ogg', 'flac': 'audio/flac', 'aiff': 'audio/aiff', 'aif': 'audio/aiff',
};
const Map<String, String> _kVideoMimes = {
  'mp4': 'video/mp4', 'm4v': 'video/mp4', 'mov': 'video/quicktime', 'webm': 'video/webm',
  'avi': 'video/x-msvideo', 'mpeg': 'video/mpeg', 'mpg': 'video/mpeg', 'mkv': 'video/x-matroska',
};
const Map<String, String> _kDocMimes = {
  'pdf': 'application/pdf', 'doc': 'application/msword',
  'docx': 'application/vnd.openxmlformats-officedocument.wordprocessingml.document',
  'xls': 'application/vnd.ms-excel',
  'xlsx': 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
  'ppt': 'application/vnd.ms-powerpoint',
  'pptx': 'application/vnd.openxmlformats-officedocument.presentationml.presentation',
};
const Map<String, String> _kTextMimes = {
  'txt': 'text/plain', 'log': 'text/plain', 'md': 'text/markdown', 'markdown': 'text/markdown',
  'json': 'application/json', 'jsonl': 'application/json', 'yaml': 'application/yaml', 'yml': 'application/yaml',
  'toml': 'application/toml', 'xml': 'application/xml', 'svg': 'image/svg+xml', 'csv': 'text/csv', 'tsv': 'text/tab-separated-values',
  'html': 'text/html', 'htm': 'text/html', 'css': 'text/css',
};
const Set<String> _kCodeExts = {
  'ini', 'conf', 'cfg', 'env', 'rs', 'dart', 'py', 'js', 'ts', 'tsx', 'jsx',
  'c', 'h', 'cpp', 'hpp', 'cs', 'java', 'kt', 'go', 'rb', 'php', 'sh', 'ps1', 'bat', 'sql', 'scss',
};

String? ziDecodeTextBytes(Uint8List bytes) {
  if (bytes.isEmpty) return '';
  if (bytes.length >= 3 && bytes[0] == 0xEF && bytes[1] == 0xBB && bytes[2] == 0xBF) {
    try { return utf8.decode(bytes.sublist(3)); } catch (_) { return null; }
  }
  final isU16Le = bytes.length >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE && !(bytes.length >= 4 && bytes[2] == 0x00 && bytes[3] == 0x00);
  final isU16Be = bytes.length >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF;
  if (isU16Le || isU16Be) {
    final codes = <int>[];
    for (var i = 2; i + 1 < bytes.length; i += 2) {
      codes.add(isU16Le ? (bytes[i] | (bytes[i + 1] << 8)) : ((bytes[i] << 8) | bytes[i + 1]));
    }
    return String.fromCharCodes(codes);
  }
  if (bytes.contains(0)) return null;
  try { return utf8.decode(bytes); } catch (_) { return null; }
}

ZiAttachmentClassification ziClassifyFileAttachment(String nameOrPath, {Uint8List? headBytes}) {
  final dot = nameOrPath.lastIndexOf('.');
  final ext = (dot >= 0 && dot + 1 < nameOrPath.length) ? nameOrPath.substring(dot + 1).toLowerCase() : '';
  if (headBytes != null && headBytes.isNotEmpty) {
    final imgMime = ZiImageMediaCodec.sniffMime(headBytes);
    if (imgMime != null) return (kind: 'image', mediaType: imgMime, inlineText: false);
    if (headBytes.length >= 5 && headBytes[0] == 0x25 && headBytes[1] == 0x50 && headBytes[2] == 0x44 && headBytes[3] == 0x46 && headBytes[4] == 0x2D) {
      return (kind: 'document', mediaType: 'application/pdf', inlineText: false);
    }
    final isU16Bom = headBytes.length >= 2 && ((headBytes[0] == 0xFF && headBytes[1] == 0xFE && !(headBytes.length >= 4 && headBytes[2] == 0 && headBytes[3] == 0)) || (headBytes[0] == 0xFE && headBytes[1] == 0xFF));
    final isU8Bom = headBytes.length >= 3 && headBytes[0] == 0xEF && headBytes[1] == 0xBB && headBytes[2] == 0xBF;
    if (isU16Bom || isU8Bom) {
      return (kind: 'text', mediaType: _kTextMimes[ext] ?? 'text/plain', inlineText: true);
    }
    if ((headBytes.length >= 3 && headBytes[0] == 0x49 && headBytes[1] == 0x44 && headBytes[2] == 0x33) ||
        (headBytes.length >= 2 && headBytes[0] == 0xFF && (headBytes[1] == 0xFB || headBytes[1] == 0xF3 || headBytes[1] == 0xF2))) {
      return (kind: 'audio', mediaType: 'audio/mpeg', inlineText: false);
    }
    if (headBytes.length >= 12 && headBytes[0] == 0x52 && headBytes[1] == 0x49 && headBytes[2] == 0x46 && headBytes[3] == 0x46) {
      final tag = String.fromCharCodes(headBytes.sublist(8, 12));
      if (tag == 'WAVE') return (kind: 'audio', mediaType: 'audio/wav', inlineText: false);
      if (tag == 'AVI ') return (kind: 'video', mediaType: 'video/x-msvideo', inlineText: false);
    }
    if (headBytes.length >= 4 && headBytes[0] == 0x4F && headBytes[1] == 0x67 && headBytes[2] == 0x67 && headBytes[3] == 0x53) {
      return (kind: 'audio', mediaType: 'audio/ogg', inlineText: false);
    }
    if (headBytes.length >= 4 && headBytes[0] == 0x66 && headBytes[1] == 0x4C && headBytes[2] == 0x61 && headBytes[3] == 0x43) {
      return (kind: 'audio', mediaType: 'audio/flac', inlineText: false);
    }
    if (headBytes.length >= 12 && headBytes[4] == 0x66 && headBytes[5] == 0x74 && headBytes[6] == 0x79 && headBytes[7] == 0x70) {
      final brand = String.fromCharCodes(headBytes.sublist(8, 12)).toLowerCase();
      if (brand == 'm4a ' || brand == 'm4b ') return (kind: 'audio', mediaType: 'audio/mp4', inlineText: false);
      if (brand == 'qt  ') return (kind: 'video', mediaType: 'video/quicktime', inlineText: false);
      if (const {'mp41', 'mp42', 'isom', 'iso2', 'avc1', 'm4v '}.contains(brand)) return (kind: 'video', mediaType: 'video/mp4', inlineText: false);
    }
  }
  if (_kAudioMimes.containsKey(ext)) return (kind: 'audio', mediaType: _kAudioMimes[ext], inlineText: false);
  if (_kVideoMimes.containsKey(ext)) return (kind: 'video', mediaType: _kVideoMimes[ext], inlineText: false);
  if (_kDocMimes.containsKey(ext)) return (kind: 'document', mediaType: _kDocMimes[ext], inlineText: false);
  if (_kTextMimes.containsKey(ext) || _kCodeExts.contains(ext)) {
    return (kind: 'text', mediaType: _kTextMimes[ext] ?? 'text/plain', inlineText: true);
  }
  if (_kImageMimes.containsKey(ext)) return (kind: 'image', mediaType: _kImageMimes[ext], inlineText: false);
  if (headBytes != null && headBytes.isNotEmpty && !headBytes.contains(0)) {
    final len = headBytes.length > 4 ? headBytes.length - 3 : headBytes.length;
    try {
      utf8.decode(headBytes.sublist(0, len));
      return (kind: 'text', mediaType: 'text/plain', inlineText: true);
    } catch (_) {}
  }
  return (kind: 'file', mediaType: null, inlineText: false);
}
