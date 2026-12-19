/// 个人智能（第 3 页）与动态/笔记双端本地同步（第 4 页）共享纯 Dart DTO。
/// 字段名与 `crates/ziagent-server/src/personal_space/mod.rs` 严格一一对应。

String _pStr(Object? v) => v == null ? '' : v.toString();

String? _pOptStr(Object? v) {
  final s = _pStr(v).trim();
  return s.isEmpty ? null : s;
}

int _pInt(Object? v, [int fallback = 0]) {
  if (v is int) return v;
  if (v is num) return v.toInt();
  return int.tryParse(_pStr(v)) ?? fallback;
}

double _pDouble(Object? v, [double fallback = 0]) {
  if (v is double) return v;
  if (v is num) return v.toDouble();
  return double.tryParse(_pStr(v)) ?? fallback;
}

List<String> _pStrList(Object? v) {
  if (v is! List) return const [];
  return [for (final item in v) if (_pStr(item).trim().isNotEmpty) _pStr(item)];
}

class MomentMediaView {
  const MomentMediaView({
    required this.sha256,
    this.kind = 'image',
    this.mime = '',
    this.bytes = 0,
    this.width = 0,
    this.height = 0,
    this.durationMs,
    this.thumbSha256,
    this.hasFullBlob = false,
  });

  final String sha256;
  final String kind; // image | gif | video | live_photo
  final String mime;
  final int bytes;
  final int width;
  final int height;
  final int? durationMs;
  final String? thumbSha256;
  final bool hasFullBlob;

  factory MomentMediaView.fromMap(Map<Object?, Object?> m) => MomentMediaView(
    sha256: _pStr(m['sha256']),
    kind: _pOptStr(m['kind']) ?? 'image',
    mime: _pStr(m['mime']),
    bytes: _pInt(m['bytes']),
    width: _pInt(m['width']),
    height: _pInt(m['height']),
    durationMs: m['duration_ms'] == null ? null : _pInt(m['duration_ms']),
    thumbSha256: _pOptStr(m['thumb_sha256']),
    hasFullBlob: m['has_full_blob'] == true,
  );

  Map<String, Object?> toJson() => {
    'sha256': sha256,
    'kind': kind,
    'mime': mime,
    'bytes': bytes,
    'width': width,
    'height': height,
    if (durationMs != null) 'duration_ms': durationMs,
    if (thumbSha256 != null) 'thumb_sha256': thumbSha256,
    'has_full_blob': hasFullBlob,
  };
}

class MomentReplyView {
  const MomentReplyView({
    required this.id,
    required this.authorKind,
    required this.authorName,
    required this.text,
    required this.createdAtMs,
    this.replyToId,
  });

  final String id;
  final String authorKind; // user | ai
  final String authorName;
  final String text;
  final int createdAtMs;
  final String? replyToId;

  bool get isAi => authorKind == 'ai';

  factory MomentReplyView.fromMap(Map<Object?, Object?> m) => MomentReplyView(
    id: _pStr(m['id']),
    authorKind: _pOptStr(m['author_kind']) ?? 'user',
    authorName: _pOptStr(m['author_name']) ?? '我',
    text: _pStr(m['text']),
    createdAtMs: _pInt(m['created_at_ms']),
    replyToId: _pOptStr(m['reply_to_id']),
  );

  Map<String, Object?> toJson() => {
    'id': id,
    'author_kind': authorKind,
    'author_name': authorName,
    'text': text,
    'created_at_ms': createdAtMs,
    if (replyToId != null) 'reply_to_id': replyToId,
  };
}

List<String> _mergeUniqueTags(List<String> tags, List<String> autoTags) {
  final seen = <String>{};
  final out = <String>[];
  for (final t in [...tags, ...autoTags]) {
    final k = t.trim().toLowerCase();
    if (k.isNotEmpty && seen.add(k)) out.add(t.trim());
  }
  return out;
}

List<MomentMediaView> _parseMediaList(Object? raw) => [
  if (raw is List)
    for (final x in raw)
      if (x is Map) MomentMediaView.fromMap(x),
];

class MomentPostView {
  const MomentPostView({
    required this.id,
    required this.text,
    this.media = const [],
    this.tags = const [],
    this.autoTags = const [],
    this.category = 'life',
    this.liked = false,
    this.replies = const [],
    required this.createdAtMs,
    required this.updatedAtMs,
    this.deleted = false,
    this.rev = 1,
  });

