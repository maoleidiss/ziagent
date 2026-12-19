import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../protocol/models.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/zi_theme.dart';
import 'zi_controls.dart';

typedef ZiPeerNodeView = ({
  String peerId,
  String endpointId,
  String hostName,
  String os,
  bool connected,
});

/// 设置 -> 连接 -> PC 协同互联（Win / Mac / Linux 单栈 iroh 1.6 网状节点协同）。
class ZiPeerMeshDetailSection extends ConsumerStatefulWidget {
  const ZiPeerMeshDetailSection({
    super.key,
    required this.palette,
    required this.lang,
    required this.en,
    required this.localInfo,
    required this.peers,
    required this.onRefresh,
    required this.onToast,
    required this.onOpenLocalQr,
  });

  final ZiDesignPalette palette;
  final String lang;
  final bool en;
  final Map<String, String> localInfo;
  final List<ZiPeerNodeView> peers;
  final Future<void> Function() onRefresh;
  final ValueChanged<String> onToast;
  final Future<void> Function() onOpenLocalQr;

  @override
  ConsumerState<ZiPeerMeshDetailSection> createState() => _ZiPeerMeshDetailSectionState();
}

class _ZiPeerMeshDetailSectionState extends ConsumerState<ZiPeerMeshDetailSection> {
  final TextEditingController _qrInputCtrl = TextEditingController();
  final FocusNode _qrInputFocus = FocusNode();
  final TextEditingController _cmdCtrl = TextEditingController();
  final FocusNode _cmdFocus = FocusNode();
  bool _busy = false;
  String? _inspectedPeerId;
  String? _selectedSessionId;
  SessionCatalog? _remoteCatalog;

  @override
  void dispose() {
    _qrInputCtrl.dispose();
    _qrInputFocus.dispose();
    _cmdCtrl.dispose();
    _cmdFocus.dispose();
    super.dispose();
  }

