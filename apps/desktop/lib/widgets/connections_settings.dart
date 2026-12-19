import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'connections_peer_mesh.dart';
import 'connections_qr_modal.dart';
import 'qr_code_view.dart';
import 'zi_controls.dart';

export 'connections_qr_modal.dart';

const List<ZiConnectionPlatformSpec> kConnectionPlatforms = [
  ZiConnectionPlatformSpec(
    id: 'qq',
    group: ZiConnectionGroup.domestic,
    nameZh: 'QQ',
    nameEn: 'QQ',
    descZh: '支持手机 QQ 扫码一键创建/绑定官方机器人并自动授权，或手动填入凭据连接',
    descEn: 'Scan with mobile QQ to auto-provision & authorize a bot, or enter credentials manually',
    modesZh: ['WebSocket 长连接', 'Webhook 回调'],
    modesEn: ['WebSocket', 'Webhook'],
    supportsQrPlaceholder: true,
    fields: [
      ZiConnectionFieldSpec('appId', 'App ID', 'App ID', '102030405'),
      ZiConnectionFieldSpec('secret', 'App Secret', 'App Secret', '••••••••', secret: true),
      ZiConnectionFieldSpec(
        'allowList',
        '允许会话 / OpenID（可选）',
        'Allowlist OpenIDs (Optional)',
        '扫码自动授权本人；也可逗号分隔追加其他号码',
      ),
    ],
  ),
  ZiConnectionPlatformSpec(
    id: 'wechat',
    group: ZiConnectionGroup.domestic,
    nameZh: '微信',
    nameEn: 'WeChat',
    descZh: '支持个人微信 iLink 扫码与企业微信智能机器人扫码一键创建，零后台空转',
    descEn: 'Bind personal WeChat iLink or WeCom AI Bot via one-click QR scan',
    modesZh: ['个人微信 iLink 扫码', '企业微信智能机器人 WS'],
    modesEn: ['Personal WeChat iLink QR', 'WeCom AI Bot WS'],
    supportsQrPlaceholder: true,
    fields: [
      ZiConnectionFieldSpec(
        'corpId',
        '企业微信 BotID / CorpID（仅企微）',
        'WeCom BotID / CorpID',
        'aibot_... / ww...',
        onlyModeIndex: 1,
      ),
      ZiConnectionFieldSpec(
        'secret',
        'Secret（仅企微）',
        'WeCom Secret',
        '••••••••',
        secret: true,
        onlyModeIndex: 1,
      ),
      ZiConnectionFieldSpec(
        'allowList',
        '允许用户 ID（可选）',
        'Allowlist User IDs (Optional)',
        '扫码后自动授权；留空则首次发消息生成 /bind 码',
      ),
    ],
  ),
  ZiConnectionPlatformSpec(
    id: 'feishu',
    group: ZiConnectionGroup.domestic,
    nameZh: '飞书',
    nameEn: 'Feishu / Lark',
    descZh: '支持手机飞书 / Lark 扫码一键创建机器人并开通长连接，免手动建应用与公网回调',
    descEn: 'Scan with Feishu / Lark to auto-create bot app and connect persistent WS',
    modesZh: ['WebSocket 长连接（推荐）', 'Webhook 事件订阅'],
    modesEn: ['WebSocket (Recommended)', 'Webhook'],
    supportsQrPlaceholder: true,
    fields: [
      ZiConnectionFieldSpec('appId', 'App ID', 'App ID', 'cli_a6...'),
      ZiConnectionFieldSpec('appSecret', 'App Secret', 'App Secret', '••••••••', secret: true),
      ZiConnectionFieldSpec(
        'allowList',
        '允许用户 OpenID（可选）',
        'Allowlist OpenIDs (Optional)',
        '扫码自动授权本人；留空则首条消息生成 /bind 码',
      ),
      ZiConnectionFieldSpec(
        'encryptKey',
        'Encrypt Key（可选）',
        'Encrypt Key (Optional)',
        '••••••••',
        secret: true,
        onlyModeIndex: 1,
      ),
      ZiConnectionFieldSpec(
        'verifyToken',
        'Verification Token',
        'Verification Token',
        '••••••••',
        secret: true,
        onlyModeIndex: 1,
      ),
    ],
  ),
  ZiConnectionPlatformSpec(
    id: 'telegram',
    group: ZiConnectionGroup.international,
    nameZh: 'Telegram',
    nameEn: 'Telegram',
    descZh: '通过 BotFather 令牌接入 Telegram 机器人与白名单控制',
    descEn: 'Connect via @BotFather token with user and group allowlist',
    modesZh: ['Long Polling', 'Webhook'],
    modesEn: ['Long Polling', 'Webhook'],
    fields: [
      ZiConnectionFieldSpec('botToken', 'Bot Token', 'Bot Token', '123456:ABC-DEF...', secret: true),
      ZiConnectionFieldSpec(
        'allowUsers',
        '允许用户 ID / @用户名',
        'Allowed User IDs / Handles',
        '@alice, 100200300',
      ),
      ZiConnectionFieldSpec(
        'proxy',
        '代理地址（可选）',
        'Proxy URL (Optional)',
        'http://127.0.0.1:<port>',
      ),
    ],
  ),
  ZiConnectionPlatformSpec(
    id: 'discord',
    group: ZiConnectionGroup.international,
    nameZh: 'Discord',
    nameEn: 'Discord',
    descZh: '接入 Discord Gateway 机器人，支持频道白名单与斜杠命令',
    descEn: 'Connect Discord Gateway bot with guild/channel allowlists',
    modesZh: ['Gateway WebSocket', 'Interactions Webhook'],
    modesEn: ['Gateway WebSocket', 'Interactions Webhook'],
    fields: [
      ZiConnectionFieldSpec('appId', 'Application ID', 'Application ID', '1209384756102938'),
      ZiConnectionFieldSpec('botToken', 'Bot Token', 'Bot Token', '••••••••', secret: true),
      ZiConnectionFieldSpec(
        'guildIds',
        '允许服务器 / 频道 ID',
        'Allowed Guild / Channel IDs',
        '可选，留空按默认策略',
      ),
    ],
  ),
  ZiConnectionPlatformSpec(
    id: 'mobile',
    group: ZiConnectionGroup.other,
    nameZh: 'Mobile（手机）',
    nameEn: 'Mobile',
    descZh: '配对移动端设备，加密直连遥控本机 ZiAgent 会话',
    descEn: 'Pair mobile companion over encrypted direct connection',
    modesZh: ['自动直连'],
    modesEn: ['Auto Direct'],
    supportsQrPlaceholder: true,
    fields: [
      ZiConnectionFieldSpec('deviceName', '宿主备注名（可选）', 'Host Alias (Optional)', '我的工作站'),
    ],
  ),
  ZiConnectionPlatformSpec(
    id: 'peer_mesh',
    group: ZiConnectionGroup.other,
    nameZh: 'PC 协同互联',
    nameEn: 'PC Mesh',
    descZh: 'Win / Mac / Linux 多台电脑端到端加密互联：跨机对话、异步委派与个人空间双向同步',
    descEn: 'Pair Windows, macOS & Linux daemons over E2EE QUIC for cross-PC tasks and Personal Space sync',
    modesZh: ['iroh 1.6 网状直连'],
    modesEn: ['iroh 1.6 Mesh'],
    fields: [],
  ),
];

