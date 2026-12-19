import 'dart:convert';
import 'dart:io';
import 'dart:isolate';
import 'dart:typed_data';

import 'package:crypto/crypto.dart';
import 'package:path_provider/path_provider.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';

import '../net/iroh_transport_client.dart';

class HostCacheSnapshot {
  const HostCacheSnapshot({
    this.lastActiveSessionId,
    this.catalog,
    this.bots = const [],
    this.botSettings,
    this.groups = const [],
    this.modelAdmin,
    this.sessions = const {},
  });

  final String? lastActiveSessionId;
  final SessionCatalog? catalog;
  final List<BotSummaryView> bots;
  final BotGlobalSettingsView? botSettings;
  final List<GroupSummaryView> groups;
  final ModelAdminSnapshotView? modelAdmin;
  final Map<String, SessionStateView> sessions;
}

/// 每台配对 PC 主机独立的本地无库 JSON 缓存（最后活跃会话 ID、目录、Bot、群聊、模型与近期会话快照）。
/// - 断网 / 冷启动秒开立即恢复上次停驻会话，绝不闪现空白页；
/// - 配合后端 `?known_rev=` 实现零冗余差量校验与实时增量同步。
class HostCacheStore {
  HostCacheStore({this.overrideDir});

  final Directory? overrideDir;
  // 只预载上次活跃会话；其余会话按需读取，镜像页独立于内存淘汰。

  Directory? _root;
  Future<Directory?>? _rootFuture;
  final Map<String, Map<String, Object?>> _metaByHost = {};
  Future<void> _persistChain = Future<void>.value();
  int _pendingOps = 0;

  bool get isIdle => _pendingOps == 0;
  Future<void> flush() => _persistChain;

  static String _safeKey(String raw) {
    final clean = raw.trim().replaceAll(RegExp(r'[^a-zA-Z0-9._-]'), '_');
    return clean.isEmpty ? 'default' : clean;
  }

  Future<Directory?> _ensureRoot() async {
    if (_root != null) return _root;
    return _rootFuture ??= () async {
      try {
        final base = overrideDir ?? await getApplicationDocumentsDirectory();
        final dir = Directory(
          '${base.path}${Platform.pathSeparator}ziagent_mobile_cache',
        );
        if (!await dir.exists()) {
          await dir.create(recursive: true);
        }
        _root = dir;
        return dir;
      } catch (_) {
        return null;
      } finally {
        _rootFuture = null;
      }
    }();
  }

  Future<Directory?> _hostDir(String hostId, {bool create = false}) async {
    final root = await _ensureRoot();
    if (root == null) return null;
    final dir = Directory(
      '${root.path}${Platform.pathSeparator}${_safeKey(hostId)}',
    );
    if (create && !await dir.exists()) {
      await dir.create(recursive: true);
    }
    return dir;
  }

  Future<T> _enqueue<T>(Future<T> Function() fn) {
    _pendingOps++;
    final op = _persistChain.then((_) => fn()).whenComplete(() {
      _pendingOps--;
    });
    _persistChain = op.then<void>((_) {}, onError: (_) {});
    return op;
  }

  Future<HostCacheSnapshot?> loadHost(String hostId) async {
    if (hostId.trim().isEmpty) return null;
    try {
      final dir = await _hostDir(hostId);
      if (dir == null || !await dir.exists()) return null;
      final metaFile = File('${dir.path}${Platform.pathSeparator}host_meta.json');
      Map<String, Object?> meta = const {};
      if (await metaFile.exists()) {
        final decoded = jsonDecode(await metaFile.readAsString());
        if (decoded is Map) {
          meta = {
            for (final e in decoded.entries)
              if (e.key != null) e.key.toString(): e.value,
          };
          _metaByHost[hostId] = Map<String, Object?>.of(meta);
        }
      }

      final lastSidRaw = meta['last_active_session_id']?.toString().trim();
      final lastSid = (lastSidRaw != null &&
              lastSidRaw.isNotEmpty &&
              !_isTransientDraftId(lastSidRaw))
          ? lastSidRaw
          : null;

      final rawCatalog = meta['catalog'] is Map
          ? SessionCatalog.fromMap(meta['catalog'] as Map)
          : null;
      final catalog = rawCatalog == null ? null : _serverCatalog(rawCatalog);
      final bots = <BotSummaryView>[
        if (meta['bots'] is List)
          for (final item in meta['bots'] as List)
            if (item is Map) BotSummaryView.fromMap(item),
      ];
      final botSettings = meta['bot_settings'] is Map
          ? BotGlobalSettingsView.fromMap(meta['bot_settings'] as Map)
          : null;
      final groups = <GroupSummaryView>[
        if (meta['groups'] is List)
          for (final item in meta['groups'] as List)
            if (item is Map) GroupSummaryView.fromMap(item),
      ];
      final modelAdmin = meta['model_admin'] is Map
          ? ModelAdminSnapshotView.fromMap(meta['model_admin'] as Map)
          : null;

      final sessions = <String, SessionStateView>{};
      if (lastSid != null) {
        final lastView = await loadSession(hostId, lastSid);
        if (lastView != null) {
          sessions[lastSid] = lastView;
        }
      }


      if (lastSid == null &&
          catalog == null &&
          bots.isEmpty &&
          groups.isEmpty &&
          modelAdmin == null &&
          sessions.isEmpty) {
        return null;
      }

      return HostCacheSnapshot(
        lastActiveSessionId: lastSid,
        catalog: catalog,
        bots: bots,
        botSettings: botSettings,
        groups: groups,
        modelAdmin: modelAdmin,
        sessions: sessions,
      );
    } catch (_) {
      return null;
    }
  }

