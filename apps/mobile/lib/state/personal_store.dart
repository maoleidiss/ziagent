import 'dart:convert';
import 'dart:io';
import 'dart:isolate';
import 'dart:typed_data';

import 'package:crypto/crypto.dart' as crypto;
import 'package:path_provider/path_provider.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';

import '../net/iroh_transport_client.dart';

/// 手机端本地无库 JSONL 存储与增量游标同步引擎（动态/笔记/画像/媒体分片 Outbox）：
/// - 离线可读可写，零数据库依赖；
/// - 联网后按游标增量拉取 + 推送待同步 Op + `256 KiB` 分片上传本地媒体；
/// - 原文完整留存，仅对「发帖」自动触发 PC 端 ~1 分钟拟人化回复，「笔记」静默分类永不刷屏回复。
class PersonalLocalStore {
  PersonalLocalStore({this.overrideDir});

  final Directory? overrideDir;

  Directory? _root;
  final Map<String, MomentPostView> _posts = {};
  final Map<String, PersonalNoteView> _notes = {};
  final List<Map<String, Object?>> _outbox = [];
  PersonalProfileView _profile = const PersonalProfileView();
  int _cursorSeq = 0;
  final Map<String, int> _hostCursors = {};
  final Map<String, Set<String>> _outboxHostAcks = {};
  int _seqSeed = 0;
  String _deviceId = 'mobile_local';
  Map<String, Object?> _prefs = {};
  Future<void> _persistChain = Future<void>.value();

  Map<String, Object?> get prefs => Map.unmodifiable(_prefs);

  List<MomentPostView>? _cachedPosts;
  List<PersonalNoteView>? _cachedNotes;

  List<MomentPostView> get posts => _cachedPosts ??= List.unmodifiable(
        _posts.values.where((p) => !p.deleted).toList()
          ..sort((a, b) => b.createdAtMs.compareTo(a.createdAtMs)),
      );

  List<PersonalNoteView> get notes => _cachedNotes ??= List.unmodifiable(
        _notes.values.where((n) => !n.deleted).toList()
          ..sort((a, b) => a.pinned != b.pinned
              ? (a.pinned ? -1 : 1)
              : b.updatedAtMs.compareTo(a.updatedAtMs)),
      );

  PersonalProfileView get profile => _profile;
  int get cursorSeq => _cursorSeq;
  int cursorForHost(String hostId) => _hostCursors[hostId] ?? 0;
  int get pendingOutboxCount => _outbox.length;

  void setDeviceId(String id) {
    if (id.trim().isNotEmpty) _deviceId = id.trim();
  }

  Future<Directory> _ensureRoot() async {
    if (_root != null) return _root!;
    final base = overrideDir ?? await getApplicationDocumentsDirectory();
    final dir = Directory('${base.path}${Platform.pathSeparator}ziagent_personal');
    if (!await dir.exists()) await dir.create(recursive: true);
    final blobs = Directory('${dir.path}${Platform.pathSeparator}blobs');
    if (!await blobs.exists()) await blobs.create(recursive: true);
    _root = dir;
    return dir;
  }

  String _nextId(String prefix) {
    _seqSeed++;
    final ms = DateTime.now().millisecondsSinceEpoch;
    return '${prefix}_${ms.toRadixString(36)}_$_seqSeed';
  }

