part of 'rich_markdown.dart';

// ── 零依赖递归 LaTeX 数学渲染器（校准基线 + 紧凑上下标 + 矢量根号/括号） ─────────

class ZiLatexView extends StatelessWidget {
  const ZiLatexView({
    super.key,
    required this.tex,
    required this.palette,
    this.displayMode = false,
    this.fontSize = 15.0,
  });

  final String tex;
  final ZiUiPalette palette;
  final bool displayMode;
  final double fontSize;

  @override
  Widget build(BuildContext context) {
    try {
      final tokens = _tokenizeTex(tex);
      final (nodes, _) = _parseTexSeq(tokens, 0, null);
      return _renderSeq(nodes, displayMode, fontSize);
    } catch (_) {
      return Text(
        tex,
        style: TextStyle(
          fontFamily: 'monospace',
          fontSize: fontSize * 0.9,
          color: palette.fgMuted,
        ),
      );
    }
  }

  TextStyle _mathStyle(double size, {bool italic = false, bool bold = false, bool sans = false, Color? color}) =>
      TextStyle(
        fontFamily: sans ? null : 'Cambria Math',
        fontFamilyFallback: sans
            ? null
            : const ['STIX Two Math', 'Latin Modern Math', 'Georgia', 'Times New Roman', 'serif'],
        fontSize: size,
        fontStyle: italic ? FontStyle.italic : FontStyle.normal,
        fontWeight: bold ? FontWeight.w700 : FontWeight.w400,
        height: 1.08,
        color: color ?? palette.fg,
      );

  Widget _renderSeq(List<_TexNode> nodes, bool display, double size) {
    if (nodes.isEmpty) return const SizedBox.shrink();
    if (nodes.length == 1) return _renderNode(nodes.first, display, size);
    return Row(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.center,
      children: [for (final n in nodes) _renderNode(n, display, size)],
    );
  }

