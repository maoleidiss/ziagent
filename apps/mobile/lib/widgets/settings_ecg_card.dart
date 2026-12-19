import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/widgets.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';

import '../theme/mobile_theme.dart';
import 'mobile_glass_motion.dart';

/// 1:1 复刻 Open Design 原型像素风实时延迟监测卡片（点阵 ECG 脉冲波形 + 节点延迟标签，零全树重建）。
class ZiPixelEcgCard extends StatefulWidget {
  const ZiPixelEcgCard({
    super.key,
    required this.palette,
    required this.telemetry,
    this.active = false,
    this.highFpsWave = true,
  });

  final ZiMobilePalette palette;
  final LinkTelemetryView telemetry;
  final bool active;
  final bool highFpsWave;

  @override
  State<ZiPixelEcgCard> createState() => _ZiPixelEcgCardState();
}

class _ZiPixelEcgCardState extends State<ZiPixelEcgCard>
    with SingleTickerProviderStateMixin, ZiThrottledStageTickerMixin {
  static const int _cols = 46;
  static const int _rows = 15;
  final List<double> _samples = List<double>.filled(_cols, 0);
  int _head = 0;
  double _phase = 0;
  double _acc = 0;
  final ValueNotifier<int> _repaint = ValueNotifier(0);
  ui.Picture? _gridPicture;
  Size _gridPictureSize = Size.zero;
  bool? _gridPictureDark;

  @override
  void initState() {
    super.initState();
    startStageTicker();
  }

  @override
  int get stageTickIntervalUs => widget.highFpsWave ? 76000 : 165000;

  @override
  void onStageFrame(double dt) {
    _acc += dt * (widget.highFpsWave ? 13.0 : 6.0);
    var stepped = false;
    while (_acc >= 1) {
      _acc -= 1;
      _sampleNext();
      stepped = true;
    }
    if (stepped) _repaint.value++;
  }

  ui.Picture _ensureGridPicture(Size size, bool isDark) {
    if (_gridPicture != null &&
        _gridPictureSize == size &&
        _gridPictureDark == isDark) {
      return _gridPicture!;
    }
    _gridPicture?.dispose();
    final recorder = ui.PictureRecorder();
    final canvas = Canvas(recorder, Offset.zero & size);
    const padX = 8.0, padY = 6.0;
    final pitchX = (size.width - padX * 2) / (_cols - 1);
    final pitchY = (size.height - padY * 2) / (_rows - 1);
    final dotR = (pitchX * 0.27).clamp(1.0, 1.45);
    final gridPaint = Paint()
      ..color = isDark ? const Color(0x0EFFFFFF) : const Color(0x0E111215);
    for (var c = 0; c < _cols; c++) {
      final cx = padX + c * pitchX;
      for (var r = 0; r < _rows; r++) {
        canvas.drawCircle(
            Offset(cx, padY + r * pitchY), dotR * 0.85, gridPaint);
      }
    }
    _gridPicture = recorder.endRecording();
    _gridPictureSize = size;
    _gridPictureDark = isDark;
    return _gridPicture!;
  }

  void _sampleNext() {
    // 用真实 Ping/Pong 实测值驱动波形（回退 QUIC 路径 RTT），不再用随机数伪造心电图。
    final rtt = widget.telemetry.pingRttMs ?? widget.telemetry.rttMs ?? 24;
    final jitter =
        (widget.telemetry.jitterMs ?? 3).toDouble().clamp(0.0, 40.0);
    final highLat = rtt >= 140 || !widget.telemetry.isConnected;
    _phase += 0.042 * (highLat ? 0.55 : 0.85);
    final p = _phase % 1;
    final amp = highLat ? 1.12 : 1.0;
    double y = 0;
    if (p > 0.16 && p <= 0.22) {
      y = -0.75 * amp;
    } else if (p > 0.26 && p <= 0.29) {
      y = 1.2 * amp;
    } else if (p > 0.29 && p <= 0.33) {
      y = -5.6 * amp;
    } else if (p > 0.33 && p <= 0.37) {
      y = 2.8 * amp;
    } else if (p > 0.42 && p <= 0.50) {
      y = -1.2 * amp;
    } else {
      // 确定性微噪由真实抖动驱动：抖动越大，基线越毛糙（见 _sampleNext 头部）。
      y = math.sin(_phase * 9.1) * jitter * 0.055 * amp;
    }
    _samples[_head] = y;
    _head = (_head + 1) % _cols;
  }

  @override
  void dispose() {
    _gridPicture?.dispose();
    _repaint.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final t = widget.telemetry;
    // 优先展示应用层 Ping 实测 RTT/抖动，回退 QUIC 路径 RTT。
    final effRtt = t.pingRttMs ?? t.rttMs;
    final modeText = switch (t.pathType) {
      'lan' => '局域网直连',
      'direct' => '跨网打洞直连',
      _ => '待连接工作站',
    };
    return Container(
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: p.surfaceElevated,
        borderRadius: BorderRadius.circular(18),
        border: Border.all(
          color: widget.active ? p.brandRing : p.borderSubtle,
        ),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Container(
            height: 82,
            decoration: BoxDecoration(
              color: p.pixelScreenBg,
              borderRadius: BorderRadius.circular(12),
              border: Border.all(color: p.borderSubtle),
            ),
            child: RepaintBoundary(
              child: ValueListenableBuilder<int>(
                valueListenable: _repaint,
                builder: (_, ver, _) => CustomPaint(
                  painter: _PixelEcgPainter(
                    samples: _samples,
                    head: _head,
                    cols: _cols,
                    rows: _rows,
                    isDark: p.isDark,
                    highLat: (effRtt ?? 0) >= 140 || !t.isConnected,
                    version: ver,
                    gridBuilder: _ensureGridPicture,
                  ),
                ),
              ),
            ),
          ),
          const SizedBox(height: 10),
          Row(
            children: [
              Expanded(
                child: Text(
                  t.hostName.isNotEmpty ? t.hostName : 'ZiAgent PC 工作站',
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(
                      fontSize: 15, fontWeight: FontWeight.w800, color: p.fg),
                ),
              ),
              Container(
                padding:
                    const EdgeInsets.symmetric(horizontal: 9, vertical: 3),
                decoration: BoxDecoration(
                  color: p.surface,
                  borderRadius: BorderRadius.circular(999),
                ),
                child: Text(
                  effRtt != null
                      ? (t.jitterMs != null
                          ? '$effRtt ms ±${t.jitterMs}'
                          : '$effRtt ms')
                      : (t.isConnected ? '已连' : '离线'),
                  style: TextStyle(
                    fontSize: 11.5,
                    fontWeight: FontWeight.w700,
                    color: t.isConnected ? p.accentGreen : p.fgMuted,
                  ),
                ),
              ),
            ],
          ),
          const SizedBox(height: 3),
          Text(
            '${t.peerEndpointId.isNotEmpty ? '${t.peerEndpointId.substring(0, math.min(12, t.peerEndpointId.length))}… · ' : ''}$modeText',
            maxLines: 1,
            overflow: TextOverflow.ellipsis,
            style: TextStyle(fontSize: 11.6, color: p.fgMuted),
          ),
        ],
      ),
    );
  }
}