class ConnectionDraft {
  const ConnectionDraft({
    this.saved = false,
    this.enabled = true,
    this.modeIndex = 0,
    this.values = const {},
  });

  final bool saved;
  final bool enabled;
  final int modeIndex;
  final Map<String, String> values;
}

class ConnectionDraftsNotifier extends Notifier<Map<String, ConnectionDraft>> {
  @override
  Map<String, ConnectionDraft> build() => const {};

  void saveDraft(String id, ConnectionDraft draft) => state = {
        ...state,
        id: ConnectionDraft(
          saved: true,
          enabled: draft.enabled,
          modeIndex: draft.modeIndex,
          values: draft.values,
        ),
      };

  void clearDraft(String id) {
    final next = Map<String, ConnectionDraft>.of(state);
    next.remove(id);
    state = next;
  }
}

final connectionDraftsProvider =
    NotifierProvider<ConnectionDraftsNotifier, Map<String, ConnectionDraft>>(
  ConnectionDraftsNotifier.new,
);

/// 设置 -> 连接（国内：QQ/微信/飞书，国外：Telegram/Discord，其他：Mobile）。
class ZiConnectionsView extends ConsumerStatefulWidget {
  const ZiConnectionsView({
    super.key,
    required this.palette,
    required this.lang,
    required this.onToast,
  });

  final ZiDesignPalette palette;
  final String lang;
  final ValueChanged<String> onToast;

  @override
  ConsumerState<ZiConnectionsView> createState() => _ZiConnectionsViewState();
}

typedef _LivePlatformStatus = ({
  String id,
  String state,
  String? mode,
  String? detail,
  String? bindCode,
  String? qrPayload,
  bool hasCredentials,
});

bool _isLiveActive(String st) => st == 'connecting' || st == 'pairing' || st == 'connected';

({String label, Color color}) _connStatusMeta(
  String st,
  ZiDesignPalette p,
  bool en, {
  bool cardMode = false,
}) {
  final color = switch (st) {
    'connected' => p.success,
    'connecting' || 'pairing' => p.brand,
    'error' => p.danger,
    _ => p.muted,
  };
  final label = switch (st) {
    'connected' => en ? 'Connected' : '已连接',
    'connecting' => en ? (cardMode ? 'Connecting' : 'Connecting...') : (cardMode ? '连接中' : '连接中…'),
    'pairing' => en ? (cardMode ? 'Pairing' : 'Awaiting Scan') : (cardMode ? '配对中' : '等待扫码配对'),
    'error' => en ? 'Error' : (cardMode ? '异常' : '连接异常'),
    _ => cardMode ? (en ? 'Connect' : '连接') : (en ? 'Dormant' : '休眠（0 内存）'),
  };
  return (label: label, color: color);
}

class _ZiConnectionsViewState extends ConsumerState<ZiConnectionsView> {
  String? _activePlatformId;
  final Map<String, TextEditingController> _ctrls = {};
  final Map<String, FocusNode> _focusNodes = {};
  final Set<String> _revealedKeys = {};
  bool _draftEnabled = true;
  int _draftModeIdx = 0;
  bool _busy = false;
  Map<String, _LivePlatformStatus> _live = const {};
  String? _mobilePairCode;
  String? _mobileQrPayload;
  int? _mobileExpiresAtMs;
  List<String> _mobileUrls = const [];
  String? _mobileHostName;
  List<({String deviceId, String name})> _pairedDevices = const [];
  Map<String, String> _localPeerInfo = const {};
  List<ZiPeerNodeView> _peerNodes = const [];
  StreamSubscription<Map<Object?, Object?>>? _gatewaySub;

  @override
  void initState() {
    super.initState();
    _gatewaySub = ref.read(workbenchProvider.notifier).gatewayEvents.listen((snap) {
      if (mounted) _applyGatewaySnapshot(snap);
    });
    unawaited(_refreshStatus());
  }