  Widget _renderNode(_TexNode node, bool display, double size) {
    Widget pad(String txt, double px, TextStyle st, {double py = 0}) =>
        Padding(padding: EdgeInsets.symmetric(horizontal: px, vertical: py), child: Text(txt, style: st));
    switch (node.kind) {
      case 'group':
        return _renderSeq(node.children, display, size);
      case 'num':
        return Text(node.text, style: _mathStyle(size));
      case 'ident':
        return Text(node.text, style: _mathStyle(size, italic: true));
      case 'roman':
        return pad(node.text, node.isText ? 2.0 : 0.5, _mathStyle(node.isText ? size * 0.86 : size, sans: node.isText));
      case 'cal':
        return Text(node.text, style: TextStyle(fontFamily: 'Georgia', fontStyle: FontStyle.italic, fontSize: size, height: 1.08, color: palette.fg));
      case 'symbol':
        return pad(node.text, '=+-<>≈≠≤≥∈∉→⇒⇔·×÷±∓'.contains(node.text) ? 3.5 : 0.5, _mathStyle(size));
      case 'punct':
        return pad(node.text == '-' ? '−' : node.text, '=+-<>'.contains(node.text) ? 3.5 : 0.5, _mathStyle(size));
      case 'bigop':
        return pad(node.text, 2, _mathStyle(display ? size * 1.38 : size * 1.15));
      case 'limitop':
        return pad(node.text, 2, _mathStyle(size));
      case 'bold':
        return DefaultTextStyle.merge(style: const TextStyle(fontWeight: FontWeight.w700), child: _renderSeq(node.children, display, size));
      case 'overline':
      case 'underline':
        final isTop = node.kind == 'overline';
        return Container(
          decoration: BoxDecoration(border: Border(top: isTop ? BorderSide(color: palette.fg) : BorderSide.none, bottom: isTop ? BorderSide.none : BorderSide(color: palette.fg))),
          padding: EdgeInsets.only(top: isTop ? 1.5 : 0, bottom: isTop ? 0 : 1.5),
          child: _renderSeq(node.children, display, size),
        );
      case 'accent':
        return Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Transform.translate(offset: Offset(0, size * 0.22), child: Text(node.text, style: _mathStyle(size * 0.68))),
            _renderSeq(node.children, display, size),
          ],
        );
      case 'frac':
      case 'binom':
        final subSize = size * (display ? 0.88 : 0.78);
        final core = Padding(
          padding: const EdgeInsets.symmetric(horizontal: 3),
          child: IntrinsicWidth(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [
                Padding(padding: const EdgeInsets.only(left: 2, right: 2, bottom: 2), child: Center(child: _renderNode(node.first!, false, subSize))),
                if (node.kind == 'frac') Container(height: 1.05, color: palette.fg.withValues(alpha: 0.90)),
                Padding(padding: const EdgeInsets.only(left: 2, right: 2, top: 2), child: Center(child: _renderNode(node.second!, false, subSize))),
              ],
            ),
          ),
        );
        return node.kind == 'binom' ? _ScalableBracketed(open: '(', close: ')', color: palette.fg, child: core) : core;
      case 'sqrt':
        return Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            if (node.second != null) Padding(padding: EdgeInsets.only(bottom: size * 0.42, right: 0.5), child: _renderNode(node.second!, false, size * 0.60)),
            CustomPaint(
              painter: _SqrtVinculumPainter(color: palette.fg),
              child: Padding(padding: EdgeInsets.only(left: size * 0.62, right: 3, top: 2.5, bottom: 1), child: _renderNode(node.first!, display, size)),
            ),
          ],
        );
      case 'delim':
        return _ScalableBracketed(
          open: node.open,
          close: node.close,
          color: palette.fg,
          child: Padding(padding: const EdgeInsets.symmetric(horizontal: 1.5), child: _renderSeq(node.children, display, size)),
        );
      case 'script':
        final base = node.first!, sub = node.sub, sup = node.sup;
        if (display && (base.kind == 'bigop' || base.kind == 'limitop')) {
          return Padding(
            padding: const EdgeInsets.symmetric(horizontal: 2.5),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: [if (sup != null) _renderNode(sup, false, size * 0.64), _renderNode(base, true, size), if (sub != null) _renderNode(sub, false, size * 0.64)],
            ),
          );
        }
        final scriptSize = size * 0.66;
        if (sub != null && sup != null) {
          return Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              _renderNode(base, display, size),
              const SizedBox(width: 1),
              Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [_renderNode(sup, false, scriptSize), SizedBox(height: size * 0.08), _renderNode(sub, false, scriptSize)],
              ),
            ],
          );
        }
        final single = sup ?? sub;
        return Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            _renderNode(base, display, size),
            if (single != null)
              Padding(
                padding: EdgeInsets.only(left: 0.8, bottom: sup != null ? size * 0.34 : 0, top: sup != null ? 0 : size * 0.34),
                child: _renderNode(single, false, scriptSize),
              ),
          ],
        );
      case 'env':
        final rows = _splitMatrixRows(node.children);
        final (leftB, rightB) = switch (node.text) {
          'pmatrix' => ('(', ')'),
          'bmatrix' => ('[', ']'),
          'Bmatrix' => ('{', '}'),
          'vmatrix' => ('|', '|'),
          'Vmatrix' => ('‖', '‖'),
          'cases' => ('{', ''),
          _ => ('', ''),
        };
        final grid = Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: node.text.startsWith('align') || node.text == 'cases' ? CrossAxisAlignment.start : CrossAxisAlignment.center,
          children: [
            for (final row in rows)
              Padding(
                padding: const EdgeInsets.symmetric(vertical: 2.5),
                child: Row(
                  mainAxisSize: MainAxisSize.min,
                  children: [for (var c = 0; c < row.length; c++) ...[if (c > 0) const SizedBox(width: 11), _renderSeq(row[c], false, size * 0.92)]],
                ),
              ),
          ],
        );
        return _ScalableBracketed(open: leftB, close: rightB, color: palette.fg, child: Padding(padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 2), child: grid));
      default:
        return const SizedBox.shrink();
    }
  }
}

/// 矢量绘制连续根号与横线（消除 Text('√') 与 Border 接缝错位）。
class _SqrtVinculumPainter extends CustomPainter {
  const _SqrtVinculumPainter({required this.color});
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final leftW = math.min(size.width * 0.4, 11.0);
    final paint = Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.15
      ..strokeCap = StrokeCap.round
      ..strokeJoin = StrokeJoin.round;