  Future<void> load() async {
    final dir = await _ensureRoot();
    _posts.clear();
    _notes.clear();
    _cachedPosts = null;
    _cachedNotes = null;
    _outbox.clear();
    _hostCursors.clear();
    _outboxHostAcks.clear();

    final postsFile = File('${dir.path}${Platform.pathSeparator}moments.jsonl');
    if (await postsFile.exists()) {
      for (final line in await postsFile.readAsLines()) {
        final t = line.trim();
        if (t.isEmpty) continue;
        try {
          final m = jsonDecode(t);
          if (m is Map) {
            final p = MomentPostView.fromMap(m);
            if (p.id.isNotEmpty) _posts[p.id] = p;
          }
        } catch (_) {}
      }
    }

    final notesFile = File('${dir.path}${Platform.pathSeparator}notes.jsonl');
    if (await notesFile.exists()) {
      for (final line in await notesFile.readAsLines()) {
        final t = line.trim();
        if (t.isEmpty) continue;
        try {
          final m = jsonDecode(t);
          if (m is Map) {
            final n = PersonalNoteView.fromMap(m);
            if (n.id.isNotEmpty) _notes[n.id] = n;
          }
        } catch (_) {}
      }
    }

    final outboxFile = File('${dir.path}${Platform.pathSeparator}outbox_ops.jsonl');
    if (await outboxFile.exists()) {
      for (final line in await outboxFile.readAsLines()) {
        final t = line.trim();
        if (t.isEmpty) continue;
        try {
          final m = jsonDecode(t);
          if (m is Map) _outbox.add(m.cast<String, Object?>());
        } catch (_) {}
      }
    }

    final metaFile = File('${dir.path}${Platform.pathSeparator}sync_meta.json');
    if (await metaFile.exists()) {
      try {
        final m = jsonDecode(await metaFile.readAsString());
        if (m is Map) {
          _cursorSeq = m['cursor_seq'] is num ? (m['cursor_seq'] as num).toInt() : 0;
          if (m['host_cursors'] is Map) {
            for (final entry in (m['host_cursors'] as Map).entries) {
              final k = entry.key?.toString() ?? '';
              final v = entry.value;
              if (k.isNotEmpty && v is num) {
                _hostCursors[k] = v.toInt();
              }
            }
          }
          if (m['outbox_acks'] is Map) {
            for (final entry in (m['outbox_acks'] as Map).entries) {
              final opId = entry.key?.toString() ?? '';
              if (opId.isNotEmpty && entry.value is List) {
                _outboxHostAcks[opId] = {
                  for (final h in entry.value as List)
                    if (h != null && h.toString().isNotEmpty) h.toString(),
                };
              }
            }
          }
          if (m['profile'] is Map) {
            _profile = PersonalProfileView.fromMap(m['profile'] as Map);
          }
        }
      } catch (_) {}
    }

    final prefsFile = File('${dir.path}${Platform.pathSeparator}prefs.json');
    if (await prefsFile.exists()) {
      try {
        final decoded = jsonDecode(await prefsFile.readAsString());
        if (decoded is Map) {
          _prefs = {
            for (final e in decoded.entries)
              if (e.key != null) e.key.toString(): e.value,
          };
        }
      } catch (_) {}
    }
  }

  Future<void> savePrefs(Map<String, Object?> next) {
    _prefs = Map<String, Object?>.of(next);
    return _persistDirty(prefs: true);
  }

  Future<void> _persistDirty({
    bool posts = false,
    bool notes = false,
    bool outbox = false,
    bool meta = false,
    bool prefs = false,
  }) {
    if (posts) _cachedPosts = null;
    if (notes) _cachedNotes = null;
    if (!posts && !notes && !outbox && !meta && !prefs) return _persistChain;
    final op = _persistChain.then((_) async {
      final dir = await _ensureRoot();
      if (posts) {
        final postsBuf = StringBuffer();
        for (final p in _posts.values) {
          postsBuf.writeln(jsonEncode(p.toJson()));
        }
        await File('${dir.path}${Platform.pathSeparator}moments.jsonl')
            .writeAsString(postsBuf.toString());
      }
      if (notes) {
        final notesBuf = StringBuffer();
        for (final n in _notes.values) {
          notesBuf.writeln(jsonEncode(n.toJson()));
        }
        await File('${dir.path}${Platform.pathSeparator}notes.jsonl')
            .writeAsString(notesBuf.toString());
      }
      if (outbox) {
        final outBuf = StringBuffer();
        for (final opItem in _outbox) {
          outBuf.writeln(jsonEncode(opItem));
        }
        await File('${dir.path}${Platform.pathSeparator}outbox_ops.jsonl')
            .writeAsString(outBuf.toString());
      }
      if (meta) {
        await File('${dir.path}${Platform.pathSeparator}sync_meta.json')
            .writeAsString(
          jsonEncode({
            'cursor_seq': _cursorSeq,
            'host_cursors': _hostCursors,
            'outbox_acks': {
              for (final e in _outboxHostAcks.entries) e.key: e.value.toList(),
            },
            'profile': _profile.toJson(),
          }),
        );
      }
      if (prefs) {
        await File('${dir.path}${Platform.pathSeparator}prefs.json')
            .writeAsString(jsonEncode(_prefs));
      }
    });
    _persistChain = op.catchError((_) {});
    return op;
  }