  Future<SessionStateView?> _readSessionFile(
    Directory hostDir,
    String sessionId,
  ) async {
    try {
      final f = File(
        '${hostDir.path}${Platform.pathSeparator}sessions${Platform.pathSeparator}${_safeKey(sessionId)}.json',
      );
      if (!await f.exists()) return null;
      final decoded = jsonDecode(await f.readAsString());
      if (decoded is Map) {
        final view = SessionStateView.fromFullView(decoded);
        return view.sessionId == sessionId ? view : null;
      }
    } catch (_) {}
    return null;
  }

  Future<SessionStateView?> loadSession(String hostId, String sessionId) async {
    if (hostId.trim().isEmpty || sessionId.trim().isEmpty) return null;
    final dir = await _hostDir(hostId);
    if (dir == null) return null;
    final live = await _readSessionFile(dir, sessionId);
    final history = _history(dir, sessionId);
    final index = File('${history.path}/index');
    try {
      if (!await index.exists()) { _versions[hostId]?.remove(sessionId); return live; }
      if (live != null && !(await index.lastModified()).isAfter(await File('${dir.path}/sessions/${_safeKey(sessionId)}.json').lastModified())) return live;
      final page = await _readPage(history, null);
      if (page != null) {
        return SessionStateView(sessionId: sessionId, sessionTitle: page.title,
          items: page.items, itemsOffset: page.offset, totalItems: page.total, serverItemsOffset: page.offset);
      }
    } catch (_) { _versions[hostId]?.remove(sessionId); }
    return live;
  }

  static bool _isTransientDraftId(String? sid) =>
      sid != null && (sid.startsWith('local_new_') || sid == '__pending_new_session__');

  static SessionCatalog _serverCatalog(SessionCatalog c) => c.copyWith(
    open: c.open.where((s) => !_isTransientDraftId(s.sessionId)).toList(),
    openUpdatedMs: Map.of(c.openUpdatedMs)..removeWhere((k, _) => _isTransientDraftId(k)),
  );

  Future<void> saveHostMeta(
    String hostId, {
    String? lastActiveSessionId,
    bool clearLastActive = false,
    SessionCatalog? catalog,
    List<BotSummaryView>? bots,
    BotGlobalSettingsView? botSettings,
    List<GroupSummaryView>? groups,
    ModelAdminSnapshotView? modelAdmin,
  }) {
    if (hostId.trim().isEmpty) return Future<void>.value();
    final meta = Map<String, Object?>.of(_metaByHost[hostId] ?? const {});
    if (clearLastActive) {
      meta.remove('last_active_session_id');
    } else if (lastActiveSessionId != null &&
        lastActiveSessionId.isNotEmpty &&
        !_isTransientDraftId(lastActiveSessionId)) {
      meta['last_active_session_id'] = lastActiveSessionId;
    }
    if (catalog != null) meta['catalog'] = _serverCatalog(catalog).toJson();
    if (bots != null) {
      meta['bots'] = [for (final b in bots) b.toJson()];
    }
    if (botSettings != null) meta['bot_settings'] = botSettings.toJson();
    if (groups != null) {
      meta['groups'] = [for (final g in groups) g.toJson()];
    }
    if (modelAdmin != null) meta['model_admin'] = modelAdmin.toJson();
    meta['updated_at_ms'] = DateTime.now().millisecondsSinceEpoch;
    _metaByHost[hostId] = meta;


    return _enqueue(() async {
      try {
        final dir = await _hostDir(hostId, create: true);
        if (dir == null) return;
        if (identical(meta, _metaByHost[hostId])) await _atomic(File('${dir.path}/host_meta.json'), await _encodeMeta(meta));
      } catch (_) {}
    });
  }

  static Future<Uint8List> _encodeMeta(Map<String,Object?> meta) => Isolate.run(() => utf8.encode(jsonEncode(meta)));

