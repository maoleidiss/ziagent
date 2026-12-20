import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:isolate';
import 'dart:typed_data';

import 'package:crypto/crypto.dart' as crypto;
import 'package:flutter/foundation.dart' show visibleForTesting;
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';

import '../net/android_shell_channel.dart';
import '../net/iroh_transport_client.dart';
import '../net/zi_net_ffi.dart';
import '../theme/liquid_glass_params.dart';
import '../theme/mobile_theme.dart';
import 'host_cache_store.dart';
import 'personal_store.dart';

part 'mobile_state_models.dart';
part 'mobile_state_actions.dart';
part 'mobile_state_social.dart';

final mobileStoreProvider =
    Provider<PersonalLocalStore>((_) => PersonalLocalStore());

final mobileHostCacheProvider =
    Provider<HostCacheStore>((_) => HostCacheStore());

final mobileTransportProvider =
    Provider<IrohTransportClient>((_) => IrohTransportClient());

final mobileProvider =
    NotifierProvider<MobileNotifier, MobileAppState>(MobileNotifier.new);

/// 同一会话连续补读（缺口修复）的尝试上限：快照装好回放再触发新缺口会递增链计数，
/// 达上限即放弃本轮补读防无限循环（计数清零，待流恢复后重新计数）。
const int _maxGapRecoveryAttempts = 3;

class MobileNotifier extends Notifier<MobileAppState> {
  final List<StreamSubscription<dynamic>> _subs = [];
  final List<String> _recentSessionIds = [];
  final Set<String> _freshCreatedSessions = {};
  final Map<String, Timer> _sessionCacheTimers = {};
  final Map<String, List<Map<Object?, Object?>>> _pendingSwitchDeltas = {};
  int _selectSessionGen = 0;
  int _optSeq = 0;
  int _localDraftSeq = 0;
  final Map<String, Future<String?>> _inFlightDraftBinds = {};
  final Map<String, String> _migratedDraftIds = {};
  final Map<String, int> _lastStreamSeq = {};
  /// 每会话当前订阅代次（服务端推送槽位 incarnation）：跨代增量拒绝拼接并触发补读。
  final Map<String, int> _streamEpoch = {};
  final Map<String, int> _catalogMissingCounts = {};
  final Set<String> _gapRecoveringSessions = {};
  /// 补读冻结期 [_gapRecoveringSessions] 含该会话时入场顺序缓冲的 delta（模式同
  /// [_pendingSwitchDeltas]）：冻结期只缓冲、不应用、不推进 [_lastStreamSeq]；
  /// 快照安装后由 `_recoverSessionGap` 按序回放（revision<=快照的丢弃）。
  final Map<String, List<Map<Object?, Object?>>> _pendingGapDeltas = {};
  /// 同一会话补读链深度计数：每次进入 `_recoverSessionGap` 递增，干净回放完成
  /// 或达 [_maxGapRecoveryAttempts] 上限放弃时清零。
  final Map<String, int> _gapRecoveryAttempts = {};
  final Set<String> _loadingEarlierSessions = {};
  final Map<String, ({int catalogEpoch, int modelsEpoch, int personalSeq})> _helloEpochs = {};
  final Map<String, ({int catalogEpoch, int modelsEpoch, int personalSeq})> _syncedEpochs = {};
  bool _resumePending = false;
  int _syncFailStreak = 0;
  Timer? _historyTimer;
  String? _mirroringHost;
  final Set<String> _dirtyHistory = {};
  final Set<String> _failedHistory = {};
  bool _scanHistory = false;
  int _historyRetries = 0;
  Future<void>? _inFlightConnectedSync;
  Timer? _toastTimer;
  bool _initialized = false;
  bool _disposed = false;
  final ZiAttachmentBytesCache _attachmentCache =
      ZiAttachmentBytesCache(maxEntries: 24, maxBytes: 16 * 1024 * 1024);
  final Map<String, List<Uint8List?>> _optimisticImageCache = {};
  final Map<String, ({String clientId, String text, List<Map<String, Object?>> atts})> _lastPendingInput = {};
  int _uiEventSeq = 0;

  SessionCatalog _catalogWithUpdatedMs(String sid, int ms) => SessionCatalog(
        workspace: state.catalog.workspace,
        open: state.catalog.open,
        saved: state.catalog.saved,
        openUpdatedMs: {...state.catalog.openUpdatedMs, sid: ms},
      );

  void _cacheOptimisticImages(String clientId, List<Uint8List?> images) {
    if (clientId.isEmpty || !images.any((b) => b != null && b.isNotEmpty)) return;
    _optimisticImageCache.remove(clientId);
    _optimisticImageCache[clientId] = images;
    while (_optimisticImageCache.length > 16) {
      _optimisticImageCache.remove(_optimisticImageCache.keys.first);
    }
  }

  Map<String, List<MobileOptimisticInput>> _dropOptimistic(
    Map<String, List<MobileOptimisticInput>> cur,
    String sid,
    String clientId,
  ) {
    final list = cur[sid];
    if (list == null || list.isEmpty) return cur;
    final next = list.where((e) => e.clientId != clientId).toList(growable: false);
    final copy = Map<String, List<MobileOptimisticInput>>.of(cur);
    return next.isEmpty ? (copy..remove(sid)) : (copy..[sid] = next);
  }

  Map<String, List<MobileOptimisticInput>> _reconcileOptimistic(
    Map<String, List<MobileOptimisticInput>> cur,
    String sid,
    SessionStateView? nextSession,
  ) {
    if (nextSession != null && _optimisticImageCache.isNotEmpty) {
      bool warmFrom(String? cid, List<DisplayAttachment> atts) {
        if (cid == null || cid.isEmpty) return false;
        final optImgs = _optimisticImageCache[cid];
        if (optImgs == null) return false;
        final imgAtts = [for (final a in atts) if (a.kind == 'image') a];
        var allCached = imgAtts.isNotEmpty;
        for (var i = 0; i < imgAtts.length && i < optImgs.length; i++) {
          final bytes = optImgs[i];
          final key = ZiAttachmentBytesCache.cacheKey(imgAtts[i]);
          if (bytes != null && bytes.isNotEmpty && key.isNotEmpty) {
            _attachmentCache.put(key, bytes);
          } else if (key.isEmpty) {
            allCached = false;
          }
        }
        return allCached && imgAtts.length >= optImgs.length;
      }

      for (final it in nextSession.items) {
        if (it.kind == 'user' && it.clientId != null) {
          if (warmFrom(it.clientId, it.attachments)) {
            _optimisticImageCache.remove(it.clientId);
          }
        }
      }
      for (final p in nextSession.pendingInputs) {
        warmFrom(p.requestId, p.attachments);
      }
    }
    final list = cur[sid];
    if (list == null || list.isEmpty || nextSession == null) return cur;
    final seenIds = <String>{
      for (final it in nextSession.items)
        if (it.kind == 'user' && it.clientId != null) it.clientId!,
      for (final p in nextSession.pendingInputs)
        if (p.requestId != null) p.requestId!,
    };
    if (seenIds.isEmpty) return cur;
    final remaining = list.where((opt) => !seenIds.contains(opt.clientId)).toList(growable: false);
    if (remaining.length == list.length) return cur;
    final copy = Map<String, List<MobileOptimisticInput>>.of(cur);
    return remaining.isEmpty ? (copy..remove(sid)) : (copy..[sid] = remaining);
  }

  void trimMemoryCaches() {
    _attachmentCache.clear();
    if (_optimisticImageCache.length > 8) _optimisticImageCache.clear();
  }

  static bool _willStartUserTurn(String clean, List<Map<String, Object?>> atts, List<Map<String, String>> images) =>
      ziWillStartUserTurn(clean, const [], hasAttachments: atts.isNotEmpty || images.isNotEmpty);

  MobileAppState get _st => state;
  void _emit(MobileAppState next) => state = next;

  static const int _maxCachedOtherSessions = 12;
  static final RegExp uuidSessionRe = RegExp(
    r'^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$',
    caseSensitive: false,
  );

  Map<String, SessionStateView> _upsertAndPruneSessions(
    Map<String, SessionStateView> current,
    String sessionId,
    SessionStateView view, {
    String? nextActiveId,
    String? nextCompanionId,
    String? nextBotId,
  }) {
    _recentSessionIds.remove(sessionId);
    _recentSessionIds.add(sessionId);
    final map = Map<String, SessionStateView>.of(current);
    map[sessionId] = view;

    final pinned = <String>{
      sessionId,
      if ((nextActiveId ?? state.activeSessionId) != null)
        (nextActiveId ?? state.activeSessionId)!,
      if ((nextCompanionId ?? state.companionSessionId) != null)
        (nextCompanionId ?? state.companionSessionId)!,
      if ((nextBotId ?? state.activeBotSessionId) != null)
        (nextBotId ?? state.activeBotSessionId)!,
    };

    var nonPinnedCount =
        map.keys.where((k) => !pinned.contains(k)).length;
    if (nonPinnedCount > _maxCachedOtherSessions) {
      for (final oldId in List.of(_recentSessionIds)) {
        if (nonPinnedCount <= _maxCachedOtherSessions) break;
        if (!pinned.contains(oldId) && map.remove(oldId) != null) {
          _recentSessionIds.remove(oldId);
          nonPinnedCount--;
        }
      }
      if (nonPinnedCount > _maxCachedOtherSessions) {
        final extras = map.keys.where((k) => !pinned.contains(k)).toList();
        for (final k in extras) {
          if (nonPinnedCount <= _maxCachedOtherSessions) break;
          map.remove(k);
          nonPinnedCount--;
        }
      }
    }
    return map;
  }