    final path = Path()
      ..moveTo(0.8, size.height * 0.56)
      ..lineTo(leftW * 0.28, size.height * 0.52)
      ..lineTo(leftW * 0.54, size.height - 2.0)
      ..lineTo(leftW * 0.88, 1.2)
      ..lineTo(size.width - 1.0, 1.2);
    canvas.drawPath(path, paint);
  }

  @override
  bool shouldRepaint(covariant _SqrtVinculumPainter old) => old.color != color;
}

/// 等线宽可伸缩数学括号/定界符（用于矩阵、\binom 与 \left...\right，避免大字体粗胖锯齿）。
class _ScalableBracketed extends StatelessWidget {
  const _ScalableBracketed({
    required this.open,
    required this.close,
    required this.color,
    required this.child,
  });

  final String open;
  final String close;
  final Color color;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    if (open.isEmpty && close.isEmpty) return child;
    return IntrinsicHeight(
      child: Row(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (open.isNotEmpty)
            SizedBox(
              width: open == '‖' ? 8.5 : 7.0,
              child: CustomPaint(painter: _MathBracketPainter(symbol: open, color: color)),
            ),
          Center(child: child),
          if (close.isNotEmpty)
            SizedBox(
              width: close == '‖' ? 8.5 : 7.0,
              child: CustomPaint(painter: _MathBracketPainter(symbol: close, color: color)),
            ),
        ],
      ),
    );
  }
}

class _MathBracketPainter extends CustomPainter {
  const _MathBracketPainter({required this.symbol, required this.color});
  final String symbol;
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final h = size.height;
    final w = size.width;
    if (h <= 2) return;
    final paint = Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.2
      ..strokeCap = StrokeCap.round
      ..strokeJoin = StrokeJoin.round;

    final left = symbol == '(' || symbol == '[' || symbol == '{';
    double mx(double x) => left ? x : w - x;
    final path = Path();
    switch (symbol) {
      case '(' || ')':
        path.moveTo(mx(w - 1.2), 1.5);
        path.cubicTo(mx(1.2), h * 0.25, mx(1.2), h * 0.75, mx(w - 1.2), h - 1.5);
      case '[' || ']':
        path.moveTo(mx(w - 1.2), 1.5);
        path.lineTo(mx(1.8), 1.5);
        path.lineTo(mx(1.8), h - 1.5);
        path.lineTo(mx(w - 1.2), h - 1.5);
      case '{' || '}':
        final mid = h * 0.5;
        path.moveTo(mx(w - 1.0), 1.5);
        path.quadraticBezierTo(mx(w * 0.48), 1.5, mx(w * 0.48), mid - 3);
        path.quadraticBezierTo(mx(w * 0.48), mid, mx(1.0), mid);
        path.quadraticBezierTo(mx(w * 0.48), mid, mx(w * 0.48), mid + 3);
        path.quadraticBezierTo(mx(w * 0.48), h - 1.5, mx(w - 1.0), h - 1.5);
      case '|':
        path.moveTo(w * 0.5, 1.5);
        path.lineTo(w * 0.5, h - 1.5);
      case '‖':
        path.moveTo(w * 0.34, 1.5);
        path.lineTo(w * 0.34, h - 1.5);
        path.moveTo(w * 0.66, 1.5);
        path.lineTo(w * 0.66, h - 1.5);
      default:
        return;
    }
    canvas.drawPath(path, paint);
  }

  @override
  bool shouldRepaint(covariant _MathBracketPainter old) =>
      old.symbol != symbol || old.color != color;
}

class _TexToken {
  const _TexToken(this.type, this.value);
  final String type;
  final String value;
}

class _TexNode {
  const _TexNode(
    this.kind, {
    this.text = '',
    this.isText = false,
    this.open = '',
    this.close = '',
    this.first,
    this.second,
    this.sub,
    this.sup,
    this.children = const [],
  });

  final String kind;
  final String text;
  final bool isText;
  final String open;
  final String close;
  final _TexNode? first;
  final _TexNode? second;
  final _TexNode? sub;
  final _TexNode? sup;
  final List<_TexNode> children;
}

