import 'dart:math' as math;

import 'package:flutter/services.dart';

import '../protocol/ipc_client.dart';

/// 终端网格单个可见单元格（已合并组合音标 / ZWJ / 变体选择符，并绑定真实列宽 1 或 2）。
class ZiTermCell {
  const ZiTermCell({
    required this.col,
    required this.width,
    required this.text,
    required this.fg,
    required this.bg,
    required this.attrs,
  });

  final int col;
  final int width;
  final String text;
  final int fg;
  final int bg;
  final int attrs;

  bool get isBold => (attrs & 0x01) != 0;
  bool get isDim => (attrs & 0x02) != 0;
  bool get isItalic => (attrs & 0x04) != 0;
  bool get isUnderline => (attrs & 0x08) != 0;
  bool get isInverse => (attrs & 0x10) != 0;
}

/// 终端全局坐标 `(row, col)`，`row` 跨越 `history + screen.lines`。
class ZiTermPos implements Comparable<ZiTermPos> {
  const ZiTermPos(this.row, this.col);

  final int row;
  final int col;

  @override
  int compareTo(ZiTermPos other) =>
      row != other.row ? row.compareTo(other.row) : col.compareTo(other.col);

  @override
  bool operator ==(Object other) =>
      identical(this, other) || other is ZiTermPos && row == other.row && col == other.col;

  @override
  int get hashCode => Object.hash(row, col);
}

/// 终端选区起止范围（`start` 与 `end` 均为闭-开语义：`start` 为起点格，`end` 为终点格右侧边界）。
class ZiTermSelection {
  const ZiTermSelection({required this.anchor, required this.focus});

  final ZiTermPos anchor;
  final ZiTermPos focus;

  bool get isEmpty => anchor == focus;

  ({ZiTermPos start, ZiTermPos end}) get normalized =>
      anchor.compareTo(focus) <= 0 ? (start: anchor, end: focus) : (start: focus, end: anchor);

  ZiTermSelection shifted(int deltaRows) => ZiTermSelection(
        anchor: ZiTermPos(anchor.row + deltaRows, anchor.col),
        focus: ZiTermPos(focus.row + deltaRows, focus.col),
      );
}

class ZiTermFindMatch {
  const ZiTermFindMatch({required this.row, required this.startCol, required this.endCol});

  final int row;
  final int startCol;
  final int endCol;
}

/// 256 色与 TrueColor 调色板解析（对 0..7 + bold 自动升亮以保持标准终端可读性）。
const List<Color> ziTermAnsi16 = [
  Color(0xFF525866), // 0: Black (高可读深灰)
  Color(0xFFF87171), // 1: Red
  Color(0xFF4ADE80), // 2: Green
  Color(0xFFFBBF24), // 3: Yellow
  Color(0xFF60A5FA), // 4: Blue
  Color(0xFFC084FC), // 5: Magenta
  Color(0xFF22D3EE), // 6: Cyan
  Color(0xFFE5E7EB), // 7: White
  Color(0xFF9CA3AF), // 8: Bright Black
  Color(0xFFFCA5A5), // 9: Bright Red
  Color(0xFF86EFAC), // 10: Bright Green
  Color(0xFFFDE68A), // 11: Bright Yellow
  Color(0xFF93C5FD), // 12: Bright Blue
  Color(0xFFD8B4FE), // 13: Bright Magenta
  Color(0xFF67E8F9), // 14: Bright Cyan
  Color(0xFFFFFFFF), // 15: Bright White
];