  IrohTransportClient get client => ref.read(mobileTransportProvider);
  PersonalLocalStore get store => ref.read(mobileStoreProvider);
  HostCacheStore get hostCache => ref.read(mobileHostCacheProvider);
  String? get _activeHostId => state.hostsVault.activeHost?.peerEndpointId;

  bool get skipAutoBootstrap => false;

  @override
  MobileAppState build() {
    _disposed = false;
    ref.onDispose(() {
      _disposed = true;
      _toastTimer?.cancel();
      _historyTimer?.cancel();
      for (final t in _sessionCacheTimers.values) {
        t.cancel();
      }
      _sessionCacheTimers.clear();
      for (final s in _subs) {
        unawaited(s.cancel());
      }
      _subs.clear();
    });
    if (!skipAutoBootstrap && !_initialized) {
      _initialized = true;
      Future.microtask(bootstrap);
    }
    return const MobileAppState();
  }

  void _scheduleCacheSession(String sessionId, SessionStateView view) {
    final hid = _activeHostId;
    if (hid == null || hid.isEmpty) return;
    _sessionCacheTimers.remove(sessionId)?.cancel();
    if (!view.busy) {
      unawaited(hostCache.saveSession(hid, view));
      return;
    }
    _sessionCacheTimers[sessionId] =
        Timer(const Duration(milliseconds: 450), () {
      _sessionCacheTimers.remove(sessionId);
      if (_disposed) return;
      final curHid = _activeHostId;
      final latest = state.sessions[sessionId];
      if (curHid != null && latest != null) {
        unawaited(hostCache.saveSession(curHid, latest));
      }
    });
  }

  Future<void> bootstrap() async {
    if (_disposed) return;
    await store.load();
    if (_disposed) return;
    _restorePrefsFromStore();
    _syncFromStore();
    _wireClientStreams();

    final vault = await AndroidShellChannel.loadHostVault();
    if (_disposed) return;
    if (!vault.isEmpty && vault.activeHost != null) {
      final hostId = vault.activeHost!.peerEndpointId;
      store.setDeviceId(vault.activeHost!.deviceId);
      final cached = await hostCache.loadHost(hostId);
      if (_disposed) return;
      if (cached != null) {
        var restoredSid = cached.lastActiveSessionId;
        if ((restoredSid == null || restoredSid.isEmpty) &&
            cached.catalog != null &&
            cached.catalog!.open.isNotEmpty) {
          final normal = cached.catalog!.open
              .where((s) =>
                  s.name != 'personal_companion' &&
                  !(uuidSessionRe.hasMatch(s.name) &&
                      s.title.trim().isEmpty &&
                      !s.busy))
              .toList();
          if (normal.isNotEmpty) {
            restoredSid = normal.first.sessionId;
          }
        }
        state = state.copyWith(
          hostVault: vault,
          catalog: cached.catalog,
          bots: cached.bots,
          botSettings: cached.botSettings,
          groups: cached.groups,
          modelAdmin: cached.modelAdmin,
          sessions: cached.sessions,
          activeSessionId: restoredSid,
          hostLastSessions: {
            ...state.hostLastSessions,
            if (restoredSid != null && restoredSid.isNotEmpty)
              hostId: restoredSid,
          },
        );
        if (restoredSid != null && restoredSid.isNotEmpty) {
          _recentSessionIds.add(restoredSid);
        }
        for (final k in cached.sessions.keys) {
          if (k != restoredSid) _recentSessionIds.add(k);
        }
      } else {
        state = state.copyWith(hostVault: vault);
      }
      await _connectVault(vault);
    }

    final launch = await AndroidShellChannel.consumePendingLaunchAction();
    if (!_disposed && launch != null) {
      await applyLaunchAction(launch);
    }
  }

  @visibleForTesting
  void wireClientStreamsForTest() => _wireClientStreams();

  /// 最近访问过且本地仍有详情的会话（自动兜底只允许回到这里，绝不跳目录第一项切走用户）。
  String? _mostRecentAliveSessionId() {
    for (final rid in _recentSessionIds.reversed) {
      if (state.sessions.containsKey(rid) && !MobileAppState.isLocalDraftId(rid)) {
        return rid;
      }
    }
    final last = _activeHostId == null ? null : state.hostLastSessions[_activeHostId];
    if (last != null && state.sessions.containsKey(last)) return last;
    return null;
  }

  void _wireClientStreams() {
    for (final s in _subs) {
      unawaited(s.cancel());
    }
    _subs.clear();
    _subs.add(client.telemetryUpdates.listen((t) {
      if (_disposed || !state.isPaired ||
          (t.peerEndpointId.isNotEmpty && t.peerEndpointId != _activeHostId)) {
        return;
      }
      final wasOffline = !state.telemetry.isConnected;
      if (!t.isConnected) {
        if (!wasOffline) _resumePending = true;
        _lastStreamSeq.clear();
        _streamEpoch.clear();
        if (_activeHostId != null) _helloEpochs.remove(_activeHostId);
      }
      state = state.copyWith(telemetry: t);
      if (wasOffline && t.isConnected) {
        _queueHistory();
        unawaited(_onConnectedSync());
      }
    }));
    _subs.add(client.hostHintUpdates.listen(_handleHostHintUpdate));
    _subs.add(client.catalogUpdates.listen((cat) {
      if (_disposed) return;
      final mergedCat = _mergeCatalogWithLocalDrafts(cat);
      // 本地优先：连接初期可能收到尚未建成的空目录帧，不得冲掉开机从本地恢复的目录。
      if (mergedCat.open.isEmpty &&
          mergedCat.saved.isEmpty &&
          (state.catalog.open.isNotEmpty || state.catalog.saved.isNotEmpty)) {
        return;
      }
      final previous = state.catalog;
      final removed = <String>[];
      final openSet = {for (final s in mergedCat.open) s.sessionId};
      final savedSet = <String>{
        for (final s in mergedCat.saved)
          if (s.sessionId != null && s.sessionId!.isNotEmpty) s.sessionId!,
      };
      for (final sid in openSet) {
        _catalogMissingCounts.remove(sid);
      }
      for (final sid in List<String>.of(state.sessions.keys)) {
        if (MobileAppState.isLocalDraftId(sid) ||
            sid == state.companionSessionId ||
            sid == state.activeBotSessionId ||
            sid == state.activeSessionId) {
          _catalogMissingCounts.remove(sid);
          continue;
        }
        // 目录缺席 ≠ 会话被删：守护进程休眠驱逐后会话只在 saved 中，
        // 且目录帧本身可能滞后。要求连续 3 帧 open+saved 双缺席才回收本地视图，
        // 且不删磁盘缓存（误删时仍可秒恢复，绝不“吃掉”会话记录）。
        if (openSet.contains(sid) || savedSet.contains(sid)) {
          _catalogMissingCounts.remove(sid);
          continue;
        }
        final view = state.sessions[sid];
        if (view != null && view.busy) {
          _catalogMissingCounts.remove(sid);
          continue;
        }
        if (!state.catalog.open.any((o) => o.sessionId == sid)) continue;
        final misses = (_catalogMissingCounts[sid] ?? 0) + 1;
        _catalogMissingCounts[sid] = misses;
        if (misses >= 3) removed.add(sid);
      }
      Map<String, SessionStateView>? nextSessions;
      if (removed.isNotEmpty) {
        nextSessions = Map<String, SessionStateView>.of(state.sessions);
        for (final sid in removed) {
          nextSessions.remove(sid);
          _freshCreatedSessions.remove(sid);
          _lastStreamSeq.remove(sid);
          _catalogMissingCounts.remove(sid);
        }
      }
      final activeGone = state.activeSessionId != null &&
          removed.contains(state.activeSessionId);
      state = state.copyWith(
        catalog: mergedCat,
        sessions: nextSessions,
        clearActiveSession: activeGone,
      );
      final hid = _activeHostId;
      if (hid != null) {
        unawaited(hostCache.saveHostMeta(hid, catalog: cat));
        if (state.historyStatus.isEmpty) {
          _queueHistory();
        } else {
          final saved = {for (final s in previous.saved) s.sessionId:s.updatedMs};
          final open = {for (final s in previous.open) s.sessionId:s.busy};
          for (final s in mergedCat.saved) {
            if (s.sessionId != null && saved[s.sessionId] != s.updatedMs) _queueHistory(s.sessionId);
          }
          for (final s in mergedCat.open) {
            if (!s.busy && open[s.sessionId] != false) _queueHistory(s.sessionId);
          }
        }
      }
      if (state.activeSessionId == null && !state.creatingSession) {
        // 永不自动切走用户会话：活跃会话被清除后只回最近访问过的会话；
        // 仅当本地从未有过任何会话详情（首次启动）时才选目录第一项。
        final recentFallback = _mostRecentAliveSessionId();
        if (recentFallback != null &&
            (nextSessions ?? state.sessions).containsKey(recentFallback)) {
          unawaited(selectSession(recentFallback, closeDrawer: false));
        } else if ((nextSessions ?? state.sessions).isEmpty) {
        final normal = mergedCat.open
            .where((s) =>
                s.name != 'personal_companion' &&
                !(uuidSessionRe.hasMatch(s.name) &&
                    s.title.trim().isEmpty &&
                    !s.busy))
            .toList();
        if (normal.isNotEmpty) {
          unawaited(selectSession(normal.first.sessionId, closeDrawer: false));
        } else {
          final savedNormal = mergedCat.saved
              .where((s) =>
                  s.name != 'personal_companion' &&
                  !(uuidSessionRe.hasMatch(s.name) && s.title.trim().isEmpty))
              .toList();
          if (savedNormal.isNotEmpty) {
            unawaited(
                openSavedSession(savedNormal.first, closeDrawer: false));
          }
        }
        }
      } else if (state.activeSessionId != null &&
          !MobileAppState.isLocalDraftId(state.activeSessionId) &&
          state.activeSession == null &&
          !state.loadingSessionIds.contains(state.activeSessionId) && state.sessionFailure.isEmpty &&
          mergedCat.open.any((s) => s.sessionId == state.activeSessionId)) {
        unawaited(
            selectSession(state.activeSessionId!, closeDrawer: false));
      }
    }));
    _subs.add(client.patches.listen(_applySessionPatch));
    _subs.add(client.botEvents.listen(_handleBotEvent));
    _subs.add(client.modelUpdates.listen(_handleModelUpdate));
    _subs.add(client.groupEvents.listen(_handleGroupEvent));
    _subs.add(client.personalEvents.listen(_handlePersonalEvent));
  }