  static Future<void> _atomic(File file, List<int> bytes) async {
    final tmp = File('${file.path}.tmp');
    await tmp.writeAsBytes(bytes, flush: true);
    await tmp.rename(file.path);
  }

  static Directory _history(Directory dir, String sid) => Directory('${dir.path}/history/${sha256.convert(utf8.encode(sid))}');

  static Future<({String title, int offset, int total, List<DisplayItem> items})?> _readPage(Directory dir, int? before) async {
    final index = File('${dir.path}/index');
    if (!await index.exists()) return null;
    final meta = jsonDecode(await index.readAsString()) as Map;
    final pages = meta['pages'] as List;
    if (pages.isEmpty) {
      return before == null ? (title: meta['title'] as String, offset: 0, total: 0, items: <DisplayItem>[]) : null;
    }
    final total = pages.last[0] as int;
    final end = before ?? total;
    if (end > total || end <= 0) return null;
    var offset = 0;
    for (final page in pages) {
      final stop = page[0] as int;
      if (stop < end) { offset = stop; continue; }
      final keys = (page[1] as List).cast<String>();
      final items = await _decodePage(dir.path, keys);
      if (items.length != stop - offset) throw const FormatException('历史页长度错误');
      return (title: meta['title'] as String, offset: offset, total: total, items: items.sublist(0, end - offset));
    }
    return null;
  }

  static Future<List<DisplayItem>> _decodePage(String dir, List<String> keys) => Isolate.run(() {
    final bytes = BytesBuilder(copy: false);
    for (final key in keys) {
      if (!_hash.hasMatch(key)) throw const FormatException('无效分块');
      final f = File('$dir/$key');
      final part = f.readAsBytesSync();
      if (sha256.convert(part).toString() != key) {
        f.deleteSync();
        throw const FormatException('缓存校验失败');
      }
      bytes.add(part);
    }
    final raw = jsonDecode(utf8.decode(gzip.decode(bytes.takeBytes()))) as List;
    return [for (final item in raw) DisplayItem.fromMap(item as Map)];
  });

  Future<({int itemsOffset, int totalItems, List<DisplayItem> items})?> earlier(String host, SessionStateView view) async {
    try {
      final dir = await _hostDir(host);
      if (dir == null) return null;
      final history = _history(dir, view.sessionId);
      final page = await _readPage(history, view.itemsOffset);
      if (page == null || page.total != view.totalItems) return null;
      // Same length can still mean edit/rewind: check the first overlapping item.
      if (view.items.isNotEmpty) {
        final edge = await _readPage(history, view.itemsOffset + 1);
        final a = edge?.items.last, b = view.items.first;
        if (a == null || a.kind != b.kind || a.messageId != b.messageId || a.text != b.text || a.callId != b.callId) return null;
      }
      return (itemsOffset: page.offset, totalItems: page.total, items: page.items);
    } catch (_) { _versions[host]?.remove(view.sessionId); return null; }
  }

  // The atomically published page indexes are the commit record, including older installs.
  final _versions = <String, Map<String,String?>>{};
  static Future<Map<String,String?>> _committed(Directory base, List<String> ids) => Isolate.run(() {
    final stamps = <String,String?>{for (final id in ids) id:null};
    for (final id in ids) {
      final dir = _history(base, id);
      final index = File('${dir.path}/index');
      if (!index.existsSync()) continue;
      try {
        final old = jsonDecode(index.readAsStringSync()) as Map;
        if ((old['pages'] as List).every((p) => (p[1] as List).every((k) => _hash.hasMatch(k) && File('${dir.path}/$k').existsSync()))) {
          stamps[id] = old['stamp'] as String;
        }
      } catch (_) {}
    }
    return stamps;
  });

  Future<List<String>> pendingHistory(String host, Iterable<String> sessions, IrohTransportClient client) async {
    final ids = sessions.toList();
    final base = await _hostDir(host);
    if (base == null || ids.isEmpty) return ids;
    final versions = _versions[host] ??= {};
    final unseen = ids.where((id) => !versions.containsKey(id)).toList();
    if (unseen.isNotEmpty) versions.addAll(await _committed(base, unseen));
    final known = {for (final id in ids) if (versions[id] != null) id: versions[id]!};
    final changed = await client.historyChanges(host, known);
    return ids.where((id) => !known.containsKey(id) || changed.contains(id)).toList();
  }