Color? ziTermDecodeColor(int encoded, {bool boldBoost = false}) {
  if (encoded == 0) return null;
  final kind = (encoded >> 24) & 0xFF;
  if (kind == 1) {
    final idx = encoded & 0xFF;
    if (idx < 16) {
      final boosted = (boldBoost && idx < 8) ? idx + 8 : idx;
      return ziTermAnsi16[boosted];
    }
    if (idx < 232) {
      final n = idx - 16;
      final r = (n ~/ 36) % 6;
      final g = (n ~/ 6) % 6;
      final b = n % 6;
      int ch(int v) => v == 0 ? 0 : 55 + v * 40;
      return Color.fromARGB(255, ch(r), ch(g), ch(b));
    }
    final gray = 8 + (idx - 232) * 10;
    return Color.fromARGB(255, gray, gray, gray);
  }
  if (kind == 2) {
    return Color(0xFF000000 | (encoded & 0x00FFFFFF));
  }
  return null;
}

({Color fg, Color? bg}) ziTermResolveColors({
  required int fgCode,
  required int bgCode,
  required int attrs,
  required Color defaultFg,
  required Color defaultBg,
}) {
  final bold = (attrs & 0x01) != 0;
  final dim = (attrs & 0x02) != 0;
  final inverse = (attrs & 0x10) != 0;
  final rawFg = ziTermDecodeColor(fgCode, boldBoost: bold) ?? defaultFg;
  final rawBg = ziTermDecodeColor(bgCode);
  var effFg = inverse ? (rawBg ?? defaultBg) : rawFg;
  final effBg = inverse ? rawFg : rawBg;
  if (dim) {
    effFg = effFg.withValues(alpha: effFg.a * 0.62);
  }
  return (fg: effFg, bg: effBg);
}

bool _isCombiningOrTrailingRune(int r) =>
    (r >= 0x0300 && r <= 0x036F) ||
    (r >= 0x1AB0 && r <= 0x1AFF) ||
    (r >= 0x1DC0 && r <= 0x1DFF) ||
    (r >= 0x20D0 && r <= 0x20FF) ||
    (r >= 0xFE00 && r <= 0xFE0F) ||
    (r >= 0xFE20 && r <= 0xFE2F) ||
    (r >= 0x1F3FB && r <= 0x1F3FF) ||
    (r >= 0xE0100 && r <= 0xE01EF);

/// 将 `ZiTermLine`（含 `wideCols` 与列对齐的 `runs`）精确切分为带列号和宽度的单元格列表。
List<ZiTermCell> ziTermSplitLineCells(ZiTermLine line) {
  if (line.text.isEmpty) return const [];
  final wideSet = line.wideCols.isEmpty ? const <int>{} : Set<int>.of(line.wideCols);
  final clusters = <String>[];
  final runes = line.text.runes.toList(growable: false);
  var i = 0;
  while (i < runes.length) {
    final buf = StringBuffer()..writeCharCode(runes[i]);
    i++;
    while (i < runes.length) {
      final next = runes[i];
      if (next == 0x200D) {
        buf.writeCharCode(next);
        i++;
        if (i < runes.length) {
          buf.writeCharCode(runes[i]);
          i++;
        }
        continue;
      }
      if (_isCombiningOrTrailingRune(next)) {
        buf.writeCharCode(next);
        i++;
        continue;
      }
      break;
    }
    clusters.add(buf.toString());
  }

  final out = <ZiTermCell>[];
  final runs = line.runs;
  var runIdx = 0;
  var col = 0;
  for (final glyph in clusters) {
    while (runIdx + 1 < runs.length && runs[runIdx + 1].start <= col) {
      runIdx++;
    }
    final activeRun = (runs.isNotEmpty && col >= runs[runIdx].start) ? runs[runIdx] : null;
    final width = wideSet.contains(col) ? 2 : 1;
    out.add(ZiTermCell(
      col: col,
      width: width,
      text: glyph,
      fg: activeRun?.fg ?? 0,
      bg: activeRun?.bg ?? 0,
      attrs: activeRun?.attrs ?? 0,
    ));
    col += width;
  }
  return out;
}

/// 终端滚动历史 + 当前屏幕状态缓冲区。
class ZiTermBuffer {
  static const int maxHistoryLines = 8000;

  /// 全部活缓冲登记（memstat 代理计数与隐藏降本修剪用）。
  static final Set<ZiTermBuffer> liveBuffers = <ZiTermBuffer>{};
  static int get totalHistoryLines => liveBuffers.fold(0, (sum, b) => sum + b.history.length);

