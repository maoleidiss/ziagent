import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter/widgets.dart';

/// 零第三方重依赖、严格符合 ISO/IEC 18004 标准的纯 Dart QR Code 编码器（Byte Mode，EC Level M，Version 1–25，最高 997 字节 UTF-8）。
class ZiQrMatrix {
  const ZiQrMatrix._({
    required this.version,
    required this.size,
    required this.mask,
    required this.modules,
  });

  final int version;
  final int size;
  final int mask;
  final Uint8List modules;

  bool isDark(int row, int col) => modules[row * size + col] != 0;

  static ZiQrMatrix encode(String text) {
    final bytes = utf8.encode(text);
    final spec = _selectVersion(bytes.length);
    final dataCodewords = _buildDataCodewords(bytes, spec);
    final finalStream = _interleaveWithEc(dataCodewords, spec);
    final size = spec.version * 4 + 17;

    final functionMask = Uint8List(size * size);
    final baseModules = Uint8List(size * size);
    _placeFunctionPatterns(baseModules, functionMask, spec.version, size);
    _placeDataBits(baseModules, functionMask, finalStream, size);

    var bestMask = 0;
    var bestPenalty = 1 << 30;
    late Uint8List bestModules;

    for (var mask = 0; mask < 8; mask++) {
      final candidate = Uint8List.fromList(baseModules);
      _applyMask(candidate, functionMask, size, mask);
      _placeFormatInfo(candidate, size, mask);
      if (spec.version >= 7) {
        _placeVersionInfo(candidate, spec.version, size);
      }
      final penalty = _evaluatePenalty(candidate, size);
      if (penalty < bestPenalty) {
        bestPenalty = penalty;
        bestMask = mask;
        bestModules = candidate;
      }
    }

    return ZiQrMatrix._(
      version: spec.version,
      size: size,
      mask: bestMask,
      modules: bestModules,
    );
  }
}

class _QrVersionSpec {
  const _QrVersionSpec(
    this.version,
    this.ecPerBlock,
    this.g1Blocks,
    this.g1Data,
    this.g2Blocks,
    this.g2Data,
  );

  final int version;
  final int ecPerBlock;
  final int g1Blocks;
  final int g1Data;
  final int g2Blocks;
  final int g2Data;

  int get totalDataCodewords => g1Blocks * g1Data + g2Blocks * g2Data;
  int get countBits => version < 10 ? 8 : 16;
  int get maxBytePayload => totalDataCodewords - (version < 10 ? 2 : 3);
}

const List<_QrVersionSpec> _kSpecsM = [
  _QrVersionSpec(1, 10, 1, 16, 0, 0),
  _QrVersionSpec(2, 16, 1, 28, 0, 0),
  _QrVersionSpec(3, 26, 1, 44, 0, 0),
  _QrVersionSpec(4, 18, 2, 32, 0, 0),
  _QrVersionSpec(5, 24, 2, 43, 0, 0),
  _QrVersionSpec(6, 16, 4, 27, 0, 0),
  _QrVersionSpec(7, 18, 4, 31, 0, 0),
  _QrVersionSpec(8, 22, 2, 38, 2, 39),
  _QrVersionSpec(9, 22, 3, 36, 2, 37),
  _QrVersionSpec(10, 26, 4, 43, 1, 44),
  _QrVersionSpec(11, 30, 1, 50, 4, 51),
  _QrVersionSpec(12, 22, 6, 36, 2, 37),
  _QrVersionSpec(13, 22, 8, 37, 1, 38),
  _QrVersionSpec(14, 24, 4, 40, 5, 41),
  _QrVersionSpec(15, 24, 5, 41, 5, 42),
  _QrVersionSpec(16, 28, 7, 45, 3, 46),
  _QrVersionSpec(17, 28, 10, 46, 1, 47),
  _QrVersionSpec(18, 26, 9, 43, 4, 44),
  _QrVersionSpec(19, 26, 3, 44, 11, 45),
  _QrVersionSpec(20, 26, 3, 41, 13, 42),
  _QrVersionSpec(21, 26, 17, 42, 0, 0),
  _QrVersionSpec(22, 28, 17, 46, 0, 0),
  _QrVersionSpec(23, 28, 4, 47, 14, 48),
  _QrVersionSpec(24, 28, 6, 45, 14, 46),
  _QrVersionSpec(25, 28, 8, 47, 13, 48),
];

