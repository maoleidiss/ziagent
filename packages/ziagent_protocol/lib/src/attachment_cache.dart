import 'dart:typed_data';

import 'models.dart';

/// 跨端共享的用户附件字节 LRU + 单飞去重缓存（桌面端与手机端共用，零平台依赖）。
class ZiAttachmentBytesCache {
  ZiAttachmentBytesCache({this.maxEntries = 24, this.maxBytes = 16 * 1024 * 1024});

  final int maxEntries, maxBytes;
  final Map<String, Uint8List> _cache = {};
  int _cacheBytes = 0;
  final Map<String, Future<Uint8List?>> _pending = {};

  static String cacheKey(DisplayAttachment att) {
    final sha = att.artifact?.sha256 ?? '';
    if (sha.isNotEmpty) return 'sha:$sha';
    final id = att.artifact?.id ?? '';
    if (id.isNotEmpty) return 'id:$id';
    final uri = att.uri?.trim() ?? '';
    return uri.isNotEmpty ? 'uri:$uri' : '';
  }

  void put(String key, Uint8List bytes) {
    if (key.isEmpty || bytes.isEmpty) return;
    final prev = _cache.remove(key);
    if (prev != null) _cacheBytes -= prev.length;
    _cache[key] = bytes;
    _cacheBytes += bytes.length;
    while (_cache.length > maxEntries || (_cacheBytes > maxBytes && _cache.length > 1)) {
      final oldestKey = _cache.keys.first;
      final removed = _cache.remove(oldestKey);
      if (removed != null) _cacheBytes -= removed.length;
    }
  }

  Uint8List? getSync(DisplayAttachment att) {
    final key = cacheKey(att);
    if (key.isEmpty) return null;
    final hit = _cache.remove(key);
    if (hit != null) _cache[key] = hit;
    return hit;
  }

  Future<Uint8List?> loadSingleFlight(
    DisplayAttachment att,
    Future<Uint8List?> Function() loader,
  ) {
    final hit = getSync(att);
    if (hit != null) return Future.value(hit);
    final key = cacheKey(att);
    final inflight = key.isNotEmpty ? _pending[key] : null;
    if (inflight != null) return inflight;
    var settled = false;
    final future = () async {
      try {
        final bytes = await loader();
        if (bytes != null && bytes.isNotEmpty && key.isNotEmpty) {
          put(key, bytes);
        }
        return (bytes != null && bytes.isNotEmpty) ? bytes : null;
      } finally {
        settled = true;
        if (key.isNotEmpty) _pending.remove(key);
      }
    }();
    if (!settled && key.isNotEmpty) _pending[key] = future;
    return future;
  }

  void trimTo({int maxKeepEntries = 8, int maxKeepBytes = 4 * 1024 * 1024}) {
    while (_cache.length > maxKeepEntries || (_cacheBytes > maxKeepBytes && _cache.isNotEmpty)) {
      final oldestKey = _cache.keys.first;
      final removed = _cache.remove(oldestKey);
      if (removed != null) _cacheBytes -= removed.length;
    }
  }

  int get entryCount => _cache.length;
  int get currentBytes => _cacheBytes;

  void clear() {
    _cache.clear();
    _cacheBytes = 0;
  }
}