  Future<MomentMediaView> stageLocalMedia({
    required Uint8List bytes,
    required String kind,
    String mime = 'image/jpeg',
    int width = 0,
    int height = 0,
  }) async {
    final dir = await _ensureRoot();
    final sha = bytes.length > 16384
        ? await Isolate.run(() => crypto.sha256.convert(bytes).toString())
        : crypto.sha256.convert(bytes).toString();
    final f = File('${dir.path}${Platform.pathSeparator}blobs${Platform.pathSeparator}$sha');
    if (!await f.exists()) {
      await f.writeAsBytes(bytes, flush: true);
    }
    return MomentMediaView(
      sha256: sha,
      kind: kind,
      mime: mime,
      bytes: bytes.length,
      width: width,
      height: height,
      hasFullBlob: true,
    );
  }

  Future<File?> localBlobFile(String sha256) async {
    if (sha256.isEmpty) return null;
    final dir = await _ensureRoot();
    final f = File('${dir.path}${Platform.pathSeparator}blobs${Platform.pathSeparator}$sha256');
    return await f.exists() ? f : null;
  }

  static String normalizeTagName(String raw) {
    final clean = raw
        .trim()
        .replaceFirst(RegExp(r'^#+'), '')
        .replaceAll(RegExp(r'\s+'), '-');
    return clean.length > 18 ? clean.substring(0, 18) : clean;
  }

  static List<String> extractInlineHashtags(String raw) {
    final out = <String>[];
    final seen = <String>{};
    for (final m in RegExp(r'#([\p{L}\p{N}_-]{1,24})', unicode: true).allMatches(raw)) {
      final t = m.group(1)!.trim();
      final k = t.toLowerCase();
      if (t.isNotEmpty && seen.add(k)) out.add(t);
    }
    return out;
  }

  static List<String> autoExtractTagsFromText(String text) {
    final tags = <String>[];
    void add(String raw) {
      final clean = normalizeTagName(raw);
      if (clean.isNotEmpty &&
          !tags.any((t) => t.toLowerCase() == clean.toLowerCase())) {
        tags.add(clean);
      }
    }

    for (final h in extractInlineHashtags(text)) {
      add(h);
    }
    final lower = text.toLowerCase();
    if (RegExp(r'traktor|usb|512b|屏幕|cnc|电池|焊|pd|硬件|rgb565').hasMatch(lower)) {
      add('硬件打样');
    }
    if (RegExp(r'ziagent|rust|flutter|code|代码|bug|动态|切页|交互|笔记|主题|ui|bot')
        .hasMatch(lower)) {
      add('开发');
    }
    if (RegExp(r'采买|待办|清单|周末|记得|明天|预约|端口').hasMatch(lower)) {
      add('待办备忘');
    }
    if (RegExp(r'设计|规范|规则|方案|草图|灵感|想法|点子').hasMatch(lower)) {
      add('灵感规则');
    }
    if (RegExp(r'咖啡|吃|晚饭|散步|日常').hasMatch(lower)) {
      add('日常');
    }
    if (RegExp(r'累|开心|烦|治愈|心情').hasMatch(lower)) {
      add('心情');
    }
    if (tags.isEmpty) add('日常随记');
    return tags.take(4).toList();
  }