const _mathSymbols = <String, String>{
  'alpha': 'α', 'beta': 'β', 'gamma': 'γ', 'delta': 'δ', 'epsilon': 'ϵ', 'varepsilon': 'ε',
  'zeta': 'ζ', 'eta': 'η', 'theta': 'θ', 'vartheta': 'ϑ', 'iota': 'ι', 'kappa': 'κ',
  'lambda': 'λ', 'mu': 'μ', 'nu': 'ν', 'xi': 'ξ', 'pi': 'π', 'varpi': 'ϖ', 'rho': 'ρ', 'varrho': 'ϱ',
  'sigma': 'σ', 'varsigma': 'ς', 'tau': 'τ', 'upsilon': 'υ', 'phi': 'ϕ', 'varphi': 'φ',
  'chi': 'χ', 'psi': 'ψ', 'omega': 'ω',
  'Gamma': 'Γ', 'Delta': 'Δ', 'Theta': 'Θ', 'Lambda': 'Λ', 'Xi': 'Ξ', 'Pi': 'Π',
  'Sigma': 'Σ', 'Upsilon': 'Υ', 'Phi': 'Φ', 'Psi': 'Ψ', 'Omega': 'Ω',
  'cdot': '·', 'cdotp': '·', 'times': '×', 'div': '÷', 'pm': '±', 'mp': '∓', 'ast': '∗', 'star': '⋆', 'circ': '∘', 'bullet': '•',
  'oplus': '⊕', 'otimes': '⊗', 'odot': '⊙', 'cap': '∩', 'cup': '∪', 'uplus': '⊎', 'sqcap': '⊓', 'sqcup': '⊔', 'vee': '∨', 'wedge': '∧', 'setminus': '∖',
  'leq': '≤', 'le': '≤', 'geq': '≥', 'ge': '≥', 'neq': '≠', 'ne': '≠', 'equiv': '≡',
  'approx': '≈', 'sim': '∼', 'simeq': '≃', 'cong': '≅', 'propto': '∝',
  'll': '≪', 'gg': '≫', 'prec': '≺', 'succ': '≻', 'preceq': '⪯', 'succeq': '⪰',
  'in': '∈', 'notin': '∉', 'ni': '∋', 'subset': '⊂', 'supset': '⊃', 'subseteq': '⊆', 'supseteq': '⊇', 'subsetneq': '⊊',
  'to': '→', 'rightarrow': '→', 'leftarrow': '←', 'leftrightarrow': '↔',
  'Rightarrow': '⇒', 'Leftarrow': '⇐', 'Leftrightarrow': '⇔', 'iff': '⟺', 'implies': '⟹', 'impliedby': '⟸',
  'mapsto': '↦', 'longmapsto': '⟼', 'uparrow': '↑', 'downarrow': '↓', 'nearrow': '↗', 'searrow': '↘',
  'infty': '∞', 'partial': '∂', 'nabla': '∇', 'forall': '∀', 'exists': '∃', 'nexists': '∄', 'neg': '¬', 'lnot': '¬', 'top': '⊤', 'bot': '⊥',
  'vdash': '⊢', 'models': '⊨', 'emptyset': '∅', 'varnothing': '∅', 'ell': 'ℓ', 'hbar': 'ℏ', 'aleph': 'ℵ', 'Re': 'ℜ', 'Im': 'ℑ', 'wp': '℘',
  'angle': '∠', 'triangle': '△', 'prime': '′', 'backprime': '‵', 'degree': '°',
  'dots': '…', 'ldots': '…', 'cdots': '⋯', 'vdots': '⋮', 'ddots': '⋱',
  'langle': '⟨', 'rangle': '⟩', 'lceil': '⌈', 'rceil': '⌉', 'lfloor': '⌊', 'rfloor': '⌋', 'Vert': '‖', '|': '‖',
  '{': '{', '}': '}', '%': '%', '&': '&', '#': '#', r'$': r'$', '_': '_', ',': ' ', ';': ' ', ':': ' ', '!': '',
  'quad': '\u2001', 'qquad': '\u2001\u2001', 'therefore': '∴', 'because': '∵', 'checkmark': '✓',
};

