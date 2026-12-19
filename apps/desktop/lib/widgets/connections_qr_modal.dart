import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:url_launcher/url_launcher.dart';

import '../platform/window_bridge.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'qr_code_view.dart';
import 'zi_controls.dart';

enum ZiConnectionGroup { domestic, international, other }

class ZiConnectionFieldSpec {
  const ZiConnectionFieldSpec(
    this.key,
    this.labelZh,
    this.labelEn,
    this.hint, {
    this.secret = false,
    this.onlyModeIndex,
  });

  final String key, labelZh, labelEn, hint;
  final bool secret;
  final int? onlyModeIndex;
}

class ZiConnectionPlatformSpec {
  const ZiConnectionPlatformSpec({
    required this.id,
    required this.group,
    required this.nameZh,
    required this.nameEn,
    required this.descZh,
    required this.descEn,
    required this.modesZh,
    required this.modesEn,
    required this.fields,
    this.supportsQrPlaceholder = false,
  });

  final String id, nameZh, nameEn, descZh, descEn;
  final ZiConnectionGroup group;
  final List<String> modesZh, modesEn;
  final List<ZiConnectionFieldSpec> fields;
  final bool supportsQrPlaceholder;
}

typedef ZiMobilePairingInfo = ({
  String? code,
  String? qrPayload,
  int? expiresAtMs,
  List<String> urls,
  String? hostName,
  String? irohId,
  List<String> irohAddrs,
});

ZiMobilePairingInfo parseMobilePairing(Map? m) {
  if (m == null) {
    return (
      code: null,
      qrPayload: null,
      expiresAtMs: null,
      urls: const [],
      hostName: null,
      irohId: null,
      irohAddrs: const [],
    );
  }
  final urls = <String>[
    if (m['urls'] is List)
      for (final u in m['urls'] as List)
        if (u != null && u.toString().isNotEmpty) u.toString(),
  ];
  final iroh = m['iroh'] is Map ? (m['iroh'] as Map) : null;
  final irohAddrs = <String>[
    if (iroh?['addrs'] is List)
      for (final a in iroh!['addrs'] as List)
        if (a != null && a.toString().isNotEmpty) a.toString(),
  ];
  final rawExp = m['expires_at_ms'];
  return (
    code: m['code']?.toString(),
    qrPayload: m['qr_payload']?.toString(),
    expiresAtMs: rawExp is int ? rawExp : int.tryParse('${rawExp ?? ''}'),
    urls: urls,
    hostName: m['host_name']?.toString(),
    irohId: iroh?['id']?.toString(),
    irohAddrs: irohAddrs,
  );
}

String formatPairCode(String code) {
  final clean = code.replaceAll(RegExp(r'\s+'), '');
  if (clean.length == 6) {
    return '${clean.substring(0, 3)} ${clean.substring(3)}';
  }
  return clean;
}

class ZiPlatformBadgeIcon extends StatelessWidget {
  const ZiPlatformBadgeIcon({
    super.key,
    required this.platformId,
    required this.size,
    required this.palette,
    this.saved = false,
  });

  final String platformId;
  final double size;
  final ZiDesignPalette palette;
  final bool saved;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final bg = p.isDark ? (p.presetId == 'pureBlack' ? const Color(0xFF222222) : const Color(0xFF282F3E)) : const Color(0xFF1F242D);
    return Stack(
      clipBehavior: Clip.none,
      children: [
        Container(
          width: size,
          height: size,
          decoration: BoxDecoration(
            shape: BoxShape.circle,
            color: bg,
            border: Border.all(
              color: p.isDark ? const Color(0x28FFFFFF) : const Color(0x14000000),
            ),
          ),
          child: Center(
            child: CustomPaint(
              size: Size.square(size * 0.56),
              painter: _PlatformGlyphPainter(platformId: platformId),
            ),
          ),
        ),
        if (saved)
          Positioned(
            right: -1,
            bottom: -1,
            child: Container(
              width: 10,
              height: 10,
              decoration: BoxDecoration(
                shape: BoxShape.circle,
                color: p.success,
                border: Border.all(color: p.paper, width: 1.6),
              ),
            ),
          ),
      ],
    );
  }
}