const List<List<int>> _kAlignCoords = [
  [],
  [6, 18],
  [6, 22],
  [6, 26],
  [6, 30],
  [6, 34],
  [6, 22, 38],
  [6, 24, 42],
  [6, 26, 46],
  [6, 28, 50],
  [6, 30, 54],
  [6, 32, 58],
  [6, 34, 62],
  [6, 26, 46, 66],
  [6, 26, 48, 70],
  [6, 26, 50, 74],
  [6, 30, 54, 78],
  [6, 30, 56, 82],
  [6, 30, 58, 86],
  [6, 34, 62, 90],
  [6, 28, 50, 72, 94],
  [6, 26, 50, 74, 98],
  [6, 30, 54, 78, 102],
  [6, 28, 54, 80, 106],
  [6, 32, 58, 84, 110],
];

_QrVersionSpec _selectVersion(int byteLen) {
  for (final s in _kSpecsM) {
    if (byteLen <= s.maxBytePayload) return s;
  }
  throw ArgumentError(
      'QR payload too large: $byteLen bytes (max ${_kSpecsM.last.maxBytePayload})');
}

Uint8List _buildDataCodewords(List<int> payload, _QrVersionSpec spec) {
  final bits = <int>[];
  void pushBits(int val, int count) {
    for (var i = count - 1; i >= 0; i--) {
      bits.add((val >> i) & 1);
    }
  }

  pushBits(0x4, 4);
  pushBits(payload.length, spec.countBits);
  for (final b in payload) {
    pushBits(b, 8);
  }

  final maxBits = spec.totalDataCodewords * 8;
  final termLen = (maxBits - bits.length).clamp(0, 4);
  for (var i = 0; i < termLen; i++) {
    bits.add(0);
  }
  while (bits.length % 8 != 0) {
    bits.add(0);
  }

  final out = Uint8List(spec.totalDataCodewords);
  var byteIdx = 0;
  for (var i = 0; i < bits.length; i += 8) {
    var b = 0;
    for (var j = 0; j < 8; j++) {
      b = (b << 1) | bits[i + j];
    }
    out[byteIdx++] = b;
  }
  const padBytes = [0xEC, 0x11];
  var padIdx = 0;
  while (byteIdx < spec.totalDataCodewords) {
    out[byteIdx++] = padBytes[padIdx & 1];
    padIdx++;
  }
  return out;
}

final Uint8List _gfExp = _initGfExp();
final Uint8List _gfLog = _initGfLog(_gfExp);

Uint8List _initGfExp() {
  final exp = Uint8List(512);
  var x = 1;
  for (var i = 0; i < 255; i++) {
    exp[i] = x;
    x <<= 1;
    if ((x & 0x100) != 0) x ^= 0x11D;
  }
  for (var i = 255; i < 512; i++) {
    exp[i] = exp[i - 255];
  }
  return exp;
}

Uint8List _initGfLog(Uint8List exp) {
  final log = Uint8List(256);
  for (var i = 0; i < 255; i++) {
    log[exp[i]] = i;
  }
  return log;
}

int _gfMul(int a, int b) =>
    (a == 0 || b == 0) ? 0 : _gfExp[_gfLog[a] + _gfLog[b]];

Uint8List _rsGeneratorPoly(int degree) {
  var poly = Uint8List.fromList([1]);
  for (var i = 0; i < degree; i++) {
    final next = Uint8List(poly.length + 1);
    final factor = _gfExp[i];
    for (var j = 0; j < poly.length; j++) {
      next[j] ^= poly[j];
      next[j + 1] ^= _gfMul(poly[j], factor);
    }
    poly = next;
  }
  return poly;
}

Uint8List _rsEncode(Uint8List data, int ecLen) {
  final gen = _rsGeneratorPoly(ecLen);
  final rem = Uint8List(ecLen);
  for (final b in data) {
    final factor = b ^ rem[0];
    for (var i = 0; i < ecLen - 1; i++) {
      rem[i] = rem[i + 1] ^ _gfMul(gen[i + 1], factor);
    }
    rem[ecLen - 1] = _gfMul(gen[ecLen], factor);
  }
  return rem;
}