const _bigOps = <String, String>{
  'sum': '∑', 'prod': '∏', 'coprod': '∐', 'int': '∫', 'iint': '∬', 'iiint': '∭', 'oint': '∮',
  'bigcup': '⋃', 'bigcap': '⋂', 'bigoplus': '⨁', 'bigotimes': '⨂', 'bigvee': '⋁', 'bigwedge': '⋀',
};

const _limitOps = <String>{
  'lim', 'limsup', 'liminf', 'sup', 'inf', 'max', 'min', 'arg', 'argmax', 'argmin',
  'det', 'dim', 'ker', 'deg', 'gcd', 'Pr', 'sin', 'cos', 'tan', 'cot', 'sec', 'csc',
  'arcsin', 'arccos', 'arctan', 'sinh', 'cosh', 'tanh', 'log', 'ln', 'lg', 'exp', 'mod',
};

const _bbMap = <String, String>{
  'A': '𝔸', 'B': '𝔹', 'C': 'ℂ', 'D': '𝔻', 'E': '𝔼', 'F': '𝔽', 'G': '𝔾', 'H': 'ℍ',
  'I': '𝕀', 'J': '𝕁', 'K': '𝕂', 'L': '𝕃', 'M': '𝕄', 'N': 'ℕ', 'O': '𝕆', 'P': 'ℙ',
  'Q': 'ℚ', 'R': 'ℝ', 'S': '𝕊', 'T': '𝕋', 'U': '𝕌', 'V': '𝕍', 'W': '𝕎', 'X': '𝕏',
  'Y': '𝕐', 'Z': 'ℤ',
};

const _accents = <String, String>{
  'hat': '^', 'widehat': '^', 'bar': '¯', 'tilde': '~', 'widetilde': '~', 'vec': '→', 'dot': '˙', 'ddot': '¨',
};

List<_TexToken> _tokenizeTex(String src) {
  final tokens = <_TexToken>[];
  var i = 0;
  final n = src.length;
  while (i < n) {
    final ch = src[i];
    if (ch.trim().isEmpty) {
      while (i < n && src[i].trim().isEmpty) {
        i++;
      }
      tokens.add(const _TexToken('space', ' '));
      continue;
    }
    if (ch == r'\') {
      if (i + 1 < n) {
        final next = src[i + 1];
        if (next == r'\') {
          tokens.add(const _TexToken('newline', r'\\'));
          i += 2;
          continue;
        }
        if (_texAlphaRe.hasMatch(next)) {
          var j = i + 1;
          while (j < n && _texAlphaRe.hasMatch(src[j])) {
            j++;
          }
          tokens.add(_TexToken('cmd', src.substring(i + 1, j)));
          i = j;
          continue;
        }
        tokens.add(_TexToken('cmd', next));
        i += 2;
        continue;
      }
      i++;
      continue;
    }
    if ('{}^_&'.contains(ch)) {
      tokens.add(_TexToken(ch, ch));
      i++;
      continue;
    }
    if (_texDigitRe.hasMatch(ch)) {
      var j = i;
      while (j < n && _texNumCharRe.hasMatch(src[j])) {
        j++;
      }
      tokens.add(_TexToken('num', src.substring(i, j)));
      i = j;
      continue;
    }
    if (_texAlphaRe.hasMatch(ch)) {
      tokens.add(_TexToken('ident', ch));
      i++;
      continue;
    }
    tokens.add(_TexToken('punct', ch));
    i++;
  }
  return tokens;
}

(String, int) _readRawGroup(List<_TexToken> tokens, int pos) {
  while (pos < tokens.length && tokens[pos].type == 'space') {
    pos++;
  }
  if (pos >= tokens.length) return ('', pos);
  if (tokens[pos].type == '{') {
    var depth = 1;
    var p = pos + 1;
    final buf = StringBuffer();
    while (p < tokens.length && depth > 0) {
      if (tokens[p].type == '{') {
        depth++;
      } else if (tokens[p].type == '}') {
        depth--;
        if (depth == 0) {
          p++;
          break;
        }
      }
      buf.write(tokens[p].type == 'cmd'
          ? (_mathSymbols[tokens[p].value] ?? tokens[p].value)
          : tokens[p].value);
      p++;
    }
    return (buf.toString().trim(), p);
  }
  return (tokens[pos].value, pos + 1);
}