  final String id;
  final String text;
  final List<MomentMediaView> media;
  final List<String> tags;
  final List<String> autoTags;
  final String category;
  final bool liked;
  final List<MomentReplyView> replies;
  final int createdAtMs;
  final int updatedAtMs;
  final bool deleted;
  final int rev;

  List<String> get allTags => _mergeUniqueTags(tags, autoTags);

  MomentPostView copyWith({
    List<MomentMediaView>? media,
    List<String>? tags,
    List<String>? autoTags,
    String? category,
    bool? liked,
    List<MomentReplyView>? replies,
    int? updatedAtMs,
    bool? deleted,
    int? rev,
  }) => MomentPostView(
    id: id,
    text: text,
    media: media ?? this.media,
    tags: tags ?? this.tags,
    autoTags: autoTags ?? this.autoTags,
    category: category ?? this.category,
    liked: liked ?? this.liked,
    replies: replies ?? this.replies,
    createdAtMs: createdAtMs,
    updatedAtMs: updatedAtMs ?? this.updatedAtMs,
    deleted: deleted ?? this.deleted,
    rev: rev ?? this.rev,
  );

  factory MomentPostView.fromMap(Map<Object?, Object?> m) => MomentPostView(
    id: _pStr(m['id']),
    text: _pStr(m['text']),
    media: _parseMediaList(m['media']),
    tags: _pStrList(m['tags']),
    autoTags: _pStrList(m['auto_tags']),
    category: _pOptStr(m['category']) ?? 'life',
    liked: m['liked'] == true,
    replies: [
      if (m['replies'] is List)
        for (final x in m['replies'] as List)
          if (x is Map) MomentReplyView.fromMap(x),
    ],
    createdAtMs: _pInt(m['created_at_ms']),
    updatedAtMs: _pInt(m['updated_at_ms']),
    deleted: m['deleted'] == true,
    rev: _pInt(m['rev'], 1),
  );

  Map<String, Object?> toJson() => {
    'id': id,
    'text': text,
    'media': [for (final item in media) item.toJson()],
    'tags': tags,
    'auto_tags': autoTags,
    'category': category,
    'liked': liked,
    'replies': [for (final r in replies) r.toJson()],
    'created_at_ms': createdAtMs,
    'updated_at_ms': updatedAtMs,
    'deleted': deleted,
    'rev': rev,
  };
}

class PersonalNoteView {
  const PersonalNoteView({
    required this.id,
    required this.title,
    required this.body,
    this.category = 'idea',
    this.tags = const [],
    this.autoTags = const [],
    this.media = const [],
    this.pinned = false,
    required this.createdAtMs,
    required this.updatedAtMs,
    this.deleted = false,
    this.rev = 1,
  });

  final String id;
  final String title;
  final String body;
  final String category;
  final List<String> tags;
  final List<String> autoTags;
  final List<MomentMediaView> media;
  final bool pinned;
  final int createdAtMs;
  final int updatedAtMs;
  final bool deleted;
  final int rev;

  List<String> get allTags => _mergeUniqueTags(tags, autoTags);

  PersonalNoteView copyWith({
    String? title,
    String? body,
    String? category,
    List<String>? tags,
    List<String>? autoTags,
    List<MomentMediaView>? media,
    bool? pinned,
    int? updatedAtMs,
    bool? deleted,
    int? rev,
  }) => PersonalNoteView(
    id: id,
    title: title ?? this.title,
    body: body ?? this.body,
    category: category ?? this.category,
    tags: tags ?? this.tags,
    autoTags: autoTags ?? this.autoTags,
    media: media ?? this.media,
    pinned: pinned ?? this.pinned,
    createdAtMs: createdAtMs,
    updatedAtMs: updatedAtMs ?? this.updatedAtMs,
    deleted: deleted ?? this.deleted,
    rev: rev ?? this.rev,
  );

  factory PersonalNoteView.fromMap(Map<Object?, Object?> m) => PersonalNoteView(
    id: _pStr(m['id']),
    title: _pStr(m['title']),
    body: _pStr(m['body']),
    category: _pOptStr(m['category']) ?? 'idea',
    tags: _pStrList(m['tags']),
    autoTags: _pStrList(m['auto_tags']),
    media: _parseMediaList(m['media']),
    pinned: m['pinned'] == true,
    createdAtMs: _pInt(m['created_at_ms']),
    updatedAtMs: _pInt(m['updated_at_ms']),
    deleted: m['deleted'] == true,
    rev: _pInt(m['rev'], 1),
  );