Uint8List _interleaveWithEc(Uint8List data, _QrVersionSpec spec) {
  final dataBlocks = <Uint8List>[];
  final ecBlocks = <Uint8List>[];
  var offset = 0;

  void addGroup(int count, int blockLen) {
    for (var i = 0; i < count; i++) {
      final blk = Uint8List.sublistView(data, offset, offset + blockLen);
      offset += blockLen;
      dataBlocks.add(blk);
      ecBlocks.add(_rsEncode(blk, spec.ecPerBlock));
    }
  }

  addGroup(spec.g1Blocks, spec.g1Data);
  addGroup(spec.g2Blocks, spec.g2Data);

  final maxDataLen = spec.g2Blocks > 0 ? spec.g2Data : spec.g1Data;
  final totalBytes =
      spec.totalDataCodewords + (spec.g1Blocks + spec.g2Blocks) * spec.ecPerBlock;
  final out = Uint8List(totalBytes);
  var outIdx = 0;

  for (var col = 0; col < maxDataLen; col++) {
    for (final blk in dataBlocks) {
      if (col < blk.length) out[outIdx++] = blk[col];
    }
  }
  for (var col = 0; col < spec.ecPerBlock; col++) {
    for (final ec in ecBlocks) {
      out[outIdx++] = ec[col];
    }
  }
  return out;
}

void _placeFunctionPatterns(Uint8List m, Uint8List fn, int version, int size) {
  void setFn(int r, int c, bool dark) {
    if (r < 0 || r >= size || c < 0 || c >= size) return;
    final idx = r * size + c;
    fn[idx] = 1;
    m[idx] = dark ? 1 : 0;
  }

  void drawFinder(int top, int left) {
    for (var dr = -1; dr <= 7; dr++) {
      for (var dc = -1; dc <= 7; dc++) {
        final r = top + dr;
        final c = left + dc;
        if (r < 0 || r >= size || c < 0 || c >= size) continue;
        final inOuter = dr >= 0 && dr <= 6 && dc >= 0 && dc <= 6;
        final dark = inOuter &&
            (dr == 0 ||
                dr == 6 ||
                dc == 0 ||
                dc == 6 ||
                (dr >= 2 && dr <= 4 && dc >= 2 && dc <= 4));
        setFn(r, c, dark);
      }
    }
  }

  drawFinder(0, 0);
  drawFinder(0, size - 7);
  drawFinder(size - 7, 0);

  for (var i = 8; i < size - 8; i++) {
    setFn(6, i, i.isEven);
    setFn(i, 6, i.isEven);
  }

  final coords = _kAlignCoords[version - 1];
  for (var i = 0; i < coords.length; i++) {
    for (var j = 0; j < coords.length; j++) {
      final isFinderCorner = (i == 0 && j == 0) ||
          (i == 0 && j == coords.length - 1) ||
          (i == coords.length - 1 && j == 0);
      if (isFinderCorner) continue;
      final cr = coords[i];
      final cc = coords[j];
      for (var dr = -2; dr <= 2; dr++) {
        for (var dc = -2; dc <= 2; dc++) {
          final dist = dr.abs() > dc.abs() ? dr.abs() : dc.abs();
          setFn(cr + dr, cc + dc, dist != 1);
        }
      }
    }
  }

  for (var i = 0; i <= 8; i++) {
    if (i != 6) {
      setFn(8, i, false);
      setFn(i, 8, false);
    }
  }
  for (var i = 0; i < 8; i++) {
    setFn(8, size - 1 - i, false);
  }
  for (var i = 0; i < 7; i++) {
    setFn(size - 1 - i, 8, false);
  }
  setFn(size - 8, 8, true);

  if (version >= 7) {
    for (var r = 0; r < 6; r++) {
      for (var c = 0; c < 3; c++) {
        setFn(r, size - 11 + c, false);
        setFn(size - 11 + c, r, false);
      }
    }
  }
}