  static List<String> inferAutoTags(String text, String category) {
    final lower = text.toLowerCase();
    final out = <String>[];
    void add(String s) {
      if (!out.contains(s)) out.add(s);
    }

    if (category == 'tech' ||
        category == '硬件与参数' ||
        lower.contains('rust') ||
        lower.contains('flutter') ||
        lower.contains('code') ||
        lower.contains('代码') ||
        lower.contains('bug')) {
      add('开发');
    }
    if (lower.contains('咖啡') || lower.contains('吃') || lower.contains('晚饭') || lower.contains('散步')) {
      add('日常');
    }
    if (lower.contains('灵感') || lower.contains('想法') || lower.contains('点子') || lower.contains('设计')) {
      add('灵感');
    }
    if (lower.contains('累') || lower.contains('开心') || lower.contains('烦') || lower.contains('治愈')) {
      add('心情');
    }
    if (out.isEmpty) add((category == 'idea' || category == '灵感规则') ? '思考' : '生活');
    return out;
  }

  void _enqueueOp(String kind, Map<String, Object?> payload) {
    _outbox.add({
      'op_id': _nextId('op'),
      'device_id': _deviceId,
      'ts_ms': DateTime.now().millisecondsSinceEpoch,
      'kind': kind,
      ...payload,
    });
  }

  Future<MomentPostView> createPost({
    required String text,
    List<String> tags = const [],
    List<MomentMediaView> media = const [],
    String category = 'life',
  }) async {
    final now = DateTime.now().millisecondsSinceEpoch;
    final combinedTags = <String>[
      ...tags,
      for (final h in extractInlineHashtags(text))
        if (!tags.any((t) => t.toLowerCase() == h.toLowerCase())) h,
    ];
    final post = MomentPostView(
      id: _nextId('post'),
      text: text, // 原文完整留存，绝不改写删节
      media: media,
      tags: combinedTags,
      autoTags: inferAutoTags(text, category),
      category: category,
      liked: false,
      replies: const [],
      createdAtMs: now,
      updatedAtMs: now,
      rev: 1,
    );
    _posts[post.id] = post;
    _enqueueOp('upsert_post', {'post': post.toJson()});
    await _persistDirty(posts: true, outbox: true);
    return post;
  }

  Future<void> togglePostLike(String postId) async {
    final cur = _posts[postId];
    if (cur == null) return;
    final nextLiked = !cur.liked;
    _posts[postId] = cur.copyWith(
      liked: nextLiked,
      updatedAtMs: DateTime.now().millisecondsSinceEpoch,
      rev: cur.rev + 1,
    );
    _enqueueOp('toggle_post_like', {'post_id': postId, 'liked': nextLiked});
    await _persistDirty(posts: true, outbox: true);
  }

  Future<void> appendUserReply(String postId, String text, {String? replyToId}) async {
    final cur = _posts[postId];
    final clean = text.trim();
    if (cur == null || clean.isEmpty) return;
    final now = DateTime.now().millisecondsSinceEpoch;
    final reply = MomentReplyView(
      id: _nextId('rep'),
      authorKind: 'user',
      authorName: _profile.nickname.isNotEmpty ? _profile.nickname : '我',
      text: clean,
      createdAtMs: now,
      replyToId: replyToId,
    );
    _posts[postId] = cur.copyWith(
      replies: [...cur.replies, reply],
      updatedAtMs: now,
      rev: cur.rev + 1,
    );
    _enqueueOp('append_reply', {'post_id': postId, 'reply': reply.toJson()});
    await _persistDirty(posts: true, outbox: true);
  }

  Future<void> deletePost(String postId) async {
    final cur = _posts[postId];
    if (cur == null) return;
    _posts[postId] = cur.copyWith(
      deleted: true,
      updatedAtMs: DateTime.now().millisecondsSinceEpoch,
      rev: cur.rev + 1,
    );
    _enqueueOp('delete_post', {'post_id': postId});
    await _persistDirty(posts: true, outbox: true);
  }