class _PlatformGlyphPainter extends CustomPainter {
  const _PlatformGlyphPainter({required this.platformId});
  final String platformId;

  @override
  void paint(Canvas canvas, Size size) {
    final w = size.width, h = size.height;
    Offset pt(double x, double y) => Offset(w * x, h * y);
    Rect box(double x, double y, double rw, double rh) =>
        Rect.fromLTWH(w * x, h * y, w * rw, h * rh);
    final fill = Paint()..color = const Color(0xFFFFFFFF);
    final stroke = Paint()
      ..color = const Color(0xFFFFFFFF)
      ..style = PaintingStyle.stroke
      ..strokeWidth = math.max(1.4, w * 0.10)
      ..strokeCap = StrokeCap.round
      ..strokeJoin = StrokeJoin.round;
    final cutout = Paint()..color = const Color(0xFF1F242D);

    switch (platformId) {
      case 'qq':
        canvas.drawOval(
            Rect.fromCenter(center: pt(0.5, 0.34), width: w * 0.50, height: h * 0.44), fill);
        canvas.drawPath(
          Path()
            ..moveTo(w * 0.22, h * 0.46)
            ..quadraticBezierTo(w * 0.14, h * 0.72, w * 0.25, h * 0.84)
            ..lineTo(w * 0.38, h * 0.88)
            ..lineTo(w * 0.62, h * 0.88)
            ..lineTo(w * 0.75, h * 0.84)
            ..quadraticBezierTo(w * 0.86, h * 0.72, w * 0.78, h * 0.46)
            ..close(),
          fill,
        );
        canvas.drawOval(
            Rect.fromCenter(center: pt(0.5, 0.66), width: w * 0.40, height: h * 0.34), cutout);
        canvas.drawCircle(pt(0.42, 0.31), w * 0.045, cutout);
        canvas.drawCircle(pt(0.58, 0.31), w * 0.045, cutout);
      case 'wechat':
        canvas.drawOval(box(0.08, 0.16, 0.58, 0.48), fill);
        canvas.drawPath(
            Path()
              ..moveTo(w * 0.20, h * 0.58)
              ..lineTo(w * 0.15, h * 0.72)
              ..lineTo(w * 0.32, h * 0.62)
              ..close(),
            fill);
        canvas.drawOval(box(0.38, 0.38, 0.52, 0.42), fill);
        for (final (cx, cy, r) in const [
          (0.29, 0.36, 0.045),
          (0.46, 0.36, 0.045),
          (0.56, 0.56, 0.038),
          (0.71, 0.56, 0.038),
        ]) {
          canvas.drawCircle(pt(cx, cy), w * r, cutout);
        }
      case 'feishu':
        canvas.drawPath(
          Path()
            ..moveTo(w * 0.16, h * 0.20)
            ..quadraticBezierTo(w * 0.54, h * 0.22, w * 0.84, h * 0.44)
            ..quadraticBezierTo(w * 0.62, h * 0.68, w * 0.28, h * 0.84)
            ..quadraticBezierTo(w * 0.44, h * 0.56, w * 0.16, h * 0.20)
            ..close(),
          fill,
        );
        canvas.drawPath(
          Path()
            ..moveTo(w * 0.46, h * 0.48)
            ..lineTo(w * 0.82, h * 0.44)
            ..quadraticBezierTo(w * 0.58, h * 0.68, w * 0.34, h * 0.78)
            ..close(),
          cutout..color = const Color(0x551F242D),
        );
      case 'telegram':
        canvas.drawPath(
          Path()
            ..moveTo(w * 0.88, h * 0.18)
            ..lineTo(w * 0.10, h * 0.48)
            ..lineTo(w * 0.39, h * 0.58)
            ..lineTo(w * 0.74, h * 0.30)
            ..lineTo(w * 0.48, h * 0.62)
            ..lineTo(w * 0.73, h * 0.82)
            ..close(),
          fill,
        );
      case 'discord':
        canvas.drawPath(
          Path()
            ..moveTo(w * 0.24, h * 0.26)
            ..quadraticBezierTo(w * 0.50, h * 0.20, w * 0.76, h * 0.26)
            ..quadraticBezierTo(w * 0.90, h * 0.48, w * 0.84, h * 0.74)
            ..lineTo(w * 0.67, h * 0.78)
            ..lineTo(w * 0.60, h * 0.68)
            ..lineTo(w * 0.40, h * 0.68)
            ..lineTo(w * 0.33, h * 0.78)
            ..lineTo(w * 0.16, h * 0.74)
            ..quadraticBezierTo(w * 0.10, h * 0.48, w * 0.24, h * 0.26)
            ..close(),
          fill,
        );
        canvas.drawCircle(pt(0.38, 0.50), w * 0.07, cutout);
        canvas.drawCircle(pt(0.62, 0.50), w * 0.07, cutout);
      case 'peer_mesh':
        canvas.drawRRect(
          RRect.fromRectAndRadius(box(0.08, 0.20, 0.44, 0.36), Radius.circular(w * 0.08)),
          stroke,
        );
        canvas.drawRRect(
          RRect.fromRectAndRadius(box(0.48, 0.44, 0.44, 0.36), Radius.circular(w * 0.08)),
          stroke,
        );
        canvas.drawLine(pt(0.52, 0.32), pt(0.72, 0.44), stroke);
        canvas.drawLine(pt(0.28, 0.56), pt(0.48, 0.68), stroke);
      default:
        canvas.drawRRect(
          RRect.fromRectAndRadius(
            Rect.fromCenter(center: pt(0.5, 0.5), width: w * 0.54, height: h * 0.84),
            Radius.circular(w * 0.12),
          ),
          stroke,
        );
        canvas.drawLine(pt(0.42, 0.78), pt(0.58, 0.78), stroke);
    }
  }