  static final _hash = RegExp(r'^[a-f0-9]{64}$');
  Future<void> syncHistory(String host, String sid, String title, IrohTransportClient client, bool Function() active) async {
    final base = await _hostDir(host);
    if (base == null) throw StateError('本地目录不可用');
    final dir = _history(base, sid);
    final index = File('${dir.path}/index');
    String? known;
    final committed = <String>{};
    final files = <String, File>{};
    if (await dir.exists()) {
      await for (final f in dir.list()) {
        if (f is File) files[f.uri.pathSegments.last] = f;
      }
      try {
        final old = jsonDecode(await index.readAsString()) as Map;
        for (final p in old['pages'] as List) {
          committed.addAll((p[1] as List).cast<String>());
        }
        if (committed.every(files.containsKey)) known = old['stamp'] as String;
      } catch (_) {}
    }
    if (!active()) return;
    final meta = await client.historyManifest(host, sid, known).timeout(const Duration(seconds: 25));
    if (meta['unchanged'] == true && known != null) { _versions[host]?[sid] = known; return; }
    final pages = meta['pages'] as List;
    final stamp = meta['stamp'] as String;
    final keys = <String>{};
    var end = 0;
    for (final p in pages) {
      if (p[0] <= end || p[0] - end > 48 || (p[1] as List).isEmpty) throw const FormatException('历史分页不连续');
      end = p[0] as int;
      keys.addAll((p[1] as List).cast<String>());
    }
    if (!keys.every(_hash.hasMatch)) throw const FormatException('无效页面校验码');
    // 已提交的块在首次落盘与每次读取时校验；重连只复核中断后未提交的块。
    Future<void> pull(String key) async {
      if (!active()) return;
      final existing = files[key];
      if (existing != null && (committed.contains(key) || sha256.convert(await existing.readAsBytes()).toString() == key)) return;
      final bytes = await client.historyPart(host, sid, key).timeout(const Duration(seconds: 20));
      if (bytes.length > 262144 || sha256.convert(bytes).toString() != key) throw const FormatException('分块校验失败');
      await _enqueue(() async {
        if (!active()) return;
        await dir.create(recursive: true);
        await _atomic(File('${dir.path}/$key'), bytes);
      });
    }
    // 两条下载流共享连接，保留普通请求池容量给首屏和翻页。
    final queue = keys.toList();
    Future<void> pump() async {
      while (active() && queue.isNotEmpty) {
        await pull(queue.removeLast());
      }
    }
    await Future.wait([pump(), pump()]);
    // Publish only after every part has been verified. Keep the previous generation on interruption.
    await _enqueue(() async {
      if (!active()) return;
      await dir.create(recursive: true);
      await _atomic(index, utf8.encode(jsonEncode({'stamp':stamp, 'pages':pages, 'title':title})));
      _versions[host]?[sid] = stamp;
      for (final key in files.keys.where((k) => _hash.hasMatch(k) && !keys.contains(k))) {
        await files[key]!.delete();
      }
    });
  }

  Future<void> saveSession(String hostId, SessionStateView view) {
    if (hostId.trim().isEmpty ||
        view.sessionId.trim().isEmpty ||
        _isTransientDraftId(view.sessionId)) {
      return Future<void>.value();
    }
    final payloadMap = view.trimItemsToTail(60, preserveActiveRun: false).toJson();
    final sid = view.sessionId;
    return _enqueue(() async {
      try {
        final dir = await _hostDir(hostId, create: true);
        if (dir == null) return;
        final sessDir = Directory('${dir.path}${Platform.pathSeparator}sessions');
        if (!await sessDir.exists()) {
          await sessDir.create(recursive: true);
        }
        final encoded = view.items.length > 24
            ? await Isolate.run(() => jsonEncode(payloadMap))
            : jsonEncode(payloadMap);
        final target = File(
          '${sessDir.path}${Platform.pathSeparator}${_safeKey(sid)}.json',
        );
        await _atomic(target, utf8.encode(encoded));
      } catch (_) {}
    });
  }

  Future<void> removeSession(String hostId, String sessionId) {
    if (hostId.trim().isEmpty || sessionId.trim().isEmpty) {
      return Future<void>.value();
    }
    return _enqueue(() async {
      try {
        final dir = await _hostDir(hostId);
        if (dir == null) return;
        final target = File(
          '${dir.path}${Platform.pathSeparator}sessions${Platform.pathSeparator}${_safeKey(sessionId)}.json',
        );
        if (await target.exists()) await target.delete();
        _versions[hostId]?.remove(sessionId);
        final history = _history(dir, sessionId);
        if (await history.exists()) await history.delete(recursive: true);
      } catch (_) {}
    });
  }

  Future<void> removeHost(String hostId) {
    if (hostId.trim().isEmpty) return Future<void>.value();
    _metaByHost.remove(hostId);
    _versions.remove(hostId);
    return _enqueue(() async {
      try {
        final dir = await _hostDir(hostId);
        if (dir != null && await dir.exists()) {
          await dir.delete(recursive: true);
        }
      } catch (_) {}
    });
  }
}