  Future<PersonalNoteView> upsertNote({
    String? id,
    String title = '',
    required String body,
    String category = '生活备忘',
    List<String> tags = const [],
    List<MomentMediaView> media = const [],
    bool replaceMedia = false,
    bool? pinned,
  }) async {
    final now = DateTime.now().millisecondsSinceEpoch;
    final existing = id != null ? _notes[id] : null;
    final combinedTags = <String>[
      ...tags,
      for (final h in extractInlineHashtags('$title $body'))
        if (!tags.any((t) => t.toLowerCase() == h.toLowerCase())) h,
    ];
    final note = PersonalNoteView(
      id: existing?.id ?? id ?? _nextId('note'),
      title: title,
      body: body, // 笔记正文同样 100% 原样保留
      category: category,
      tags: combinedTags,
      autoTags: inferAutoTags('$title $body', category),
      media: replaceMedia
          ? media
          : (media.isNotEmpty ? media : (existing?.media ?? const [])),
      pinned: pinned ?? existing?.pinned ?? false,
      createdAtMs: existing?.createdAtMs ?? now,
      updatedAtMs: now,
      rev: (existing?.rev ?? 0) + 1,
    );
    _notes[note.id] = note;
    _enqueueOp('upsert_note', {'note': note.toJson()});
    await _persistDirty(notes: true, outbox: true);
    return note;
  }

  Future<void> toggleNotePin(String noteId) async {
    final cur = _notes[noteId];
    if (cur == null) return;
    final next = cur.copyWith(
      pinned: !cur.pinned,
      updatedAtMs: DateTime.now().millisecondsSinceEpoch,
      rev: cur.rev + 1,
    );
    _notes[noteId] = next;
    _enqueueOp('upsert_note', {'note': next.toJson()});
    await _persistDirty(notes: true, outbox: true);
  }

  Future<void> updatePostTags(String postId, List<String> tags) async {
    final cur = _posts[postId];
    if (cur == null) return;
    final clean = <String>[];
    final seen = <String>{};
    for (final t in tags) {
      final s = t.trim().replaceFirst(RegExp(r'^#+'), '');
      if (s.isNotEmpty && seen.add(s.toLowerCase())) clean.add(s);
    }
    final next = cur.copyWith(
      tags: clean,
      autoTags: const [],
      updatedAtMs: DateTime.now().millisecondsSinceEpoch,
      rev: cur.rev + 1,
    );
    _posts[postId] = next;
    _enqueueOp('upsert_post', {'post': next.toJson()});
    await _persistDirty(posts: true, outbox: true);
  }

  Future<void> updateNoteTags(
    String noteId, {
    required List<String> tags,
    String? category,
  }) async {
    final cur = _notes[noteId];
    if (cur == null) return;
    final clean = <String>[];
    final seen = <String>{};
    for (final t in tags) {
      final s = t.trim().replaceFirst(RegExp(r'^#+'), '');
      if (s.isNotEmpty && seen.add(s.toLowerCase())) clean.add(s);
    }
    final next = cur.copyWith(
      tags: clean,
      autoTags: const [],
      category: category ?? cur.category,
      updatedAtMs: DateTime.now().millisecondsSinceEpoch,
      rev: cur.rev + 1,
    );
    _notes[noteId] = next;
    _enqueueOp('upsert_note', {'note': next.toJson()});
    await _persistDirty(notes: true, outbox: true);
  }

  Future<void> deleteNote(String noteId) async {
    final cur = _notes[noteId];
    if (cur == null) return;
    _notes[noteId] = cur.copyWith(
      deleted: true,
      updatedAtMs: DateTime.now().millisecondsSinceEpoch,
      rev: cur.rev + 1,
    );
    _enqueueOp('delete_note', {'note_id': noteId});
    await _persistDirty(notes: true, outbox: true);
  }

  Future<void> updateProfileLocal(PersonalProfileView next) async {
    _profile = next;
    _enqueueOp('update_profile', {'profile': next.toJson()});
    await _persistDirty(outbox: true, meta: true);
  }