  Map<String, Object?> toJson() => {
    'id': id,
    'title': title,
    'body': body,
    'category': category,
    'tags': tags,
    'auto_tags': autoTags,
    'media': [for (final item in media) item.toJson()],
    'pinned': pinned,
    'created_at_ms': createdAtMs,
    'updated_at_ms': updatedAtMs,
    'deleted': deleted,
    'rev': rev,
  };
}

class PersonalProfileView {
  const PersonalProfileView({
    this.nickname = '我',
    this.bio = '',
    this.companionName = 'ZiAgent',
    this.companionStyle = 'warm_pal',
    this.companionSoul = '',
    this.avatarSha256,
    this.avatarScale = 1.0,
    this.interestTags = const {},
    this.updatedAtMs = 0,
  });

  final String nickname;
  final String bio;
  final String companionName;
  final String companionStyle; // warm_pal | calm_chief | lively_muse | custom
  final String companionSoul;
  final String? avatarSha256;
  final double avatarScale;
  final Map<String, int> interestTags;
  final int updatedAtMs;

  factory PersonalProfileView.fromMap(Map<Object?, Object?> m) {
    final rawTags = m['interest_tags'];
    final tags = <String, int>{};
    if (rawTags is Map) {
      for (final entry in rawTags.entries) {
        tags[_pStr(entry.key)] = _pInt(entry.value);
      }
    }
    return PersonalProfileView(
      nickname: _pOptStr(m['nickname']) ?? '我',
      bio: _pStr(m['bio']),
      companionName: _pOptStr(m['companion_name']) ?? 'ZiAgent',
      companionStyle: _pOptStr(m['companion_style']) ?? 'warm_pal',
      companionSoul: _pStr(m['companion_soul']),
      avatarSha256: _pOptStr(m['avatar_sha256']),
      avatarScale: _pDouble(m['avatar_scale'], 1.0).clamp(0.7, 1.45),
      interestTags: tags,
      updatedAtMs: _pInt(m['updated_at_ms']),
    );
  }

  Map<String, Object?> toJson() => {
    'nickname': nickname,
    'bio': bio,
    'companion_name': companionName,
    'companion_style': companionStyle,
    'companion_soul': companionSoul,
    if (avatarSha256 != null) 'avatar_sha256': avatarSha256,
    'avatar_scale': avatarScale,
    'interest_tags': interestTags,
    'updated_at_ms': updatedAtMs,
  };
}

class DelegationRecordView {
  const DelegationRecordView({
    required this.id,
    required this.botScope,
    required this.botName,
    required this.botDisplayName,
    this.groupId,
    this.botSessionId,
    required this.title,
    required this.instructions,
    required this.status,
    this.summary,
    required this.createdAtMs,
    required this.updatedAtMs,
    this.completedAtMs,
  });

  final String id;
  final String botScope;
  final String botName;
  final String botDisplayName;
  final String? groupId;
  final String? botSessionId;
  final String title;
  final String instructions;
  final String status; // running | done | failed | cancelled
  final String? summary;
  final int createdAtMs;
  final int updatedAtMs;
  final int? completedAtMs;

  bool get isRunning => status == 'running';

  factory DelegationRecordView.fromMap(Map<Object?, Object?> m) => DelegationRecordView(
    id: _pStr(m['id']),
    botScope: _pStr(m['bot_scope']),
    botName: _pStr(m['bot_name']),
    botDisplayName: _pOptStr(m['bot_display_name']) ?? _pStr(m['bot_name']),
    groupId: _pOptStr(m['group_id']),
    botSessionId: _pOptStr(m['bot_session_id']),
    title: _pStr(m['title']),
    instructions: _pStr(m['instructions']),
    status: _pOptStr(m['status']) ?? 'running',
    summary: _pOptStr(m['summary']),
    createdAtMs: _pInt(m['created_at_ms']),
    updatedAtMs: _pInt(m['updated_at_ms']),
    completedAtMs: m['completed_at_ms'] == null ? null : _pInt(m['completed_at_ms']),
  );
}