(List<_TexNode>, int) _parseTexSeq(
  List<_TexToken> tokens,
  int pos,
  bool Function(_TexToken)? stopOn,
) {
  final items = <_TexNode>[];
  while (pos < tokens.length) {
    final tk = tokens[pos];
    if (tk.type == 'space') {
      pos++;
      continue;
    }
    if (stopOn != null && stopOn(tk)) break;
    if (tk.type == '}') {
      if (stopOn != null) break;
      pos++;
      continue;
    }
    if (tk.type == 'newline' || tk.type == '&') {
      items.add(_TexNode(tk.type));
      pos++;
      continue;
    }
    final (atom, nextPos) = _parseTexAtom(tokens, pos);
    pos = nextPos;
    if (atom == null) continue;
    _TexNode? sub;
    _TexNode? sup;
    while (pos < tokens.length &&
        (tokens[pos].type == 'space' || tokens[pos].type == '_' || tokens[pos].type == '^')) {
      if (tokens[pos].type == 'space') {
        if (pos + 1 < tokens.length &&
            (tokens[pos + 1].type == '_' || tokens[pos + 1].type == '^')) {
          pos++;
          continue;
        }
        break;
      }
      final kind = tokens[pos].type;
      pos++;
      final (arg, p2) = _parseTexAtom(tokens, pos);
      pos = p2;
      if (kind == '_') {
        sub = arg;
      } else {
        sup = arg;
      }
    }
    if (sub != null || sup != null) {
      items.add(_TexNode('script', first: atom, sub: sub, sup: sup));
    } else {
      items.add(atom);
    }
  }
  return (items, pos);
}