class _PixelEcgPainter extends CustomPainter {
  const _PixelEcgPainter({
    required this.samples,
    required this.head,
    required this.cols,
    required this.rows,
    required this.isDark,
    required this.highLat,
    required this.version,
    required this.gridBuilder,
  });

  final List<double> samples;
  final int head, cols, rows, version;
  final bool isDark, highLat;
  final ui.Picture Function(Size size, bool isDark) gridBuilder;

  @override
  void paint(Canvas canvas, Size size) {
    if (size.isEmpty) return;
    canvas.drawPicture(gridBuilder(size, isDark));

    const padX = 8.0, padY = 6.0;
    final pitchX = (size.width - padX * 2) / (cols - 1);
    final pitchY = (size.height - padY * 2) / (rows - 1);
    final dotR = (pitchX * 0.27).clamp(1.0, 1.45);
    final baseRow = (rows * 0.56).round();

    final mainCol = highLat
        ? (isDark ? const Color(0xFF34D399) : const Color(0xFF15803D))
        : (isDark ? const Color(0xFF22C55E) : const Color(0xFF16A34A));
    final peakCol = highLat
        ? (isDark ? const Color(0xFFFBBF24) : const Color(0xFFD97706))
        : (isDark ? const Color(0xFF86EFAC) : const Color(0xFF14532D));
    final newestIdx = (head - 1 + cols) % cols;
    final dotPaint = Paint();

    for (var c = 0; c < cols; c++) {
      final distAhead = (c - newestIdx + cols) % cols;
      if (distAhead >= 1 && distAhead <= 5) continue;
      double alpha = 0.92;
      if (distAhead > 5 && distAhead <= 19) {
        alpha = 0.14 + ((distAhead - 5) / 14.0) * 0.44;
      } else if ((newestIdx - c + cols) % cols < 4) {
        alpha = 1.0;
      }
      final val = samples[c];
      final prev = samples[(c - 1 + cols) % cols];
      final rc = (baseRow + val).round().clamp(0, rows - 1);
      final rp = (baseRow + prev).round().clamp(0, rows - 1);
      final r0 = math.min(rc, rp);
      final r1 = math.max(rc, rp);
      final cx = padX + c * pitchX;
      for (var r = r0; r <= r1; r++) {
        final col = (r - baseRow).abs() >= 3 ? peakCol : mainCol;
        dotPaint.color = col.withValues(alpha: r == rc ? alpha : alpha * 0.78);
        canvas.drawCircle(
          Offset(cx, padY + r * pitchY),
          r == rc ? dotR * 1.05 : dotR * 0.92,
          dotPaint,
        );
      }
    }
  }

  @override
  bool shouldRepaint(covariant _PixelEcgPainter old) =>
      old.version != version ||
      old.isDark != isDark ||
      old.highLat != highLat;
}