  void _disposeControllers() {
    for (final c in _ctrls.values) {
      c.dispose();
    }
    for (final f in _focusNodes.values) {
      f.dispose();
    }
    _ctrls.clear();
    _focusNodes.clear();
  }

  @override
  void dispose() {
    unawaited(_gatewaySub?.cancel());
    _disposeControllers();
    super.dispose();
  }

  void _applyGatewaySnapshot(Map<Object?, Object?> raw) {
    final nextLive = <String, _LivePlatformStatus>{};
    final list = raw['platforms'];
    if (list is List) {
      for (final el in list) {
        if (el is Map) {
          final id = (el['id'] ?? '').toString();
          if (id.isEmpty) continue;
          nextLive[id] = (
            id: id,
            state: (el['state'] ?? 'dormant').toString(),
            mode: el['mode']?.toString(),
            detail: el['detail']?.toString(),
            bindCode: el['bind_code']?.toString(),
            qrPayload: el['qr_payload']?.toString(),
            hasCredentials: el['has_credentials'] == true,
          );
        }
      }
    }
    final mp = parseMobilePairing(raw['mobile_pairing'] is Map ? (raw['mobile_pairing'] as Map) : null);
    final devices = <({String deviceId, String name})>[
      if (raw['paired_devices'] is List)
        for (final d in raw['paired_devices'] as List)
          if (d is Map)
            (deviceId: (d['device_id'] ?? '').toString(), name: (d['name'] ?? 'Mobile').toString()),
    ];
    if (_peerNodes.isNotEmpty) {
      nextLive['peer_mesh'] = (
        id: 'peer_mesh',
        state: 'connected',
        mode: 'iroh 1.6',
        detail: '已互联 ${_peerNodes.length} 台电脑',
        bindCode: null,
        qrPayload: null,
        hasCredentials: true,
      );
    }
    setState(() {
      _live = nextLive;
      _mobilePairCode = mp.code;
      _mobileQrPayload = mp.qrPayload;
      _mobileExpiresAtMs = mp.expiresAtMs;
      _mobileUrls = mp.urls;
      _mobileHostName = mp.hostName;
      _pairedDevices = devices;
    });
  }

  Future<void> _refreshStatus({bool silent = false}) async {
    try {
      final wb = ref.read(workbenchProvider.notifier);
      final results = await Future.wait([
        wb.gatewayStatus(),
        wb.peerMeshList().catchError((_) => const <Object?, Object?>{}),
      ]);
      if (!mounted) return;
      final meshRaw = results[1];
      final localMap = <String, String>{};
      if (meshRaw['local'] is Map) {
        for (final entry in (meshRaw['local'] as Map).entries) {
          if (entry.value != null) localMap[entry.key.toString()] = entry.value.toString();
        }
      }
      final peers = <ZiPeerNodeView>[
        if (meshRaw['peers'] is List)
          for (final p in meshRaw['peers'] as List)
            if (p is Map)
              (
                peerId: (p['peer_id'] ?? '').toString(),
                endpointId: (p['endpoint_id'] ?? '').toString(),
                hostName: (p['host_name'] ?? 'Peer PC').toString(),
                os: (p['os'] ?? 'desktop').toString(),
                connected: p['connected'] == true,
              ),
      ];
      _localPeerInfo = localMap;
      _peerNodes = peers;
      _applyGatewaySnapshot(results[0]);
    } catch (e) {
      if (!silent && mounted) widget.onToast('读取网关状态失败：$e');
    }
  }