  @override
  bool shouldRepaint(covariant _PlatformGlyphPainter old) => old.platformId != platformId;
}

class ZiQrPairingModal extends ConsumerStatefulWidget {
  const ZiQrPairingModal({
    super.key,
    required this.spec,
    required this.palette,
    required this.lang,
    required this.en,
    required this.modeIndex,
    required this.vals,
    required this.initialPairedCount,
    required this.onToast,
    required this.onRefreshParent,
    this.onSwitchToManual,
    this.initialQrPayload,
    this.initialPairCode,
    this.initialExpiresAtMs,
    this.initialUrls = const [],
    this.initialHostName,
  });

  final ZiConnectionPlatformSpec spec;
  final ZiDesignPalette palette;
  final String lang;
  final bool en;
  final int modeIndex;
  final Map<String, String> vals;
  final int initialPairedCount;
  final String? initialQrPayload;
  final String? initialPairCode;
  final int? initialExpiresAtMs;
  final List<String> initialUrls;
  final String? initialHostName;
  final ValueChanged<String> onToast;
  final Future<void> Function() onRefreshParent;
  final VoidCallback? onSwitchToManual;

  @override
  ConsumerState<ZiQrPairingModal> createState() => _ZiQrPairingModalState();
}

class _ZiQrPairingModalState extends ConsumerState<ZiQrPairingModal> {
  late final WorkbenchNotifier _wb;
  String? _qrPayload;
  String? _validatedQrPayload;
  bool _validatedQrOk = false;
  String? _pairCode;
  int? _expiresAtMs;
  List<String> _urls = const [];
  String? _hostName;
  String? _irohId;
  List<String> _irohAddrs = const [];
  String _state = 'pairing';
  String? _detail;
  bool _refreshing = false;
  bool _connected = false;
  bool _cancelSent = false;
  bool _closing = false;
  Timer? _tickTimer;
  StreamSubscription<Map<Object?, Object?>>? _gatewaySub;
  StreamSubscription<bool>? _visSub;