  void _handleBotEvent(Map<Object?, Object?> ev) {
    if (_disposed) return;
    final kind = (ev['kind'] ?? '').toString();
    final hid = _activeHostId;
    if (kind == 'bot_upserted' && ev['bot'] is Map) {
      final bot = BotSummaryView.fromMap(ev['bot'] as Map);
      final nextBots = [
        for (final b in state.bots)
          if (b.key != bot.key) b,
        bot,
      ];
      state = state.copyWith(bots: nextBots);
      if (hid != null) {
        unawaited(hostCache.saveHostMeta(hid, bots: nextBots));
      }
      return;
    }
    if (kind == 'bot_deleted') {
      final scope = (ev['scope'] ?? 'global').toString();
      final name = (ev['name'] ?? '').toString();
      final key = '$scope:$name';
      final nextBots = [
        for (final b in state.bots)
          if (b.key != key) b,
      ];
      state = state.copyWith(
        bots: nextBots,
        clearActiveBot:
            state.activeBotScope == scope && state.activeBotName == name,
      );
      if (hid != null) {
        unawaited(hostCache.saveHostMeta(hid, bots: nextBots));
      }
      return;
    }
    if (kind == 'bot_status_changed') {
      final scope = (ev['scope'] ?? 'global').toString();
      final name = (ev['name'] ?? '').toString();
      final key = '$scope:$name';
      final sid = ev['active_session_id']?.toString();
      final busy = ev['busy'] == true;
      final activity = ev['activity']?.toString();
      final hasError = ev['has_error'] == true;
      final nextBots = [
        for (final b in state.bots)
          if (b.key == key)
            b.withLiveState(
              activeSessionId: sid,
              clearActiveSessionId: sid == null || sid.isEmpty,
              busy: busy,
              activity: activity,
              clearActivity: activity == null || activity.isEmpty,
              hasError: hasError,
            )
          else
            b,
      ];
      state = state.copyWith(bots: nextBots);
      return;
    }
    if (kind == 'bot_settings_updated' && ev['settings'] is Map) {
      final settings = BotGlobalSettingsView.fromMap(ev['settings'] as Map);
      state = state.copyWith(botSettings: settings);
      if (hid != null) {
        unawaited(hostCache.saveHostMeta(hid, botSettings: settings));
      }
      return;
    }
    if (kind == 'bot_sessions_changed') {
      final scope = (ev['scope'] ?? 'global').toString();
      final name = (ev['name'] ?? '').toString();
      if (name.isNotEmpty) {
        unawaited(refreshBotSessions(scope, name));
      }
      unawaited(refreshBotsAndGroups());
      return;
    }
    unawaited(refreshBotsAndGroups());
  }

  void _handleModelUpdate(Map<Object?, Object?> frame) {
    if (_disposed) return;
    final defModel = (frame['default_model'] ?? '').toString().trim();
    if (defModel.isNotEmpty && defModel != state.modelAdmin.defaultModel) {
      final nextAdmin = ModelAdminSnapshotView(
        defaultModel: defModel,
        imageModel: state.modelAdmin.imageModel,
        defaultContextWindow: state.modelAdmin.defaultContextWindow,
        compactionSummaryPercent: state.modelAdmin.compactionSummaryPercent,
        compactionKeepPercent: state.modelAdmin.compactionKeepPercent,
        globalEffort: state.modelAdmin.globalEffort,
        providers: state.modelAdmin.providers,
      );
      state = state.copyWith(modelAdmin: nextAdmin);
      final hid = _activeHostId;
      if (hid != null) {
        unawaited(hostCache.saveHostMeta(hid, modelAdmin: nextAdmin));
      }
    }
    unawaited(refreshModelAdmin());
  }

  void _handleGroupEvent(Map<Object?, Object?> ev) {
    if (_disposed) return;
    final kind = (ev['kind'] ?? '').toString();
    final hid = _activeHostId;
    if (kind == 'groups_list_changed' && ev['groups'] is List) {
      final groups = <GroupSummaryView>[
        for (final g in ev['groups'] as List)
          if (g is Map) GroupSummaryView.fromMap(g),
      ];
      state = state.copyWith(groups: groups);
      if (hid != null) {
        unawaited(hostCache.saveHostMeta(hid, groups: groups));
      }
      return;
    }
    if (kind == 'group_snapshot' && ev['view'] is Map) {
      final gid = ev['group_id']?.toString();
      if (gid != null && state.activeGroup?.group.id == gid) {
        state = state.copyWith(
          activeGroup: GroupViewState.fromMap(ev['view'] as Map),
        );
      }
      return;
    }
    if (kind == 'member_stream' && ev['state'] is Map) {
      final gid = ev['group_id']?.toString();
      if (gid != null && state.activeGroup?.group.id == gid) {
        state = state.copyWith(
          activeGroup: state.activeGroup!.withMemberStream(
            MemberLiveStateView.fromMap(ev['state'] as Map),
          ),
        );
      }
      return;
    }
    final gid = state.activeGroup?.group.id;
    if (gid != null && ev['group_id']?.toString() == gid) {
      unawaited(refreshActiveGroup(gid));
    }
    unawaited(refreshBotsAndGroups());
  }

  void _handleHostHintUpdate(Map<Object?, Object?> frame) {
    if (_disposed) return;
    final active = state.hostsVault.activeHost;
    if (active == null) return;
    final peerId = frame['peer_endpoint_id']?.toString().trim();
    if (peerId != null &&
        peerId.isNotEmpty &&
        peerId != active.peerEndpointId) {
      return;
    }
    final catEp = (frame['catalog_epoch'] as num?)?.toInt();
    final mdlEp = (frame['models_epoch'] as num?)?.toInt();
    final perSeq = (frame['personal_latest_seq'] as num?)?.toInt();
    if (catEp != null || mdlEp != null || perSeq != null) {
      final cur = _helloEpochs[active.peerEndpointId];
      final nextEp = (
        catalogEpoch: catEp ?? cur?.catalogEpoch ?? 0,
        modelsEpoch: mdlEp ?? cur?.modelsEpoch ?? 0,
        personalSeq: perSeq ?? cur?.personalSeq ?? 0,
      );
      _helloEpochs[active.peerEndpointId] = nextEp;
      final synced = _syncedEpochs[active.peerEndpointId];
      if (state.telemetry.isConnected && synced != null) {
        if (catEp != null && catEp > 0 && catEp != synced.catalogEpoch) {
          unawaited(_refreshAndCacheCatalog(active.peerEndpointId));
        }
        if (mdlEp != null && mdlEp > 0 && mdlEp != synced.modelsEpoch) {
          unawaited(refreshModelAdmin());
        }
        if (perSeq != null && perSeq > store.cursorForHost(active.peerEndpointId)) {
          unawaited(_reconcileCurrentHost().then((_) => _syncFromStore()).catchError((_) {}));
        }
        _syncedEpochs[active.peerEndpointId] = nextEp;
      }
    }
    final rawAddrs = frame['direct_addrs'];
    final nextAddrs = rawAddrs is List
        ? [
            for (final a in rawAddrs)
              if (a != null && a.toString().trim().isNotEmpty)
                a.toString().trim(),
          ]
        : const <String>[];
    final nextRelay = (frame['relay_url'] ?? '').toString().trim();
    final relayChanged = nextRelay.isNotEmpty && nextRelay != active.relayUrl;
    final addrsChanged = nextAddrs.isNotEmpty &&
        (nextAddrs.length != active.directAddrs.length ||
            !List.generate(
              nextAddrs.length,
              (i) => i < active.directAddrs.length && nextAddrs[i] == active.directAddrs[i],
            ).every((e) => e));
    if (!addrsChanged && !relayChanged) return;
    final updated = active.copyWith(
      directAddrs: nextAddrs.isNotEmpty ? nextAddrs : active.directAddrs,
      relayUrl: nextRelay.isNotEmpty ? nextRelay : active.relayUrl,
    );
    final nextVault = state.hostsVault.upsertHost(updated, makeActive: true);
    state = state.copyWith(hostVault: nextVault);
    unawaited(AndroidShellChannel.saveHostVault(nextVault));
    // 同步给正在运行的 Rust 连接层：identity 未变时只空闲合并新直连地址、不断推送流，
    // 否则监督环重连仍用旧直连地址，界面就一直停在未连接（此前根因）。
    unawaited(() async {
      try {
        await client.driver.configureMulti(nextVault, sessionId: state.activeSessionId);
      } catch (_) {}
    }());
  }