  /// 处理来自 `iroh` 推送流的单条 `PersonalPushEvent`（如 ~1 分钟后到来的 AI 评论）。
  Future<bool> applyPushEvent(Map<Object?, Object?> ev) async {
    final kind = (ev['kind'] ?? '').toString();
    var dirtyPosts = false;
    var dirtyNotes = false;
    var dirtyMeta = false;
    switch (kind) {
      case 'moment_upserted':
        if (ev['post'] is Map) {
          _mergePost(MomentPostView.fromMap(ev['post'] as Map));
          dirtyPosts = true;
        }
      case 'moment_replied':
        final postId = (ev['post_id'] ?? '').toString();
        final replyMap = ev['reply'];
        if (postId.isNotEmpty && replyMap is Map && _posts.containsKey(postId)) {
          final rep = MomentReplyView.fromMap(replyMap);
          final cur = _posts[postId]!;
          if (!cur.replies.any((r) => r.id == rep.id)) {
            _posts[postId] = cur.copyWith(
              replies: [...cur.replies, rep],
              updatedAtMs: rep.createdAtMs,
            );
            dirtyPosts = true;
          }
        }
      case 'note_upserted':
        if (ev['note'] is Map) {
          _mergeNote(PersonalNoteView.fromMap(ev['note'] as Map));
          dirtyNotes = true;
        }
      case 'profile_updated':
        if (ev['profile'] is Map) {
          _profile = PersonalProfileView.fromMap(ev['profile'] as Map);
          dirtyMeta = true;
        }
    }
    final changed = dirtyPosts || dirtyNotes || dirtyMeta;
    if (changed) {
      await _persistDirty(posts: dirtyPosts, notes: dirtyNotes, meta: dirtyMeta);
    }
    return changed;
  }

  void _mergePost(MomentPostView incoming) {
    final existing = _posts[incoming.id];
    if (existing == null) {
      _posts[incoming.id] = incoming;
      return;
    }
    final mergedReplies = <String, MomentReplyView>{
      for (final r in existing.replies) r.id: r,
      for (final r in incoming.replies) r.id: r,
    }.values.toList()
      ..sort((a, b) => a.createdAtMs.compareTo(b.createdAtMs));
    final winner = (incoming.rev > existing.rev ||
            (incoming.rev == existing.rev && !existing.deleted && incoming.deleted))
        ? incoming
        : existing;
    _posts[incoming.id] = winner.copyWith(replies: mergedReplies);
  }

  void _mergeNote(PersonalNoteView incoming) {
    final existing = _notes[incoming.id];
    if (existing == null ||
        incoming.rev > existing.rev ||
        (incoming.rev == existing.rev && !existing.deleted && incoming.deleted)) {
      _notes[incoming.id] = incoming;
    }
  }

  void _applyRemoteOp(Map<Object?, Object?> op) {
    final kind = (op['kind'] ?? '').toString();
    switch (kind) {
      case 'upsert_post':
        if (op['post'] is Map) _mergePost(MomentPostView.fromMap(op['post'] as Map));
      case 'delete_post':
        final id = (op['post_id'] ?? '').toString();
        final cur = _posts[id];
        if (cur != null) _posts[id] = cur.copyWith(deleted: true);
      case 'append_reply':
        final id = (op['post_id'] ?? '').toString();
        if (op['reply'] is Map && _posts.containsKey(id)) {
          final rep = MomentReplyView.fromMap(op['reply'] as Map);
          final cur = _posts[id]!;
          if (!cur.replies.any((r) => r.id == rep.id)) {
            _posts[id] = cur.copyWith(
                replies: [...cur.replies, rep], updatedAtMs: rep.createdAtMs);
          }
        }
      case 'toggle_post_like':
        final id = (op['post_id'] ?? '').toString();
        final cur = _posts[id];
        if (cur != null) {
          _posts[id] = cur.copyWith(liked: op['liked'] == true);
        }
      case 'upsert_note':
        if (op['note'] is Map) _mergeNote(PersonalNoteView.fromMap(op['note'] as Map));
      case 'delete_note':
        final id = (op['note_id'] ?? '').toString();
        final cur = _notes[id];
        if (cur != null) _notes[id] = cur.copyWith(deleted: true);
      case 'update_profile':
        if (op['profile'] is Map) {
          _profile = PersonalProfileView.fromMap(op['profile'] as Map);
        }
    }
  }

