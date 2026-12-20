import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart';

import '../net/android_shell_channel.dart';
import '../state/mobile_state.dart';
import '../theme/liquid_glass_params.dart';
import '../theme/mobile_theme.dart';
import 'mobile_composer.dart';
import 'mobile_glass_motion.dart';
import 'mobile_icon.dart';
import 'portrait_3d.dart';
import 'qr_pair_sheet.dart';
import 'settings_ecg_card.dart';

/// 第 5 页：设置（像素 ECG 延迟卡 + 四大清晰分区：外观与交互 / 模型与对话 / 个人资料 / 保活与关于）。
class ZiViewSettings extends ConsumerStatefulWidget {
  const ZiViewSettings({super.key, required this.responsive});
  final ZiMobileResponsive responsive;
  @override
  ConsumerState<ZiViewSettings> createState() => _ZiViewSettingsState();
}

class _ZiViewSettingsState extends ConsumerState<ZiViewSettings> {
  String _section = 'appearance';
  GlassScope _glassScopeSel = GlassScope.dock;
  bool _mobileDetailOpen = false;
  bool _qrPasteOpen = false;
  bool _cameraPermissionBlocked = false;
  final _qrCtrl = TextEditingController(), _nickCtrl = TextEditingController(), _bioCtrl = TextEditingController(), _companionNameCtrl = TextEditingController(), _companionSoulCtrl = TextEditingController();
  final _qrFocus = FocusNode(), _nickFocus = FocusNode(), _bioFocus = FocusNode(), _companionNameFocus = FocusNode(), _companionSoulFocus = FocusNode();
  String _companionStyle = 'warm_pal';
  VoidCallback? _unregBack;
  ZiMobileBackRegistry? _boundBackRegistry;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final reg = ZiBackScope.maybeOf(context);
    if (!identical(reg, _boundBackRegistry)) {
      _unregBack?.call();
      _boundBackRegistry = reg;
      _unregBack = reg?.register(_handleBack, priority: 60);
    }
  }

  bool _handleBack() {
    if (!mounted || ref.read(mobileProvider).tab != MobileTab.settings) return false;
    if (_qrPasteOpen) {
      FocusManager.instance.primaryFocus?.unfocus();
      setState(() => _qrPasteOpen = false);
      return true;
    }
    if (_mobileDetailOpen && !widget.responsive.isSplit) {
      FocusManager.instance.primaryFocus?.unfocus();
      setState(() => _mobileDetailOpen = false);
      return true;
    }
    return false;
  }

  @override
  void dispose() {
    _unregBack?.call();
    _qrCtrl.dispose();
    _qrFocus.dispose();
    _nickCtrl.dispose();
    _nickFocus.dispose();
    _bioCtrl.dispose();
    _bioFocus.dispose();
    _companionNameCtrl.dispose();
    _companionNameFocus.dispose();
    _companionSoulCtrl.dispose();
    _companionSoulFocus.dispose();
    super.dispose();
  }

  void _openSection(String sec) {
    final normalized = sec == 'lab' ? 'appearance' : sec;
    setState(() {
      _section = normalized;
      _mobileDetailOpen = true;
      if (normalized == 'profile') {
        final prof = ref.read(mobileProvider).profile;
        _nickCtrl.text = prof.nickname;
        _bioCtrl.text = prof.bio;
        _companionNameCtrl.text = prof.companionName;
        _companionSoulCtrl.text = prof.companionSoul;
        _companionStyle = prof.companionStyle;
      }
      if (normalized == 'archived') {
        unawaited(ref.read(mobileProvider.notifier).fetchArchivedSessions());
      }
    });
  }

  Future<void> _scanOrPastePair(MobileNotifier notifier) => runMobileQrScan(
        isMounted: () => mounted,
        notifier: notifier,
        onPermissionBlocked: (blocked) { if (mounted) setState(() => _cameraPermissionBlocked = blocked); },
        onPasteFallback: () { if (mounted) setState(() { _cameraPermissionBlocked = false; _qrPasteOpen = true; }); },
      );

  @override
  Widget build(BuildContext context) {
    ref.watch(mobileProvider.select((s) => (
      s.fontScale, s.auraIntensity, s.ziAvatarSize, s.ziNameScale, s.localAvatarPreset,
      s.highFpsWave, s.glassBoost, s.hapticsEnabled,
      s.sendOnEnter, s.asyncMode, s.streamRender, s.autoScrollOnReply, s.copyPlainText, s.selectedEffort,
      s.thoughtDefaultExpanded, s.archivedSessions, s.activeSession?.outputStyle, s.activeSessionId,
      s.settingsSectionRequest, s.historyStatus, s.sessionFailure, s.activeSession != null,
      s.loadingSessionIds.contains(s.activeSessionId),
      s.modelAdmin, s.isPaired, s.pairingBusy, s.hasMultipleHosts, s.pairedHosts, s.credentials,
      s.hostsVault, s.profile, ((_mobileDetailOpen || widget.responsive.isSplit) && _section == 'connection') ? s.telemetry : null,
    )));
    final st = ref.read(mobileProvider);
    final notifier = ref.read(mobileProvider.notifier);
    final p = st.palette;
    // 抽屉底部快捷栏的分区打开请求（归档/连接）：消费后打开对应分区。
    final sectionReq = st.settingsSectionRequest;
    if (sectionReq != null) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted) return;
        notifier.consumeSettingsSectionRequest();
        _openSection(sectionReq);
      });
    }
    if (widget.responsive.isSplit) {
      return Row(
        children: [
          SizedBox(
            width: widget.responsive.sidePaneWidth,
            child: Container(
              decoration: BoxDecoration(border: Border(right: BorderSide(color: p.borderSoft, width: 0.5))),
              child: _buildMainPane(st, p, highlightSection: _section),
            ),
          ),
          Expanded(child: _buildDetailPane(st, notifier, p, showBack: false)),
        ],
      );
    }
    return ZiSubviewPushHost(
      showDetail: _mobileDetailOpen,
      onPopDetail: () => setState(() => _mobileDetailOpen = false),
      mainChild: _buildMainPane(st, p),
      detailChild: _buildDetailPane(st, notifier, p, showBack: true),
    );
  }

  Widget _buildMainPane(MobileAppState st, ZiMobilePalette p, {String? highlightSection}) {
    final padTop = MediaQuery.paddingOf(context).top;
    return ListView(
      padding: EdgeInsets.fromLTRB(16, padTop + 14, 16, 28),
      children: [
        Padding(padding: const EdgeInsets.only(right: 52, bottom: 14), child: Text('设置', style: TextStyle(fontSize: 28, fontWeight: FontWeight.w800, color: p.fg))),
        ZiSpringTap(
          onTap: () => _openSection('connection'),
          pressDelta: 0.015,
          child: Consumer(builder: (_, cRef, _) {
            final slice = cRef.watch(mobileProvider.select((s) => (s.telemetry, s.highFpsWave)));
            return ZiPixelEcgCard(palette: ZiMobilePalette.white, telemetry: slice.$1, active: highlightSection == 'connection', highFpsWave: slice.$2);
          }),
        ),
        const SizedBox(height: 14),
        _navGroup(p, [
          ('appearance', 'palette', '外观与交互', '${p.label}${st.hapticsEnabled ? ' · 震动开' : ' · 静音'}', highlightSection == 'appearance'),
          ('chatModel', 'bubble', '模型与对话', st.modelAdmin.defaultModel.isNotEmpty ? ziShortModelId(st.modelAdmin.defaultModel) : (st.selectedEffort?.toUpperCase() ?? '默认'), highlightSection == 'chatModel'),
          ('archived', 'archive', '归档会话', st.archivedSessions.isEmpty ? '管理归档' : '${st.archivedSessions.length} 条', highlightSection == 'archived'),
          ('profile', 'users', '个人资料', st.profile.nickname, highlightSection == 'profile'),
          ('about', 'wrench', '保活与关于', 'v1.25.0', highlightSection == 'about'),
        ]),
      ],
    );
  }

  Widget _navGroup(ZiMobilePalette p, List<(String id, String icon, String label, String meta, bool active)> rows) => Container(
        decoration: BoxDecoration(
          color: p.surfaceElevated,
          borderRadius: BorderRadius.circular(18),
          border: Border.all(color: p.borderSubtle),
          
        ),
        child: Column(children: [
          for (var i = 0; i < rows.length; i++)
            ZiSpringTap(
              onTap: () => _openSection(rows[i].$1),
              pressDelta: 0.014,
              child: Container(
                padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 13.5),
                decoration: BoxDecoration(
                  color: rows[i].$5 ? p.surfaceSubtle : null,
                  borderRadius: BorderRadius.vertical(
                    top: i == 0 ? const Radius.circular(18) : Radius.zero,
                    bottom: i == rows.length - 1 ? const Radius.circular(18) : Radius.zero,
                  ),
                  border: i < rows.length - 1 ? Border(bottom: BorderSide(color: p.borderSubtle, width: 0.5)) : null,
                ),
                child: Row(children: [
                  ZiMobileIcon(rows[i].$2, size: 18, color: p.fgSecondary),
                  const SizedBox(width: 12),
                  Text(rows[i].$3, style: TextStyle(fontSize: 14.5, fontWeight: FontWeight.w500, color: p.fg)),
                  const Spacer(),
                  Text(rows[i].$4, style: TextStyle(fontSize: 12.6, color: p.fgMuted)),
                  const SizedBox(width: 6),
                  ZiMobileIcon('chev-r', size: 14, color: p.fgMuted),
                ]),
              ),
            ),
        ]),
      );

  Widget _buildDetailPane(MobileAppState st, MobileNotifier notifier, ZiMobilePalette p, {required bool showBack}) {
    final padTop = MediaQuery.paddingOf(context).top;
    final padBot = MediaQuery.paddingOf(context).bottom;
    final kb = MediaQuery.viewInsetsOf(context).bottom;
    final title = switch (_section) { 'connection' => '连接与设备配对', 'profile' => '个人资料', 'chatModel' => '模型与对话', 'archived' => '归档会话', 'about' => '保活与关于', _ => '外观与交互' };
    return GestureDetector(
      behavior: HitTestBehavior.translucent,
      onTap: () => FocusManager.instance.primaryFocus?.unfocus(),
      child: Container(
        color: p.bg,
        child: Column(children: [
          Container(
            padding: EdgeInsets.fromLTRB(14, padTop + 10, 68, 10),
            decoration: BoxDecoration(color: p.bgFade92, border: Border(bottom: BorderSide(color: p.borderSubtle, width: 0.5))),
            child: Row(children: [
              if (showBack) ...[
                ZiSpringTap(
                  onTap: () { FocusManager.instance.primaryFocus?.unfocus(); setState(() => _mobileDetailOpen = false); },
                  child: Padding(padding: const EdgeInsets.all(4), child: ZiMobileIcon('arrow-l', size: 19, color: p.fg)),
                ),
                const SizedBox(width: 10),
              ],
              Text(title, style: TextStyle(fontSize: 17, fontWeight: FontWeight.w700, color: p.fg)),
            ]),
          ),
          Expanded(
            child: ListView(
              padding: EdgeInsets.fromLTRB(18, 18, 18, 18 + (kb > 0 ? kb + 8 : padBot)),
              children: switch (_section) {
                'connection' => _buildConnectionSection(st, notifier, p),
                'profile' => _buildProfileSection(st, notifier, p),
                'chatModel' => _buildChatModelSection(st, notifier, p),
                'archived' => _buildArchivedSection(st, notifier, p),
                'about' => _buildAboutSection(p),
                _ => _buildAppearanceSection(st, notifier, p),
              },
            ),
          ),
        ]),
      ),
    );
  }

  Widget _actionBtn(String label, ZiMobilePalette p, VoidCallback onTap, {Color? bg, Color? fg, Color? border, double fontSize = 13.5, FontWeight weight = FontWeight.w600, double radius = 14, EdgeInsetsGeometry padding = const EdgeInsets.symmetric(vertical: 11)}) =>
      ZiSpringTap(
        onTap: onTap,
        child: Container(
          padding: padding,
          decoration: BoxDecoration(color: bg ?? p.surfaceElevated, borderRadius: BorderRadius.circular(radius), border: border != null ? Border.all(color: border) : null),
          child: Center(child: Text(label, style: TextStyle(fontSize: fontSize, fontWeight: weight, color: fg ?? p.fg))),
        ),
      );

  Widget _tagPill(String label, Color bg, Color fg, {Color? border, EdgeInsetsGeometry margin = EdgeInsets.zero, VoidCallback? onTap}) {
    final body = Container(
      margin: margin,
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
      decoration: BoxDecoration(color: bg, borderRadius: BorderRadius.circular(999), border: border != null ? Border.all(color: border) : null),
      child: Text(label, style: TextStyle(fontSize: 11.4, fontWeight: FontWeight.w600, color: fg)),
    );
    return onTap != null ? ZiSpringTap(onTap: onTap, child: body) : body;
  }

  List<Widget> _buildConnectionSection(MobileAppState st, MobileNotifier notifier, ZiMobilePalette p) {
    // 直连优先、中继兜底：reconnecting 时显示「重连中」而非误报「未连接」。
    final linkState = st.telemetry.state;
    final pathLabel = (linkState == 'reconnecting' || linkState == 'connecting')
        ? '重连中…'
        : switch (st.telemetry.pathType) { 'lan' => '局域网 UDP 直连', 'direct' => st.telemetry.probeLast.isEmpty ? '跨网直连（IPv6/打洞）' : '跨网直连·${st.telemetry.probeLast}', 'relay' => '自定义中继连接', _ => '未连接' };
    final hostTitle = st.telemetry.hostName.isNotEmpty ? st.telemetry.hostName : (st.credentials?.hostName.isNotEmpty == true ? st.credentials!.hostName : '未配对');
    final eid = st.credentials?.peerEndpointId ?? '';
    final effRtt = st.telemetry.pingRttMs ?? st.telemetry.rttMs;
    String diagAdvice() {
      if (!st.telemetry.isConnected) {
        if (st.telemetry.state == 'reconnecting' || st.telemetry.state == 'connecting') {
          return '连接暂时中断，正在自动重连：手机会自动重连，无需反复打开应用；若数分钟后仍未恢复，请确认 PC 端守护进程在线并复制下方诊断报告。';
        }
        return '当前未连接：请确认 PC 端 ZiAgent 守护进程正在运行，且手机与 PC 网络互通（同网段直连或跨网打洞可达）。';
      }
      if (st.sessionFailure.isNotEmpty) return '网络已连接，${st.sessionFailure}';
      if (st.loadingSessionIds.contains(st.activeSessionId)) return '网络已连接，正在等待电脑返回会话内容。';
      if (effRtt != null && effRtt >= 140) {
        return '路径已直连但延迟偏高：多为运营商跨网绕路或信号弱，可尝试切换网络（Wi-Fi/5G）对比。';
      }
      final jitter = st.telemetry.jitterMs;
      if (jitter != null && jitter >= 30) {
        return '延迟抖动偏大：信号不稳定或网络拥塞时常见，短暂重试即可恢复；长时间发生请复制诊断报告反馈。';
      }
      return '网络已连接。连接耗时和往返延迟只反映网络，不代表历史已同步。';
    }
    String buildDiagReport() {
      final b = StringBuffer()
        ..writeln('ZiAgent Mobile 连接诊断')
        ..writeln('历史同步：${st.historyStatus} ${st.sessionFailure}')
        ..writeln('主机：$hostTitle')
        ..writeln('路径：$pathLabel (${st.telemetry.pathType})')
        ..writeln('状态：${st.telemetry.state}')
        ..writeln('路径RTT：${st.telemetry.rttMs ?? '—'} ms')
        ..writeln('实测RTT：${st.telemetry.pingRttMs ?? '—'} ms')
        ..writeln('抖动：${st.telemetry.jitterMs ?? '—'} ms')
        ..writeln('建连耗时：${st.telemetry.connectMs ?? '—'} ms')
        ..writeln('NAT类型：${st.telemetry.natSymmetric == true ? '对称型（CGNAT可能）' : (st.telemetry.natSymmetric == false ? '锥形' : '未知')}')
        ..writeln('直连探针：${st.telemetry.probeLast.isEmpty ? '—' : st.telemetry.probeLast}')
        ..writeln('本机直连地址：${st.telemetry.localAddrs.isEmpty ? '—' : st.telemetry.localAddrs.join('、')}')
        ..writeln('节点：$eid')
        ..writeln('连接方式：IPv6 直连优先 · 免费中继已移除（当前路径：$pathLabel）')
        ..writeln('建议：${diagAdvice()}');
      if (st.telemetry.lastError != null) b.writeln('最近错误：${st.telemetry.lastError}');
      return b.toString();
    }
    return [
      _cardBox(p, title: '单栈 E2EE QUIC 状态', children: [
        _kvRow('主机名称', hostTitle, p),
        _kvRow('传输路径', pathLabel, p),
        _kvRow('历史同步', st.historyStatus.isEmpty ? '尚未核对' : st.historyStatus, p),
        _kvRow('实测往返', effRtt != null ? '$effRtt ms' : '—', p),
        _kvRow('抖动', st.telemetry.jitterMs != null ? '±${st.telemetry.jitterMs} ms' : '—', p),
        _kvRow('建连耗时', st.telemetry.connectMs != null ? '${st.telemetry.connectMs} ms' : '—', p),
        _kvRow('NAT类型', st.telemetry.natSymmetric == true ? '对称型（CGNAT 可能）' : (st.telemetry.natSymmetric == false ? '锥形' : '未知'), p),
        if (st.telemetry.probeLast.isNotEmpty) _kvRow('直连探针', st.telemetry.probeLast, p),
        _kvRow('本机直连地址', st.telemetry.localAddrs.isEmpty ? '—' : '${st.telemetry.localAddrs.length} 个', p),
        if (st.telemetry.lastError != null) _kvRow('最近错误', st.telemetry.lastError!.length > 60 ? '${st.telemetry.lastError!.substring(0, 60)}…' : st.telemetry.lastError!, p),
        if (st.credentials != null) _kvRow('节点公钥', eid.length > 18 ? '${eid.substring(0, 10)}…${eid.substring(eid.length - 6)}' : eid, p),
      ]),
      const SizedBox(height: 14),
      _cardBox(p, title: '链路诊断', children: [
        Text(diagAdvice(), style: TextStyle(fontSize: 12.6, height: 1.5, color: p.fgSecondary)),
        const SizedBox(height: 10),
        _actionBtn('复制诊断报告', p, () {
          unawaited(Clipboard.setData(ClipboardData(text: buildDiagReport())).then((_) => notifier.showToast('诊断报告已复制')));
        }, border: p.borderSoft, padding: const EdgeInsets.symmetric(vertical: 9)),
      ]),
      const SizedBox(height: 14),
      Row(children: [
        Expanded(child: _actionBtn(st.pairingBusy ? '正在配对…' : (st.isPaired ? '扫码添加新 PC' : '扫码连接 PC'), p, () => unawaited(_scanOrPastePair(notifier)), bg: p.fg, fg: p.bg, fontSize: 14, weight: FontWeight.w700, padding: const EdgeInsets.symmetric(vertical: 12))),
        const SizedBox(width: 10),
        _actionBtn('粘贴载荷', p, () => setState(() => _qrPasteOpen = !_qrPasteOpen), border: p.borderSoft, padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 12)),
      ]),
      if (_cameraPermissionBlocked) ...[const SizedBox(height: 10), ZiCameraPermissionBanner(palette: p, onDismiss: () => setState(() => _cameraPermissionBlocked = false))],
      if (_qrPasteOpen) ...[
        const SizedBox(height: 12),
        ZiQrPasteCard(palette: p, controller: _qrCtrl, focusNode: _qrFocus, onToast: notifier.showToast, onConfirm: (raw) { setState(() => _qrPasteOpen = false); unawaited(notifier.pairWithQrJson(raw)); }),
      ],
      if (st.hasMultipleHosts) ...[
        const SizedBox(height: 14),
        _cardBox(p, title: '已配对电脑 (${st.pairedHosts.length})', children: [
          for (var i = 0; i < st.pairedHosts.length; i++) ...[
            if (i > 0) Container(height: 0.5, margin: const EdgeInsets.symmetric(vertical: 8), color: p.borderSubtle),
            Row(children: [
              Expanded(
                child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                  Text(st.pairedHosts[i].displayName, style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w600, color: p.fg)),
                  const SizedBox(height: 2),
                  Text(
                    [
                      if (st.pairedHosts[i].peerEndpointId == st.credentials?.peerEndpointId) '当前活跃',
                      if (st.pairedHosts[i].peerEndpointId == st.hostsVault.primaryHostId) '主通知主机',
                      if (st.pairedHosts[i].peerEndpointId != st.credentials?.peerEndpointId && st.pairedHosts[i].peerEndpointId != st.hostsVault.primaryHostId) '待机节点',
                    ].join(' · '),
                    style: TextStyle(fontSize: 11.4, color: st.pairedHosts[i].peerEndpointId == st.credentials?.peerEndpointId ? p.brand : p.fgMuted),
                  ),
                ]),
              ),
              if (st.pairedHosts[i].peerEndpointId != st.credentials?.peerEndpointId)
                _tagPill('切换', p.brandSoft, p.brand, margin: const EdgeInsets.only(right: 6), onTap: () => unawaited(notifier.switchHost(st.pairedHosts[i].peerEndpointId))),
              if (st.pairedHosts[i].peerEndpointId != st.hostsVault.primaryHostId)
                _tagPill('设为主机', p.surface, p.fgSecondary, border: p.borderSubtle, margin: const EdgeInsets.only(right: 6), onTap: () => unawaited(notifier.setPrimaryHost(st.pairedHosts[i].peerEndpointId))),
              _tagPill('移除', const Color(0x14EF4444), const Color(0xFFEF4444), onTap: () => unawaited(notifier.removeHost(st.pairedHosts[i].peerEndpointId))),
            ]),
          ],
        ]),
      ],
      if (st.isPaired) ...[
        const SizedBox(height: 12),
        _cardBox(p, title: '连接说明', children: [
          Text('优先局域网直连与 IPv6 直连（电脑端自动映射路由器端口）；免费 n0 中继已移除，打洞不成时不再经慢速中继转发。手机凭节点公钥即可寻址电脑，全部路径均为端到端加密。若仍无法连接，请确认 PC 端守护进程在线、双方网络支持 IPv6，并复制上方诊断报告。', style: TextStyle(fontSize: 12.6, height: 1.5, color: p.fgSecondary)),
        ]),
        const SizedBox(height: 12),
        _actionBtn('立即同步双端动态与笔记', p, () => unawaited(notifier.syncMomentsNow()), border: p.borderSoft),
        const SizedBox(height: 10),
        _actionBtn('断开并清除当前配对凭据', p, () => unawaited(notifier.disconnectDevice()), bg: const Color(0x16EF4444), fg: const Color(0xFFEF4444), padding: const EdgeInsets.symmetric(vertical: 12)),
      ],
    ];
  }

  List<Widget> _buildAppearanceSection(MobileAppState st, MobileNotifier notifier, ZiMobilePalette p) => [
        _cardBox(p, title: '个人智能形象比例与微动', children: [
          Container(
            padding: const EdgeInsets.symmetric(vertical: 16),
            decoration: BoxDecoration(color: p.surface, borderRadius: BorderRadius.circular(14)),
            child: Center(
              child: ZiPortrait3D(
                palette: p, state: 'idle', mood: 'neutral', statusLabel: 'ziagent',
                size: st.ziAvatarSize, nameScale: st.ziNameScale, auraIntensity: st.auraIntensity, interactive: false,
              ),
            ),
          ),
          const SizedBox(height: 12),
          _sliderRow('头像大小', '${st.ziAvatarSize.round()} px', st.ziAvatarSize, 52, 108, 1, p, notifier.setZiAvatarSize),
          _sliderRow('状态药丸比例', '${(st.ziNameScale * 100).round()}%', st.ziNameScale, 0.75, 1.35, 0.05, p, notifier.setZiNameScale),
          _sliderRow('灵动光环强度', '${(st.auraIntensity * 100).round()}%', st.auraIntensity, 0.25, 1.40, 0.05, p, notifier.setAuraIntensity),
          _sliderRow('正文字号缩放', '${(st.fontScale * 100).round()}%', st.fontScale, 0.85, 1.30, 0.05, p, notifier.setFontScale),
          const SizedBox(height: 6),
          Align(
            alignment: Alignment.centerRight,
            child: _tagPill('恢复默认比例', p.surface, p.fgSecondary, border: p.borderSoft, onTap: notifier.resetZiHeroRatio),
          ),
        ]),
        const SizedBox(height: 14),
        _cardBox(p, title: '液态玻璃质感', children: [
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              for (final sc in GlassScope.values)
                ZiSpringTap(
                  onTap: () => setState(() => _glassScopeSel = sc),
                  child: Container(
                    padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 9),
                    decoration: BoxDecoration(
                      color: _glassScopeSel == sc ? p.brandSoft : p.surface,
                      borderRadius: BorderRadius.circular(12),
                      border: Border.all(color: _glassScopeSel == sc ? p.brandRing : p.borderSubtle),
                    ),
                    child: Text(sc.labelZh, style: TextStyle(fontSize: 13, fontWeight: FontWeight.w600, color: _glassScopeSel == sc ? p.brand : p.fgSecondary)),
                  ),
                ),
            ],
          ),
          const SizedBox(height: 12),
          _sliderRow('模糊半径', '${liquidGlassFor(st.glassParams, _glassScopeSel).blurRadius.round()} px', liquidGlassFor(st.glassParams, _glassScopeSel).blurRadius, 0, 40, 1, p, (v) => notifier.setGlassParams(_glassScopeSel, liquidGlassFor(st.glassParams, _glassScopeSel).copyWith(blurRadius: v))),
          const SizedBox(height: 6),
          Align(
            alignment: Alignment.centerRight,
            child: _tagPill('恢复默认', p.surface, p.fgSecondary, border: p.borderSoft, onTap: () => notifier.setGlassParams(_glassScopeSel, _glassScopeSel.defaults)),
          ),
        ]),
        const SizedBox(height: 14),
        _cardBox(p, title: '触感反馈与视觉效果', children: [
          _switchRow('触感振动反馈', '全局总开关：开启后全应用切页、按钮、抽屉与滑条提供振动；关闭后全局静音', st.hapticsEnabled, p, (v) => notifier.setLabFlag(hapticsEnabled: v)),
          _switchRow('液态玻璃散射增强', '悬浮胶囊、导航与底座启用实时背景高斯模糊', st.glassBoost, p, (v) => notifier.setLabFlag(glassBoost: v)),
          _switchRow('高刷新率心电波', '开启后以 13Hz 实时刷新网络点阵心跳图', st.highFpsWave, p, (v) => notifier.setLabFlag(highFpsWave: v)),
        ]),
        const SizedBox(height: 14),
        _actionBtn('恢复默认外观与交互参数', p, notifier.resetLocalPreferences, border: p.borderSoft, padding: const EdgeInsets.symmetric(vertical: 12)),
      ];

  Widget _sliderRow(String label, String valueLabel, double value, double min, double max, double step, ZiMobilePalette p, ValueChanged<double> onChanged) => Padding(
        padding: const EdgeInsets.symmetric(vertical: 6),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Row(
              children: [
                Text(label, style: TextStyle(fontSize: 13, fontWeight: FontWeight.w600, color: p.fg)),
                const Spacer(),
                Text(valueLabel, style: TextStyle(fontSize: 12.2, fontWeight: FontWeight.w700, color: p.brand)),
              ],
            ),
            const SizedBox(height: 6),
            ZiBlockShellSwipe(child: ZiRangeSlider(value: value, min: min, max: max, step: step, palette: p, onChanged: onChanged)),
          ],
        ),
      );

  List<Widget> _buildProfileSection(MobileAppState st, MobileNotifier notifier, ZiMobilePalette p) => [
        _cardBox(p, title: '个人名片与头像', children: [
          Row(
            children: [
              Container(
                width: 48,
                height: 48,
                decoration: BoxDecoration(shape: BoxShape.circle, color: p.fg),
                clipBehavior: Clip.antiAlias,
                child: st.localAvatarPreset == 'c2'
                    ? Image.asset('assets/images/c2-cutout.png', cacheWidth: (48 * MediaQuery.devicePixelRatioOf(context)).round().clamp(48, 192), fit: BoxFit.cover, alignment: const Alignment(0, -0.6))
                    : Center(child: Text(st.profile.nickname.isNotEmpty ? st.profile.nickname.characters.first : '我', style: TextStyle(fontSize: 20, fontWeight: FontWeight.w700, color: p.bg))),
              ),
              const SizedBox(width: 12),
              Expanded(
                child: Wrap(
                  spacing: 6,
                  runSpacing: 6,
                  children: [
                    for (final preset in const [('initial', '文字首字母'), ('c2', 'C2 立绘')])
                      _tagPill(
                        preset.$2,
                        st.localAvatarPreset == preset.$1 ? p.brandSoft : p.surface,
                        st.localAvatarPreset == preset.$1 ? p.brand : p.fgSecondary,
                        border: st.localAvatarPreset == preset.$1 ? p.brandRing : p.borderSubtle,
                        onTap: () => notifier.setLocalAvatarPreset(preset.$1),
                      ),
                  ],
                ),
              ),
            ],
          ),
          const SizedBox(height: 14),
          Text('显示名称', style: TextStyle(fontSize: 12, color: p.fgMuted)),
          const SizedBox(height: 6),
          Container(
            decoration: BoxDecoration(color: p.surface, borderRadius: BorderRadius.circular(11), border: Border.all(color: p.borderSubtle)),
            child: ZiMobileEditableField(palette: p, controller: _nickCtrl, focusNode: _nickFocus, style: TextStyle(fontSize: 14, color: p.fg), padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 9)),
          ),
          const SizedBox(height: 10),
          Text('个人简介', style: TextStyle(fontSize: 12, color: p.fgMuted)),
          const SizedBox(height: 6),
          Container(
            decoration: BoxDecoration(color: p.surface, borderRadius: BorderRadius.circular(11), border: Border.all(color: p.borderSubtle)),
            child: ZiMobileEditableField(palette: p, controller: _bioCtrl, focusNode: _bioFocus, maxLines: 3, alignment: Alignment.topLeft, style: TextStyle(fontSize: 13.5, color: p.fg), padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 9)),
          ),
        ]),
        const SizedBox(height: 14),
        _cardBox(p, title: '伴侣身份与性格设定 (Identity & Soul)', children: [
          Text('伴侣称呼（显示在主舞台与动态评论区）', style: TextStyle(fontSize: 12, color: p.fgMuted)),
          const SizedBox(height: 6),
          Container(
            decoration: BoxDecoration(color: p.surface, borderRadius: BorderRadius.circular(11), border: Border.all(color: p.borderSubtle)),
            child: ZiMobileEditableField(palette: p, controller: _companionNameCtrl, focusNode: _companionNameFocus, placeholder: 'ZiAgent', placeholderStyle: TextStyle(fontSize: 13.5, color: p.fgMuted), style: TextStyle(fontSize: 14, color: p.fg), padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 9)),
          ),
          const SizedBox(height: 10),
          Text('说话气质预设', style: TextStyle(fontSize: 12, color: p.fgMuted)),
          const SizedBox(height: 6),
          Wrap(
            spacing: 6,
            runSpacing: 6,
            children: [
              for (final s in const [('warm_pal', '损友搭子'), ('calm_chief', '沉稳管家'), ('lively_muse', '元气创意'), ('custom', '自定义')])
                _tagPill(
                  s.$2,
                  _companionStyle == s.$1 ? p.brandSoft : p.surface,
                  _companionStyle == s.$1 ? p.brand : p.fgSecondary,
                  border: _companionStyle == s.$1 ? p.brandRing : p.borderSubtle,
                  onTap: () => setState(() => _companionStyle = s.$1),
                ),
            ],
          ),
          const SizedBox(height: 10),
          Text('自定义性格与底色（Soul）', style: TextStyle(fontSize: 12, color: p.fgMuted)),
          const SizedBox(height: 6),
          Container(
            decoration: BoxDecoration(color: p.surface, borderRadius: BorderRadius.circular(11), border: Border.all(color: p.borderSubtle)),
            child: ZiMobileEditableField(
              palette: p,
              controller: _companionSoulCtrl,
              focusNode: _companionSoulFocus,
              maxLines: 4,
              alignment: Alignment.topLeft,
              placeholder: '例：像认识十年的损友，少点说教、别写括号动作，关心人藏在调侃里',
              placeholderStyle: TextStyle(fontSize: 12.6, color: p.fgMuted),
              style: TextStyle(fontSize: 13.3, color: p.fg),
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 9),
            ),
          ),
        ]),
        const SizedBox(height: 14),
        _actionBtn(
          '保存名片与伴侣人设',
          p,
          () {
            FocusManager.instance.primaryFocus?.unfocus();
            final n = _nickCtrl.text.trim();
            final cname = _companionNameCtrl.text.trim();
            unawaited(notifier.updateProfile(PersonalProfileView(
              nickname: n.isEmpty ? '我' : n,
              bio: _bioCtrl.text.trim(),
              companionName: cname.isEmpty ? 'ZiAgent' : cname,
              companionStyle: _companionStyle,
              companionSoul: _companionSoulCtrl.text.trim(),
              avatarSha256: st.profile.avatarSha256,
              avatarScale: st.profile.avatarScale,
              interestTags: st.profile.interestTags,
              updatedAtMs: DateTime.now().millisecondsSinceEpoch,
            )));
            notifier.showToast('已保存资料与伴侣人设');
          },
          bg: p.fg,
          fg: p.bg,
          weight: FontWeight.w700,
          radius: 12,
          padding: const EdgeInsets.symmetric(vertical: 11),
        ),
      ];

  List<Widget> _buildModelGroupPicker(
    List<({String name, List<AdminModelItemView> models})> groups,
    ZiMobilePalette p, {
    required bool isPaired,
    required String? selectedId,
    required ValueChanged<String> onSelect,
    bool showCount = false,
  }) {
    if (groups.isEmpty) {
      return [
        Text(
          isPaired ? '当前工作站暂无可选模型目录' : '扫码连接 PC 后将自动同步可用模型列表',
          style: TextStyle(fontSize: 12.6, color: p.fgMuted),
        ),
      ];
    }
    return [
      for (var gi = 0; gi < groups.length; gi++) ...[
        Padding(
          padding: EdgeInsets.fromLTRB(2, gi == 0 ? 0 : 8, 2, 5),
          child: Row(children: [
            Container(width: 6, height: 6, decoration: BoxDecoration(shape: BoxShape.circle, color: p.brand)),
            const SizedBox(width: 6),
            Expanded(child: Text(groups[gi].name, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.6, fontWeight: FontWeight.w700, color: p.fgSecondary))),
            if (showCount) Text('${groups[gi].models.length}', style: TextStyle(fontSize: 10.6, color: p.fgMuted)),
          ]),
        ),
        for (final m in groups[gi].models)
          Padding(
            padding: const EdgeInsets.only(left: 10),
            child: ZiSpringTap(
              onTap: () => onSelect(m.id),
              child: Container(
                margin: const EdgeInsets.only(bottom: 6),
                padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 9),
                decoration: BoxDecoration(
                  color: m.id == selectedId ? p.brandSoft : p.surface,
                  borderRadius: BorderRadius.circular(11),
                  border: Border.all(color: m.id == selectedId ? p.brandRing : p.borderSubtle),
                ),
                child: Row(children: [
                  Expanded(child: Text(m.title, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 13, fontWeight: FontWeight.w600, color: p.fg))),
                  if (m.id == selectedId) ZiMobileIcon('check', size: 15, color: p.brand),
                ]),
              ),
            ),
          ),
      ],
    ];
  }

  List<Widget> _buildChatModelSection(MobileAppState st, MobileNotifier notifier, ZiMobilePalette p) {
    final groups = [
      for (final prov in st.modelAdmin.providers)
        if (prov.models.isNotEmpty) (name: prov.name.trim().isNotEmpty ? prov.name.trim() : prov.id, models: prov.models),
    ];
    final activeSid = st.activeSessionId;
    final curStyle = st.activeSession?.outputStyle ?? 'standard';
    final curContent = st.activeSession?.contentStyle ?? 'product';
    final sumPct = st.modelAdmin.compactionSummaryPercent;
    final keepPct = st.modelAdmin.compactionKeepPercent;
    final ctxWin = st.modelAdmin.defaultContextWindow;
    return [
      _cardBox(p, title: '全局默认思考强度（6 档全解禁）', children: [
        ZiBlockShellSwipe(
          child: ZiEffortSparkleSlider(
            palette: p.toUiPalette(),
            value: st.selectedEffort ?? st.modelAdmin.globalEffort,
            iceTheme: false,
            tier4GradColors: p.tier4GradColors,
            tier5GradColors: p.tier5GradColors,
            onStepHaptic: (tier) => tier >= 4 ? ZiHaptics.medium() : ZiHaptics.tick(),
            onChanged: (v) {
              notifier.setEffort(v);
              if (st.isPaired) {
                unawaited(notifier.updateModelPolicy(globalEffort: v ?? 'default', toast: '已同步全局思考强度'));
              }
            },
          ),
        ),
      ]),
      const SizedBox(height: 14),
      _cardBox(p, title: '桌面端默认模型同步切换', children: _buildModelGroupPicker(
        groups, p, isPaired: st.isPaired, selectedId: st.modelAdmin.defaultModel, showCount: true,
        onSelect: (id) => unawaited(notifier.updateDefaultModel(id)),
      )),
      const SizedBox(height: 14),
      _cardBox(p, title: '生图模型（1 对 1 路由）', children: [
        if ((st.modelAdmin.imageModel ?? '').isNotEmpty)
          Padding(
            padding: const EdgeInsets.only(bottom: 8),
            child: Row(children: [
              Expanded(child: Text('当前：${ziShortModelId(st.modelAdmin.imageModel!)}', maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 12.2, fontWeight: FontWeight.w600, color: p.brand))),
              ZiSpringTap(
                onTap: () => unawaited(notifier.updateImageModel(null)),
                child: Text('清除', style: TextStyle(fontSize: 12.0, fontWeight: FontWeight.w600, color: p.fgMuted)),
              ),
            ]),
          ),
        ..._buildModelGroupPicker(
          groups, p, isPaired: st.isPaired, selectedId: st.modelAdmin.imageModel,
          onSelect: (id) => unawaited(notifier.updateImageModel(id)),
        ),
      ]),
      if (st.isPaired) ...[
        const SizedBox(height: 14),
        _cardBox(p, title: '内置模型能力库 (models.dev)', children: [
          _kvRow('内置模型数', st.modelAdmin.modelsDevCount > 0 ? '${st.modelAdmin.modelsDevCount} 款${st.modelAdmin.modelsDevCached ? ' (已同步)' : ''}' : '待同步', p),
          _actionBtn('从 models.dev 拉取最新能力与定价', p, () => unawaited(notifier.syncModelsDev()), bg: p.brandSoft, fg: p.brand, border: p.brandRing),
        ]),
        const SizedBox(height: 14),
        _cardBox(p, title: '上下文窗口与自动压缩策略', children: [
          _kvRow('窗口使用达到此比例时摘要', '$sumPct%', p),
          Wrap(spacing: 6, runSpacing: 6, children: [
            for (final pct in const [60, 75, 78, 85, 90, 95, 100])
              _tagPill('$pct%', sumPct == pct ? p.brandSoft : p.surface, sumPct == pct ? p.brand : p.fgSecondary,
                  border: sumPct == pct ? p.brandRing : p.borderSubtle,
                  onTap: () => unawaited(notifier.updateModelPolicy(compactionSummaryPercent: pct, toast: '压缩触发阈值已设为 $pct%'))),
          ]),
          const SizedBox(height: 10),
          _kvRow('摘要后保留近期原文的目标比例', '$keepPct%', p),
          Wrap(spacing: 6, runSpacing: 6, children: [
            for (final kp in const [1, 5, 8, 10, 15, 20, 25, 30, 35, 40])
              _tagPill('$kp%', keepPct == kp ? p.brandSoft : p.surface, keepPct == kp ? p.brand : p.fgSecondary,
                  border: keepPct == kp ? p.brandRing : p.borderSubtle,
                  onTap: () => unawaited(notifier.updateModelPolicy(compactionKeepPercent: kp, toast: '近期原文保留目标已设为 $kp%'))),
          ]),
          const SizedBox(height: 10),
          _kvRow('默认上下文窗口', ziFormatCompactTokenCount(ctxWin), p),
          Wrap(spacing: 6, runSpacing: 6, children: [
            _tagPill('恢复默认', p.surface, p.fgSecondary,
                border: p.borderSubtle,
                onTap: () => unawaited(notifier.updateModelPolicy(resetContextWindow: true, toast: '已恢复默认上下文窗口'))),
            for (final w in const [(128000, '128K'), (200000, '200K'), (400000, '400K'), (500000, '500K'), (700000, '700K'), (1000000, '1M')])
              _tagPill(w.$2, ctxWin == w.$1 ? p.brandSoft : p.surface, ctxWin == w.$1 ? p.brand : p.fgSecondary,
                  border: ctxWin == w.$1 ? p.brandRing : p.borderSubtle,
                  onTap: () => unawaited(notifier.updateModelPolicy(defaultContextWindow: w.$1, toast: '默认上下文窗口已设为 ${w.$2}'))),
          ]),
        ]),
      ],
      const SizedBox(height: 14),
      _cardBox(p, title: '发送行为与显示偏好', children: [
        Row(
          children: [
            for (final item in const [('steer', '插队引导'), ('queue', '顺延排队')])
              Expanded(
                child: Padding(
                  padding: const EdgeInsets.symmetric(horizontal: 4),
                  child: _actionBtn(
                    item.$2,
                    p,
                    () => notifier.setAsyncMode(item.$1),
                    bg: st.asyncMode == item.$1 ? p.brandSoft : p.surface,
                    fg: st.asyncMode == item.$1 ? p.brand : p.fgSecondary,
                    border: st.asyncMode == item.$1 ? p.brandRing : p.borderSubtle,
                    fontSize: 13,
                    radius: 11,
                    padding: const EdgeInsets.symmetric(vertical: 10),
                  ),
                ),
              ),
          ],
        ),
        if (activeSid != null) ...[
          const SizedBox(height: 10),
          Text('当前会话输出风格', style: TextStyle(fontSize: 12.0, fontWeight: FontWeight.w600, color: p.fgMuted)),
          const SizedBox(height: 6),
          Wrap(spacing: 6, runSpacing: 6, children: [
            for (final s in const [('concise', '精简'), ('standard', '标准'), ('detailed', '详尽'), ('explanatory', '讲解'), ('learning', '教学')])
              _tagPill(s.$2, curStyle == s.$1 ? p.brandSoft : p.surface, curStyle == s.$1 ? p.brand : p.fgSecondary,
                  border: curStyle == s.$1 ? p.brandRing : p.borderSubtle,
                  onTap: () => unawaited(notifier.setSessionOutputStyle(activeSid, s.$1))),
          ]),
          const SizedBox(height: 10),
          Text('当前会话内容风格', style: TextStyle(fontSize: 12.0, fontWeight: FontWeight.w600, color: p.fgMuted)),
          const SizedBox(height: 6),
          Wrap(spacing: 6, runSpacing: 6, children: [
            for (final s in const [('product', '按产品'), ('technical', '按技术')])
              _tagPill(s.$2, curContent == s.$1 ? p.brandSoft : p.surface, curContent == s.$1 ? p.brand : p.fgSecondary,
                  border: curContent == s.$1 ? p.brandRing : p.borderSubtle,
                  onTap: () => unawaited(notifier.setSessionContentStyle(activeSid, s.$1))),
          ]),
        ],
        const SizedBox(height: 10),
        _switchRow('默认展开思考过程', '新回合与历史思维链默认展开详细思考正文', st.thoughtDefaultExpanded, p, notifier.setThoughtDefaultExpanded),
        _switchRow('键盘回车直接发送', '关闭后回车用于换行', st.sendOnEnter, p, notifier.setSendOnEnter),
        _switchRow('流式渐进渲染', '逐段实时呈现思考链与 Markdown', st.streamRender, p, (v) => notifier.setChatPref(streamRender: v)),
        _switchRow('回复自动滚到底部', '新回合到达时平滑定位到末尾', st.autoScrollOnReply, p, (v) => notifier.setChatPref(autoScrollOnReply: v)),
        _switchRow('复制时剥离 Markdown 符号', '便于直接粘贴到微信或备忘录', st.copyPlainText, p, (v) => notifier.setChatPref(copyPlainText: v)),
      ]),
    ];
  }

  List<Widget> _buildArchivedSection(MobileAppState st, MobileNotifier notifier, ZiMobilePalette p) {
    return [
      _cardBox(p, title: '已归档会话 (${st.archivedSessions.length})', children: [
        if (!st.isPaired)
          Text('连接 PC 工作站后即可查看与恢复归档会话', style: TextStyle(fontSize: 12.6, color: p.fgMuted))
        else if (st.archivedSessions.isEmpty)
          Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              Text('暂无已归档会话', style: TextStyle(fontSize: 13.0, color: p.fgMuted)),
              const SizedBox(height: 10),
              _actionBtn('刷新列表', p, () => unawaited(notifier.fetchArchivedSessions()), bg: p.surface, border: p.borderSubtle, fontSize: 12.6, radius: 11, padding: const EdgeInsets.symmetric(vertical: 9)),
            ],
          )
        else ...[
          for (final item in st.archivedSessions)
            Container(
              margin: const EdgeInsets.only(bottom: 8),
              padding: const EdgeInsets.all(11),
              decoration: BoxDecoration(color: p.surface, borderRadius: BorderRadius.circular(12), border: Border.all(color: p.borderSubtle)),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(
                    item.title.isNotEmpty ? item.title : (item.name.isNotEmpty ? item.name : '未命名会话'),
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(fontSize: 13.2, fontWeight: FontWeight.w700, color: p.fg),
                  ),
                  if (item.workspace.isNotEmpty) ...[
                    const SizedBox(height: 2),
                    Text(ziProjectLabel(item.workspace), maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.2, color: p.fgMuted)),
                  ],
                  const SizedBox(height: 8),
                  Row(children: [
                    _tagPill('恢复到列表', p.brandSoft, p.brand, border: p.brandRing, onTap: () => unawaited(notifier.restoreArchivedSession(item))),
                    const SizedBox(width: 8),
                    _tagPill('彻底删除', const Color(0x16EF4444), const Color(0xFFEF4444), border: const Color(0x44EF4444), onTap: () => unawaited(notifier.deleteArchivedSession(item))),
                  ]),
                ],
              ),
            ),
        ],
      ]),
    ];
  }

  Widget _switchRow(String title, String desc, bool value, ZiMobilePalette p, ValueChanged<bool> onChanged) => Padding(
        padding: const EdgeInsets.symmetric(vertical: 7),
        child: Row(
          children: [
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  Text(title, style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w600, color: p.fg)),
                  const SizedBox(height: 2),
                  Text(desc, style: TextStyle(fontSize: 11.4, color: p.fgMuted)),
                ],
              ),
            ),
            const SizedBox(width: 10),
            ZiSpringSwitch(value: value, palette: p, onChanged: onChanged),
          ],
        ),
      );

  List<Widget> _buildAboutSection(ZiMobilePalette p) => [
        _cardBox(p, title: '应用版本与架构', children: [
          _kvRow('应用名称', 'ZiAgent Mobile', p),
          _kvRow('应用版本', 'v1.25.0', p),
          _kvRow('目标平台', 'Android 17 (API 37) / iOS 就绪', p),
          _kvRow('传输内核', '单栈 iroh 1.6 E2EE QUIC', p),
        ]),
        const SizedBox(height: 14),
        _cardBox(p, title: 'Android 17 轻量化保活与自启动', children: [
          Text(
            '后台仅驻留轻量 Kotlin 服务 + Rust iroh .so，不启动任何 Flutter 引擎或后台 WebView。为确保国产定制系统息屏断网后仍能秒推动态回复，建议开启无限制电池与自启动。',
            style: TextStyle(fontSize: 12.6, height: 1.55, color: p.fgSecondary),
          ),
          const SizedBox(height: 12),
          Row(
            children: [
              Expanded(child: _actionBtn('忽略电池优化', p, () => unawaited(AndroidShellChannel.openBatteryOptimizationSettings()), bg: p.surface, border: p.borderSoft, fontSize: 12.8, radius: 11, padding: const EdgeInsets.symmetric(vertical: 10))),
              const SizedBox(width: 8),
              Expanded(child: _actionBtn('OEM 自启动设置', p, () => unawaited(AndroidShellChannel.openOemAutoStartSettings()), bg: p.surface, border: p.borderSoft, fontSize: 12.8, radius: 11, padding: const EdgeInsets.symmetric(vertical: 10))),
            ],
          ),
        ]),
      ];

  Widget _cardBox(ZiMobilePalette p, {required String title, required List<Widget> children}) => ZiLiquidGlass(
        palette: p,
        scope: GlassScope.panel,
        borderRadius: BorderRadius.circular(18),
        padding: const EdgeInsets.all(14),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(title, style: TextStyle(fontSize: 12.2, fontWeight: FontWeight.w700, color: p.fgMuted)),
            const SizedBox(height: 10),
            ...children,
          ],
        ),
      );

  Widget _kvRow(String k, String v, ZiMobilePalette p) => Padding(
        padding: const EdgeInsets.symmetric(vertical: 5),
        child: Row(
          children: [
            Text(k, style: TextStyle(fontSize: 13.2, color: p.fgSecondary)),
            const SizedBox(width: 12),
            Expanded(
              child: Text(
                v,
                textAlign: TextAlign.right,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(fontSize: 13.2, fontWeight: FontWeight.w600, color: p.fg),
              ),
            ),
          ],
        ),
      );
}