  void _applySessionPatch(ZiSessionPatchEvent ev) {
    if (_disposed) return;
    final sid = ev.sessionId;
    final pending = _pendingSwitchDeltas[sid];
    if (pending != null) pending.add(ev.patch);
    // 订阅代次门：增量帧代次与本地基线代次不一致时拒绝跨基线拼接——丢弃本帧并补读快照重建基线；
    // 无 seq 的 Ack 代次标记帧直接采纳代次（本地缓存即服务端当前基线，清水位待首帧增量接入）。
    final rawTopEpoch = ev.patch['subscription_epoch'];
    final topEpoch = rawTopEpoch is num ? rawTopEpoch.toInt() : null;
    final isDeltaPatchTop =
        !ev.patch.containsKey('session') && !ev.patch.containsKey('view');
    if (isDeltaPatchTop && topEpoch != null && topEpoch > 0) {
      if (!ev.patch.containsKey('seq')) {
        _streamEpoch[sid] = topEpoch;
        _lastStreamSeq.remove(sid);
        return;
      }
      final storedEpoch = _streamEpoch[sid];
      if (storedEpoch != null && storedEpoch != topEpoch) {
        if (_gapRecoveringSessions.contains(sid)) return;
        _streamEpoch.remove(sid);
        _lastStreamSeq.remove(sid);
        unawaited(_recoverSessionGap(sid));
        return;
      }
      _streamEpoch[sid] = topEpoch;
    }
    // 补读冻结期：该会话正由 _recoverSessionGap 拉快照修复缺口时，delta 只按入场顺序
    // 缓冲，不应用、不推进 lastSeq（快照装好后按序回放，revision<=快照的由回放端丢弃）；
    // 全量快照帧（session/view）不冻结，仍走下方正常安装路径。回放由补读端先清冻结标记
    // 再逐条走本函数，若回放中途再开缺口（新补读把该会话重新加入冻结集），其余条目
    // 会在此重新落回缓冲等待下一轮快照。
    if (_gapRecoveringSessions.contains(sid) &&
        !ev.patch.containsKey('session') &&
        !ev.patch.containsKey('view')) {
      (_pendingGapDeltas[sid] ??= []).add(ev.patch);
      return;
    }
    final prev = state.sessions[sid];
    final SessionStateView next;
    if (ev.patch.containsKey('session') || ev.patch.containsKey('view')) {
      final snap = SessionStateView.fromFullView(ev.patch);
      if (prev != null &&
          snap.eventRevision > 0 &&
          prev.eventRevision > 0 &&
          snap.eventRevision < prev.eventRevision &&
          !snap.busy) {
        return;
      }
      final snapSeq = ev.patch['seq'];
      final snapEpochRaw = ev.patch['subscription_epoch'];
      final snapEpoch = snapEpochRaw is num ? snapEpochRaw.toInt() : null;
      if (snapEpoch != null && snapEpoch > 0) {
        // 新代次快照装基线：旧代冻结缓冲作废（快照已包含其内容），代次/水位随快照采纳。
        if (_streamEpoch[sid] != snapEpoch) _pendingGapDeltas.remove(sid);
        _streamEpoch[sid] = snapEpoch;
      } else {
        _streamEpoch.remove(sid);
      }
      if (snapSeq is num) {
        _lastStreamSeq[sid] = snapSeq.toInt();
      } else {
        final snapBaseRaw = ev.patch['base_seq'];
        if (snapEpoch != null && snapEpoch > 0 && snapBaseRaw is num) {
          _lastStreamSeq[sid] = snapBaseRaw.toInt();
        } else {
          _lastStreamSeq.remove(sid);
        }
      }
      next = snap;
    } else if (prev != null) {
      final rawSeq = ev.patch['seq'];
      final rawSeqMin = ev.patch['seq_min'] ?? rawSeq;
      if (rawSeq is num) {
        final seq = rawSeq.toInt();
        final seqMin = rawSeqMin is num ? rawSeqMin.toInt() : seq;
        final lastSeq = _lastStreamSeq[sid];
        if (lastSeq != null && seq <= lastSeq) {
          // 服务端推送槽位重建/重订阅后 seq 从 0 重计：新序号虽小于旧水位，但版本已更新的
          // 增量不是重播，必须重置水位并应用——否则桌面端在同会话发出消息会被旧水位静默丢弃，
          // 手机端永远看不到，破坏同会话双向同步。只有版本不更新的帧才是真重播。
          final revNow = ev.patch['event_revision'];
          final revIsNewer = revNow is num && prev.eventRevision > 0 && revNow.toInt() > prev.eventRevision;
          // 同代内序号单调：seq<=lastSeq 必为重播/旧帧，版本再新也丢弃（跨代重计已在代次门拒绝补读）；
          // 仅旧端无代次帧保留「版本更新即重置水位」的回退语义。
          final rawEpochInner = ev.patch['subscription_epoch'];
          final hasEpochInner = rawEpochInner is num && rawEpochInner.toInt() > 0;
          if (!revIsNewer || hasEpochInner) return;
        }
        if (lastSeq != null && lastSeq > 0 && seqMin > lastSeq + 1) {
          _lastStreamSeq.remove(sid);
          unawaited(_recoverSessionGap(sid));
          return;
        }
        _lastStreamSeq[sid] = seq;
      }
      final rawRev = ev.patch['event_revision'];
      if (rawRev is num && prev.eventRevision > 0 && rawRev.toInt() < prev.eventRevision) {
        return;
      }
      next = prev.applyDelta(ev.patch);
    } else {
      return;
    }
    final map = _upsertAndPruneSessions(state.sessions, sid, next);
    final nextOptInputs = _reconcileOptimistic(state.optimisticInputs, sid, next);
    final updatedCatalog = (next.lastRequestMs > 0 && (state.catalog.openUpdatedMs[sid] ?? 0) != next.lastRequestMs)
        ? _catalogWithUpdatedMs(sid, next.lastRequestMs)
        : null;
    state = state.copyWith(sessions: map, optimisticInputs: nextOptInputs, catalog: updatedCatalog,
        sessionFailure: state.activeSessionId == sid ? '' : null);
    _scheduleCacheSession(sid, next);
    if (!next.busy && (prev?.busy == true || prev?.totalItems != next.totalItems)) _queueHistory(sid);
  }

  Future<void> _handlePersonalEvent(Map<Object?, Object?> ev) async {
    if (_disposed) return;
    final kind = (ev['kind'] ?? '').toString();
    if (kind == 'companion_status_changed' && ev['status'] is Map) {
      state = state.copyWith(
          companionStatus: CompanionStatusView.fromMap(ev['status'] as Map));
      return;
    }
    if (kind == 'delegation_updated' && ev['delegation'] is Map) {
      final rec = DelegationRecordView.fromMap(ev['delegation'] as Map);
      final list = [...state.delegations];
      final idx = list.indexWhere((d) => d.id == rec.id);
      if (idx >= 0) {
        list[idx] = rec;
      } else {
        list.insert(0, rec);
      }
      state = state.copyWith(delegations: list);
      return;
    }
    if (kind == 'sync_ops_available') {
      await _reconcileCurrentHost();
      if (!_disposed) _syncFromStore();
      return;
    }
    if (await store.applyPushEvent(ev) && !_disposed) {
      _syncFromStore();
    }
  }

  void _restorePrefsFromStore() {
    if (_disposed) return;
    final m = store.prefs;
    if (m.isEmpty) {
      ZiHaptics.enabled = state.hapticsEnabled;
      return;
    }
    double? numVal(String k, double min, double max) {
      final v = m[k];
      return v is num ? v.toDouble().clamp(min, max).toDouble() : null;
    }
    bool? boolVal(String k) => m[k] is bool ? m[k] as bool : null;
    Map<String, bool>? drawerExpandedVal(String k) {
      final v = m[k];
      if (v is! Map) return null;
      return {
        for (final e in v.entries)
          if (e.key != null) e.key.toString(): e.value == true,
      };
    }

    final rawEffort = m['selected_effort']?.toString();
    final rawMode = m['async_mode']?.toString();
    final rawAvatar = m['local_avatar_preset']?.toString();
    final haptics = boolVal('haptics_enabled') ?? state.hapticsEnabled;
    ZiHaptics.enabled = haptics;

    state = state.copyWith(
      fontScale: numVal('font_scale', 0.85, 1.3),
      auraIntensity: numVal('aura_intensity', 0.25, 1.4),
      ziAvatarSize: numVal('zi_avatar_size', 52.0, 108.0),
      ziNameScale: numVal('zi_name_scale', 0.75, 1.35),
      selectedEffort:
          (rawEffort != null && rawEffort.isNotEmpty) ? rawEffort : null,
      clearSelectedEffort: rawEffort != null && rawEffort.isEmpty,
      thoughtDefaultExpanded: boolVal('thought_default_expanded'),
      sendOnEnter: boolVal('send_on_enter'),
      asyncMode: (rawMode == 'steer' || rawMode == 'queue') ? rawMode : null,
      streamRender: boolVal('stream_render'),
      autoScrollOnReply: boolVal('auto_scroll_on_reply'),
      copyPlainText: boolVal('copy_plain_text'),
      highFpsWave: boolVal('high_fps_wave'),
      glassBoost: boolVal('glass_boost'),
      hapticsEnabled: haptics,
      localAvatarPreset:
          (rawAvatar == 'initial' || rawAvatar == 'c2') ? rawAvatar : null,
      drawerGroupMode: m['drawer_group_mode']?.toString(),
      drawerGroupExpanded: drawerExpandedVal('drawer_group_expanded'),
      glassParams: decodeGlassParams(m['liquid_glass_params']),
    );
  }