  ZiTermBuffer() {
    liveBuffers.add(this);
  }

  void detach() => liveBuffers.remove(this);

  int lastActivityMs = DateTime.now().millisecondsSinceEpoch;

  final List<ZiTermLine> history = <ZiTermLine>[];
  ZiTermScreen? screen;
  int scrollOffset = 0;
  ZiTermSelection? selection;

  bool get altScreen => screen?.altScreen ?? false;
  int get cols => screen?.cols ?? 96;
  int get rows => screen?.rows ?? 28;

  int get totalRows {
    final s = screen;
    if (s == null) return 0;
    return s.altScreen ? s.lines.length : history.length + s.lines.length;
  }

  int get maxScroll => altScreen ? 0 : history.length;

  int get viewportStartRow {
    final s = screen;
    if (s == null) return 0;
    if (s.altScreen) return 0;
    return (history.length - scrollOffset).clamp(0, history.length);
  }

  ZiTermLine? lineAtGlobalRow(int globalRow) {
    final s = screen;
    if (s == null || globalRow < 0) return null;
    if (s.altScreen) {
      return globalRow < s.lines.length ? s.lines[globalRow] : null;
    }
    if (globalRow < history.length) return history[globalRow];
    final local = globalRow - history.length;
    return local < s.lines.length ? s.lines[local] : null;
  }

  void resetAll() {
    history.clear();
    screen = null;
    scrollOffset = 0;
    selection = null;
  }

  void clearHistoryKeepScreen() {
    history.clear();
    scrollOffset = 0;
    selection = null;
  }

  /// 隐藏标签降本：只保留最近 [keep] 行历史（当前屏幕与壳进程不受影响）。
  void trimHistoryTo(int keep) {
    if (history.length <= keep) return;
    final drop = history.length - keep;
    history.removeRange(0, drop);
    if (selection != null) {
      final shifted = selection!.shifted(-drop);
      final norm = shifted.normalized;
      selection = norm.end.row < 0
          ? null
          : ZiTermSelection(
              anchor: ZiTermPos(math.max(0, shifted.anchor.row), shifted.anchor.col),
              focus: ZiTermPos(math.max(0, shifted.focus.row), shifted.focus.col),
            );
    }
    scrollOffset = (scrollOffset - drop).clamp(0, history.length);
  }

  void applyScreen(ZiTermScreen next) {
    final wasAlt = screen?.altScreen ?? false;
    if (next.historyReset) {
      history.clear();
      scrollOffset = 0;
      selection = null;
    }
    if (next.appendedHistory.isNotEmpty) {
      lastActivityMs = DateTime.now().millisecondsSinceEpoch;
      history.addAll(next.appendedHistory);
      final overflow = history.length - maxHistoryLines;
      if (overflow > 0) {
        history.removeRange(0, overflow);
        if (selection != null) {
          final shifted = selection!.shifted(-overflow);
          final norm = shifted.normalized;
          selection = norm.end.row < 0
              ? null
              : ZiTermSelection(
                  anchor: ZiTermPos(math.max(0, shifted.anchor.row), shifted.anchor.col),
                  focus: ZiTermPos(math.max(0, shifted.focus.row), shifted.focus.col),
                );
        }
      }
      if (scrollOffset > 0 && !next.altScreen) {
        scrollOffset = (scrollOffset + next.appendedHistory.length).clamp(0, history.length);
      }
    }
    screen = next;
    if (next.altScreen || wasAlt != next.altScreen) {
      scrollOffset = 0;
      if (wasAlt != next.altScreen) selection = null;
    } else {
      scrollOffset = scrollOffset.clamp(0, history.length);
    }
  }

  void scrollByLines(int deltaLines) {
    if (altScreen || history.isEmpty) {
      scrollOffset = 0;
      return;
    }
    scrollOffset = (scrollOffset + deltaLines).clamp(0, history.length);
  }