class CompanionStatusView {
  const CompanionStatusView({
    this.state = 'idle',
    this.label = 'ziagent',
    this.mood = 'neutral',
    this.activeDelegations = 0,
    this.updatedAtMs = 0,
  });

  final String state; // idle | thinking | delegating | reading_moment | replying
  final String label;
  final String mood; // neutral | happy | teasing | focused | caring
  final int activeDelegations;
  final int updatedAtMs;

  factory CompanionStatusView.fromMap(Map<Object?, Object?> m) {
    final rawLabel = _pOptStr(m['label']);
    final cleanLabel =
        (rawLabel == null || rawLabel == '自由状态') ? 'ziagent' : rawLabel;
    return CompanionStatusView(
      state: _pOptStr(m['state']) ?? 'idle',
      label: cleanLabel,
      mood: _pOptStr(m['mood']) ?? 'neutral',
      activeDelegations: _pInt(m['active_delegations']),
      updatedAtMs: _pInt(m['updated_at_ms']),
    );
  }
}

class LifeMemoryView {
  const LifeMemoryView({
    required this.id,
    this.category = 'life',
    required this.fact,
    this.source = '',
    this.createdAtMs = 0,
    this.updatedAtMs = 0,
  });

  final String id;
  final String category;
  final String fact;
  final String source;
  final int createdAtMs;
  final int updatedAtMs;

  factory LifeMemoryView.fromMap(Map<Object?, Object?> m) => LifeMemoryView(
        id: _pStr(m['id']),
        category: _pOptStr(m['category']) ?? 'life',
        fact: _pStr(m['fact']),
        source: _pStr(m['source']),
        createdAtMs: _pInt(m['created_at_ms']),
        updatedAtMs: _pInt(m['updated_at_ms']),
      );
}

class LinkTelemetryView {
  const LinkTelemetryView({
    this.state = 'disconnected',
    this.pathType = 'offline',
    this.rttMs,
    this.pingRttMs,
    this.jitterMs,
    this.connectMs,
    this.hostName = '',
    this.peerEndpointId = '',
    this.deviceId = '',
    this.lastError,
    this.natSymmetric,
    this.probeLast = '',
    this.localAddrs = const [],
  });

  final String state; // disconnected | connecting | connected | reconnecting
  final String pathType; // lan | direct | relay | offline
  final int? rttMs;
  /// 应用层 Ping/Pong 实测 RTT（EMA），优先于 QUIC 路径 RTT 展示。
  final int? pingRttMs;
  /// 实测抖动（EMA，毫秒）。
  final int? jitterMs;
  /// 最近一次成功建连耗时（毫秒）。
  final int? connectMs;
  final String hostName;
  final String peerEndpointId;
  final String deviceId;
  final String? lastError;
  /// STUN 预探对称 NAT 提示（true 多半为运营商 CGNAT，对称映射下 IPv4 直连基本无解）。
  final bool? natSymmetric;
  /// 最近一次直连探针结果原文（如 direct-ok·s2 / fail·s2 / seen-direct-not-selected·s2）。
  final String probeLast;
  /// 本机端点当前直连地址清单。
  final List<String> localAddrs;

  bool get isConnected => state == 'connected';

  factory LinkTelemetryView.fromMap(Map<Object?, Object?> m) => LinkTelemetryView(
    state: _pOptStr(m['state']) ?? 'disconnected',
    pathType: _pOptStr(m['path_type']) ?? 'offline',
    rttMs: m['rtt_ms'] == null ? null : _pInt(m['rtt_ms']),
    pingRttMs: m['ping_rtt_ms'] == null ? null : _pInt(m['ping_rtt_ms']),
    jitterMs: m['jitter_ms'] == null ? null : _pInt(m['jitter_ms']),
    connectMs: m['connect_ms'] == null ? null : _pInt(m['connect_ms']),
    hostName: _pStr(m['host_name']),
    peerEndpointId: _pStr(m['peer_endpoint_id']),
    deviceId: _pStr(m['device_id']),
    lastError: _pOptStr(m['last_error']),
    natSymmetric: m['nat_symmetric'] == true ? true : (m['nat_symmetric'] == false ? false : null),
    probeLast: _pStr(m['probe_last']),
    localAddrs: m['local_addrs'] is List
        ? [for (final e in m['local_addrs'] as List) e.toString()]
        : const [],
  );
}