  @override
  void initState() {
    super.initState();
    _wb = ref.read(workbenchProvider.notifier);
    _wb.markPairingPending(widget.spec.id);
    _qrPayload = widget.initialQrPayload;
    _pairCode = widget.initialPairCode;
    _expiresAtMs = widget.initialExpiresAtMs;
    _urls = widget.initialUrls;
    _hostName = widget.initialHostName;
    _gatewaySub = _wb.gatewayEvents.listen((raw) {
      if (mounted && !_connected) _applyGatewaySnapshot(raw);
    });
    unawaited(_pollOnce());
    _tickTimer = Timer.periodic(const Duration(seconds: 1), (_) {
      if (mounted && _expiresAtMs != null && !_connected) {
        setState(() {});
      }
    });
    _visSub = ZiWindowBridge.onVisibilityChanged.listen((visible) {
      if (!visible && !_connected) {
        unawaited(_cancelPendingOnBackend());
        _closeModalSafely();
      }
    });
  }

  @override
  void dispose() {
    _tickTimer?.cancel();
    unawaited(_gatewaySub?.cancel());
    unawaited(_visSub?.cancel());
    if (!_connected && !_cancelSent) {
      unawaited(_cancelPendingOnBackend());
    }
    super.dispose();
  }

  Future<void> _cancelPendingOnBackend() async {
    if (_connected || _cancelSent) return;
    _cancelSent = true;
    await _wb.cancelPendingPairingIfAny(widget.spec.id);
    unawaited(widget.onRefreshParent());
  }

  void _closeModalSafely() {
    if (_closing || !mounted) return;
    _closing = true;
    Navigator.of(context, rootNavigator: true).maybePop();
  }

  Future<void> _openInBrowser(String rawUrl) async {
    final uri = Uri.tryParse(rawUrl.trim());
    if (uri == null || (uri.scheme != 'http' && uri.scheme != 'https')) return;
    try {
      await launchUrl(uri, mode: LaunchMode.externalApplication);
    } catch (e) {
      widget.onToast(widget.en ? 'Failed to open browser: $e' : '打开浏览器失败：$e');
    }
  }

  Future<void> _pollOnce() async {
    try {
      final raw = await _wb.gatewayStatus();
      if (!mounted) return;
      _applyGatewaySnapshot(raw);
    } catch (_) {}
  }

  void _applyGatewaySnapshot(Map<Object?, Object?> raw) {
    if (!mounted || _connected) return;
    if (widget.spec.id == 'mobile') {
      final pairing = raw['mobile_pairing'] is Map ? (raw['mobile_pairing'] as Map) : null;
      final devices = raw['paired_devices'] is List ? (raw['paired_devices'] as List) : const [];
      final mp = parseMobilePairing(pairing);
      final pairedNow = devices.length > widget.initialPairedCount;
      setState(() {
        if (pairing != null) {
          _qrPayload = mp.qrPayload ?? _qrPayload;
          _pairCode = mp.code ?? _pairCode;
          _expiresAtMs = mp.expiresAtMs ?? _expiresAtMs;
          if (mp.urls.isNotEmpty) _urls = mp.urls;
          _hostName = mp.hostName ?? _hostName;
          _irohId = mp.irohId ?? _irohId;
          if (mp.irohAddrs.isNotEmpty) _irohAddrs = mp.irohAddrs;
        }
        if (pairedNow) {
          _connected = true;
          _state = 'connected';
          _detail = widget.en ? 'Mobile device paired & connected!' : '手机端扫码配对成功，已建立加密连接！';
        }
      });
      if (pairedNow) {
        _wb.markPairingCompleted('mobile');
        unawaited(_gatewaySub?.cancel());
        unawaited(widget.onRefreshParent());
        widget.onToast(widget.en ? 'Mobile paired successfully' : '手机端扫码连接成功');
        Future.delayed(const Duration(milliseconds: 900), () {
          if (mounted) _closeModalSafely();
        });
      }
    } else {
      final list = raw['platforms'] is List ? (raw['platforms'] as List) : const [];
      Map? plat;
      for (final el in list) {
        if (el is Map && el['id']?.toString() == widget.spec.id) {
          plat = el;
          break;
        }
      }
      if (plat == null) return;
      final st = (plat['state'] ?? 'dormant').toString();
      final det = plat['detail']?.toString();
      final qr = plat['qr_payload']?.toString();
      final isDone = st == 'connected';
      setState(() {
        _state = st;
        _detail = det;
        if (qr != null && qr.isNotEmpty) _qrPayload = qr;
        if (isDone) _connected = true;
      });
      if (isDone) {
        _wb.markPairingCompleted(widget.spec.id);
        unawaited(_gatewaySub?.cancel());
        unawaited(widget.onRefreshParent());
        widget.onToast(
          widget.en ? '${widget.spec.nameEn} connected!' : '${widget.spec.nameZh}扫码连接成功！',
        );
        Future.delayed(const Duration(milliseconds: 900), () {
          if (mounted) _closeModalSafely();
        });
      }
    }
  }