  void scrollToBottom() {
    scrollOffset = 0;
  }

  /// 将屏幕行选区导出为原生终端文本（尊重 `wrapped` 自动折行拼接，不插入多余换行）。
  String extractSelectedText() {
    final sel = selection;
    if (sel == null || sel.isEmpty || totalRows == 0) return '';
    final norm = sel.normalized;
    final startRow = norm.start.row.clamp(0, totalRows - 1);
    final endRow = norm.end.row.clamp(0, totalRows - 1);
    final out = StringBuffer();
    for (var r = startRow; r <= endRow; r++) {
      final line = lineAtGlobalRow(r);
      if (line == null) continue;
      final rowStart = r == startRow ? norm.start.col : 0;
      final rowEnd = r == endRow ? norm.end.col : 0x7FFFFFFF;
      final cells = ziTermSplitLineCells(line);
      final lineBuf = StringBuffer();
      for (final c in cells) {
        if (c.col + c.width <= rowStart) continue;
        if (c.col >= rowEnd) break;
        lineBuf.write(c.text);
      }
      final trimmed = lineBuf.toString().replaceFirst(RegExp(r'\s+$'), '');
      out.write(trimmed);
      if (r < endRow && !line.wrapped) {
        out.write('\n');
      }
    }
    return out.toString();
  }

  static bool _isWordChar(String s) {
    if (s.isEmpty || s.trim().isEmpty) return false;
    final r = s.runes.first;
    if ((r >= 0x30 && r <= 0x39) ||
        (r >= 0x41 && r <= 0x5A) ||
        (r >= 0x61 && r <= 0x7A) ||
        r == 0x5F ||
        r == 0x2D ||
        r == 0x2E ||
        r == 0x2F ||
        r == 0x5C ||
        r == 0x3A) {
      return true;
    }
    return r >= 0x4E00 && r <= 0x9FFF;
  }

  ZiTermSelection? wordSelectionAt(int row, int col) {
    final line = lineAtGlobalRow(row);
    if (line == null) return null;
    final cells = ziTermSplitLineCells(line);
    if (cells.isEmpty) return null;
    var idx = cells.indexWhere((c) => col >= c.col && col < c.col + c.width);
    if (idx < 0) idx = cells.length - 1;
    final targetWord = _isWordChar(cells[idx].text);
    var left = idx;
    while (left > 0 && _isWordChar(cells[left - 1].text) == targetWord && (targetWord || cells[left - 1].text == cells[idx].text)) {
      left--;
    }
    var right = idx;
    while (right + 1 < cells.length && _isWordChar(cells[right + 1].text) == targetWord && (targetWord || cells[right + 1].text == cells[idx].text)) {
      right++;
    }
    return ZiTermSelection(
      anchor: ZiTermPos(row, cells[left].col),
      focus: ZiTermPos(row, cells[right].col + cells[right].width),
    );
  }

  ZiTermSelection? logicalLineSelectionAt(int row) {
    if (row < 0 || row >= totalRows) return null;
    var start = row;
    while (start > 0 && (lineAtGlobalRow(start - 1)?.wrapped ?? false)) {
      start--;
    }
    var end = row;
    while (end + 1 < totalRows && (lineAtGlobalRow(end)?.wrapped ?? false)) {
      end++;
    }
    final lastLine = lineAtGlobalRow(end);
    final lastCells = lastLine != null ? ziTermSplitLineCells(lastLine) : const <ZiTermCell>[];
    final endCol = lastCells.isEmpty ? 0 : lastCells.last.col + lastCells.last.width;
    return ZiTermSelection(
      anchor: ZiTermPos(start, 0),
      focus: ZiTermPos(end, math.max(endCol, cols)),
    );
  }