  Map<String, Object?> _buildPrefsMap() => {
        'font_scale': state.fontScale,
        'aura_intensity': state.auraIntensity,
        'zi_avatar_size': state.ziAvatarSize,
        'zi_name_scale': state.ziNameScale,
        'selected_effort': state.selectedEffort ?? '',
        'thought_default_expanded': state.thoughtDefaultExpanded,
        'send_on_enter': state.sendOnEnter,
        'async_mode': state.asyncMode,
        'stream_render': state.streamRender,
        'auto_scroll_on_reply': state.autoScrollOnReply,
        'copy_plain_text': state.copyPlainText,
        'high_fps_wave': state.highFpsWave,
        'glass_boost': state.glassBoost,
        'haptics_enabled': state.hapticsEnabled,
        'local_avatar_preset': state.localAvatarPreset,
        'drawer_group_mode': state.drawerGroupMode,
        'drawer_group_expanded': state.drawerGroupExpanded,
        'liquid_glass_params': jsonEncode(encodeGlassParams(state.glassParams)),
      };

  void _persistPrefs() {
    unawaited(store.savePrefs(_buildPrefsMap()));
  }

  /// 仅落盘抽屉分组偏好（不触发全站状态重建）：抽屉本地状态同帧生效，写盘后台合并完成。
  void persistDrawerPrefsOnly(String mode, Map<String, bool> expanded) {
    const allowed = {'time', 'project', 'time_project', 'project_time'};
    final m = _buildPrefsMap();
    m['drawer_group_mode'] = allowed.contains(mode) ? mode : 'time';
    m['drawer_group_expanded'] = Map<String, bool>.of(expanded);
    unawaited(store.savePrefs(m));
  }

  /// 更新某作用域的液态玻璃参数（设置页滑条调节，持久化整表）。
  void setGlassParams(GlassScope scope, LiquidGlassParams params) {
    state = state.copyWith(glassParams: {...state.glassParams, scope: params});
    _persistPrefs();
  }

  /// 抽屉底部快捷栏请求打开设置页指定分区（归档/连接）。
  void openSettingsSection(String section) {
    state = state.copyWith(tab: MobileTab.settings, settingsSectionRequest: section);
  }

  void consumeSettingsSectionRequest() {
    if (state.settingsSectionRequest != null) {
      state = state.copyWith(clearSettingsSectionRequest: true);
    }
  }

  /// 抽屉页签打开请求（通知点击 Bot 消息时落到会话页并打开 Bot 页签）。
  void openDrawerTab(String tab) {
    state = state.copyWith(tab: MobileTab.sessions, drawerOpen: true, drawerTabRequest: tab);
  }

  void consumeDrawerTabRequest() {
    if (state.drawerTabRequest != null) {
      state = state.copyWith(clearDrawerTabRequest: true);
    }
  }

  void _syncFromStore() {
    if (_disposed) return;
    state = state.copyWith(
      momentsPosts: store.posts,
      momentsNotes: store.notes,
      profile: store.profile,
    );
  }

  Future<void> _reconcileCurrentHost({bool allHosts = false}) async {
    final vault = state.hostsVault;
    final activeId = vault.activeHost?.peerEndpointId;
    final allIds = vault.hostIds;
    if (allHosts && vault.hosts.length >= 2) {
      if (activeId != null) {
        try {
          await store.reconcile(client, hostId: activeId, allHostIds: allIds);
        } catch (_) {}
      }
      for (final h in vault.hosts) {
        if (h.peerEndpointId == activeId) continue;
        try {
          await store.reconcile(client, hostId: h.peerEndpointId, allHostIds: allIds);
        } catch (_) {}
      }
    } else {
      await store.reconcile(client, hostId: activeId, allHostIds: allIds);
    }
  }

  Future<void> _connectVault(ZiHostVault vault) async {
    try {
      await client.driver.configureMulti(vault, sessionId: state.activeSessionId);
      await AndroidShellChannel.startLinkServiceVault(vault);
      if (!_disposed) await _refreshLink();
    } catch (e) {
      if (!_disposed) showToast('连接 PC 失败：$e');
    }
  }

  Future<void> onAppResumed() async {
    if (_disposed || !state.isPaired) return;
    // MainActivity 仅在服务已退出时拉起。恢复不是换网，已有拨号/退避归原生监督器。
    _resumePending = true;
    _helloEpochs.remove(_activeHostId);
    try {
      await _refreshLink(resuming: true);
    } catch (_) {}
  }

  Future<void> _refreshLink({bool resuming = false}) async {
    final hid = _activeHostId;
    final prior = state.telemetry;
    final live = await client.driver.telemetry();
    if (_disposed || hid != _activeHostId ||
        (live.peerEndpointId.isNotEmpty && live.peerEndpointId != hid)) {
      return;
    }
    // 查询期间可能已收到更近的推送，不倒写旧状态。
    if (identical(prior, state.telemetry)) state = state.copyWith(telemetry: live);
    if (state.telemetry.isConnected) {
      await _onConnectedSync();
    } else if (resuming && state.telemetry.state == 'disconnected') {
      await _connectVault(state.hostsVault);
    }
  }

  Future<void> _onConnectedSync() {
    final existing = _inFlightConnectedSync;
    if (existing != null) return existing;
    final run = _drainConnectedSync();
    _inFlightConnectedSync = run;
    return run.whenComplete(() {
      if (identical(_inFlightConnectedSync, run)) _inFlightConnectedSync = null;
    });
  }

  Future<void> _drainConnectedSync() async {
    // 退后台会清空 UI 队列。旧同步尚未结束时合并成一次尾随补齐，不按时间吞掉恢复。
    do {
      if (_disposed || !state.telemetry.isConnected) return;
      final resume = _resumePending;
      _resumePending = false;
      await _runConnectedSync(resume);
    } while (_resumePending);
  }