  Future<void> _regenerateQr() async {
    if (_refreshing) return;
    setState(() {
      _refreshing = true;
      _cancelSent = false;
      _state = 'connecting';
      if (widget.spec.id != 'mobile') _qrPayload = null;
    });
    try {
      if (widget.spec.id == 'mobile') {
        final ticket = await _wb.mobilePairStart(mode: 'lan');
        if (mounted) {
          final mp = parseMobilePairing(ticket);
          setState(() {
            _qrPayload = mp.qrPayload;
            _pairCode = mp.code;
            _expiresAtMs = mp.expiresAtMs;
            _urls = mp.urls;
            _hostName = mp.hostName;
            _irohId = mp.irohId;
            _irohAddrs = mp.irohAddrs;
            _state = 'pairing';
            _detail = null;
          });
        }
      } else {
        final modeStr =
            widget.spec.modesZh[widget.modeIndex.clamp(0, widget.spec.modesZh.length - 1)];
        await _wb.gatewayConnect(
          platform: widget.spec.id,
          mode: modeStr,
          fields: widget.vals,
          qrLogin: true,
        );
        await _pollOnce();
      }
      unawaited(widget.onRefreshParent());
    } catch (e) {
      if (mounted) {
        setState(() {
          _state = 'error';
          _detail = '$e';
        });
      }
    } finally {
      if (mounted) setState(() => _refreshing = false);
    }
  }

  String _remainingLabel() {
    if (_expiresAtMs == null) return '';
    final leftMs = _expiresAtMs! - DateTime.now().millisecondsSinceEpoch;
    if (leftMs <= 0) return widget.en ? 'Expired' : '已过期';
    final secs = leftMs ~/ 1000;
    final m = (secs ~/ 60).toString().padLeft(2, '0');
    final s = (secs % 60).toString().padLeft(2, '0');
    return '$m:$s';
  }

  ({String title, String subtitle}) _headerCopy() {
    final en = widget.en;
    return switch (widget.spec.id) {
      'mobile' => (
          title: en ? 'Scan to Connect Mobile' : '扫码连接 ZiAgent 手机端',
          subtitle: en ? 'IPv6 Direct-first · Free Relay Removed · End-to-end Token' : 'IPv6 直连优先 · 免费中继已移除 · 一次一密自动鉴权',
        ),
      'qq' => (
          title: en ? 'Scan with QQ to Link Bot' : 'QQ 扫码创建并绑定机器人',
          subtitle: en ? 'Open mobile QQ scanner to auto-provision & link' : '打开手机 QQ 扫一扫，一键创建或绑定并自动授权',
        ),
      'feishu' => (
          title: en ? 'Scan with Feishu / Lark' : '飞书扫码一键创建机器人',
          subtitle: en ? 'Open Feishu / Lark scanner to provision & connect WS' : '打开手机飞书 / Lark 扫一扫，自动创建应用并开通长连接',
        ),
      'wechat' when widget.modeIndex == 1 => (
          title: en ? 'Scan with WeCom' : '企业微信扫码创建智能机器人',
          subtitle: en ? 'Open WeCom scanner to create & connect streaming bot' : '打开手机企业微信扫一扫，确认后自动建立流式连接',
        ),
      _ => (
          title: en ? 'Scan with WeChat' : '微信扫码登录连接',
          subtitle: en ? 'Open WeChat camera to scan & confirm' : '打开手机微信扫一扫，确认后自动绑定上线',
        ),
    };
  }