  List<ZiTermFindMatch> findMatches(String query, {bool caseSensitive = false}) {
    if (query.isEmpty || totalRows == 0) return const [];
    final needle = caseSensitive ? query : query.toLowerCase();
    final hits = <ZiTermFindMatch>[];
    for (var r = 0; r < totalRows; r++) {
      final line = lineAtGlobalRow(r);
      if (line == null || line.text.isEmpty) continue;
      final cells = ziTermSplitLineCells(line);
      if (cells.isEmpty) continue;
      final hayBuf = StringBuffer();
      final charToCellIdx = <int>[];
      for (var ci = 0; ci < cells.length; ci++) {
        final t = cells[ci].text;
        hayBuf.write(t);
        for (var k = 0; k < t.length; k++) {
          charToCellIdx.add(ci);
        }
      }
      final rawStr = hayBuf.toString();
      final hay = caseSensitive ? rawStr : rawStr.toLowerCase();
      var from = 0;
      while (from <= hay.length - needle.length) {
        final pos = hay.indexOf(needle, from);
        if (pos < 0) break;
        final endChar = pos + needle.length - 1;
        if (pos < charToCellIdx.length && endChar < charToCellIdx.length) {
          final startCell = cells[charToCellIdx[pos]];
          final endCell = cells[charToCellIdx[endChar]];
          hits.add(ZiTermFindMatch(
            row: r,
            startCol: startCell.col,
            endCol: endCell.col + endCell.width,
          ));
        }
        from = pos + math.max(1, needle.length);
      }
    }
    return hits;
  }
}

/// 输入法全文与「已转发给 PTY 的全文」对账：返回需要补发的退格数与新增后缀。
/// 平台把每个字母先放在预编辑（composing）区时，客户端必须立刻把预编辑文本当作
/// 已输入转发（后续替换时用退格对账），否则字符永远卡在预编辑里、终端无回显。
(int backspaces, String suffix) ziImeForwardDelta(String sent, String full) {
  var common = 0;
  final limit = sent.length < full.length ? sent.length : full.length;
  while (common < limit && sent.codeUnitAt(common) == full.codeUnitAt(common)) {
    common++;
  }
  return (sent.length - common, full.substring(common));
}