void _placeDataBits(Uint8List m, Uint8List fn, Uint8List codewords, int size) {
  var bitIdx = 0;
  final totalBits = codewords.length * 8;
  var upward = true;

  for (var rightCol = size - 1; rightCol >= 1; rightCol -= 2) {
    if (rightCol == 6) rightCol = 5;
    for (var step = 0; step < size; step++) {
      final row = upward ? (size - 1 - step) : step;
      for (var dx = 0; dx < 2; dx++) {
        final col = rightCol - dx;
        final idx = row * size + col;
        if (fn[idx] != 0) continue;
        var dark = 0;
        if (bitIdx < totalBits) {
          dark = (codewords[bitIdx >> 3] >> (7 - (bitIdx & 7))) & 1;
          bitIdx++;
        }
        m[idx] = dark;
      }
    }
    upward = !upward;
  }
}

bool _maskCondition(int mask, int r, int c) {
  switch (mask) {
    case 0:
      return (r + c) % 2 == 0;
    case 1:
      return r % 2 == 0;
    case 2:
      return c % 3 == 0;
    case 3:
      return (r + c) % 3 == 0;
    case 4:
      return ((r ~/ 2) + (c ~/ 3)) % 2 == 0;
    case 5:
      return ((r * c) % 2) + ((r * c) % 3) == 0;
    case 6:
      return (((r * c) % 2) + ((r * c) % 3)) % 2 == 0;
    default:
      return (((r + c) % 2) + ((r * c) % 3)) % 2 == 0;
  }
}

void _applyMask(Uint8List m, Uint8List fn, int size, int mask) {
  for (var r = 0; r < size; r++) {
    for (var c = 0; c < size; c++) {
      final idx = r * size + c;
      if (fn[idx] == 0 && _maskCondition(mask, r, c)) {
        m[idx] ^= 1;
      }
    }
  }
}

int _formatBitsM(int mask) {
  final data = (0 << 3) | (mask & 0x7);
  var rem = data << 10;
  for (var i = 4; i >= 0; i--) {
    if (((rem >> (i + 10)) & 1) != 0) {
      rem ^= 0x537 << i;
    }
  }
  return ((data << 10) | rem) ^ 0x5412;
}

void _placeFormatInfo(Uint8List m, int size, int mask) {
  final bits = _formatBitsM(mask);
  int bitAt(int i) => (bits >> i) & 1;

  const tlCoords = [
    (8, 0), (8, 1), (8, 2), (8, 3), (8, 4), (8, 5), (8, 7), (8, 8),
    (7, 8), (5, 8), (4, 8), (3, 8), (2, 8), (1, 8), (0, 8),
  ];
  for (var i = 0; i < 15; i++) {
    final (r, c) = tlCoords[i];
    m[r * size + c] = bitAt(14 - i);
  }
  for (var i = 0; i < 7; i++) {
    m[(size - 1 - i) * size + 8] = bitAt(14 - i);
  }
  for (var i = 0; i < 8; i++) {
    m[8 * size + (size - 8 + i)] = bitAt(7 - i);
  }
}

void _placeVersionInfo(Uint8List m, int version, int size) {
  var rem = version << 12;
  for (var i = 5; i >= 0; i--) {
    if (((rem >> (i + 12)) & 1) != 0) {
      rem ^= 0x1F25 << i;
    }
  }
  final bits = (version << 12) | rem;
  for (var i = 0; i < 18; i++) {
    final dark = (bits >> i) & 1;
    final a = i ~/ 3;
    final b = size - 11 + (i % 3);
    m[a * size + b] = dark;
    m[b * size + a] = dark;
  }
}