  /// 双端游标增量对账（支持单机默认游标与多 PC 独立节点游标）：
  /// 1) 媒体 256 KiB 分片补传 2) Outbox 分批推送并按主机记录确认 3) 按目标主机独立游标增量拉取。
  Future<void> reconcile(
    IrohTransportClient client, {
    String? hostId,
    List<String> allHostIds = const [],
  }) async {
    final hashes = <String>{};
    for (final p in _posts.values) {
      for (final m in p.media) {
        if (m.sha256.isNotEmpty) hashes.add(m.sha256);
      }
    }
    for (final n in _notes.values) {
      for (final m in n.media) {
        if (m.sha256.isNotEmpty) hashes.add(m.sha256);
      }
    }
    if (hashes.isNotEmpty) {
      final missing = await client.checkMissingBlobs(hashes.toList(), hostId: hostId);
      for (final sha in missing) {
        final f = await localBlobFile(sha);
        if (f != null) {
          await client.uploadBlobFileChunked(sha, f, hostId: hostId);
        }
      }
    }

    final hostKey = (hostId != null && hostId.isNotEmpty) ? hostId : 'default';
    var hadOutboxWork = false;
    if (_outbox.isNotEmpty) {
      hadOutboxWork = true;
      final pendingForHost = [
        for (final op in _outbox)
          if (!(_outboxHostAcks[(op['op_id'] ?? '').toString()]?.contains(hostKey) ?? false))
            op,
      ];
      for (var i = 0; i < pendingForHost.length; i += 50) {
        final end = (i + 50).clamp(0, pendingForHost.length);
        final batch = pendingForHost.sublist(i, end);
        await client.syncPush(batch, hostId: hostId);
        for (final op in batch) {
          final id = (op['op_id'] ?? '').toString();
          if (id.isNotEmpty) {
            (_outboxHostAcks[id] ??= <String>{}).add(hostKey);
          }
        }
      }
      final requiredHosts = allHostIds.where((h) => h.isNotEmpty).toSet();
      if (requiredHosts.length <= 1) {
        _outbox.clear();
        _outboxHostAcks.clear();
      } else {
        _outbox.removeWhere((op) {
          final id = (op['op_id'] ?? '').toString();
          final acks = _outboxHostAcks[id];
          final done = acks != null && requiredHosts.every(acks.contains);
          if (done) _outboxHostAcks.remove(id);
          return done;
        });
      }
    }

    var cursor = hostId == null || hostId.isEmpty
        ? _cursorSeq
        : (_hostCursors[hostKey] ?? (_hostCursors.isEmpty ? _cursorSeq : 0));
    var pulledAny = false;
    var dirtyPosts = false;
    var dirtyNotes = false;
    var dirtyProfile = false;
    while (true) {
      final res = await client.syncPull(sinceSeq: cursor, limit: 64, hostId: hostId);
      for (final op in res.ops) {
        pulledAny = true;
        final kind = (op['kind'] ?? '').toString();
        if (kind == 'upsert_post' ||
            kind == 'delete_post' ||
            kind == 'append_reply' ||
            kind == 'toggle_post_like') {
          dirtyPosts = true;
        } else if (kind == 'upsert_note' || kind == 'delete_note') {
          dirtyNotes = true;
        } else if (kind == 'update_profile') {
          dirtyProfile = true;
        }
        _applyRemoteOp(op);
      }
      cursor = res.nextSeq;
      if (!res.hasMore) break;
    }
    var dirtyMeta = dirtyProfile || pulledAny || hadOutboxWork;
    if (hostId != null && hostId.isNotEmpty) {
      if (_hostCursors[hostKey] != cursor) {
        _hostCursors[hostKey] = cursor;
        dirtyMeta = true;
      }
    }
    if (hostId == null || hostId.isEmpty || _hostCursors.length <= 1) {
      if (_cursorSeq != cursor) {
        _cursorSeq = cursor;
        dirtyMeta = true;
      }
    }
    await _persistDirty(
      posts: dirtyPosts,
      notes: dirtyNotes,
      outbox: hadOutboxWork,
      meta: dirtyMeta,
    );
  }
}