  Future<void> _runBusyAction(String errPrefix, Future<void> Function() action) async {
    if (_busy) return;
    setState(() => _busy = true);
    try {
      await action();
      await _refreshStatus(silent: true);
    } catch (e) {
      widget.onToast('$errPrefix：$e');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  bool _hasManualCredentials(ZiConnectionPlatformSpec spec, int modeIndex, Map<String, String> vals) {
    bool nonEmpty(String k) => (vals[k] ?? '').trim().isNotEmpty;
    return switch (spec.id) {
      'qq' => nonEmpty('appId') && nonEmpty('secret'),
      'feishu' => nonEmpty('appId') && nonEmpty('appSecret'),
      'wechat' => modeIndex == 1 && nonEmpty('corpId') && nonEmpty('secret'),
      'telegram' => nonEmpty('botToken'),
      'discord' => nonEmpty('botToken'),
      _ => false,
    };
  }

  Future<void> _connectCurrent(
    ZiConnectionPlatformSpec spec,
    bool en, {
    bool forceQr = false,
  }) {
    final vals = <String, String>{
      for (final e in _ctrls.entries)
        if (e.value.text.trim().isNotEmpty) e.key: e.value.text.trim(),
    };
    ref.read(connectionDraftsProvider.notifier).saveDraft(
          spec.id,
          ConnectionDraft(saved: true, enabled: _draftEnabled, modeIndex: _draftModeIdx, values: vals),
        );
    final liveHasCreds = _live[spec.id]?.hasCredentials == true;
    final hasManual = _hasManualCredentials(spec, _draftModeIdx, vals);
    final shouldQr = forceQr ||
        spec.id == 'mobile' ||
        (spec.supportsQrPlaceholder && !hasManual && !liveHasCreds);
    return _startConnection(
      spec,
      en,
      modeIndex: _draftModeIdx,
      vals: vals,
      qrLogin: forceQr || (spec.supportsQrPlaceholder && !hasManual && !liveHasCreds),
      openModal: shouldQr,
    );
  }

  Future<void> _quickConnectCard(ZiConnectionPlatformSpec spec, ConnectionDraft? draft, bool en) {
    if (spec.id == 'peer_mesh') {
      _openPlatform(spec);
      return Future.value();
    }
    final live = _live[spec.id];
    final modeIdx = (draft?.modeIndex ?? 0).clamp(0, spec.modesZh.length - 1);
    final vals = draft?.values ?? const <String, String>{};
    if (live?.state == 'pairing' && spec.supportsQrPlaceholder) {
      _openQrModal(spec, en, modeIndex: modeIdx, vals: vals);
      return Future.value();
    }
    if (!spec.supportsQrPlaceholder) {
      if (live?.hasCredentials == true || _hasManualCredentials(spec, modeIdx, vals)) {
        return _startConnection(
          spec,
          en,
          modeIndex: modeIdx,
          vals: vals,
          qrLogin: false,
          openModal: false,
        );
      }
      _openPlatform(spec);
      return Future.value();
    }
    final hasCreds =
        spec.id != 'mobile' && (live?.hasCredentials == true || _hasManualCredentials(spec, modeIdx, vals));
    return _startConnection(
      spec,
      en,
      modeIndex: modeIdx,
      vals: vals,
      qrLogin: !hasCreds && spec.id != 'mobile',
      openModal: !hasCreds || spec.id == 'mobile',
    );
  }

  Future<void> _startConnection(
    ZiConnectionPlatformSpec spec,
    bool en, {
    required int modeIndex,
    required Map<String, String> vals,
    required bool qrLogin,
    required bool openModal,
  }) =>
      _runBusyAction(en ? 'Connect failed' : '连接失败', () async {
        final wb = ref.read(workbenchProvider.notifier);
        if (spec.id == 'mobile') {
          final ticket = await wb.mobilePairStart(mode: 'lan');
          if (!mounted) {
            unawaited(wb.cancelPendingPairingIfAny('mobile'));
            return;
          }
          final mp = parseMobilePairing(ticket);
          setState(() {
            _mobilePairCode = mp.code;
            _mobileQrPayload = mp.qrPayload;
            _mobileExpiresAtMs = mp.expiresAtMs;
            _mobileUrls = mp.urls;
            _mobileHostName = mp.hostName;
          });
          _openQrModal(spec, en, modeIndex: modeIndex, vals: vals);
        } else {
          final modeStr = spec.modesZh[modeIndex.clamp(0, spec.modesZh.length - 1)];
          await wb.gatewayConnect(
            platform: spec.id,
            mode: modeStr,
            fields: vals,
            qrLogin: qrLogin,
          );
          if (!mounted) {
            if (openModal || qrLogin) {
              unawaited(wb.cancelPendingPairingIfAny(spec.id));
            }
            return;
          }
          if (openModal) {
            _openQrModal(spec, en, modeIndex: modeIndex, vals: vals);
          } else {
            widget.onToast(en ? '${spec.nameEn} connecting...' : '${spec.nameZh} 网关已按需启动连接');
          }
        }
      });

  void _openQrModal(
    ZiConnectionPlatformSpec spec,
    bool en, {
    int modeIndex = 0,
    Map<String, String> vals = const {},
  }) {
    if (!mounted) return;
    final initialPairedCount = _pairedDevices.length;
    ziShowCenteredDialog<void>(
      context,
      barrierLabel: 'qr_pairing',
      builder: (_) => ZiQrPairingModal(
        spec: spec,
        palette: widget.palette,
        lang: widget.lang,
        en: en,
        modeIndex: modeIndex,
        vals: vals,
        initialPairedCount: initialPairedCount,
        initialQrPayload: spec.id == 'mobile' ? _mobileQrPayload : _live[spec.id]?.qrPayload,
        initialPairCode: spec.id == 'mobile' ? _mobilePairCode : null,
        initialExpiresAtMs: spec.id == 'mobile' ? _mobileExpiresAtMs : null,
        initialUrls: spec.id == 'mobile' ? _mobileUrls : const [],
        initialHostName: spec.id == 'mobile' ? _mobileHostName : null,
        onToast: widget.onToast,
        onRefreshParent: () => _refreshStatus(silent: true),
        onSwitchToManual: spec.id == 'mobile' ? null : () => _openPlatform(spec),
      ),
    );
  }

  Future<void> _disconnectCurrent(ZiConnectionPlatformSpec spec, bool en) =>
      _runBusyAction('断开失败', () async {
        final wb = ref.read(workbenchProvider.notifier);
        if (spec.id == 'mobile') {
          await wb.mobilePairCancel();
        } else {
          await wb.gatewayDisconnect(spec.id);
        }
        widget.onToast(en ? '${spec.nameEn} disconnected (dormant)' : '${spec.nameZh} 已断开并归零休眠');
      });

  void _openPlatform(ZiConnectionPlatformSpec spec) {
    _disposeControllers();
    _revealedKeys.clear();

    final existing = ref.read(connectionDraftsProvider)[spec.id];
    final liveMode = _live[spec.id]?.mode;
    var modeIdx = existing?.modeIndex ?? 0;
    if (existing == null && liveMode != null && liveMode.isNotEmpty) {
      final matched = spec.modesZh.indexWhere((m) => m == liveMode);
      if (matched >= 0) modeIdx = matched;
    }
    _draftEnabled = existing?.enabled ?? true;
    _draftModeIdx = modeIdx.clamp(0, spec.modesZh.length - 1);
    for (final f in spec.fields) {
      _ctrls[f.key] = TextEditingController(text: existing?.values[f.key] ?? '');
      _focusNodes[f.key] = FocusNode();
    }
    setState(() => _activePlatformId = spec.id);
  }

  void _closeDetail() => setState(() => _activePlatformId = null);

  @override
  Widget build(BuildContext context) {
    final drafts = ref.watch(connectionDraftsProvider);
    final p = widget.palette;
    final en = widget.lang == 'en';

    if (_activePlatformId != null) {
      final spec = kConnectionPlatforms.firstWhere(
        (e) => e.id == _activePlatformId,
        orElse: () => kConnectionPlatforms.first,
      );
      return ZiCrossfadeEntrance(
        key: ValueKey('conn-detail-${spec.id}'),
        offsetY: 6,
        duration: const Duration(milliseconds: 180),
        child: _buildDetail(spec, drafts[spec.id], p, en),
      );
    }

    final groups = [
      (
        ZiConnectionGroup.domestic,
        en ? 'Domestic' : '国内平台',
        en ? 'One-click QR pairing for QQ, WeChat/WeCom & Feishu' : '支持 QQ、微信/企业微信、飞书扫码一键绑定与免配置直连',
      ),
      (
        ZiConnectionGroup.international,
        en ? 'International' : '国外平台',
        en ? 'Global chat bots & community gateways' : '面向海外消息机器人与社区频道',
      ),
      (
        ZiConnectionGroup.other,
        en ? 'Other' : '其他设备',
        en ? 'Companion mobile pairing & remote control' : '移动端配对与远程控制入口',
      ),
    ];

    return ZiCrossfadeEntrance(
      key: const ValueKey('conn-overview'),
      offsetY: 5,
      duration: const Duration(milliseconds: 170),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          ZiSettingsPageHead(
            title: en ? 'Connections' : '连接',

            palette: p,
            bottomPadding: 22,
            badge: ZiBadge(
              label: en ? 'Dormant · Zero-Idle RAM' : '按需连接 · 闲置零内存',
              color: p.success,
              backgroundColor: p.success.withValues(alpha: p.isDark ? 0.16 : 0.10),
              borderColor: p.success.withValues(alpha: 0.35),
              fontSize: 11,
              padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2.5),
            ),
          ),
          for (var gi = 0; gi < groups.length; gi++) ...[
            if (gi > 0) const SizedBox(height: 24),
            _buildGroupSection(
              title: groups[gi].$2,
              subtitle: groups[gi].$3,
              specs: kConnectionPlatforms.where((s) => s.group == groups[gi].$1).toList(),
              drafts: drafts,
              p: p,
              en: en,
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildGroupSection({
    required String title, required String subtitle, required List<ZiConnectionPlatformSpec> specs,
    required Map<String, ConnectionDraft> drafts, required ZiDesignPalette p, required bool en,
  }) => Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        Row(children: [
          Text(title, style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w600, color: p.ink)),
          const SizedBox(width: 8),
          Expanded(child: Text(subtitle, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.8, color: p.muted))),
        ]),
        const SizedBox(height: 10),
        LayoutBuilder(builder: (context, box) {
          final twoCols = box.maxWidth >= 560;
          const gap = 12.0;
          final cardW = twoCols ? (box.maxWidth - gap) * 0.5 : box.maxWidth;
          return Wrap(spacing: gap, runSpacing: gap, children: [
            for (final spec in specs)
              SizedBox(width: cardW, child: _PlatformCard(spec: spec, draft: drafts[spec.id], live: _live[spec.id], palette: p, en: en, onTap: () => _openPlatform(spec), onQuickConnect: () => _quickConnectCard(spec, drafts[spec.id], en))),
          ]);
        }),
      ]);

  Widget _buildDetailHeader(ZiConnectionPlatformSpec spec, Color liveColor, String liveLabel, ZiDesignPalette p, bool en) => Row(children: [
        ZiPlatformBadgeIcon(platformId: spec.id, size: 42, palette: p),
        const SizedBox(width: 14),
        Expanded(child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
          Row(children: [
            Text(en ? spec.nameEn : spec.nameZh, style: TextStyle(fontSize: 21, fontWeight: FontWeight.w600, letterSpacing: -0.4, color: p.ink)),
            const SizedBox(width: 10),
            ZiBadge(label: liveLabel, color: liveColor, backgroundColor: liveColor.withValues(alpha: p.isDark ? 0.16 : 0.10), fontSize: 11, padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2)),
          ]),
          const SizedBox(height: 4),
          Text(en ? spec.descEn : spec.descZh, style: TextStyle(fontSize: 12.6, height: 1.5, color: p.muted)),
        ])),
      ]);

  Widget _buildDetailBanner(_LivePlatformStatus live, Color liveColor, ZiDesignPalette p) => Container(
        margin: const EdgeInsets.only(top: 16), padding: const EdgeInsets.symmetric(horizontal: 13, vertical: 10),
        decoration: BoxDecoration(color: liveColor.withValues(alpha: p.isDark ? 0.15 : 0.08), borderRadius: BorderRadius.circular(10), border: Border.all(color: liveColor.withValues(alpha: 0.35))),
        child: Row(children: [
          ZiIcon('spark', size: 14, color: liveColor),
          const SizedBox(width: 9),
          Expanded(child: Text([?live.detail, if (live.bindCode != null) '首次使用请向机器人发送 /bind ${live.bindCode} 完成私密授权'].join(' · '), style: TextStyle(fontSize: 12, height: 1.45, color: p.ink))),
          if (live.bindCode != null)
            ZiButton(label: '复制 /bind', fontSize: 11.2, padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3), palette: p, onTap: () {
              Clipboard.setData(ClipboardData(text: '/bind ${live.bindCode}'));
              widget.onToast('已复制 /bind ${live.bindCode}');
            }),
        ]),
      );

  Widget _buildDetailField(ZiConnectionFieldSpec f, ZiDesignPalette p, bool en) => Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
        const SizedBox(height: 14),
        Row(children: [
          Expanded(child: Text(en ? f.labelEn : f.labelZh, style: TextStyle(fontSize: 12.4, fontWeight: FontWeight.w600, color: p.ink))),
          if (f.secret)
            ZiHoverTap(
              onTap: () => setState(() { if (!_revealedKeys.remove(f.key)) _revealedKeys.add(f.key); }),
              builder: (_, hovered, _) => Text(_revealedKeys.contains(f.key) ? (en ? 'Hide' : '隐藏') : (en ? 'Show' : '显示'), style: TextStyle(fontSize: 11.4, fontWeight: FontWeight.w500, color: hovered ? p.brand : p.muted)),
            ),
        ]),
        const SizedBox(height: 6),
        ZiTextFieldBox(
          controller: _ctrls[f.key]!, focusNode: _focusNodes[f.key]!, palette: p, placeholder: f.hint,
          obscureText: f.secret && !_revealedKeys.contains(f.key), height: 36, padding: const EdgeInsets.symmetric(horizontal: 11),
          backgroundColor: p.surface.withValues(alpha: p.isDark ? 0.52 : 0.85), focusedBorderColor: p.brandRing,
          style: ZiTypography.mono(fontSize: 12.2, color: p.ink, lang: widget.lang), locale: ZiTypography.appLocale(widget.lang),
        ),
      ]);

  Widget _buildQrBox(ZiConnectionPlatformSpec spec, String? qrPayload, ZiDesignPalette p, bool en) {
    final live = _live[spec.id], hasCreds = live?.hasCredentials == true && spec.id != 'mobile';
    void openOrQrScan() {
      if (qrPayload != null) {
        _openQrModal(spec, en, modeIndex: _draftModeIdx, vals: {for (final e in _ctrls.entries) if (e.value.text.trim().isNotEmpty) e.key: e.value.text.trim()});
      } else {
        unawaited(_connectCurrent(spec, en, forceQr: true));
      }
    }

    final qrSub = switch (spec.id) {
      'qq' => en ? 'Scan with mobile QQ to create/link bot and auto-authorize your account.' : '使用手机 QQ 扫码即可一键生成或绑定机器人并自动授权当前账号，无需手动配置 AppID。',
      'feishu' => en ? 'Scan with Feishu / Lark to auto-create bot app and subscribe to WebSocket events.' : '使用手机飞书 / Lark 扫码即可一键创建机器人并开通长连接与收发权限，全程免手动操作。',
      'wechat' when _draftModeIdx == 1 => en ? 'Scan with WeCom to create an intelligent streaming bot in one click.' : '使用手机企业微信扫码即可一键创建智能机器人并建立流式长连接。',
      'wechat' => en ? 'Scan with WeChat to bind iLink personal bot and auto-authorize your account.' : '使用手机微信扫码即可登录 iLink 个人机器人；断开或关闭弹窗立即停止后台监听。',
      _ => en ? 'Click Connect to immediately pop open a real scannable QR code modal. Disconnecting sleeps with zero RAM.' : '点击连接后立即弹出高清可扫描二维码，手机扫码即可稳定连接；断开后立即回收监听与内存。',
    };

    return Container(
      margin: const EdgeInsets.only(top: 14), padding: const EdgeInsets.all(14),
      decoration: ziMutedCardDeco(p, radius: 11, color: p.shell.withValues(alpha: p.isDark ? 0.45 : 0.72), borderColor: qrPayload != null ? p.brandRing.withValues(alpha: 0.45) : p.line),
      child: Row(children: [
        ZiHoverTap(
          onTap: openOrQrScan,
          builder: (_, hovered, _) => Container(
            width: 92, height: 92,
            decoration: BoxDecoration(color: const Color(0xFFFFFFFF), borderRadius: BorderRadius.circular(11), border: Border.all(color: hovered ? p.brand : p.line, width: hovered ? 1.5 : 1)),
            child: qrPayload != null
                ? ZiQrCodeView(data: qrPayload, size: 90, quietModules: 3, borderRadius: 10)
                : Center(child: Column(mainAxisSize: MainAxisSize.min, children: [
                    ZiIcon('spark', size: 22, color: p.brand),
                    const SizedBox(height: 5),
                    Text(en ? 'Scan QR' : '点击扫码', style: const TextStyle(fontSize: 10.5, fontWeight: FontWeight.w600, color: Color(0xFF4B5563))),
                  ])),
          ),
        ),
        const SizedBox(width: 14),
        Expanded(child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
          Text(
            qrPayload != null
                ? (spec.id == 'mobile' && _mobilePairCode != null ? '扫码配对已就绪 · 配对码 ${formatPairCode(_mobilePairCode!)}' : (en ? 'Live QR Ready — Scan to Connect' : '实时二维码已就绪 · 扫码即连'))
                : (hasCreds ? (en ? 'Saved Credentials Ready · Or Re-scan QR' : '已保存凭据 · 可一键直连或重新扫码') : (en ? 'One-Click QR Pairing (Dormant)' : '一键扫码连接（当前休眠）')),
            style: TextStyle(fontSize: 13, fontWeight: FontWeight.w600, color: p.ink),
          ),
          const SizedBox(height: 4),
          Text(
            qrPayload != null
                ? (spec.id == 'mobile' && _mobileUrls.isNotEmpty ? '${_mobileUrls.first}${_mobileUrls.length > 1 ? ' 等 ${_mobileUrls.length} 个地址' : ''}' : (live?.detail ?? (en ? 'Click QR to enlarge for effortless scanning.' : '点击左侧二维码或下方按钮放大扫码。')))
                : qrSub,
            maxLines: 3, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.4, height: 1.45, color: p.muted),
          ),
          const SizedBox(height: 8),
          Wrap(spacing: 8, runSpacing: 6, children: [
            ZiButton(
              label: qrPayload != null ? (en ? 'Show Large QR' : '弹出高清二维码') : (hasCreds ? (en ? 'Re-scan QR' : '重新扫码绑定') : (en ? 'Generate QR & Connect' : '生成二维码并连接')),
              icon: 'spark', variant: hasCreds ? ZiButtonVariant.secondary : ZiButtonVariant.primary,
              fontSize: 11.4, padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4), palette: p, onTap: openOrQrScan,
            ),
            if (hasCreds && !_isLiveActive(live?.state ?? 'dormant'))
              ZiButton(label: en ? 'Quick Connect' : '用已存凭据直连', variant: ZiButtonVariant.primary, fontSize: 11.4, padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4), palette: p, onTap: () => unawaited(_connectCurrent(spec, en, forceQr: false))),
            if (qrPayload != null)
              ZiButton(label: en ? 'Copy Payload' : '复制配对载荷', icon: 'copy', fontSize: 11.4, padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4), palette: p, onTap: () { Clipboard.setData(ClipboardData(text: qrPayload)); widget.onToast('已复制配对载荷'); }),
          ]),
        ])),
      ]),
    );
  }

  Widget _buildDetail(ZiConnectionPlatformSpec spec, ConnectionDraft? existing, ZiDesignPalette p, bool en) {
    final modes = en ? spec.modesEn : spec.modesZh;
    final notifier = ref.read(connectionDraftsProvider.notifier);
    final live = _live[spec.id] ?? (id: spec.id, state: 'dormant', mode: null, detail: null, bindCode: null, qrPayload: null, hasCredentials: false);
    final stMeta = _connStatusMeta(live.state, p, en);
    final qrPayload = spec.id == 'mobile' ? _mobileQrPayload : live.qrPayload;
    final visibleFields = spec.fields.where((f) => f.onlyModeIndex == null || f.onlyModeIndex == _draftModeIdx).toList();

    return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
      Align(alignment: Alignment.centerLeft, child: ZiButton(icon: 'arrow-left', label: en ? 'Back to Connections' : '返回连接列表', radius: 8, padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6), palette: p, onTap: _closeDetail)),
      const SizedBox(height: 18),
      _buildDetailHeader(spec, stMeta.color, stMeta.label, p, en),
      if (live.detail != null || live.bindCode != null) _buildDetailBanner(live, stMeta.color, p),
      const SizedBox(height: 18),
      if (spec.id == 'peer_mesh')
        ZiPeerMeshDetailSection(
          palette: p, lang: widget.lang, en: en, localInfo: _localPeerInfo, peers: _peerNodes,
          onRefresh: () => _refreshStatus(silent: true), onToast: widget.onToast,
          onOpenLocalQr: () => _startConnection(kConnectionPlatforms.firstWhere((e) => e.id == 'mobile'), en, modeIndex: 0, vals: const {}, qrLogin: true, openModal: true),
        )
      else
        ZiGlassCard(
          palette: p,
          useGradient: true,
          padding: const EdgeInsets.all(16),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Row(
                children: [
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Text(
                          en ? 'Enable Channel' : '启用该连接通道',
                          style: TextStyle(fontSize: 13, fontWeight: FontWeight.w600, color: p.ink),
                        ),
                        const SizedBox(height: 2),
                        Text(
                          en ? 'Allow daemon to start listener once backend connects' : '按需激活接入通道，断开即停止后台任务',
                          style: TextStyle(fontSize: 11.8, color: p.muted),
                        ),
                      ],
                    ),
                  ),
                  ZiToggleSwitch(value: _draftEnabled, palette: p, onChanged: (v) => setState(() => _draftEnabled = v)),
                ],
              ),
              if (modes.length > 1) ...[
                ziDivider(p, margin: const EdgeInsets.symmetric(vertical: 14)),
                Text(en ? 'Transport Mode' : '接入模式', style: TextStyle(fontSize: 12.6, fontWeight: FontWeight.w600, color: p.ink)),
                const SizedBox(height: 8),
                Wrap(spacing: 8, runSpacing: 8, children: [
                  for (var i = 0; i < modes.length; i++)
                    ZiButton(label: modes[i], variant: ZiButtonVariant.chip, selected: _draftModeIdx == i, palette: p, onTap: () => setState(() => _draftModeIdx = i)),
                ]),
              ],
              if (spec.supportsQrPlaceholder) _buildQrBox(spec, qrPayload, p, en),
              if (visibleFields.isNotEmpty) ...[
                ziDivider(p, margin: const EdgeInsets.only(top: 16, bottom: 2)),
                Text(spec.supportsQrPlaceholder && spec.id != 'mobile' ? (en ? 'Optional / Manual Configuration' : '可选参数 / 手动填写凭据') : (en ? 'Channel Settings' : '连接参数配置'), style: TextStyle(fontSize: 12, fontWeight: FontWeight.w600, color: p.muted)),
                for (final f in visibleFields) _buildDetailField(f, p, en),
              ],
              if (spec.id == 'mobile' && _pairedDevices.isNotEmpty) ...[
                const SizedBox(height: 14),
                Text(en ? 'Paired Mobile Devices' : '已授权手机设备', style: TextStyle(fontSize: 12.4, fontWeight: FontWeight.w600, color: p.ink)),
                const SizedBox(height: 8),
                for (final dev in _pairedDevices)
                  Container(
                    margin: const EdgeInsets.only(bottom: 6), padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 8), decoration: ziMutedCardDeco(p, radius: 9),
                    child: Row(children: [
                      Expanded(child: Text('${dev.name} (${dev.deviceId})', maxLines: 1, overflow: TextOverflow.ellipsis, style: ZiTypography.mono(fontSize: 11.8, color: p.ink))),
                      ZiButton(label: en ? 'Revoke' : '吊销', variant: ZiButtonVariant.danger, fontSize: 11.2, padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 3), palette: p, onTap: () async {
                        await ref.read(workbenchProvider.notifier).mobileDeviceRevoke(dev.deviceId);
                        await _refreshStatus(silent: true);
                        widget.onToast('已吊销设备 ${dev.name}');
                      }),
                    ]),
                  ),
              ],
              const SizedBox(height: 18),
              Wrap(spacing: 10, runSpacing: 8, crossAxisAlignment: WrapCrossAlignment.center, children: [
                ZiButton(
                  label: _busy ? (en ? 'Working...' : '处理中…') : (spec.id == 'mobile' ? (en ? 'Start Mobile Pairing' : '开启手机配对') : (_isLiveActive(live.state) ? (en ? 'Reconnect' : '重新连接') : (en ? 'Connect Channel' : '连接通道'))),
                  variant: ZiButtonVariant.primary, palette: p, onTap: () => _connectCurrent(spec, en),
                ),
                if (_isLiveActive(live.state) || live.state == 'error')
                  ZiButton(label: en ? 'Disconnect (Sleep)' : '断开并休眠', variant: ZiButtonVariant.danger, palette: p, onTap: () => _disconnectCurrent(spec, en)),
                ZiButton(label: en ? 'Refresh Status' : '刷新状态', palette: p, onTap: () => _refreshStatus()),
                if (existing?.saved == true)
                  ZiButton(label: en ? 'Clear Draft' : '清空表单', palette: p, onTap: () { for (final c in _ctrls.values) { c.clear(); } notifier.clearDraft(spec.id); widget.onToast(en ? 'Cleared' : '已清空表单'); }),
              ]),
            ],
          ),
        ),
      ],
    );
  }
}