  Widget _buildQrArea(ZiDesignPalette p, bool en, bool isErr, bool isExpired) {
    if (_connected) {
      return Column(
        mainAxisAlignment: MainAxisAlignment.center,
        children: [
          Container(
            width: 64,
            height: 64,
            decoration: BoxDecoration(
              color: p.success.withValues(alpha: 0.14),
              shape: BoxShape.circle,
            ),
            child: Center(child: ZiIcon('check', size: 32, color: p.success)),
          ),
          const SizedBox(height: 14),
          Text(
            en ? 'Connected!' : '扫码连接成功！',
            style: TextStyle(fontSize: 16, fontWeight: FontWeight.w700, color: p.success),
          ),
        ],
      );
    }
    if (_qrPayload != null && _qrPayload!.isNotEmpty && !isExpired) {
      if (_validatedQrPayload != _qrPayload) {
        _validatedQrPayload = _qrPayload;
        try {
          ZiQrMatrix.encode(_qrPayload!);
          _validatedQrOk = true;
        } catch (_) {
          _validatedQrOk = false;
        }
      }
      if (_validatedQrOk) {
        return ZiQrCodeView(
          data: _qrPayload!,
          size: 320,
          quietModules: 4,
          borderRadius: 10,
        );
      }
      return Padding(
        padding: const EdgeInsets.all(14),
        child: Column(
          mainAxisAlignment: MainAxisAlignment.center,
          children: [
            ZiIcon('globe', size: 28, color: p.brand),
            const SizedBox(height: 10),
            Text(
              en ? 'Authorization URL is ready' : '授权链接已生成，请在浏览器中完成授权',
              textAlign: TextAlign.center,
              style: const TextStyle(fontSize: 12.6, fontWeight: FontWeight.w600, color: Color(0xFF374151)),
            ),
          ],
        ),
      );
    }
    return Column(
      mainAxisAlignment: MainAxisAlignment.center,
      children: [
        ZiIcon(isErr ? 'alert' : 'spark', size: 30, color: isErr ? p.danger : p.brand),
        const SizedBox(height: 12),
        Text(
          isExpired
              ? (en ? 'QR Code Expired' : '二维码已过期')
              : (isErr
                  ? (en ? 'Failed to fetch QR' : '获取二维码失败')
                  : (en ? 'Generating live QR code...' : '正在获取实时登录二维码…')),
          textAlign: TextAlign.center,
          style: TextStyle(
            fontSize: 12.8,
            fontWeight: FontWeight.w600,
            color: isErr ? p.danger : const Color(0xFF374151),
          ),
        ),
      ],
    );
  }