(_TexNode?, int) _parseTexAtom(List<_TexToken> tokens, int pos) {
  while (pos < tokens.length && tokens[pos].type == 'space') {
    pos++;
  }
  if (pos >= tokens.length) return (null, pos);
  final tk = tokens[pos];
  if (tk.type == '{') {
    final (body, nextPos) = _parseTexSeq(tokens, pos + 1, (t) => t.type == '}');
    final end = nextPos < tokens.length && tokens[nextPos].type == '}' ? nextPos + 1 : nextPos;
    return (_TexNode('group', children: body), end);
  }
  if (tk.type == 'cmd') {
    final cmd = tk.value;
    pos++;
    if (cmd == 'frac' || cmd == 'dfrac' || cmd == 'tfrac' || cmd == 'cfrac' ||
        cmd == 'binom' || cmd == 'tbinom' || cmd == 'dbinom') {
      final (num, p1) = _parseTexAtom(tokens, pos);
      final (den, p2) = _parseTexAtom(tokens, p1);
      return (
        _TexNode(
          cmd.contains('binom') ? 'binom' : 'frac',
          first: num ?? const _TexNode('roman', text: ''),
          second: den ?? const _TexNode('roman', text: ''),
        ),
        p2,
      );
    }
    if (cmd == 'sqrt') {
      _TexNode? idx;
      if (pos < tokens.length && tokens[pos].type == 'punct' && tokens[pos].value == '[') {
        final (idxBody, pIdx) =
            _parseTexSeq(tokens, pos + 1, (t) => t.type == 'punct' && t.value == ']');
        idx = _TexNode('group', children: idxBody);
        pos = pIdx < tokens.length ? pIdx + 1 : pIdx;
      }
      final (body, p2) = _parseTexAtom(tokens, pos);
      return (_TexNode('sqrt', first: body ?? const _TexNode('roman', text: ''), second: idx), p2);
    }
    if (cmd == 'mathbb') {
      final (raw, p1) = _readRawGroup(tokens, pos);
      final mapped = raw.split('').map((c) => _bbMap[c] ?? c).join();
      return (_TexNode('symbol', text: mapped), p1);
    }
    if (cmd == 'mathcal' || cmd == 'mathscr') {
      final (raw, p1) = _readRawGroup(tokens, pos);
      return (_TexNode('cal', text: raw), p1);
    }
    if (cmd == 'text' || cmd == 'textrm' || cmd == 'mbox' || cmd == 'mathrm' || cmd == 'operatorname') {
      final (raw, p1) = _readRawGroup(tokens, pos);
      return (_TexNode('roman', text: raw, isText: cmd == 'text' || cmd == 'textrm' || cmd == 'mbox'), p1);
    }
    if (cmd == 'mathbf' || cmd == 'boldsymbol' || cmd == 'bm') {
      final (arg, p1) = _parseTexAtom(tokens, pos);
      return (_TexNode('bold', children: [?arg]), p1);
    }
    if (cmd == 'overline' || cmd == 'underline') {
      final (arg, p1) = _parseTexAtom(tokens, pos);
      return (_TexNode(cmd, children: [?arg]), p1);
    }
    if (_accents.containsKey(cmd)) {
      final (arg, p1) = _parseTexAtom(tokens, pos);
      return (_TexNode('accent', text: _accents[cmd]!, children: [?arg]), p1);
    }
    if (cmd == 'not' && pos < tokens.length) {
      if (tokens[pos].type == 'cmd' && tokens[pos].value == 'in') {
        return (const _TexNode('symbol', text: '∉'), pos + 1);
      }
      if (tokens[pos].type == 'punct' && tokens[pos].value == '=') {
        return (const _TexNode('symbol', text: '≠'), pos + 1);
      }
    }
    if (cmd == 'left') {
      while (pos < tokens.length && tokens[pos].type == 'space') {
        pos++;
      }
      var open = '(';
      if (pos < tokens.length) {
        final ot = tokens[pos++];
        open = ot.type == 'cmd' ? (_mathSymbols[ot.value] ?? ot.value) : ot.value;
      }
      if (open == '.') open = '';
      final (body, p1) = _parseTexSeq(tokens, pos, (t) => t.type == 'cmd' && t.value == 'right');
      var close = '';
      if (p1 < tokens.length && tokens[p1].type == 'cmd' && tokens[p1].value == 'right') {
        pos = p1 + 1;
        while (pos < tokens.length && tokens[pos].type == 'space') {
          pos++;
        }
        if (pos < tokens.length) {
          final ct = tokens[pos++];
          close = ct.type == 'cmd' ? (_mathSymbols[ct.value] ?? ct.value) : ct.value;
        }
        if (close == '.') close = '';
      } else {
        pos = p1;
      }
      return (_TexNode('delim', open: open, close: close, children: body), pos);
    }
    if (cmd == 'begin') {
      final (env, p1) = _readRawGroup(tokens, pos);
      final (body, p2) = _parseTexSeq(tokens, p1, (t) => t.type == 'cmd' && t.value == 'end');
      var end = p2;
      if (p2 < tokens.length && tokens[p2].type == 'cmd' && tokens[p2].value == 'end') {
        final (_, p3) = _readRawGroup(tokens, p2 + 1);
        end = p3;
      }
      return (_TexNode('env', text: env.trim(), children: body), end);
    }
    if (_bigOps.containsKey(cmd)) return (_TexNode('bigop', text: _bigOps[cmd]!), pos);
    if (_limitOps.contains(cmd)) return (_TexNode('limitop', text: cmd), pos);
    if (_mathSymbols.containsKey(cmd)) return (_TexNode('symbol', text: _mathSymbols[cmd]!), pos);
    return (_TexNode('roman', text: cmd), pos);
  }
  pos++;
  return (_TexNode(tk.type, text: tk.value), pos);
}

List<List<List<_TexNode>>> _splitMatrixRows(List<_TexNode> nodes) {
  final rows = <List<List<_TexNode>>>[[<_TexNode>[]]];
  for (final n in nodes) {
    if (n.kind == 'newline') {
      rows.add([<_TexNode>[]]);
    } else if (n.kind == '&') {
      rows.last.add(<_TexNode>[]);
    } else {
      rows.last.last.add(n);
    }
  }
  return rows.where((r) => r.any((c) => c.isNotEmpty)).toList();
}