  Future<void> _runConnectedSync(bool resume) async {
    final hid = _activeHostId;
    final hello = hid == null ? null : _helloEpochs[hid];
    final synced = hid == null ? null : _syncedEpochs[hid];
    var catalogSynced = true;
    var modelsSynced = true;
    var personalSynced = true;
    // 恢复窗口内跳过的增量不可直接拼接；当前会话先补快照，不依赖目录查询成功。
    final sid = state.activeSessionId;
    final snapshot = resume && sid != null && sid.isNotEmpty && !MobileAppState.isLocalDraftId(sid)
        ? selectSession(sid, closeDrawer: false, refreshSnapshot: true)
        : null;
    final needCatalog = resume || hello == null ||
        synced == null ||
        hello.catalogEpoch == 0 ||
        hello.catalogEpoch != synced.catalogEpoch ||
        state.catalog.open.every((s) => MobileAppState.isLocalDraftId(s.sessionId));
    try {
      // 目录拉取分级：已知 synced epoch 时先走 epoch 短路（未变只回小帧），
      // 服务端目录在 PC 侧无变化时避免全量目录重建+传输拖慢回前台首帧。
      final syncedEpoch = synced?.catalogEpoch;
      final fetchedCat = !needCatalog
          ? state.catalog
          : (syncedEpoch != null && syncedEpoch > 0
              ? (await client.fetchCatalogIfChanged(knownEpoch: syncedEpoch) ?? state.catalog)
              : await client.fetchCatalog());
      final cat = fetchedCat;
      if (_disposed || hid != _activeHostId || !state.telemetry.isConnected) return;
      final mergedCat = _mergeCatalogWithLocalDrafts(cat);
      if (needCatalog) {
        state = state.copyWith(catalog: mergedCat);
        if (hid != null) unawaited(hostCache.saveHostMeta(hid, catalog: cat));
      }
      Future<void> pickFallback() async {
        // 重连兜底绝不直接跳目录第一项：先回最近访问过的会话；本地已有会话时保持不乱切。
        final recent = _mostRecentAliveSessionId();
        if (recent != null) {
          await selectSession(recent, closeDrawer: false);
          return;
        }
        if (state.sessions.isNotEmpty) return;
        final normal = mergedCat.open.where((s) => s.name != 'personal_companion' && !(uuidSessionRe.hasMatch(s.name) && s.title.trim().isEmpty && !s.busy)).toList();
        if (normal.isNotEmpty) {
          await selectSession(normal.first.sessionId, closeDrawer: false);
          return;
        }
        final savedNormal = mergedCat.saved.where((s) => s.name != 'personal_companion' && !(uuidSessionRe.hasMatch(s.name) && s.title.trim().isEmpty)).toList();
        if (savedNormal.isNotEmpty) await openSavedSession(savedNormal.first, closeDrawer: false);
      }

      final desiredSid = state.activeSessionId;
      if (desiredSid != null && desiredSid.isNotEmpty) {
        if (snapshot != null && sid == desiredSid && (mergedCat.open.any((s) => s.sessionId == desiredSid) ||
            !mergedCat.saved.any((s) => s.sessionId == desiredSid || s.name == desiredSid))) {
          await snapshot;
        } else if (MobileAppState.isLocalDraftId(desiredSid)) {
          // 保留用户正在编辑的本地新建草稿，不强制切换或覆盖
        } else if (mergedCat.open.any((s) => s.sessionId == desiredSid)) {
          await selectSession(desiredSid, closeDrawer: false);
        } else {
          final savedMatch = mergedCat.saved.cast<SavedSessionEntry?>().firstWhere((e) => e!.sessionId == desiredSid || e.name == desiredSid, orElse: () => null);
          if (savedMatch != null) {
            await openSavedSession(savedMatch, closeDrawer: false);
          } else {
            await pickFallback();
          }
        }
      } else {
        await pickFallback();
      }
    } catch (_) {
      catalogSynced = false;
      // 同步失败不再永久停在加载态：连接仍在时限次延迟重试（连败上限防故障时空转）。
      if (!_disposed && _syncFailStreak < 3 && state.telemetry.isConnected) {
        _syncFailStreak++;
        unawaited(Future<void>.delayed(const Duration(seconds: 2), () async {
          if (!_disposed && state.telemetry.isConnected) {
            await _onConnectedSync();
          }
        }));
      }
    }
    if (_disposed || hid != _activeHostId || !state.telemetry.isConnected) return;
    unawaited(refreshBotsAndGroups());
    unawaited(refreshPersonalStatus());
    final needModels = resume || hello == null ||
        synced == null ||
        hello.modelsEpoch == 0 ||
        hello.modelsEpoch != synced.modelsEpoch ||
        state.modelAdmin.providers.isEmpty;
    Future<void>? modelsFuture;
    if (needModels) {
      modelsFuture = client.fetchModelAdmin().then((admin) {
        _applyModelAdmin(admin);
      }).catchError((_) {
        modelsSynced = false;
      });
    }
    if (state.companionSessionId != null || state.tab == MobileTab.home) {
      unawaited(ensurePersonalCompanion());
    }
    final botSid = state.activeBotSessionId;
    if (botSid != null && botSid.isNotEmpty) {
      final cachedBot = resume ? null : state.sessions[botSid];
      unawaited(client
          .subscribeSession(
        botSid,
        knownRev: cachedBot?.eventRevision,
        cached: cachedBot,
      )
          .then((view) {
        if (_disposed || hid != _activeHostId || state.activeBotSessionId != botSid) return;
        final map = _upsertAndPruneSessions(
          state.sessions,
          botSid,
          view,
          nextBotId: botSid,
        );
        state = state.copyWith(sessions: map);
      }).catchError((_) {}));
    }
    final grpId = state.activeGroup?.group.id;
    if (grpId != null && grpId.isNotEmpty) {
      unawaited(client.subscribeGroup(grpId).catchError((_) {}));
      unawaited(refreshActiveGroup(grpId));
    }
    final needPersonal = resume || hello == null ||
        hid == null ||
        store.pendingOutboxCount > 0 ||
        hello.personalSeq == 0 ||
        store.cursorForHost(hid) < hello.personalSeq;
    if (needPersonal) {
      // P2 延后同步：个人空间增量不阻塞首屏（目录+当前会话先行），1.2s 后台尾执行；
      // 游标未推进时下次同步自动重试，无需在此标记失败。
      final deferHid = hid;
      unawaited(Future<void>.delayed(const Duration(milliseconds: 1200), () async {
        if (_disposed || _activeHostId != deferHid) return;
        try {
          await _reconcileCurrentHost();
          if (!_disposed) _syncFromStore();
        } catch (_) {}
      }));
    }
    if (modelsFuture != null) await modelsFuture;
    if (!_disposed &&
        hid != null &&
        hello != null &&
        _helloEpochs[hid] == hello &&
        catalogSynced &&
        modelsSynced &&
        personalSynced) {
        _syncFailStreak = 0;
      _syncedEpochs[hid] = hello;
    }
    if (!_disposed && hid != null && _activeHostId == hid && catalogSynced) _queueHistory();
  }

  void _queueHistory([String? changed]) {
    if (_disposed) return;
    if (changed == null) {
      _scanHistory = true;
      _historyRetries = 0;
    } else {
      _dirtyHistory.add(changed);
    }
    if (_mirroringHost != null || _historyTimer?.isActive == true) return;
    _historyTimer = Timer(const Duration(seconds: 2), () => unawaited(_syncHistory()));
  }

  Future<void> _syncHistory() async {
    final host = _activeHostId;
    if (host == null || _mirroringHost != null || !state.telemetry.isConnected) return;
    _mirroringHost = host;
    bool active() => !_disposed && _activeHostId == host && state.telemetry.isConnected;
    final titles = <String,String>{
      for (final s in state.catalog.open) if (!MobileAppState.isLocalDraftId(s.sessionId)) s.sessionId: s.title,
      for (final s in state.catalog.saved) if (s.sessionId?.isNotEmpty == true) s.sessionId!: s.displayTitle,
    };
    final full = _scanHistory;
    final candidates = <String>{if (full && state.activeSessionId != null) state.activeSessionId!, ..._dirtyHistory, if (full) ...titles.keys}.where(titles.containsKey).toList();
    _scanHistory = false;
    _dirtyHistory.clear();
    _failedHistory.removeWhere((s) => !titles.containsKey(s));
    var ok = 0;
    try {
      final ids = await hostCache.pendingHistory(host, candidates, client);
      if (!active()) return;
      _failedHistory.removeAll(candidates);
      for (final sid in ids) {
        if (!active()) return;
        state = state.copyWith(historyStatus: '同步中 $ok/${ids.length}');
        bool valid() => active() && (state.catalog.open.any((s) => s.sessionId == sid) || state.catalog.saved.any((s) => s.sessionId == sid));
        try {
          await hostCache.syncHistory(host, sid, titles[sid]!, client, valid);
          if (valid()) { ok++; _failedHistory.remove(sid); }
          if (valid() && state.activeSessionId == sid && state.activeSession == null) {
            final local = await hostCache.loadSession(host, sid);
            if (valid() && local != null && state.activeSessionId == sid && state.activeSession == null) {
              state = state.copyWith(sessions: _upsertAndPruneSessions(state.sessions, sid, local));
            }
          }
        } on UnsupportedError catch (e) {
          if (active()) state = state.copyWith(historyStatus: e.message);
          return;
        } catch (_) { if (valid()) _failedHistory.add(sid); }
      }
      final failed = _failedHistory.length;
      final legacy = state.catalog.saved.where((s) => s.sessionId?.isNotEmpty != true).length;
      final checked = ids.isEmpty ? '历史已是最新' : '已同步 $ok 个会话';
      if (active()) state = state.copyWith(historyStatus: failed > 0 ? '$failed 个会话待重试' : legacy > 0 ? '$checked，$legacy 个旧会话需在线打开' : checked);
    } catch (_) {
      if (active()) {
        _failedHistory.addAll(candidates);
        state = state.copyWith(historyStatus: '历史比对失败，待重试');
      }
    } finally {
      _mirroringHost = null;
      if (!_disposed && state.telemetry.isConnected) {
        if (_activeHostId != host || _scanHistory || _dirtyHistory.isNotEmpty) {
          _historyTimer = Timer(const Duration(seconds: 2), () => unawaited(_syncHistory()));
        } else if (_failedHistory.isNotEmpty && _historyRetries < 2) {
          _dirtyHistory.addAll(_failedHistory);
          _historyTimer = Timer(Duration(seconds: 15 * ++_historyRetries), () => unawaited(_syncHistory()));
        }
      }
      if (!_disposed && !state.telemetry.isConnected) state = state.copyWith(historyStatus: '暂停，重连后继续');
    }
  }

  Future<void> syncMomentsNow() async {
    if (!state.isPaired) {
      showToast('尚未配对桌面端工作站');
      return;
    }
    try {
      await _reconcileCurrentHost(allHosts: true);
      if (!_disposed) {
        _syncFromStore();
        showToast(state.hasMultipleHosts ? '已与各在线 PC 完成增量同步' : '已完成双端增量同步');
      }
    } catch (e) {
      if (!_disposed) showToast('同步失败：$e');
    }
  }

  Future<void> pairWithQrJson(String qrJson,
      {String deviceName = 'Android'}) async {
    if (state.pairingBusy) return;
    state = state.copyWith(pairingBusy: true);
    try {
      final creds = await client.driver.pairWithQr(qrJson, deviceName);
      final nextVault = state.hostsVault.upsertHost(creds, makeActive: true);
      store.setDeviceId(creds.deviceId);
      await AndroidShellChannel.saveHostVault(nextVault);
      if (_disposed) return;
      _recentSessionIds.clear();
      state = state.copyWith(
        hostVault: nextVault,
        clearActiveSession: true,
        clearCompanionSession: true,
        clearActiveBot: true,
        clearActiveGroup: true,
        catalog: const SessionCatalog(workspace: '', open: []),
        sessions: const {},
        pairingBusy: false,
      );
      await _connectVault(nextVault);
      showToast(
          '扫码配对成功：${creds.hostName.isNotEmpty ? creds.hostName : 'PC 工作站'}');
    } catch (e) {
      if (!_disposed) {
        state = state.copyWith(pairingBusy: false);
        showToast('配对失败：$e');
      }
    }
  }