/// 将桌面键盘事件编码为 VT/xterm 字节序列（兼容应用光标模式、修饰键与功能键）。
String? ziEncodeTerminalKey(
  KeyEvent ev, {
  required bool ctrl,
  required bool alt,
  required bool shift,
  bool appCursor = false,
  bool appKeypad = false,
  bool allowPrintableFallback = false,
}) {
  if (ev is! KeyDownEvent && ev is! KeyRepeatEvent) return null;
  final key = ev.logicalKey;
  final mod = 1 + (shift ? 1 : 0) + (alt ? 2 : 0) + (ctrl ? 4 : 0);

  if (key == LogicalKeyboardKey.enter || key == LogicalKeyboardKey.numpadEnter) {
    if (appKeypad && key == LogicalKeyboardKey.numpadEnter && mod == 1) return '\x1bOM';
    return alt ? '\x1b\r' : '\r';
  }
  if (key == LogicalKeyboardKey.backspace) {
    if (ctrl) return alt ? '\x1b\x08' : '\x08';
    return alt ? '\x1b\x7f' : '\x7f';
  }
  if (key == LogicalKeyboardKey.tab) {
    if (shift) return '\x1b[Z';
    return alt ? '\x1b\t' : '\t';
  }
  if (key == LogicalKeyboardKey.escape) return '\x1b';

  String? csiLetter(String letter, {bool ss3WhenPlain = false}) {
    if (mod == 1) return (ss3WhenPlain && appCursor) ? '\x1bO$letter' : '\x1b[$letter';
    return '\x1b[1;$mod$letter';
  }

  String tilde(int code) => mod == 1 ? '\x1b[$code~' : '\x1b[$code;$mod~';

  if (key == LogicalKeyboardKey.arrowUp) return csiLetter('A', ss3WhenPlain: true);
  if (key == LogicalKeyboardKey.arrowDown) return csiLetter('B', ss3WhenPlain: true);
  if (key == LogicalKeyboardKey.arrowRight) return csiLetter('C', ss3WhenPlain: true);
  if (key == LogicalKeyboardKey.arrowLeft) return csiLetter('D', ss3WhenPlain: true);
  if (key == LogicalKeyboardKey.home) return csiLetter('H', ss3WhenPlain: true);
  if (key == LogicalKeyboardKey.end) return csiLetter('F', ss3WhenPlain: true);
  if (key == LogicalKeyboardKey.insert) return tilde(2);
  if (key == LogicalKeyboardKey.delete) return tilde(3);
  if (key == LogicalKeyboardKey.pageUp) return tilde(5);
  if (key == LogicalKeyboardKey.pageDown) return tilde(6);

  String fnSs3(String letter) => mod == 1 ? '\x1bO$letter' : '\x1b[1;$mod$letter';
  if (key == LogicalKeyboardKey.f1) return fnSs3('P');
  if (key == LogicalKeyboardKey.f2) return fnSs3('Q');
  if (key == LogicalKeyboardKey.f3) return fnSs3('R');
  if (key == LogicalKeyboardKey.f4) return fnSs3('S');
  if (key == LogicalKeyboardKey.f5) return tilde(15);
  if (key == LogicalKeyboardKey.f6) return tilde(17);
  if (key == LogicalKeyboardKey.f7) return tilde(18);
  if (key == LogicalKeyboardKey.f8) return tilde(19);
  if (key == LogicalKeyboardKey.f9) return tilde(20);
  if (key == LogicalKeyboardKey.f10) return tilde(21);
  if (key == LogicalKeyboardKey.f11) return tilde(23);
  if (key == LogicalKeyboardKey.f12) return tilde(24);

  if (ctrl && !alt) {
    final id = key.keyId;
    if (id >= LogicalKeyboardKey.keyA.keyId && id <= LogicalKeyboardKey.keyZ.keyId) {
      final code = id - LogicalKeyboardKey.keyA.keyId + 1;
      return String.fromCharCode(code);
    }
    if (key == LogicalKeyboardKey.space) return '\x00';
    if (key == LogicalKeyboardKey.bracketLeft) return '\x1b';
    if (key == LogicalKeyboardKey.backslash) return '\x1c';
    if (key == LogicalKeyboardKey.bracketRight) return '\x1d';
    if (key == LogicalKeyboardKey.digit6 && shift) return '\x1e';
    if (key == LogicalKeyboardKey.minus && shift) return '\x1f';
  }

  final ch = ev.character;
  if (ch != null && ch.isNotEmpty) {
    final first = ch.codeUnitAt(0);
    if (first >= 0x20 && first != 0x7F) {
      if (alt && !ctrl) return '\x1b$ch';
      if (allowPrintableFallback && !ctrl && !alt) return ch;
    }
  }
  return null;
}

String ziEncodeBracketedPaste(String raw, {required bool bracketedPaste}) {
  if (!bracketedPaste) {
    return raw.replaceAll('\r\n', '\r').replaceAll('\n', '\r');
  }
  final safe = raw.replaceAll('\x1b[201~', '').replaceAll('\x1b[200~', '');
  return '\x1b[200~$safe\x1b[201~';
}

String? ziEncodeMouseEvent({
  required int button,
  required int col,
  required int row,
  required bool press,
  required bool sgr,
  bool motion = false,
  bool shift = false,
  bool alt = false,
  bool ctrl = false,
}) {
  var cb = button + (motion ? 32 : 0) + (shift ? 4 : 0) + (alt ? 8 : 0) + (ctrl ? 16 : 0);
  if (sgr) {
    final suffix = press ? 'M' : 'm';
    return '\x1b[<$cb;${col + 1};${row + 1}$suffix';
  }
  final x = col + 1;
  final y = row + 1;
  if (x > 223 || y > 223) return null;
  if (!press && button < 64) cb = 3;
  return String.fromCharCodes([0x1B, 0x5B, 0x4D, 32 + cb, 32 + x, 32 + y]);
}