class _PlatformCard extends StatelessWidget {
  const _PlatformCard({required this.spec, required this.draft, required this.live, required this.palette, required this.en, required this.onTap, this.onQuickConnect});
  final ZiConnectionPlatformSpec spec;
  final ConnectionDraft? draft;
  final _LivePlatformStatus? live;
  final ZiDesignPalette palette;
  final bool en;
  final VoidCallback onTap;
  final VoidCallback? onQuickConnect;

  @override
  Widget build(BuildContext context) {
    final p = palette, st = live?.state ?? 'dormant', connected = st == 'connected', coloredPill = st != 'dormant';
    final hasSavedCreds = connected || (live?.hasCredentials == true) || (draft?.saved == true);
    final meta = _connStatusMeta(st, p, en, cardMode: true), statusColor = meta.color;
    final showScanPill = !connected && st == 'dormant' && spec.supportsQrPlaceholder && (spec.id == 'mobile' || !(live?.hasCredentials == true));
    final pillText = showScanPill ? (en ? 'Scan QR' : '扫码连接') : meta.label;

    return ZiHoverTap(
      onTap: onTap,
      builder: (_, hovered, _) => AnimatedContainer(
        duration: const Duration(milliseconds: 145), padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 13),
        decoration: BoxDecoration(
          color: p.surface.withValues(alpha: p.isDark ? (hovered ? 0.64 : 0.48) : (hovered ? 0.96 : 0.86)),
          borderRadius: BorderRadius.circular(14), border: Border.all(color: hovered ? p.brandRing.withValues(alpha: 0.55) : p.line),
          boxShadow: [BoxShadow(color: p.isDark ? const Color(0x28000000) : const Color(0x0B30160A), blurRadius: hovered ? 16 : 10, offset: const Offset(0, 3))],
        ),
        child: Row(children: [
          ZiPlatformBadgeIcon(platformId: spec.id, size: 34, palette: p, saved: connected || (live?.hasCredentials == true)),
          const SizedBox(width: 13),
          Expanded(child: Column(crossAxisAlignment: CrossAxisAlignment.start, mainAxisSize: MainAxisSize.min, children: [
            Text(en ? spec.nameEn : spec.nameZh, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 14, fontWeight: FontWeight.w600, color: p.ink)),
            if (live?.detail != null || hasSavedCreds) ...[
              const SizedBox(height: 1.5),
              Text(live?.detail ?? (en ? 'Dormant · Saved' : '休眠中 · 已保存凭据'), maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.2, color: statusColor)),
            ],
          ])),
          const SizedBox(width: 8),
          GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTap: (onQuickConnect != null && !connected) ? onQuickConnect : onTap,
            child: AnimatedContainer(
              duration: const Duration(milliseconds: 140), padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 5),
              decoration: BoxDecoration(
                color: coloredPill ? statusColor.withValues(alpha: p.isDark ? 0.20 : 0.12) : (hovered ? p.sendHover : p.brand),
                borderRadius: BorderRadius.circular(999), border: coloredPill ? Border.all(color: statusColor.withValues(alpha: 0.35)) : null,
              ),
              child: Text(pillText, style: TextStyle(fontSize: 11.8, fontWeight: FontWeight.w600, color: coloredPill ? statusColor : p.brandOn)),
            ),
          ),
          const SizedBox(width: 8),
          ZiIcon('chevron', size: 14, color: hovered ? p.ink : p.muted),
        ]),
      ),
    );
  }
}