  @override
  Widget build(BuildContext context) {
    ref.listen<bool>(
      workbenchProvider.select((s) => s.settingsOpen && s.settingsSection == 'connections'),
      (prev, next) {
        if (prev == true && !next && !_connected) {
          unawaited(_cancelPendingOnBackend());
          _closeModalSafely();
        }
      },
    );

    final p = widget.palette;
    final en = widget.en;
    final isMobile = widget.spec.id == 'mobile';
    final leftStr = _remainingLabel();
    final isExpired = _expiresAtMs != null && DateTime.now().millisecondsSinceEpoch >= _expiresAtMs!;
    final isErr = _state == 'error' || isExpired;
    final header = _headerCopy();
    final hasHttpUrl = _qrPayload != null &&
        (_qrPayload!.startsWith('http://') || _qrPayload!.startsWith('https://'));

    return PopScope(
      onPopInvokedWithResult: (didPop, _) {
        if (didPop && !_connected) {
          unawaited(_cancelPendingOnBackend());
        }
      },
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: () {
          if (!_connected) unawaited(_cancelPendingOnBackend());
          _closeModalSafely();
        },
        child: Center(
          child: GestureDetector(
            onTap: () {},
            child: Container(
              width: 420,
              constraints: const BoxConstraints(maxWidth: 430),
              margin: const EdgeInsets.all(24),
              padding: const EdgeInsets.fromLTRB(24, 22, 24, 22),
              decoration: BoxDecoration(
                color: p.isDark ? const Color(0xF51A1C22) : const Color(0xFAFFFFFF),
                borderRadius: BorderRadius.circular(20),
                border: Border.all(
                  color: _connected
                      ? p.success.withValues(alpha: 0.65)
                      : (isErr ? p.danger.withValues(alpha: 0.55) : p.brandRing.withValues(alpha: 0.45)),
                  width: 1.2,
                ),
                boxShadow: const [
                  BoxShadow(
                    color: Color(0x44000000),
                    blurRadius: 34,
                    offset: Offset(0, 14),
                  ),
                ],
              ),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.center,
                children: [
                  Row(
                    children: [
                      ZiPlatformBadgeIcon(
                        platformId: widget.spec.id,
                        size: 36,
                        palette: p,
                        saved: _connected,
                      ),
                      const SizedBox(width: 12),
                      Expanded(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Text(
                              header.title,
                              style: TextStyle(fontSize: 16, fontWeight: FontWeight.w700, color: p.ink),
                            ),
                            const SizedBox(height: 2),
                            Text(
                              header.subtitle,
                              style: TextStyle(fontSize: 11.6, color: p.muted),
                            ),
                          ],
                        ),
                      ),
                      ZiHoverTap(
                        onTap: () {
                          if (!_connected) unawaited(_cancelPendingOnBackend());
                          _closeModalSafely();
                        },
                        builder: (_, hovered, _) => Container(
                          width: 28,
                          height: 28,
                          decoration: BoxDecoration(
                            color: hovered ? p.line : const Color(0x00000000),
                            borderRadius: BorderRadius.circular(8),
                          ),
                          child: Center(
                            child: ZiIcon('close', size: 14, color: hovered ? p.ink : p.muted),
                          ),
                        ),
                      ),
                    ],
                  ),
                  const SizedBox(height: 20),
                  AnimatedContainer(
                    duration: const Duration(milliseconds: 220),
                    padding: const EdgeInsets.all(12),
                    decoration: BoxDecoration(
                      color: const Color(0xFFFFFFFF),
                      borderRadius: BorderRadius.circular(18),
                      border: Border.all(
                        color: _connected
                            ? p.success
                            : (isErr
                                ? p.danger.withValues(alpha: 0.6)
                                : p.brandRing.withValues(alpha: 0.35)),
                        width: 1.6,
                      ),
                      boxShadow: [
                        BoxShadow(
                          color: (_connected ? p.success : p.brand).withValues(alpha: 0.14),
                          blurRadius: 22,
                          offset: const Offset(0, 6),
                        ),
                      ],
                    ),
                    child: SizedBox(
                      width: 236,
                      height: 236,
                      child: _buildQrArea(p, en, isErr, isExpired),
                    ),
                  ),
                  const SizedBox(height: 16),
                  if (isMobile && _pairCode != null && !_connected) ...[
                    Container(
                      padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
                      decoration: BoxDecoration(
                        color: p.surface.withValues(alpha: p.isDark ? 0.55 : 0.9),
                        borderRadius: BorderRadius.circular(10),
                        border: Border.all(color: p.line),
                      ),
                      child: Row(
                        mainAxisSize: MainAxisSize.min,
                        children: [
                          Text(
                            en ? 'Pair Code ' : '配对码 ',
                            style: TextStyle(fontSize: 11.8, color: p.muted),
                          ),
                          Text(
                            formatPairCode(_pairCode!),
                            style: ZiTypography.mono(
                              fontSize: 16,
                              fontWeight: FontWeight.w700,
                              color: p.brand,
                            ).copyWith(letterSpacing: 1.6),
                          ),
                          if (leftStr.isNotEmpty) ...[
                            const SizedBox(width: 12),
                            Container(width: 1, height: 14, color: p.line),
                            const SizedBox(width: 12),
                            ZiHopNumber(
                              text: leftStr,
                              style: ZiTypography.mono(
                                fontSize: 12,
                                fontWeight: FontWeight.w600,
                                color: isExpired ? p.danger : p.muted,
                              ),
                            ),
                          ],
                        ],
                      ),
                    ),
                    const SizedBox(height: 10),
                  ],
                  if (_detail != null && _detail!.isNotEmpty)
                    Padding(
                      padding: const EdgeInsets.only(bottom: 10),
                      child: Text(
                        _detail!,
                        textAlign: TextAlign.center,
                        style: TextStyle(
                          fontSize: 12.2,
                          height: 1.45,
                          fontWeight: FontWeight.w500,
                          color: _connected ? p.success : (isErr ? p.danger : p.ink),
                        ),
                      ),
                    ),
                  if (isMobile && (_urls.isNotEmpty || _irohId != null) && !_connected) ...[
                    Container(
                      width: double.infinity,
                      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
                      decoration: BoxDecoration(
                        color: p.shell.withValues(alpha: p.isDark ? 0.45 : 0.72),
                        borderRadius: BorderRadius.circular(10),
                        border: Border.all(color: p.line),
                      ),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: [
                          Text(
                            _irohId != null
                                ? '${_hostName != null && _hostName!.isNotEmpty ? '${_hostName!} · ' : ''}${en ? 'Single-Stack E2EE QUIC (Direct-First)' : '单栈 E2EE QUIC（直连优先）'}'
                                : '${_hostName != null && _hostName!.isNotEmpty ? '${_hostName!} · ' : ''}${en ? 'Reachable Addresses' : '已自动探测局域网入口'}',
                            style: TextStyle(fontSize: 10.8, fontWeight: FontWeight.w600, color: p.muted),
                          ),
                          const SizedBox(height: 4),
                          if (_irohId != null)
                            Text(
                              'Peer ${_irohId!.length > 18 ? '${_irohId!.substring(0, 10)}…${_irohId!.substring(_irohId!.length - 6)}' : _irohId!}',
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: ZiTypography.mono(fontSize: 11.2, height: 1.45, color: p.brand),
                            ),
                          for (final u in (_irohAddrs.isNotEmpty ? _irohAddrs : _urls).take(3))
                            Text(
                              u,
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: ZiTypography.mono(fontSize: 11.2, height: 1.45, color: p.ink),
                            ),
                        ],
                      ),
                    ),
                    const SizedBox(height: 14),
                  ],
                  Wrap(
                    spacing: 8,
                    runSpacing: 8,
                    alignment: WrapAlignment.center,
                    children: [
                      if (!_connected)
                        ZiButton(
                          label: _refreshing
                              ? (en ? 'Refreshing...' : '刷新中…')
                              : (en ? 'Refresh QR' : '刷新二维码'),
                          icon: 'refresh',
                          variant: isErr ? ZiButtonVariant.primary : ZiButtonVariant.secondary,
                          palette: p,
                          onTap: _regenerateQr,
                        ),
                      if (hasHttpUrl && !_connected)
                        ZiButton(
                          label: en ? 'Open in Browser' : '在浏览器打开',
                          icon: 'up-right',
                          palette: p,
                          onTap: () => unawaited(_openInBrowser(_qrPayload!)),
                        ),
                      if (_qrPayload != null && _qrPayload!.isNotEmpty && !_connected && !hasHttpUrl)
                        ZiButton(
                          label: en ? 'Copy Payload' : '复制载荷',
                          icon: 'copy',
                          palette: p,
                          onTap: () {
                            Clipboard.setData(ClipboardData(text: _qrPayload!));
                            widget.onToast(en ? 'QR payload copied' : '已复制二维码配对载荷');
                          },
                        ),
                      if (widget.onSwitchToManual != null && !_connected)
                        ZiButton(
                          label: en ? 'Manual Setup' : '手动填写',
                          palette: p,
                          onTap: () async {
                            await _cancelPendingOnBackend();
                            _closeModalSafely();
                            widget.onSwitchToManual?.call();
                          },
                        ),
                      if (!_connected)
                        ZiButton(
                          label: en ? 'Cancel Pairing' : '取消并休眠',
                          variant: ZiButtonVariant.danger,
                          palette: p,
                          onTap: () async {
                            await _cancelPendingOnBackend();
                            _closeModalSafely();
                          },
                        ),
                    ],
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }
}