int _evaluatePenalty(Uint8List m, int size) {
  var penalty = 0;
  var darkCount = 0;

  for (var r = 0; r < size; r++) {
    var runVal = -1;
    var runLen = 0;
    for (var c = 0; c < size; c++) {
      final v = m[r * size + c];
      if (v != 0) darkCount++;
      if (v == runVal) {
        runLen++;
      } else {
        if (runLen >= 5) penalty += 3 + (runLen - 5);
        runVal = v;
        runLen = 1;
      }
    }
    if (runLen >= 5) penalty += 3 + (runLen - 5);
  }
  for (var c = 0; c < size; c++) {
    var runVal = -1;
    var runLen = 0;
    for (var r = 0; r < size; r++) {
      final v = m[r * size + c];
      if (v == runVal) {
        runLen++;
      } else {
        if (runLen >= 5) penalty += 3 + (runLen - 5);
        runVal = v;
        runLen = 1;
      }
    }
    if (runLen >= 5) penalty += 3 + (runLen - 5);
  }

  for (var r = 0; r < size - 1; r++) {
    for (var c = 0; c < size - 1; c++) {
      final v = m[r * size + c];
      if (v == m[r * size + c + 1] &&
          v == m[(r + 1) * size + c] &&
          v == m[(r + 1) * size + c + 1]) {
        penalty += 3;
      }
    }
  }

  bool matchFinder(List<int> seq) {
    const p1 = [1, 0, 1, 1, 1, 0, 1, 0, 0, 0, 0];
    const p2 = [0, 0, 0, 0, 1, 0, 1, 1, 1, 0, 1];
    var m1 = true;
    var m2 = true;
    for (var i = 0; i < 11; i++) {
      if (seq[i] != p1[i]) m1 = false;
      if (seq[i] != p2[i]) m2 = false;
    }
    return m1 || m2;
  }

  final buf = List<int>.filled(11, 0);
  for (var r = 0; r < size; r++) {
    for (var c = 0; c <= size - 11; c++) {
      for (var k = 0; k < 11; k++) {
        buf[k] = m[r * size + c + k];
      }
      if (matchFinder(buf)) penalty += 40;
    }
  }
  for (var c = 0; c < size; c++) {
    for (var r = 0; r <= size - 11; r++) {
      for (var k = 0; k < 11; k++) {
        buf[k] = m[(r + k) * size + c];
      }
      if (matchFinder(buf)) penalty += 40;
    }
  }

  final total = size * size;
  final pct = (darkCount * 100) ~/ total;
  final dev = ((pct - 50).abs()) ~/ 5;
  penalty += dev * 10;
  return penalty;
}

/// 纯 Skia 高对比标准二维码绘制组件（带 4-module 标准静区，静止 0 FPS，手机摄像头秒扫）。
class ZiQrCodeView extends StatelessWidget {
  const ZiQrCodeView({
    super.key,
    required this.data,
    this.size = 200,
    this.foreground = const Color(0xFF141110),
    this.background = const Color(0xFFFFFFFF),
    this.quietModules = 4,
    this.borderRadius = 14,
  });

  final String data;
  final double size;
  final Color foreground;
  final Color background;
  final int quietModules;
  final double borderRadius;

  @override
  Widget build(BuildContext context) {
    ZiQrMatrix? matrix;
    try {
      if (data.isNotEmpty) {
        matrix = ZiQrMatrix.encode(data);
      }
    } catch (_) {
      matrix = null;
    }
    return ClipRRect(
      borderRadius: BorderRadius.circular(borderRadius),
      child: Container(
        width: size,
        height: size,
        color: background,
        child: matrix == null
            ? const SizedBox.shrink()
            : CustomPaint(
                size: Size.square(size),
                painter: _ZiQrCodePainter(
                  matrix: matrix,
                  foreground: foreground,
                  background: background,
                  quietModules: quietModules,
                ),
              ),
      ),
    );
  }
}

class _ZiQrCodePainter extends CustomPainter {
  const _ZiQrCodePainter({
    required this.matrix,
    required this.foreground,
    required this.background,
    required this.quietModules,
  });

  final ZiQrMatrix matrix;
  final Color foreground;
  final Color background;
  final int quietModules;

  @override
  void paint(Canvas canvas, Size size) {
    final bgPaint = Paint()..color = background;
    canvas.drawRect(Offset.zero & size, bgPaint);

    final totalModules = matrix.size + quietModules * 2;
    final cell = size.width / totalModules;
    final paint = Paint()
      ..color = foreground
      ..isAntiAlias = false;

    for (var r = 0; r < matrix.size; r++) {
      for (var c = 0; c < matrix.size; c++) {
        if (!matrix.isDark(r, c)) continue;
        final x0 = ((c + quietModules) * cell).floorToDouble();
        final y0 = ((r + quietModules) * cell).floorToDouble();
        final x1 = ((c + quietModules + 1) * cell).ceilToDouble();
        final y1 = ((r + quietModules + 1) * cell).ceilToDouble();
        canvas.drawRect(Rect.fromLTRB(x0, y0, x1, y1), paint);
      }
    }
  }

  @override
  bool shouldRepaint(covariant _ZiQrCodePainter old) =>
      old.matrix.size != matrix.size ||
      old.matrix.mask != matrix.mask ||
      old.foreground != foreground ||
      old.background != background;
}