  Future<void> switchHost(String hostId) async {
    final vault = state.hostsVault;
    final target = vault.findHost(hostId);
    if (target == null || target.peerEndpointId == vault.activeHost?.peerEndpointId) {
      return;
    }
    final nextLastSessions = Map<String, String>.of(state.hostLastSessions);
    final prevHostId = vault.activeHost?.peerEndpointId;
    if (prevHostId != null &&
        state.activeSessionId != null &&
        !MobileAppState.isLocalDraftId(state.activeSessionId)) {
      nextLastSessions[prevHostId] = state.activeSessionId!;
      unawaited(
        hostCache.saveHostMeta(
          prevHostId,
          lastActiveSessionId: state.activeSessionId,
        ),
      );
    }
    final cached = await hostCache.loadHost(hostId);
    if (_disposed) return;
    final restoredSid =
        nextLastSessions[hostId] ?? cached?.lastActiveSessionId;
    final nextVault = vault.copyWith(activeHostId: hostId);
    store.setDeviceId(target.deviceId);
    _clearSessionTracking();
    state = state.copyWith(
      hostVault: nextVault,
      hostLastSessions: nextLastSessions,
      activeSessionId: restoredSid,
      clearActiveSession: restoredSid == null,
      clearCompanionSession: true,
      clearActiveBot: true,
      clearActiveGroup: true,
      catalog: cached?.catalog ?? const SessionCatalog(workspace: '', open: []),
      sessions: cached?.sessions ?? const {},
      bots: cached?.bots ?? const [],
      botSettings: cached?.botSettings ?? const BotGlobalSettingsView(),
      groups: cached?.groups ?? const [],
      modelAdmin: cached?.modelAdmin ?? const ModelAdminSnapshotView(),
    );
    await AndroidShellChannel.saveHostVault(nextVault);
    try {
      await client.switchHost(hostId, sessionId: restoredSid);
      _resumePending = true;
      await _refreshLink();
      showToast('已切换至 ${target.displayName}');
    } catch (e) {
      if (!_disposed) showToast('切换电脑失败：$e');
    }
  }

  Future<void> setPrimaryHost(String hostId) async {
    final vault = state.hostsVault;
    final target = vault.findHost(hostId);
    if (target == null) return;
    final nextVault = vault.copyWith(primaryHostId: hostId);
    state = state.copyWith(hostVault: nextVault);
    await AndroidShellChannel.saveHostVault(nextVault);
    showToast('已将 ${target.displayName} 设为主通知主机');
  }

  Future<void> removeHost(String hostId) async {
    unawaited(hostCache.removeHost(hostId));
    final nextVault = state.hostsVault.removeHost(hostId);
    if (nextVault.isEmpty) {
      await disconnectDevice();
      return;
    }
    final nextLast = Map<String, String>.of(state.hostLastSessions)..remove(hostId);
    final activeChanged =
        nextVault.activeHost?.peerEndpointId != state.hostsVault.activeHost?.peerEndpointId;
    final newActiveId = nextVault.activeHost?.peerEndpointId;
    final cached = activeChanged && newActiveId != null
        ? await hostCache.loadHost(newActiveId)
        : null;
    if (_disposed) return;
    final restoredSid = activeChanged
        ? (nextLast[newActiveId] ?? cached?.lastActiveSessionId)
        : state.activeSessionId;
    if (activeChanged) _clearSessionTracking();
    state = state.copyWith(
      hostVault: nextVault,
      hostLastSessions: nextLast,
      activeSessionId: restoredSid,
      clearActiveSession: activeChanged && restoredSid == null,
      clearCompanionSession: activeChanged,
      clearActiveBot: activeChanged,
      clearActiveGroup: activeChanged,
      catalog: activeChanged
          ? (cached?.catalog ?? const SessionCatalog(workspace: '', open: []))
          : null,
      sessions: activeChanged ? (cached?.sessions ?? const {}) : null,
      bots: activeChanged ? (cached?.bots ?? const []) : null,
      groups: activeChanged ? (cached?.groups ?? const []) : null,
      modelAdmin: activeChanged
          ? (cached?.modelAdmin ?? const ModelAdminSnapshotView())
          : null,
    );
    await AndroidShellChannel.saveHostVault(nextVault);
    await _connectVault(nextVault);
    showToast('已移除该配对电脑');
  }

  void _clearSessionTracking() {
    _recentSessionIds.clear();
    _freshCreatedSessions.clear();
    _optimisticImageCache.clear();
    _inFlightDraftBinds.clear();
    _migratedDraftIds.clear();
    _lastStreamSeq.clear();
    _streamEpoch.clear();
    _gapRecoveringSessions.clear();
    _pendingGapDeltas.clear();
    _gapRecoveryAttempts.clear();
    _helloEpochs.clear();
    _syncedEpochs.clear();
    _historyTimer?.cancel();
    _dirtyHistory.clear();
    _failedHistory.clear();
    _scanHistory = true;
    _inFlightConnectedSync = null;
    _pendingSwitchDeltas.clear();
    _selectSessionGen++;
    for (final t in _sessionCacheTimers.values) {
      t.cancel();
    }
    _sessionCacheTimers.clear();
  }

  Future<void> disconnectDevice() async {
    for (final h in state.pairedHosts) {
      unawaited(hostCache.removeHost(h.peerEndpointId));
    }
    await client.driver.disconnect();
    await AndroidShellChannel.stopLinkService();
    await AndroidShellChannel.clearCredentials();
    if (_disposed) return;
    _clearSessionTracking();
    state = state.copyWith(
      clearCredentials: true,
      clearActiveSession: true,
      clearCompanionSession: true,
      clearActiveBot: true,
      clearActiveGroup: true,
      hostLastSessions: const {},
      catalog: const SessionCatalog(workspace: '', open: []),
      sessions: const {},
      optimisticInputs: const {},
      bots: const [],
      groups: const [],
      telemetry: const LinkTelemetryView(),
    );
    showToast('已断开并清除配对凭据');
  }

  void setFormFactor(String factor) {
    client.setFormFactor(factor);
    if (state.formFactor != factor) {
      state = state.copyWith(formFactor: factor);
    }
  }

  void setTab(MobileTab tab) {
    state = state.copyWith(
      tab: tab,
      drawerOpen: false,
      hideNavDock: tab == MobileTab.moments ? state.hideNavDock : false,
    );
    if (tab == MobileTab.home &&
        state.companionSessionId == null &&
        state.isPaired) {
      unawaited(ensurePersonalCompanion());
    }
  }

  void setHideNavDock(bool hide) {
    if (state.hideNavDock != hide) {
      state = state.copyWith(hideNavDock: hide);
    }
  }

  void setDrawerOpen(bool open) => state = state.copyWith(drawerOpen: open);

  void setFontScale(double scale) {
    state = state.copyWith(fontScale: scale.clamp(0.85, 1.3));
    _persistPrefs();
  }

  void setAuraIntensity(double aura) {
    state = state.copyWith(auraIntensity: aura.clamp(0.25, 1.4));
    _persistPrefs();
  }

  void setZiAvatarSize(double size) {
    state = state.copyWith(ziAvatarSize: size.clamp(52.0, 108.0));
    _persistPrefs();
  }

  void setZiNameScale(double scale) {
    state = state.copyWith(ziNameScale: scale.clamp(0.75, 1.35));
    _persistPrefs();
  }

  void resetZiHeroRatio() {
    state = state.copyWith(ziAvatarSize: 70.0, ziNameScale: 1.0);
    _persistPrefs();
  }

  void setLocalAvatarPreset(String preset) {
    state = state.copyWith(localAvatarPreset: preset);
    _persistPrefs();
  }

  void setChatPref({
    bool? streamRender,
    bool? autoScrollOnReply,
    bool? copyPlainText,
  }) {
    state = state.copyWith(
      streamRender: streamRender,
      autoScrollOnReply: autoScrollOnReply,
      copyPlainText: copyPlainText,
    );
    _persistPrefs();
  }

  void setLabFlag({
    bool? highFpsWave,
    bool? glassBoost,
    bool? hapticsEnabled,
  }) {
    final wasHaptics = state.hapticsEnabled;
    if (hapticsEnabled != null) {
      ZiHaptics.enabled = hapticsEnabled;
      if (hapticsEnabled && !wasHaptics) {
        ZiHaptics.light();
      }
    }
    state = state.copyWith(
      highFpsWave: highFpsWave,
      glassBoost: glassBoost,
      hapticsEnabled: hapticsEnabled,
    );
    _persistPrefs();
  }

  void resetLocalPreferences() {
    ZiHaptics.enabled = true;
    state = state.copyWith(
      fontScale: 1.0,
      auraIntensity: 1.0,
      ziAvatarSize: 70.0,
      ziNameScale: 1.0,
      streamRender: true,
      autoScrollOnReply: true,
      copyPlainText: false,
      highFpsWave: true,
      glassBoost: true,
      hapticsEnabled: true,
      localAvatarPreset: 'initial',
    );
    _persistPrefs();
    showToast('已恢复默认外观与交互参数');
  }