  Future<void> _pairWithPayload() async {
    final raw = _qrInputCtrl.text.trim();
    if (raw.isEmpty || _busy) return;
    setState(() => _busy = true);
    try {
      final res = await ref.read(workbenchProvider.notifier).peerMeshPair(raw);
      final peer = res['peer'] is Map ? res['peer'] as Map : const {};
      final host = (peer['host_name'] ?? 'Peer PC').toString();
      _qrInputCtrl.clear();
      await widget.onRefresh();
      widget.onToast(widget.en ? 'Paired with $host' : '已互联电脑：$host');
    } catch (e) {
      widget.onToast('${widget.en ? 'Pair failed' : '互联配对失败'}：$e');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _syncPersonal(ZiPeerNodeView peer) async {
    if (_busy) return;
    setState(() => _busy = true);
    try {
      final res = await ref.read(workbenchProvider.notifier).peerMeshSyncPersonal(peer.endpointId);
      final pushed = res['pushed_ops'] ?? 0;
      final pulled = res['pulled_applied'] ?? 0;
      widget.onToast(
        widget.en
            ? 'Synced with ${peer.hostName} (+$pulled / ↑$pushed)'
            : '已与 ${peer.hostName} 完成个人空间同步（拉取 $pulled / 推送 $pushed）',
      );
    } catch (e) {
      widget.onToast('${widget.en ? 'Sync failed' : '跨机同步失败'}：$e');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _inspectSessions(ZiPeerNodeView peer) async {
    if (_busy) return;
    setState(() => _busy = true);
    try {
      final cat = await ref.read(workbenchProvider.notifier).peerMeshRemoteSessions(peer.endpointId);
      if (!mounted) return;
      setState(() {
        _inspectedPeerId = peer.endpointId;
        _remoteCatalog = cat;
        _selectedSessionId = cat.open.isNotEmpty ? cat.open.first.sessionId : null;
      });
    } catch (e) {
      widget.onToast('${widget.en ? 'Load remote sessions failed' : '读取远程会话失败'}：$e');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _sendRemoteCommand(ZiPeerNodeView peer) async {
    final msg = _cmdCtrl.text.trim();
    if (msg.isEmpty || _busy) return;
    setState(() => _busy = true);
    try {
      await ref.read(workbenchProvider.notifier).peerMeshRemoteCommand(
            peer: peer.endpointId,
            sessionId: _selectedSessionId,
            message: msg,
          );
      _cmdCtrl.clear();
      widget.onToast(widget.en ? 'Sent to ${peer.hostName}' : '已向 ${peer.hostName} 派发跨机指令');
    } catch (e) {
      widget.onToast('${widget.en ? 'Remote command failed' : '派发失败'}：$e');
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  String _shortId(String id) =>
      id.length > 18 ? '${id.substring(0, 10)}…${id.substring(id.length - 6)}' : id;

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final en = widget.en;
    final hostName = widget.localInfo['host_name'] ?? 'Workstation';
    final osName = widget.localInfo['os'] ?? 'desktop';
    final nodeId = widget.localInfo['endpoint_id'] ?? '';

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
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
                          en ? 'Local Node ($hostName · $osName)' : '本机节点：$hostName（$osName）',
                          style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w600, color: p.ink),
                        ),
                        const SizedBox(height: 3),
                        Text(
                          nodeId.isNotEmpty
                              ? '${en ? 'Node ID' : '公钥'} ${_shortId(nodeId)}'
                              : (en ? 'Dormant until paired' : '未配对前休眠（零后台内存）'),
                          style: ZiTypography.mono(fontSize: 11.4, color: p.muted, lang: widget.lang),
                        ),
                      ],
                    ),
                  ),
                  ZiButton(
                    label: en ? 'Generate Host QR' : '生成本机配对码',
                    icon: 'spark',
                    variant: ZiButtonVariant.primary,
                    palette: p,
                    onTap: () => unawaited(widget.onOpenLocalQr()),
                  ),
                ],
              ),
              ziDivider(p, margin: const EdgeInsets.symmetric(vertical: 14)),
              Text(
                en ? 'Connect Another PC (Win / Mac / Linux)' : '连接另一台 ZiAgent 电脑（Win / Mac / Linux）',
                style: TextStyle(fontSize: 12.6, fontWeight: FontWeight.w600, color: p.ink),
              ),
              const SizedBox(height: 4),
              Text(
                en
                    ? 'Copy the v2 pairing payload from another PC and paste below to link daemons over iroh E2EE QUIC.'
                    : '从另一台电脑复制「生成本机配对码」的 JSON 载荷粘贴到下方，即可建立端到端加密跨机直连与互发指令。',
                style: TextStyle(fontSize: 11.6, height: 1.45, color: p.muted),
              ),
              const SizedBox(height: 10),
              ZiTextFieldBox(
                controller: _qrInputCtrl,
                focusNode: _qrInputFocus,
                palette: p,
                placeholder: en ? '{"v":2,"code":...}' : '粘贴另一台电脑的配对载荷 JSON…',
                height: 38,
                padding: const EdgeInsets.symmetric(horizontal: 11),
                backgroundColor: p.surface.withValues(alpha: p.isDark ? 0.52 : 0.85),
                focusedBorderColor: p.brandRing,
                style: ZiTypography.mono(fontSize: 12, color: p.ink, lang: widget.lang),
                locale: ZiTypography.appLocale(widget.lang),
              ),
              const SizedBox(height: 10),
              Wrap(
                spacing: 8,
                runSpacing: 8,
                children: [
                  ZiButton(
                    label: _busy ? (en ? 'Connecting...' : '配对中…') : (en ? 'Pair PC' : '连接电脑'),
                    variant: ZiButtonVariant.primary,
                    palette: p,
                    onTap: () => unawaited(_pairWithPayload()),
                  ),
                  ZiButton(
                    label: en ? 'Paste Clipboard' : '从剪贴板填入',
                    palette: p,
                    onTap: () {
                      unawaited(Clipboard.getData(Clipboard.kTextPlain).then((clip) {
                        final t = clip?.text?.trim() ?? '';
                        if (t.isNotEmpty) _qrInputCtrl.text = t;
                      }));
                    },
                  ),
                  ZiButton(
                    label: en ? 'Refresh' : '刷新节点',
                    palette: p,
                    onTap: () => unawaited(widget.onRefresh()),
                  ),
                ],
              ),
            ],
          ),
        ),
        const SizedBox(height: 16),
        ZiGlassCard(
          palette: p,
          padding: const EdgeInsets.all(16),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              ZiHopNumber(
                prefix: en ? 'Paired PCs (' : '已互联电脑（',
                text: '${widget.peers.length}',
                suffix: en ? ')' : '）',
                style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w600, color: p.ink),
              ),
              const SizedBox(height: 10),
              if (widget.peers.isEmpty)
                Text(
                  en
                      ? 'No peer PCs paired yet. Local daemon stays dormant with 0 background mesh traffic.'
                      : '暂未互联其他电脑；当前仅在按需配对后唤醒协同通道。',
                  style: TextStyle(fontSize: 12, color: p.muted),
                ),
              for (final peer in widget.peers) ...[
                Container(
                  margin: const EdgeInsets.only(bottom: 10),
                  padding: const EdgeInsets.all(12),
                  decoration: ziMutedCardDeco(p, radius: 10),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      Row(
                        children: [
                          Expanded(
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: [
                                Row(
                                  children: [
                                    Text(
                                      peer.hostName,
                                      style: TextStyle(fontSize: 13.2, fontWeight: FontWeight.w600, color: p.ink),
                                    ),
                                    const SizedBox(width: 8),
                                    ZiBadge(
                                      label: peer.os,
                                      color: p.muted,
                                      backgroundColor: p.surface,
                                      fontSize: 10.5,
                                      padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1.5),
                                    ),
                                    const SizedBox(width: 6),
                                    ZiBadge(
                                      label: peer.connected
                                          ? (en ? 'Live' : '已连通')
                                          : (en ? 'Standby' : '待机'),
                                      color: peer.connected ? p.success : p.muted,
                                      backgroundColor: (peer.connected ? p.success : p.muted)
                                          .withValues(alpha: p.isDark ? 0.16 : 0.10),
                                      fontSize: 10.5,
                                      padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1.5),
                                    ),
                                  ],
                                ),
                                const SizedBox(height: 3),
                                Text(
                                  _shortId(peer.endpointId),
                                  style: ZiTypography.mono(fontSize: 11, color: p.muted, lang: widget.lang),
                                ),
                              ],
                            ),
                          ),
                        ],
                      ),
                      const SizedBox(height: 10),
                      Wrap(
                        spacing: 8,
                        runSpacing: 6,
                        children: [
                          ZiButton(
                            label: en ? 'Remote Sessions' : '查看会话 / 派发指令',
                            fontSize: 11.4,
                            padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 4),
                            palette: p,
                            onTap: () => unawaited(_inspectSessions(peer)),
                          ),
                          ZiButton(
                            label: en ? 'Sync Personal Space' : '双向同步个人空间',
                            fontSize: 11.4,
                            padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 4),
                            palette: p,
                            onTap: () => unawaited(_syncPersonal(peer)),
                          ),
                          ZiButton(
                            label: en ? 'Remove' : '移除',
                            variant: ZiButtonVariant.danger,
                            fontSize: 11.4,
                            padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 4),
                            palette: p,
                            onTap: () async {
                              await ref.read(workbenchProvider.notifier).peerMeshRemove(peer.endpointId);
                              if (_inspectedPeerId == peer.endpointId && mounted) {
                                setState(() {
                                  _inspectedPeerId = null;
                                  _remoteCatalog = null;
                                });
                              }
                              await widget.onRefresh();
                            },
                          ),
                        ],
                      ),
                      ZiCollapsible(
                        expanded: _inspectedPeerId == peer.endpointId && _remoteCatalog != null,
                        duration: const Duration(milliseconds: 185),
                        reverseDuration: const Duration(milliseconds: 150),
                        child: _remoteCatalog != null
                            ? Column(
                                crossAxisAlignment: CrossAxisAlignment.stretch,
                                children: [
                                  ziDivider(p, margin: const EdgeInsets.symmetric(vertical: 10)),
                                  ZiHopNumber(
                                    prefix: en ? 'Remote Open Sessions (' : '对方活跃会话（',
                                    text: '${_remoteCatalog!.open.length}',
                                    suffix: en ? ')' : '）— 选择目标会话后可直接发送跨机指令：',
                                    style: TextStyle(fontSize: 11.6, fontWeight: FontWeight.w600, color: p.muted),
                                  ),
                                  const SizedBox(height: 6),
                                  Wrap(
                                    spacing: 6,
                                    runSpacing: 6,
                                    children: [
                                      ZiButton(
                                        label: en ? 'New Remote Session' : '新建远程会话',
                                        variant: ZiButtonVariant.chip,
                                        selected: _selectedSessionId == null,
                                        fontSize: 11.2,
                                        palette: p,
                                        onTap: () => setState(() => _selectedSessionId = null),
                                      ),
                                      for (final s in _remoteCatalog!.open.take(6))
                                        ZiButton(
                                          label: s.title.isNotEmpty ? s.title : s.name,
                                          variant: ZiButtonVariant.chip,
                                          selected: _selectedSessionId == s.sessionId,
                                          fontSize: 11.2,
                                          palette: p,
                                          onTap: () => setState(() => _selectedSessionId = s.sessionId),
                                        ),
                                    ],
                                  ),
                                  const SizedBox(height: 8),
                                  Row(
                                    children: [
                                      Expanded(
                                        child: ZiTextFieldBox(
                                          controller: _cmdCtrl,
                                          focusNode: _cmdFocus,
                                          palette: p,
                                          placeholder: en ? 'Send instruction to ${peer.hostName}...' : '向 ${peer.hostName} 发送消息或委派指令…',
                                          height: 34,
                                          padding: const EdgeInsets.symmetric(horizontal: 10),
                                          backgroundColor: p.surface.withValues(alpha: p.isDark ? 0.55 : 0.9),
                                          focusedBorderColor: p.brandRing,
                                          style: TextStyle(fontSize: 12.2, color: p.ink),
                                          locale: ZiTypography.appLocale(widget.lang),
                                        ),
                                      ),
                                      const SizedBox(width: 8),
                                      ZiButton(
                                        label: en ? 'Send' : '发送',
                                        variant: ZiButtonVariant.primary,
                                        palette: p,
                                        onTap: () => unawaited(_sendRemoteCommand(peer)),
                                      ),
                                    ],
                                  ),
                                ],
                              )
                            : const SizedBox.shrink(),
                      ),
                    ],
                  ),
                ),
              ],
            ],
          ),
        ),
      ],
    );
  }
}