  void setEffort(String? effort) {
    final clean = (effort == null || effort.trim().isEmpty || effort == 'default') ? null : effort.trim();
    state = state.copyWith(selectedEffort: clean, clearSelectedEffort: clean == null);
    _persistPrefs();
  }

  void setThoughtDefaultExpanded(bool v) {
    state = state.copyWith(thoughtDefaultExpanded: v);
    _persistPrefs();
  }

  void clearCommandDataEvent() {
    if (state.commandDataEvent != null) state = state.copyWith(clearCommandDataEvent: true);
  }

  void setSendOnEnter(bool v) {
    state = state.copyWith(sendOnEnter: v);
    _persistPrefs();
  }

  void setAsyncMode(String m) {
    state = state.copyWith(asyncMode: m);
    _persistPrefs();
  }

  void showToast(String msg) {
    if (_disposed) return;
    _toastTimer?.cancel();
    state = state.copyWith(toastMessage: msg);
    _toastTimer = Timer(const Duration(milliseconds: 2400), () {
      if (!_disposed) state = state.copyWith(clearToast: true);
    });
  }

  bool _isDisposableEmptyNewSession(String sid) {
    if (!_freshCreatedSessions.contains(sid)) return false;
    if (sid == state.companionSessionId || sid == state.activeBotSessionId) {
      return false;
    }
    final s = state.sessions[sid];
    if (s == null) return true;
    return !s.busy &&
        s.sessionTitle.trim().isEmpty &&
        s.partialText.trim().isEmpty &&
        s.items.isEmpty &&
        s.pendingInputs.isEmpty &&
        s.activeTools.isEmpty &&
        s.planningTools.isEmpty &&
        s.pendingQuestion == null &&
        s.goal == null &&
        (s.todo == null || s.todo!.flatSteps.isEmpty);
  }

  Future<void> _disposeUnusedNewSessionIfLeaving(
    String? leavingSid, {
    String? stayingOnSid,
  }) async {
    if (leavingSid == null ||
        leavingSid == stayingOnSid ||
        !_isDisposableEmptyNewSession(leavingSid)) {
      return;
    }
    _freshCreatedSessions.remove(leavingSid);
    final hid = _activeHostId;
    if (hid != null) {
      unawaited(hostCache.removeSession(hid, leavingSid));
    }
    final nextSessions = Map<String, SessionStateView>.of(state.sessions)
      ..remove(leavingSid);
    final nextOpt = state.optimisticInputs.containsKey(leavingSid)
        ? (Map<String, List<MobileOptimisticInput>>.of(state.optimisticInputs)
          ..remove(leavingSid))
        : null;
    final nextCatalog = SessionCatalog(
      workspace: state.catalog.workspace,
      open: [
        for (final s in state.catalog.open)
          if (s.sessionId != leavingSid) s,
      ],
      saved: [
        for (final s in state.catalog.saved)
          if (s.sessionId != leavingSid) s,
      ],
      openUpdatedMs: Map<String, int>.of(state.catalog.openUpdatedMs)
        ..remove(leavingSid),
    );
    state = state.copyWith(
      sessions: nextSessions,
      optimisticInputs: nextOpt,
      catalog: nextCatalog,
    );
    if (hid != null) {
      unawaited(hostCache.saveHostMeta(hid, catalog: nextCatalog));
    }
    unawaited(client.unsubscribeSession(leavingSid).catchError((_) {}));
    unawaited(client.deleteSession(leavingSid).catchError((_) {}));
  }

  // ── Page 1: Sessions ────────────────────────────────────────────────────

  Future<void> selectSession(String sessionId, {bool closeDrawer = true, bool refreshSnapshot = false}) async {
    if (MobileAppState.isLocalDraftId(sessionId)) {
      final prevSid = state.activeSessionId;
      state = state.copyWith(
        activeSessionId: sessionId,
        drawerOpen: closeDrawer ? false : state.drawerOpen,
      );
      if (prevSid != null && prevSid != sessionId) {
        unawaited(_disposeUnusedNewSessionIfLeaving(prevSid, stayingOnSid: sessionId));
      }
      return;
    }
    if (!refreshSnapshot && state.activeSessionId == sessionId && state.loadingSessionIds.contains(sessionId)) return;
    final gen = ++_selectSessionGen;
    final prevSid = state.activeSessionId;
    final hid = _activeHostId;
    var cached = state.sessions[sessionId];
    final nextLast = Map<String, String>.of(state.hostLastSessions);
    if (hid != null) {
      nextLast[hid] = sessionId;
      unawaited(hostCache.saveHostMeta(hid, lastActiveSessionId: sessionId));
    }
    final initLoading = <String>{if (cached == null) sessionId};
    state = state.copyWith(
      activeSessionId: sessionId,
      drawerOpen: closeDrawer ? false : state.drawerOpen,
      botChatOpen: closeDrawer || prevSid != sessionId ? false : state.botChatOpen,
      hostLastSessions: nextLast,
      loadingSessionIds: initLoading, sessionFailure: '',
    );
    if (prevSid != null && prevSid != sessionId) {
      unawaited(
          _disposeUnusedNewSessionIfLeaving(prevSid, stayingOnSid: sessionId));
    }
    if (cached == null && hid != null) {
      try { cached = await hostCache.loadSession(hid, sessionId).timeout(const Duration(seconds: 3)); } catch (_) {}
      if (_disposed || gen != _selectSessionGen || hid != _activeHostId) return;
      if (cached != null && !state.sessions.containsKey(sessionId)) {
        // 磁盘缓存命中：立即展示本地内容并解除加载态，后续订阅只做后台刷新。
        final shownIds = Set<String>.of(state.loadingSessionIds)
          ..remove(sessionId);
        state = state.copyWith(
          sessions: _upsertAndPruneSessions(
            state.sessions,
            sessionId,
            cached,
            nextActiveId: sessionId,
          ),
          loadingSessionIds: shownIds,
        );
      }
    }
    if (cached != null && !state.telemetry.isConnected) return;
    _lastStreamSeq.remove(sessionId);
    _streamEpoch.remove(sessionId);
    final pending = <Map<Object?, Object?>>[];
    _pendingSwitchDeltas[sessionId] = pending;
    try {
      final view = await client.subscribeSession(
        sessionId,
        knownRev: refreshSnapshot ? null : cached?.eventRevision,
        cached: refreshSnapshot ? null : cached,
      );
      if (_disposed || hid != _activeHostId || _pendingSwitchDeltas[sessionId] != pending) return;
      final consumedSeq = client.takeLastPushResolvedSeq(sessionId);
      if (consumedSeq != null && consumedSeq > 0) {
        final curSeq = _lastStreamSeq[sessionId] ?? 0;
        if (consumedSeq > curSeq) _lastStreamSeq[sessionId] = consumedSeq;
      }
      final buffered = pending;
      var resolved = view;
      for (final patch in buffered) {
        final pSeq = patch['seq'];
        if (pSeq is num && consumedSeq != null && consumedSeq > 0 && pSeq.toInt() <= consumedSeq) {
          continue;
        }
        if (patch.containsKey('session') || patch.containsKey('view')) {
          final snap = SessionStateView.fromFullView(patch);
          if (snap.eventRevision > resolved.eventRevision ||
              (snap.eventRevision == resolved.eventRevision && pSeq is num)) {
            resolved = snap;
          }
        } else {
          final pRev = patch['event_revision'];
          if (pRev is! num || pRev.toInt() > resolved.eventRevision) {
            resolved = resolved.applyDelta(patch);
          }
        }
      }
      final map = _upsertAndPruneSessions(state.sessions, sessionId, resolved, nextActiveId: state.activeSessionId);
      final nextOpt = _reconcileOptimistic(state.optimisticInputs, sessionId, resolved);
      final doneLoading = Set<String>.of(state.loadingSessionIds)..remove(sessionId);
      final updatedCatalog = (resolved.lastRequestMs > 0 && (state.catalog.openUpdatedMs[sessionId] ?? 0) != resolved.lastRequestMs)
          ? _catalogWithUpdatedMs(sessionId, resolved.lastRequestMs)
          : null;
      state = state.copyWith(sessions: map, optimisticInputs: nextOpt, loadingSessionIds: doneLoading, catalog: updatedCatalog);
      _pendingSwitchDeltas.remove(sessionId);
      if (hid != null) {
        unawaited(hostCache.saveSession(hid, resolved));
        if (updatedCatalog != null) {
          unawaited(hostCache.saveHostMeta(hid, catalog: updatedCatalog));
        }
      }
    } catch (e) {
      if (!_disposed && hid == _activeHostId && _pendingSwitchDeltas[sessionId] == pending) {
        _pendingSwitchDeltas.remove(sessionId);
        final empty = !state.sessions.containsKey(sessionId);
        final reason = e is TimeoutException ? '电脑返回会话超时' : '无法从电脑获取最新记录';
        state = state.copyWith(loadingSessionIds: {...state.loadingSessionIds}..remove(sessionId),
            sessionFailure: gen == _selectSessionGen ? (empty ? '$reason，暂无本地记录' : '$reason，显示本地记录') : null);
      }
    }
  }
}
