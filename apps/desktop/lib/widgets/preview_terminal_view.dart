import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math' as math;

import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../platform/window_bridge.dart';
import '../protocol/ipc_client.dart';
import '../protocol/models.dart';
import '../services/desktop_logger.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'preview_find_bar.dart';
import '../state/preview_terminal_model.dart';
import 'selectable_area.dart';
import 'zi_controls.dart';

/// 原生桌面级 ConPTY 终端（纯 Skia 网格画布、OS IME 原位组字、零底部假输入框）。
class ZiInteractiveTerminalView extends ConsumerStatefulWidget {
  const ZiInteractiveTerminalView({
    super.key,
    required this.session,
    required this.preview,
    required this.palette,
    this.sessionId,
  });

  final SessionStateView? session;
  final PreviewState preview;
  final ZiDesignPalette palette;
  final String? sessionId;

  @override
  ConsumerState<ZiInteractiveTerminalView> createState() => _ZiInteractiveTerminalViewState();
}

class _ZiInteractiveTerminalViewState extends ConsumerState<ZiInteractiveTerminalView>
    with TextInputClient {
  static const double _padH = 12.0;
  static const double _padV = 10.0;

  late final WorkbenchNotifier _wb;
  late final AppLifecycleListener _lifecycle;
  final FocusNode _termFocus = FocusNode();
  final GlobalKey _canvasKey = GlobalKey();
  final TextEditingController _findCtrl = TextEditingController();
  final FocusNode _findFocus = FocusNode();
  final TextEditingController _jobStdinCtrl = TextEditingController();
  final FocusNode _jobStdinFocus = FocusNode();
  final ZiTermBuffer _buffer = ZiTermBuffer();
  final Map<String, List<ZiIpcPtyEvent>> _earlyEvents = {};

  StreamSubscription<ZiIpcPtyEvent>? _sub;
  StreamSubscription<String>? _remoteCharSub;
  TextInputConnection? _inputConn;
  OverlayEntry? _ctxEntry;
  Timer? _resizeTimer;
  Timer? _blinkTimer;
  Timer? _autoScrollTimer;
  Timer? _imeFallbackTimer;
  String _pendingFallbackText = '';
  int _lastImeUpdateMs = 0;

  String? _ptyId, _error, _selectedShellOverride;
  String _shellLabel = 'Shell';
  String _imeComposing = '';
  String _imeCommittedPrefix = '';
  String _imeSentText = '';
  TextEditingValue? _lastEchoedValue;
  bool _starting = false, _exited = false, _showAgentJobs = false;
  bool _cursorBlinkOn = true, _windowFocused = true, _shellMenuOpen = false;
  bool _findOpen = false, _findCase = false, _draggingSel = false, _draggingScroll = false;
  double _fontSize = 12.5, _cellW = 7.4, _lineH = 17.5;
  int _termCols = 96, _termRows = 28;
  int? _exitCode;
  int _clickStreak = 0, _lastClickMs = 0, _lastWheelTickMs = 0, _paintVersion = 0;
  double _wheelAccum = 0.0;
  Offset? _lastClickPos, _lastDragGlobalPos;
  List<ZiTermFindMatch> _findMatches = const [];
  int _findMatchIdx = 0;

  void _markRepaint() => _paintVersion++;

  @override
  void initState() {
    super.initState();
    _wb = ref.read(workbenchProvider.notifier);
    _showAgentJobs = widget.preview.focusedJobId != null;
    _recomputeMetrics();
    _termFocus.addListener(_onFocusChanged);
    _remoteCharSub = ZiWindowBridge.onRemoteKeyboardChar.listen(_insertRemoteChar);
    _lifecycle = AppLifecycleListener(
      onShow: () => _setWindowFocused(true),
      onResume: () => _setWindowFocused(true),
      onHide: () => _setWindowFocused(false),
      onPause: () => _setWindowFocused(false),
    );
    if (!_showAgentJobs) {
      unawaited(_openPty(fromInit: true));
    }
  }

  @override
  void didUpdateWidget(covariant ZiInteractiveTerminalView oldWidget) {
    super.didUpdateWidget(oldWidget);
    final nextJobId = widget.preview.focusedJobId;
    if (nextJobId != null && nextJobId != oldWidget.preview.focusedJobId && !_showAgentJobs) {
      setState(() => _showAgentJobs = true);
      _detachInput();
      _stopBlink();
      if (_ptyId != null && _buffer.history.isEmpty && (_buffer.screen?.lines.isEmpty ?? true)) {
        final old = _ptyId!;
        _ptyId = null;
        unawaited(_wb.ptyClose(old));
      }
    }
  }

  @override
  void dispose() {
    _buffer.detach();
    _dismissContextMenu();
    _resizeTimer?.cancel();
    _imeFallbackTimer?.cancel();
    _blinkTimer?.cancel();
    _autoScrollTimer?.cancel();
    _detachInput();
    _lifecycle.dispose();
    _termFocus.removeListener(_onFocusChanged);
    _remoteCharSub?.cancel();
    unawaited(_sub?.cancel());
    // 不在此关闭 PTY：服务端按（会话,Shell）键复用同一 Shell，关掉预览再回来历史与进程都在；
    // 长时间不用由服务端空闲回收，显式重启按钮才强制新开。
    _termFocus.dispose();
    _findCtrl.dispose();
    _findFocus.dispose();
    _jobStdinCtrl.dispose();
    _jobStdinFocus.dispose();
    super.dispose();
  }

  void _recomputeMetrics() {
    final tp = TextPainter(
      text: TextSpan(text: 'MMMMMMMMMM', style: ZiTypography.mono(fontSize: _fontSize, height: 1.0)),
      textDirection: TextDirection.ltr,
    )..layout();
    _cellW = math.max(5.0, tp.width / 10.0);
    _lineH = math.max((_fontSize * 1.38).ceilToDouble(), tp.height.ceilToDouble() + 2.0);
    tp.dispose();
  }

  void _setWindowFocused(bool focused) {
    if (_windowFocused == focused) return;
    _windowFocused = focused;
    _syncBlinkTimer();
    if (focused && mounted && !_showAgentJobs && _ptyId != null) _termFocus.requestFocus();
    if (mounted) setState(() {});
  }

  void _insertRemoteChar(String ch) {
    // 键盘布局漂移接管：runner 已吞掉引擎错位翻译，终端聚焦时直接把正确字符写入 PTY。
    if (!mounted || !_termFocus.hasFocus || _ptyId == null || _exited || _showAgentJobs || ch.isEmpty) return;
    _buffer.scrollToBottom();
    if (_buffer.selection != null) setState(() => _buffer.selection = null);
    unawaited(_sendRaw(ch));
  }

  void _onFocusChanged() {
    if (_termFocus.hasFocus && !_showAgentJobs) {
      _attachInput();
      _syncBlinkTimer();
      if (_buffer.screen?.focusEvents == true) unawaited(_sendRaw('\x1b[I'));
    } else {
      _detachInput();
      _stopBlink();
      if (_buffer.screen?.focusEvents == true) unawaited(_sendRaw('\x1b[O'));
    }
    if (mounted) setState(() {});
  }

  void _syncBlinkTimer() {
    final screen = _buffer.screen;
    final wantBlink = _termFocus.hasFocus &&
        _windowFocused &&
        !_showAgentJobs &&
        !_exited &&
        (screen?.cursorVisible ?? true) &&
        (screen?.cursorBlink ?? true);
    if (!wantBlink) {
      _stopBlink();
      return;
    }
    _blinkTimer ??= Timer.periodic(const Duration(milliseconds: 530), (_) {
      if (!mounted) return;
      _markRepaint();
      setState(() => _cursorBlinkOn = !_cursorBlinkOn);
    });
  }

  void _stopBlink() {
    _blinkTimer?.cancel();
    _blinkTimer = null;
    _cursorBlinkOn = true;
  }

  void _resetBlinkPhase() {
    _cursorBlinkOn = true;
    if (_blinkTimer != null) {
      _blinkTimer!.cancel();
      _blinkTimer = null;
      _syncBlinkTimer();
    }
  }

  // ── OS 输入法与直接键入通道 (`TextInputClient`) ───────────────────────────────

  void _attachInput() {
    _lastImeUpdateMs = DateTime.now().millisecondsSinceEpoch;
    if (_inputConn != null && _inputConn!.attached) {
      _inputConn!.show();
      _syncImeMetrics();
      return;
    }
    _imeCommittedPrefix = '';
    _imeComposing = '';
    _imeSentText = '';
    _lastEchoedValue = null;
    _inputConn = TextInput.attach(
      this,
      TextInputConfiguration(
        inputType: TextInputType.multiline,
        inputAction: TextInputAction.newline,
        enableSuggestions: false,
        autocorrect: false,
        keyboardAppearance: widget.palette.isDark ? Brightness.dark : Brightness.light,
      ),
    );
    _inputConn!.setEditingState(TextEditingValue.empty);
    _inputConn!.show();
    _syncImeMetrics();
  }

  void _detachInput() {
    _imeFallbackTimer?.cancel();
    _imeFallbackTimer = null;
    _pendingFallbackText = '';
    _imeComposing = '';
    _imeCommittedPrefix = '';
    _imeSentText = '';
    _lastEchoedValue = null;
    if (_inputConn != null && _inputConn!.attached) {
      _inputConn!.close();
    }
    _inputConn = null;
  }

  void _syncImeMetrics() {
    final conn = _inputConn;
    final ro = _canvasKey.currentContext?.findRenderObject();
    if (conn == null || !conn.attached || ro is! RenderBox || !ro.hasSize) return;
    conn.setEditableSizeAndTransform(ro.size, ro.getTransformTo(null));
    final s = _buffer.screen;
    final row = s != null ? (s.cursorRow + _buffer.scrollOffset).clamp(0, math.max(0, _termRows - 1)) : 0;
    final col = s?.cursorCol.clamp(0, math.max(0, _termCols - 1)) ?? 0;
    final caretRect = Rect.fromLTWH(_padH + col * _cellW, _padV + row * _lineH, _cellW, _lineH);
    conn.setCaretRect(caretRect);
    conn.setComposingRect(caretRect);
  }

  @override
  TextEditingValue? get currentTextEditingValue => TextEditingValue(
        text: '$_imeCommittedPrefix$_imeComposing',
        selection: TextSelection.collapsed(offset: _imeCommittedPrefix.length + _imeComposing.length),
        composing: _imeComposing.isEmpty
            ? TextRange.empty
            : TextRange(start: _imeCommittedPrefix.length, end: _imeCommittedPrefix.length + _imeComposing.length),
      );

  @override
  AutofillScope? get currentAutofillScope => null;

  void _cancelImeFallback() {
    _imeFallbackTimer?.cancel();
    _imeFallbackTimer = null;
    _pendingFallbackText = '';
  }

  /// 输入法沉默兜底：字符键已按下但 70ms 内平台未投递 updateEditingValue 时直传补发，
  /// 并记入已发送全文对账，避免输入法恢复投递后重复发送（防双发）。
  void _scheduleImeFallback(String ch) {
    _pendingFallbackText += ch;
    _imeFallbackTimer?.cancel();
    _imeFallbackTimer = Timer(const Duration(milliseconds: 70), () {
      final pending = _pendingFallbackText;
      _pendingFallbackText = '';
      _imeFallbackTimer = null;
      if (!mounted || pending.isEmpty || _ptyId == null || _exited || _showAgentJobs) return;
      _imeSentText += pending;
      DesktopLogger.warn('terminal', 'IME silent >70ms, direct fallback flushed ${pending.length} char(s)');
      _buffer.scrollToBottom();
      unawaited(_sendRaw(pending));
    });
  }

  @override
  void updateEditingValue(TextEditingValue value) {
    _lastImeUpdateMs = DateTime.now().millisecondsSinceEpoch;
    _cancelImeFallback();
    if (_showAgentJobs || _ptyId == null) return;
    final hasComp = value.composing.isValid && !value.composing.isCollapsed;
    final commitEnd = hasComp ? value.composing.start.clamp(0, value.text.length) : value.text.length;
    final rawCommitted = value.text.substring(0, commitEnd);
    final nextComposing = hasComp ? value.composing.textInside(value.text) : '';

    // 关键修复：把预编辑（composing）文本也当作已输入立即转发，并用已转发全文对账
    //（替换预编辑时先退格再补新字）；随后必须回写 setEditingState 向平台确认新状态，
    // 否则 Windows TSF 会停留在预编辑态、后续按键永远不提交——表现为字母完全无回显、
    // 只有回车/方向键（走 onKeyEvent 直达通道）有反应。
    final (backspaces, suffix) = ziImeForwardDelta(_imeSentText, value.text);
    if (backspaces > 0 || suffix.isNotEmpty) {
      final clean = suffix.replaceAll('\r\n', '\r').replaceAll('\n', '\r');
      final payload = '${'\x7f' * backspaces}$clean';
      if (payload.isNotEmpty) {
        _buffer.scrollToBottom();
        unawaited(_sendRaw(payload));
      }
    }
    _imeSentText = value.text;
    _imeCommittedPrefix = rawCommitted;
    _imeComposing = nextComposing;

    if (!hasComp && _imeCommittedPrefix.length >= 64) {
      _imeCommittedPrefix = '';
      _imeSentText = '';
      _lastEchoedValue = TextEditingValue.empty;
      _inputConn?.setEditingState(TextEditingValue.empty);
    } else {
      final current = currentTextEditingValue;
      if (current != null && current != _lastEchoedValue) {
        _lastEchoedValue = current;
        _inputConn?.setEditingState(current);
      }
    }
    if (mounted) setState(() {});
    _syncImeMetrics();
  }

  @override
  void performAction(TextInputAction action) {
    if (_showAgentJobs || _ptyId == null || _imeComposing.isNotEmpty) return;
    if (action == TextInputAction.done || action == TextInputAction.send || action == TextInputAction.go) {
      _buffer.scrollToBottom();
      unawaited(_sendRaw('\r'));
    }
  }

  @override
  void performPrivateCommand(String action, Map<String, dynamic> data) {}

  @override
  void updateFloatingCursor(RawFloatingCursorPoint point) {}

  @override
  void showAutocorrectionPromptRect(int start, int end) {}

  @override
  void connectionClosed() {
    _inputConn = null;
    _imeComposing = '';
    _imeCommittedPrefix = '';
    _imeSentText = '';
    _lastEchoedValue = null;
    if (mounted) setState(() {});
  }

  // ── PTY 会话生命周期与事件接收（含首帧竞态缓冲） ───────────────────────────

  /// 预览终端暂不呈现 PowerShell 7：其输入通道在自绘终端下不稳定。
  /// 保留其他 shell 的原选择；未选择或指向 pwsh 时退到第一个非 pwsh，Windows 再兜底 PS 5.1。
  String? _previewShellWithoutPwsh(String? requested) {
    if (requested != null && requested.isNotEmpty && requested != 'pwsh') return requested;
    for (final sh in widget.session?.shellEnv?.available ?? const <ShellSpecView>[]) {
      if (sh.kind != 'pwsh') return sh.kind;
    }
    return Platform.isWindows ? 'powershell' : null;
  }

  Future<void> _openPty({String? shellOverride, bool fromInit = false, bool forceNew = false}) async {
    if (_starting || !mounted) return;
    _sub ??= _wb.ptyEvents.listen(_onPtyEvent);
    final targetShell = _previewShellWithoutPwsh(shellOverride ?? _selectedShellOverride);
    if (fromInit) {
      _starting = true;
      _error = null;
      _exited = false;
      _exitCode = null;
      _selectedShellOverride = targetShell;
      _buffer.resetAll();
      _findMatches = const [];
    } else {
      setState(() {
        _starting = true;
        _error = null;
        _exited = false;
        _exitCode = null;
        _selectedShellOverride = targetShell;
        _buffer.resetAll();
        _findMatches = const [];
      });
    }
    if (_ptyId != null) {
      final old = _ptyId!;
      _ptyId = null;
      await _wb.ptyClose(old);
    }
    try {
      ({String ptyId, String shell}) res;
      var attempt = 0;
      while (true) {
        try {
          res = await _wb.ptyOpen(
            cols: _termCols,
            rows: _termRows,
            shell: targetShell,
            sessionId: widget.sessionId,
            forceNew: forceNew,
          );
          break;
        } catch (e) {
          attempt++;
          if (attempt >= 3 || !mounted) rethrow;
          DesktopLogger.error('terminal', 'pty open attempt $attempt failed, retrying', e);
          await Future<void>.delayed(Duration(milliseconds: attempt == 1 ? 700 : 1800));
        }
      }
      if (!mounted) {
        await _wb.ptyClose(res.ptyId);
        return;
      }
      _ptyId = res.ptyId;
      _shellLabel = res.shell;
      _starting = false;
      final buffered = _earlyEvents.remove(res.ptyId);
      _earlyEvents.clear();
      if (buffered != null) {
        for (final ev in buffered) {
          _applyPtyEvent(ev);
        }
      }
      _syncBlinkTimer();
      setState(() {});
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && !_showAgentJobs) {
          _termFocus.requestFocus();
          _syncImeMetrics();
        }
      });
    } catch (e) {
      _earlyEvents.clear();
      DesktopLogger.error('terminal', 'pty open failed', e);
      if (mounted) {
        setState(() {
          _error = '$e';
          _starting = false;
        });
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (mounted) _termFocus.requestFocus();
        });
      }
    }
  }

  void _onPtyEvent(ZiIpcPtyEvent ev) {
    if (!mounted) return;
    if (_ptyId == null && _starting) {
      _earlyEvents.putIfAbsent(ev.ptyId, () => []).add(ev);
      return;
    }
    if (ev.ptyId != _ptyId) return;
    _applyPtyEvent(ev);
  }

  void _applyPtyEvent(ZiIpcPtyEvent ev) {
    if (ev.exited) {
      setState(() {
        _exited = true;
        _exitCode = ev.exitCode;
      });
      _stopBlink();
      return;
    }
    final screen = ev.screen;
    if (screen != null) {
      final clip = screen.clipboard;
      if (clip != null && clip.isNotEmpty) {
        unawaited(Clipboard.setData(ClipboardData(text: clip)));
      }
      _buffer.applyScreen(screen);
      if (_findOpen && _findCtrl.text.isNotEmpty) {
        _recomputeFindMatches(jumpToFirst: false);
      }
      _markRepaint();
      setState(() {});
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) _syncImeMetrics();
      });
    }
  }

  void _schedulePtyResize(double maxW, double maxH) {
    final nextCols = ((maxW - _padH * 2) / _cellW).floor().clamp(20, 400);
    final nextRows = ((maxH - _padV * 2) / _lineH).floor().clamp(6, 160);
    if (nextCols == _termCols && nextRows == _termRows) return;
    _termCols = nextCols;
    _termRows = nextRows;
    final pid = _ptyId;
    if (pid == null) return;
    _resizeTimer?.cancel();
    _resizeTimer = Timer(const Duration(milliseconds: 70), () {
      if (mounted && _ptyId == pid) {
        unawaited(_wb.ptyResize(pid, _termCols, _termRows));
      }
    });
  }

  Future<void> _sendRaw(String text) async {
    final pid = _ptyId;
    if (pid == null || _exited || text.isEmpty) return;
    _resetBlinkPhase();
    try {
      await _wb.ptyWrite(pid, Uint8List.fromList(utf8.encode(text)));
    } catch (e) {
      // 守护重启/连接切换后旧 pty_id 在新守护上不存在，写入必失败：标记断开并切到可重启的错误态，
      // 避免画面冻在最后一帧、按键被静默吞掉（表现为黑屏且无法输入）。
      DesktopLogger.error('terminal', 'pty write failed, marking disconnected', e);
      if (mounted && _ptyId == pid) {
        _detachInput();
        setState(() {
          _ptyId = null;
          _error = '终端连接已断开（守护可能已重启），请重新启动终端。';
        });
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (mounted) _termFocus.requestFocus();
        });
      }
    }
  }

  // ── 剪贴板复制 / 括号粘贴 / 缩放 / 终端查找 ────────────────────────────────

  Future<void> _copySelection({bool clear = true}) async {
    final txt = _buffer.extractSelectedText();
    if (txt.isEmpty) return;
    await Clipboard.setData(ClipboardData(text: txt));
    if (!mounted) return;
    if (clear) setState(() => _buffer.selection = null);
    final en = ref.read(themePrefsProvider).language == 'en';
    _wb.showToast(en ? 'Copied selection' : '已复制终端选区');
  }

  Future<void> _pasteClipboard() async {
    if (_ptyId == null || _exited) return;
    final clip = await Clipboard.getData(Clipboard.kTextPlain);
    var text = clip?.text ?? '';
    if (text.isEmpty && Platform.isWindows) {
      final media = await ZiWindowBridge.readClipboardMedia();
      if (media.filePaths.isNotEmpty) {
        text = media.filePaths.map((p) => p.contains(' ') ? '"$p"' : p).join(' ');
      }
    }
    if (text.isEmpty) return;
    _buffer.scrollToBottom();
    final encoded = ziEncodeBracketedPaste(text, bracketedPaste: _buffer.screen?.bracketedPaste ?? false);
    await _sendRaw(encoded);
  }

  void _adjustZoom(double delta) {
    final next = delta == 0 ? 12.5 : (_fontSize + delta).clamp(9.0, 24.0);
    if ((next - _fontSize).abs() < 0.05) return;
    setState(() {
      _fontSize = next;
      _recomputeMetrics();
    });
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      final ro = _canvasKey.currentContext?.findRenderObject();
      if (ro is RenderBox && ro.hasSize) {
        _schedulePtyResize(ro.size.width, ro.size.height);
      }
      _syncImeMetrics();
    });
  }

  void _openFind() {
    setState(() => _findOpen = true);
    _recomputeFindMatches(jumpToFirst: true);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _findFocus.requestFocus();
    });
  }

  void _closeFind() {
    setState(() {
      _findOpen = false;
      _findMatches = const [];
      _findMatchIdx = 0;
    });
    _termFocus.requestFocus();
  }

  void _recomputeFindMatches({bool jumpToFirst = true}) {
    final hits = _buffer.findMatches(_findCtrl.text, caseSensitive: _findCase);
    setState(() {
      _findMatches = hits;
      _findMatchIdx = hits.isEmpty ? 0 : (jumpToFirst ? hits.length - 1 : _findMatchIdx.clamp(0, hits.length - 1));
    });
    if (jumpToFirst && hits.isNotEmpty) _scrollToFindMatch(_findMatchIdx);
  }

  void _stepFind(int delta) {
    if (_findMatches.isEmpty) return;
    final next = (_findMatchIdx + delta) % _findMatches.length;
    setState(() => _findMatchIdx = next < 0 ? next + _findMatches.length : next);
    _scrollToFindMatch(_findMatchIdx);
  }

  void _scrollToFindMatch(int idx) {
    if (idx < 0 || idx >= _findMatches.length || _buffer.altScreen) return;
    final m = _findMatches[idx];
    final targetStart = (m.row - (_termRows ~/ 2)).clamp(0, _buffer.history.length);
    setState(() => _buffer.scrollOffset = (_buffer.history.length - targetStart).clamp(0, _buffer.history.length));
  }

  // ── 键盘直传与快捷键路由 ──────────────────────────────────────────────────

  KeyEventResult _handleTerminalKey(KeyEvent ev) {
    if (ev is! KeyDownEvent && ev is! KeyRepeatEvent) return KeyEventResult.ignored;
    if (_showAgentJobs) return KeyEventResult.ignored;
    if (_imeComposing.isNotEmpty) {
      // 输入法连接断裂时组字态可能卡住导致整段键盘失灵；Esc 在此自救清组字并重挂输入连接。
      // 组字超过 1200ms 无任何投递同样判定卡死：重挂连接后让本次按键落到下方直传通道，
      // 不再整段吞键（日志便于区分是组字卡死还是连接沉默）。
      final composingStale = _lastImeUpdateMs > 0 && DateTime.now().millisecondsSinceEpoch - _lastImeUpdateMs > 1200;
      if (ev.logicalKey == LogicalKeyboardKey.escape || composingStale) {
        _imeComposing = '';
        _imeCommittedPrefix = '';
        _imeSentText = '';
        _lastEchoedValue = null;
        _detachInput();
        _attachInput();
        if (composingStale && ev.logicalKey != LogicalKeyboardKey.escape) {
          DesktopLogger.warn('terminal', 'composing stale >1200ms, input reattached, key falls through to direct path');
        } else {
          return KeyEventResult.handled;
        }
      } else {
        return KeyEventResult.ignored;
      }
    }

    final kb = HardwareKeyboard.instance;
    final ctrl = kb.isControlPressed;
    final alt = kb.isAltPressed;
    final shift = kb.isShiftPressed;
    final macMeta = Platform.isMacOS && kb.isMetaPressed;
    final key = ev.logicalKey;

    if ((ctrl || macMeta) && !alt) {
      if (key == LogicalKeyboardKey.keyF) {
        _openFind();
        return KeyEventResult.handled;
      }
      if ((key == LogicalKeyboardKey.keyC && (shift || macMeta || (_buffer.selection != null && !_buffer.selection!.isEmpty))) ||
          (key == LogicalKeyboardKey.copy)) {
        unawaited(_copySelection());
        return KeyEventResult.handled;
      }
      if ((key == LogicalKeyboardKey.keyV) || (key == LogicalKeyboardKey.paste)) {
        unawaited(_pasteClipboard());
        return KeyEventResult.handled;
      }
      if (ctrl && shift && key == LogicalKeyboardKey.keyA || (macMeta && key == LogicalKeyboardKey.keyA)) {
        if (_buffer.totalRows > 0) {
          _markRepaint();
          setState(() {
            _buffer.selection = ZiTermSelection(
              anchor: const ZiTermPos(0, 0),
              focus: ZiTermPos(_buffer.totalRows - 1, _termCols),
            );
          });
        }
        return KeyEventResult.handled;
      }
      if (key == LogicalKeyboardKey.equal || key == LogicalKeyboardKey.numpadAdd) {
        _adjustZoom(1.0);
        return KeyEventResult.handled;
      }
      if (key == LogicalKeyboardKey.minus || key == LogicalKeyboardKey.numpadSubtract) {
        _adjustZoom(-1.0);
        return KeyEventResult.handled;
      }
      if (key == LogicalKeyboardKey.digit0 || key == LogicalKeyboardKey.numpad0) {
        _adjustZoom(0.0);
        return KeyEventResult.handled;
      }
    }

    if (shift && !ctrl && !alt) {
      if (key == LogicalKeyboardKey.pageUp) {
        setState(() => _buffer.scrollByLines(math.max(1, _termRows - 2)));
        return KeyEventResult.handled;
      }
      if (key == LogicalKeyboardKey.pageDown) {
        setState(() => _buffer.scrollByLines(-math.max(1, _termRows - 2)));
        return KeyEventResult.handled;
      }
      if (key == LogicalKeyboardKey.home) {
        setState(() => _buffer.scrollOffset = _buffer.maxScroll);
        return KeyEventResult.handled;
      }
      if (key == LogicalKeyboardKey.end) {
        setState(() => _buffer.scrollToBottom());
        return KeyEventResult.handled;
      }
    }

    if (_ptyId == null || _exited) {
      // 无活终端时吞掉按键（回车/空格及可打印字符明确重试），防止空格激活残留焦点的工具栏按钮反复重启。
      final ch = ev.character;
      if (key == LogicalKeyboardKey.enter || key == LogicalKeyboardKey.space || (ch != null && ch.isNotEmpty)) {
        DesktopLogger.warn('terminal', 'key arrived while pty is null (key=$key), retrying open instead of silently swallowing');
        unawaited(_openPty());
      }
      return KeyEventResult.handled;
    }

    final s = _buffer.screen;
    final seq = ziEncodeTerminalKey(
      ev,
      ctrl: ctrl,
      alt: alt,
      shift: shift,
      appCursor: s?.appCursor ?? false,
      appKeypad: s?.appKeypad ?? false,
      allowPrintableFallback: !(_inputConn?.attached ?? false),
    );
    if (seq != null) {
      _buffer.scrollToBottom();
      if (_buffer.selection != null) setState(() => _buffer.selection = null);
      unawaited(_sendRaw(seq));
      return KeyEventResult.handled;
    }

    // 可打印字符在直传通道无编码、且输入法连接处于已挂接状态时，本来只能等
    // updateEditingValue 投递；若平台 TSF 已假活（连接在但永不投递），字符整段被吞、
    // 仅回车/方向键（上方直编码）有反应，与故障表现完全一致。故在此登记 70ms 兜底：
    // 窗口内有投递则取消（输入法正常路径不双发），无投递才补发并对账。
    final fbCh = ev.character;
    if (fbCh != null && fbCh.isNotEmpty && !ctrl && !alt && _imeComposing.isEmpty && fbCh.codeUnitAt(0) >= 0x20 && fbCh.codeUnitAt(0) != 0x7f) {
      _scheduleImeFallback(fbCh);
      return KeyEventResult.handled;
    }
    return KeyEventResult.ignored;
  }

  // ── 鼠标选区 / 滚轮 / 鼠标协议上报 / 右键上下文菜单 ──────────────────────

  ({int globalRow, int viewRow, int col}) _hitCell(Offset localPos) {
    final int c = ((localPos.dx - _padH) / _cellW).floor().clamp(0, _termCols).toInt();
    final int vRow = ((localPos.dy - _padV) / _lineH).floor().clamp(0, math.max(0, _termRows - 1)).toInt();
    final total = _buffer.totalRows;
    final int gRow = total == 0 ? 0 : (_buffer.viewportStartRow + vRow).clamp(0, total - 1).toInt();
    return (globalRow: gRow, viewRow: vRow, col: c);
  }

  bool get _mouseReportingActive =>
      (_buffer.screen?.mouseMode ?? 'none') != 'none' &&
      !HardwareKeyboard.instance.isShiftPressed;

  void _onPointerDown(PointerDownEvent ev) {
    _dismissContextMenu();
    if (!_termFocus.hasFocus) _termFocus.requestFocus();
    final ro = _canvasKey.currentContext?.findRenderObject();
    if (ro is! RenderBox || !ro.hasSize) return;
    final local = ro.globalToLocal(ev.position);
    final hit = _hitCell(local);

    if ((ev.buttons & kMiddleMouseButton) != 0) {
      unawaited(_pasteClipboard());
      return;
    }

    if ((ev.buttons & kSecondaryMouseButton) != 0) {
      if (_mouseReportingActive) {
        final s = _buffer.screen!;
        final seq = ziEncodeMouseEvent(
          button: 2,
          col: hit.col.clamp(0, _termCols - 1),
          row: hit.viewRow,
          press: true,
          sgr: s.mouseSgr,
          shift: HardwareKeyboard.instance.isShiftPressed,
          alt: HardwareKeyboard.instance.isAltPressed,
          ctrl: HardwareKeyboard.instance.isControlPressed,
        );
        if (seq != null) unawaited(_sendRaw(seq));
        return;
      }
      _showContextMenu(ev.position);
      return;
    }

    if ((ev.buttons & kPrimaryMouseButton) == 0) return;

    if (local.dx >= ro.size.width - 12.0 && _buffer.maxScroll > 0) {
      _draggingScroll = true;
      _scrollFromBarY(local.dy, ro.size.height);
      return;
    }

    if (_mouseReportingActive) {
      final s = _buffer.screen!;
      final seq = ziEncodeMouseEvent(
        button: 0,
        col: hit.col.clamp(0, _termCols - 1),
        row: hit.viewRow,
        press: true,
        sgr: s.mouseSgr,
        shift: HardwareKeyboard.instance.isShiftPressed,
        alt: HardwareKeyboard.instance.isAltPressed,
        ctrl: HardwareKeyboard.instance.isControlPressed,
      );
      if (seq != null) unawaited(_sendRaw(seq));
      return;
    }

    final nowMs = DateTime.now().millisecondsSinceEpoch;
    final near = _lastClickPos != null && (local - _lastClickPos!).distance <= 6.0;
    _clickStreak = (nowMs - _lastClickMs <= 420 && near) ? ((_clickStreak % 3) + 1) : 1;
    _lastClickMs = nowMs;
    _lastClickPos = local;
    _draggingSel = true;
    _lastDragGlobalPos = ev.position;

    setState(() {
      if (_clickStreak == 2) {
        _buffer.selection = _buffer.wordSelectionAt(hit.globalRow, hit.col);
      } else if (_clickStreak == 3) {
        _buffer.selection = _buffer.logicalLineSelectionAt(hit.globalRow);
      } else {
        final pos = ZiTermPos(hit.globalRow, hit.col);
        _buffer.selection = ZiTermSelection(anchor: pos, focus: pos);
      }
    });
  }

  void _onPointerMove(PointerMoveEvent ev) {
    final ro = _canvasKey.currentContext?.findRenderObject();
    if (ro is! RenderBox || !ro.hasSize) return;
    final local = ro.globalToLocal(ev.position);

    if (_draggingScroll) {
      _scrollFromBarY(local.dy, ro.size.height);
      return;
    }

    if (_mouseReportingActive && (ev.buttons & kPrimaryMouseButton) != 0) {
      final mode = _buffer.screen?.mouseMode;
      if (mode == 'drag' || mode == 'motion') {
        final hit = _hitCell(local);
        final seq = ziEncodeMouseEvent(
          button: 0,
          col: hit.col.clamp(0, _termCols - 1),
          row: hit.viewRow,
          press: true,
          motion: true,
          sgr: _buffer.screen!.mouseSgr,
        );
        if (seq != null) unawaited(_sendRaw(seq));
      }
      return;
    }

    if (!_draggingSel || _buffer.selection == null) return;
    _lastDragGlobalPos = ev.position;
    if (local.dy < 0 || local.dy > ro.size.height) {
      _startEdgeAutoScroll();
    } else {
      _autoScrollTimer?.cancel();
      _autoScrollTimer = null;
    }
    final hit = _hitCell(local);
    setState(() {
      _buffer.selection = ZiTermSelection(
        anchor: _buffer.selection!.anchor,
        focus: ZiTermPos(hit.globalRow, hit.col),
      );
    });
  }

  void _onPointerUp(PointerUpEvent ev) {
    _draggingScroll = false;
    _autoScrollTimer?.cancel();
    _autoScrollTimer = null;

    if (_mouseReportingActive) {
      final ro = _canvasKey.currentContext?.findRenderObject();
      if (ro is RenderBox && ro.hasSize) {
        final hit = _hitCell(ro.globalToLocal(ev.position));
        final seq = ziEncodeMouseEvent(
          button: 0,
          col: hit.col.clamp(0, _termCols - 1),
          row: hit.viewRow,
          press: false,
          sgr: _buffer.screen!.mouseSgr,
        );
        if (seq != null) unawaited(_sendRaw(seq));
      }
    }
    if (_draggingSel) {
      _draggingSel = false;
      if (_buffer.selection != null && _buffer.selection!.isEmpty && _clickStreak == 1) {
        setState(() => _buffer.selection = null);
      }
    }
  }

  void _startEdgeAutoScroll() {
    _autoScrollTimer ??= Timer.periodic(const Duration(milliseconds: 55), (_) {
      final gPos = _lastDragGlobalPos;
      final ro = _canvasKey.currentContext?.findRenderObject();
      if (!mounted || !_draggingSel || gPos == null || ro is! RenderBox || !ro.hasSize) {
        _autoScrollTimer?.cancel();
        _autoScrollTimer = null;
        return;
      }
      final local = ro.globalToLocal(gPos);
      if (local.dy < 0) {
        _buffer.scrollByLines(2);
      } else if (local.dy > ro.size.height) {
        _buffer.scrollByLines(-2);
      }
      final hit = _hitCell(local);
      setState(() {
        if (_buffer.selection != null) {
          _buffer.selection = ZiTermSelection(
            anchor: _buffer.selection!.anchor,
            focus: ZiTermPos(hit.globalRow, hit.col),
          );
        }
      });
    });
  }

  void _scrollFromBarY(double dy, double height) {
    final maxS = _buffer.maxScroll;
    if (maxS <= 0 || height <= 20) return;
    final frac = (1.0 - (dy / height)).clamp(0.0, 1.0);
    setState(() => _buffer.scrollOffset = (frac * maxS).round().clamp(0, maxS));
  }

  void _onPointerSignal(PointerSignalEvent ev) {
    if (ev is! PointerScrollEvent) return;
    if (HardwareKeyboard.instance.isControlPressed) {
      _adjustZoom(ev.scrollDelta.dy < 0 ? 1.0 : -1.0);
      return;
    }
    if (_mouseReportingActive) {
      final ro = _canvasKey.currentContext?.findRenderObject();
      if (ro is RenderBox && ro.hasSize) {
        final hit = _hitCell(ro.globalToLocal(ev.position));
        final btn = ev.scrollDelta.dy < 0 ? 64 : 65;
        final seq = ziEncodeMouseEvent(
          button: btn,
          col: hit.col.clamp(0, _termCols - 1),
          row: hit.viewRow,
          press: true,
          sgr: _buffer.screen!.mouseSgr,
        );
        if (seq != null) unawaited(_sendRaw(seq));
      }
      return;
    }
    if (_buffer.altScreen) {
      final up = ev.scrollDelta.dy < 0;
      final prefix = (_buffer.screen?.appCursor ?? false) ? '\x1bO' : '\x1b[';
      final arrow = up ? '${prefix}A' : '${prefix}B';
      unawaited(_sendRaw('$arrow$arrow$arrow'));
      return;
    }
    final now = DateTime.now().millisecondsSinceEpoch;
    if (now - _lastWheelTickMs > 250) _wheelAccum = 0.0;
    _lastWheelTickMs = now;
    _wheelAccum += (-ev.scrollDelta.dy / _lineH) * 2.2;
    final steps = _wheelAccum.truncate();
    if (steps != 0) {
      _wheelAccum -= steps;
      _markRepaint();
      setState(() => _buffer.scrollByLines(steps));
    }
  }

  void _dismissContextMenu() {
    _ctxEntry?.remove();
    _ctxEntry = null;
  }

  void _showContextMenu(Offset globalPos) {
    _dismissContextMenu();
    final overlay = Overlay.maybeOf(context, rootOverlay: true);
    if (overlay == null) return;
    final en = ref.read(themePrefsProvider).language == 'en';
    final hasSel = _buffer.selection != null && !_buffer.selection!.isEmpty;
    _ctxEntry = OverlayEntry(
      builder: (ctx) => Stack(
        children: [
          Positioned.fill(
            child: GestureDetector(
              behavior: HitTestBehavior.translucent,
              onTap: _dismissContextMenu,
              onSecondaryTap: _dismissContextMenu,
            ),
          ),
          ZiTextContextMenu(
            anchors: TextSelectionToolbarAnchors(primaryAnchor: globalPos),
            actions: [
              (
                icon: 'copy',
                label: en ? 'Copy' : '复制',
                shortcut: 'Ctrl+C',
                enabled: hasSel,
                onPressed: () {
                  _dismissContextMenu();
                  unawaited(_copySelection());
                },
              ),
              (
                icon: 'paste',
                label: en ? 'Paste' : '粘贴',
                shortcut: 'Ctrl+V',
                enabled: _ptyId != null && !_exited,
                onPressed: () {
                  _dismissContextMenu();
                  unawaited(_pasteClipboard());
                },
              ),
              (
                icon: 'select-all',
                label: en ? 'Select All' : '全选',
                shortcut: 'Ctrl+Shift+A',
                enabled: _buffer.totalRows > 0,
                onPressed: () {
                  _dismissContextMenu();
                  if (_buffer.totalRows > 0) {
                    setState(() {
                      _buffer.selection = ZiTermSelection(
                        anchor: const ZiTermPos(0, 0),
                        focus: ZiTermPos(_buffer.totalRows - 1, _termCols),
                      );
                    });
                  }
                },
              ),
              (
                icon: 'search',
                label: en ? 'Find' : '查找',
                shortcut: 'Ctrl+F',
                enabled: true,
                onPressed: () {
                  _dismissContextMenu();
                  _openFind();
                },
              ),
              (
                icon: 'bolt',
                label: en ? 'Send Ctrl+C' : '发送 Ctrl+C 中断',
                shortcut: null,
                enabled: _ptyId != null && !_exited,
                onPressed: () {
                  _dismissContextMenu();
                  unawaited(_sendRaw('\x03'));
                },
              ),
              (
                icon: 'trash',
                label: en ? 'Clear Buffer' : '清屏',
                shortcut: null,
                enabled: true,
                onPressed: () {
                  _dismissContextMenu();
                  _clearTerminal();
                },
              ),
            ],
          ),
        ],
      ),
    );
    overlay.insert(_ctxEntry!);
  }

  void _clearTerminal() {
    setState(() {
      _buffer.clearHistoryKeepScreen();
      _findMatches = const [];
    });
    if (_ptyId != null && !_exited) unawaited(_sendRaw('\x0c'));
  }

  JobView? _focusedJob(List<JobView> jobs) {
    if (jobs.isEmpty) return null;
    final active = jobs.where((j) => j.isActive).toList();
    final fallback = active.isNotEmpty ? active.first : jobs.last;
    final fid = widget.preview.focusedJobId;
    return (fid == null || fid.isEmpty) ? fallback : jobs.firstWhere((j) => j.jobId == fid, orElse: () => fallback);
  }

  void _submitJobStdin() {
    final cmd = _jobStdinCtrl.text.trim();
    _jobStdinCtrl.clear();
    final focused = _focusedJob(widget.session?.jobs ?? const <JobView>[]);
    if (focused != null && focused.isActive && cmd.isNotEmpty) {
      _wb.sendJobInput(focused.jobId, cmd, sessionId: widget.sessionId ?? widget.session?.sessionId);
    }
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final prefs = ref.watch(themePrefsProvider);
    final lang = prefs.language;
    final en = lang == 'en';
    final jobs = widget.session?.jobs ?? const <JobView>[];
    final activeJobs = widget.session?.activeJobs ?? const <JobView>[];
    final focusedJob = _focusedJob(jobs);
    final availableShells = [
      for (final sh in widget.session?.shellEnv?.available ?? const <ShellSpecView>[])
        if (sh.kind != 'pwsh') sh,
    ];

    final canvasBg = p.isDark
        ? (p.presetId == 'pureBlack' ? const Color(0xFF070708) : const Color(0xFF0B0D12))
        : const Color(0xFF161514);
    const defaultFg = Color(0xFFEAE6DF);

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        _buildToolbar(p, prefs, en, jobs, activeJobs, availableShells),
        if (_findOpen && !_showAgentJobs)
          ZiPreviewFindBar(
            palette: p,
            language: lang,
            controller: _findCtrl,
            focusNode: _findFocus,
            matchIndex: _findMatchIdx,
            matchCount: _findMatches.length,
            caseSensitive: _findCase,
            onToggleCase: () {
              setState(() => _findCase = !_findCase);
              _recomputeFindMatches(jumpToFirst: true);
            },
            onChanged: (_) => _recomputeFindMatches(jumpToFirst: true),
            onPrev: () => _stepFind(-1),
            onNext: () => _stepFind(1),
            onClose: _closeFind,
          ),
        Expanded(
          child: ColoredBox(
            color: canvasBg,
            child: _showAgentJobs
                ? _buildJobsBody(p, focusedJob, en)
                : (_error != null
                    ? Focus(
                        focusNode: _termFocus,
                        onKeyEvent: (_, ev) {
                          if (ev is KeyDownEvent && (ev.logicalKey == LogicalKeyboardKey.enter || ev.logicalKey == LogicalKeyboardKey.space)) {
                            unawaited(_openPty());
                          }
                          return KeyEventResult.handled;
                        },
                        child: Center(
                          child: Padding(
                            padding: const EdgeInsets.all(20),
                            child: Column(
                              mainAxisSize: MainAxisSize.min,
                              children: [
                                Text(en ? 'Terminal failed to start: $_error' : '终端启动失败：$_error', textAlign: TextAlign.center, style: ZiTypography.mono(fontSize: 12, color: const Color(0xFFFCA5A5))),
                                const SizedBox(height: 8),
                                Text(en ? 'Press Enter or Space to retry' : '按回车或空格键重试', style: TextStyle(fontSize: 11, color: p.muted)),
                                const SizedBox(height: 12),
                                ZiButton(label: en ? 'Retry' : '重试启动', variant: ZiButtonVariant.primary, palette: p, onTap: () => unawaited(_openPty())),
                              ],
                            ),
                          ),
                        ),
                      )
                    : LayoutBuilder(
                        builder: (context, box) {
                          _schedulePtyResize(box.maxWidth, box.maxHeight);
                          return Stack(
                            fit: StackFit.expand,
                            children: [
                              MouseRegion(
                                cursor: _mouseReportingActive ? SystemMouseCursors.basic : SystemMouseCursors.text,
                                child: Listener(
                                  behavior: HitTestBehavior.opaque,
                                  onPointerDown: _onPointerDown,
                                  onPointerMove: _onPointerMove,
                                  onPointerUp: _onPointerUp,
                                  onPointerSignal: _onPointerSignal,
                                  child: Focus(
                                    focusNode: _termFocus,
                                    onKeyEvent: (_, ev) => _handleTerminalKey(ev),
                                    child: RepaintBoundary(
                                      key: _canvasKey,
                                      child: CustomPaint(
                                        painter: _ZiTerminalGridPainter(
                                          paintVersion: _paintVersion,
                                          buffer: _buffer,
                                          screen: _buffer.screen,
                                          scrollOffset: _buffer.scrollOffset,
                                          selection: _buffer.selection,
                                          palette: p,
                                          canvasBg: canvasBg,
                                          defaultFg: defaultFg,
                                          fontSize: _fontSize,
                                          cellWidth: _cellW,
                                          lineHeight: _lineH,
                                          padH: _padH,
                                          padV: _padV,
                                          focused: _termFocus.hasFocus && _windowFocused,
                                          cursorBlinkOn: _cursorBlinkOn,
                                          imeComposing: _imeComposing,
                                          findMatches: _findOpen ? _findMatches : const [],
                                          activeFindIdx: _findMatchIdx,
                                        ),
                                        child: const SizedBox.expand(),
                                      ),
                                    ),
                                  ),
                                ),
                              ),
                              if (_buffer.scrollOffset > 0)
                                Positioned(
                                  right: 16,
                                  bottom: 12,
                                  child: ZiHoverTap(
                                    onTap: () => setState(() => _buffer.scrollToBottom()),
                                    pressScale: 0.94,
                                    builder: (_, hovered, _) => Container(
                                      padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 4.5),
                                      decoration: BoxDecoration(
                                        color: hovered ? p.brand : const Color(0xD91F2430),
                                        borderRadius: BorderRadius.circular(999),
                                        border: Border.all(color: hovered ? p.brand : const Color(0x3DFFFFFF)),
                                      ),
                                      child: Row(
                                        mainAxisSize: MainAxisSize.min,
                                        children: [
                                          const ZiIcon('down', size: 11.5, color: Color(0xFFFFFFFF)),
                                          const SizedBox(width: 4),
                                          Text(
                                            en ? 'Bottom' : '回到底部',
                                            style: const TextStyle(fontSize: 11, fontWeight: FontWeight.w600, color: Color(0xFFFFFFFF)),
                                          ),
                                        ],
                                      ),
                                    ),
                                  ),
                                ),
                              if (_exited)
                                Positioned(
                                  left: 12,
                                  right: 12,
                                  bottom: 10,
                                  child: Align(
                                    alignment: Alignment.bottomLeft,
                                    child: Container(
                                      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
                                      decoration: BoxDecoration(
                                        color: const Color(0xE0181B22),
                                        borderRadius: BorderRadius.circular(8),
                                        border: Border.all(color: const Color(0x38FFFFFF)),
                                      ),
                                      child: Row(
                                        mainAxisSize: MainAxisSize.min,
                                        children: [
                                          ZiIcon('alert', size: 13, color: p.warn),
                                          const SizedBox(width: 6),
                                          Text(
                                            en ? 'Process exited (${_exitCode ?? 0})' : '终端进程已退出（退出码 ${_exitCode ?? 0}）',
                                            style: ZiTypography.mono(fontSize: 11.2, color: defaultFg),
                                          ),
                                          const SizedBox(width: 8),
                                          ZiButton(
                                            label: en ? 'Restart' : '重新启动',
                                            variant: ZiButtonVariant.primary,
                                            fontSize: 11,
                                            padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
                                            palette: p,
                                            onTap: () => unawaited(_openPty()),
                                          ),
                                        ],
                                      ),
                                    ),
                                  ),
                                ),
                            ],
                          );
                        },
                      )),
          ),
        ),
        if (_showAgentJobs && focusedJob != null && focusedJob.isActive)
          Container(
            padding: const EdgeInsets.fromLTRB(8, 7, 8, 8),
            decoration: ziTopLineDeco(p, color: p.surface.withValues(alpha: p.isDark ? 0.52 : 0.85)),
            child: Row(
              children: [
                Text('❯', style: ZiTypography.mono(fontSize: 12.5, fontWeight: FontWeight.w700, color: p.brand)),
                const SizedBox(width: 7),
                Expanded(
                  child: ZiTextFieldBox(
                    controller: _jobStdinCtrl,
                    focusNode: _jobStdinFocus,
                    palette: p,
                    radius: 8,
                    padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 6),
                    backgroundColor: p.shell.withValues(alpha: 0.72),
                    style: ZiTypography.mono(fontSize: 12, color: p.ink),
                    placeholder: en ? 'Send stdin to background job…' : '向后台作业发送 stdin…',
                    onSubmitted: (_) => _submitJobStdin(),
                  ),
                ),
                const SizedBox(width: 6),
                ZiButton(label: en ? 'Send' : '发送', palette: p, variant: ZiButtonVariant.primary, radius: 8, fontSize: 11.6, padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6), onTap: _submitJobStdin),
              ],
            ),
          ),
      ],
    );
  }

  Widget _buildToolbar(
    ZiDesignPalette p,
    ZiThemePrefs prefs,
    bool en,
    List<JobView> jobs,
    List<JobView> activeJobs,
    List<ShellSpecView> availableShells,
  ) {
    final shellChip = ZiHoverTap(
      enabled: !_showAgentJobs && availableShells.isNotEmpty,
      onTap: () => setState(() => _shellMenuOpen = !_shellMenuOpen),
      builder: (_, hovered, _) => AnimatedContainer(
        duration: const Duration(milliseconds: 80),
        padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 3),
        decoration: BoxDecoration(
          color: _shellMenuOpen || hovered ? p.hover : p.surface.withValues(alpha: 0.45),
          borderRadius: BorderRadius.circular(6),
          border: Border.all(color: _shellMenuOpen ? p.brandRing : p.line, width: 0.75),
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            ZiIcon('terminal', size: 12.5, color: _exited ? p.warn : p.brand),
            const SizedBox(width: 5),
            Text(
              _shellLabel,
              style: TextStyle(fontSize: 11.2, fontWeight: FontWeight.w600, color: p.ink),
            ),
            if (availableShells.isNotEmpty) ...[
              const SizedBox(width: 3),
              ZiIcon('down', size: 10.5, color: p.muted),
            ],
          ],
        ),
      ),
    );

    final shellPicker = availableShells.isEmpty
        ? shellChip
        : ZiAnchoredPopover(
            isOpen: _shellMenuOpen,
            targetAnchor: Alignment.bottomLeft,
            followerAnchor: Alignment.topLeft,
            offset: const Offset(0, 6),
            onTapOutside: () => setState(() => _shellMenuOpen = false),
            popoverBuilder: (_) => ZiGlassPanel.fromPrefs(
              palette: p,
              prefs: prefs,
              layer: ZiGlassLayer.popover,
              radius: 12,
              elevated: true,
              padding: const EdgeInsets.all(5),
              child: SizedBox(
                width: 220,
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    for (final sh in availableShells)
                      ZiMenuRow(
                        icon: 'terminal',
                        label: sh.label,
                        fontSize: 12.0,
                        selected: _selectedShellOverride == sh.kind || (_selectedShellOverride == null && sh.label == _shellLabel),
                        showCheck: true,
                        palette: p,
                        onTap: () {
                          setState(() => _shellMenuOpen = false);
                          unawaited(_openPty(shellOverride: sh.kind, forceNew: true));
                        },
                      ),
                  ],
                ),
              ),
            ),
            child: shellChip,
          );

    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
      decoration: ziBottomLineDeco(p),
      child: Row(
        children: [
          if (_showAgentJobs) ...[
            ZiIcon('activity', size: 13, color: p.brand),
            const SizedBox(width: 6),
            Expanded(
              child: Text(
                activeJobs.isNotEmpty ? (en ? 'Running Jobs' : '运行中作业') : (en ? 'Jobs' : '后台作业'),
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(fontSize: 11.2, fontWeight: FontWeight.w600, color: p.ink),
              ),
            ),
          ] else ...[
            shellPicker,
            const SizedBox(width: 8),
            Expanded(
              child: _starting
                  ? Text(
                      en ? 'Starting terminal…' : '正在启动终端…',
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: ZiTypography.mono(fontSize: 10.8, color: p.muted),
                    )
                  : const SizedBox.shrink(),
            ),
          ],
          if (!_showAgentJobs) ...[
            ZiIconButton(
              icon: 'search',
              palette: p,
              size: 25,
              iconSize: 13.0,
              radius: 7,
              active: _findOpen,
              tooltip: en ? 'Find (Ctrl+F)' : '查找 (Ctrl+F)',
              tooltipBelow: true,
              onTap: () => _findOpen ? _closeFind() : _openFind(),
            ),
            const SizedBox(width: 2),
            ZiIconButton(
              icon: 'trash',
              palette: p,
              size: 25,
              iconSize: 13.0,
              radius: 7,
              tooltip: en ? 'Clear' : '清屏',
              tooltipBelow: true,
              onTap: _clearTerminal,
            ),
            const SizedBox(width: 2),
            ZiIconButton(
              icon: 'refresh',
              palette: p,
              size: 25,
              iconSize: 13.0,
              radius: 7,
              tooltip: en ? 'Restart Shell' : '重启终端',
              tooltipBelow: true,
              tooltipAlignEnd: true,
              onTap: () => unawaited(_openPty(forceNew: true)),
            ),
          ],
        ],
      ),
    );
  }

  Widget _buildJobsBody(ZiDesignPalette p, JobView? focused, bool en) {
    final text = focused != null
        ? '\$ ${focused.command}\n[cwd: ${focused.cwd} | ${focused.status}${focused.exitCode != null ? ' · exit ${focused.exitCode}' : ''} · ${ziFormatDuration(focused.elapsedSecs * 1000)}]\n\n${focused.tail.isEmpty ? (focused.isActive ? (en ? "(Waiting for output…)" : "(等待输出…)") : (en ? "(No output)" : "(无终端输出)")) : focused.tail}${focused.error != null && focused.error!.isNotEmpty ? '\n\n[错误] ${focused.error}' : ''}'
        : (en ? 'No background jobs in this session.' : '当前会话无后台运行中的作业。');
    return SingleChildScrollView(
      padding: const EdgeInsets.all(12),
      child: ZiSelectableArea(
        child: Text(text, style: ZiTypography.mono(fontSize: 12.0, height: 1.48, color: const Color(0xFFE7E2DC))),
      ),
    );
  }
}

/// 纯 Skia VT100 网格画布：严格等宽列对齐、无隙方块图元、选区/查找高亮、焦点门控光标与原位 IME 组字浮层。
class _ZiTerminalGridPainter extends CustomPainter {
  const _ZiTerminalGridPainter({
    required this.paintVersion,
    required this.buffer,
    required this.screen,
    required this.scrollOffset,
    required this.selection,
    required this.palette,
    required this.canvasBg,
    required this.defaultFg,
    required this.fontSize,
    required this.cellWidth,
    required this.lineHeight,
    required this.padH,
    required this.padV,
    required this.focused,
    required this.cursorBlinkOn,
    required this.imeComposing,
    required this.findMatches,
    required this.activeFindIdx,
  });

  final int paintVersion;
  final ZiTermBuffer buffer;
  final ZiTermScreen? screen;
  final int scrollOffset;
  final ZiTermSelection? selection;
  final ZiDesignPalette palette;
  final Color canvasBg;
  final Color defaultFg;
  final double fontSize, cellWidth, lineHeight, padH, padV;
  final bool focused, cursorBlinkOn;
  final String imeComposing;
  final List<ZiTermFindMatch> findMatches;
  final int activeFindIdx;

  @override
  void paint(Canvas canvas, Size size) {
    final s = buffer.screen;
    if (s == null) return;

    final startRow = buffer.viewportStartRow;
    final maxVisibleRows = ((size.height - padV * 2) / lineHeight).floor().clamp(1, math.max(1, s.rows));
    final selNorm = (buffer.selection != null && !buffer.selection!.isEmpty) ? buffer.selection!.normalized : null;

    final matchesByRow = <int, List<(int startCol, int endCol, bool active)>>{};
    if (findMatches.isNotEmpty) {
      for (var i = 0; i < findMatches.length; i++) {
        final m = findMatches[i];
        if (m.row >= startRow && m.row < startRow + maxVisibleRows) {
          matchesByRow.putIfAbsent(m.row, () => []).add((m.startCol, m.endCol, i == activeFindIdx));
        }
      }
    }

    final bgPaint = Paint()..style = PaintingStyle.fill;
    final selColor = palette.brand.withValues(alpha: 0.36);

    // 1. 按行绘制：背景段 -> 选区/查找高亮 -> 无隙方块图元 -> 字形与下划线
    for (var vr = 0; vr < maxVisibleRows; vr++) {
      final gRow = startRow + vr;
      final line = buffer.lineAtGlobalRow(gRow);
      if (line == null) continue;
      final y = padV + vr * lineHeight;
      final cells = ziTermSplitLineCells(line);

      // 1a. 样式背景色（合并连续同色单元格减少 drawRect 调用）
      Color? runBg;
      int runStartCol = 0;
      int runEndCol = 0;
      void flushBg() {
        if (runBg != null && runEndCol > runStartCol) {
          bgPaint.color = runBg!;
          canvas.drawRect(
            Rect.fromLTWH(padH + runStartCol * cellWidth, y, (runEndCol - runStartCol) * cellWidth + 0.3, lineHeight + 0.3),
            bgPaint,
          );
        }
        runBg = null;
      }

      for (final cell in cells) {
        final cols = ziTermResolveColors(
          fgCode: cell.fg,
          bgCode: cell.bg,
          attrs: cell.attrs,
          defaultFg: defaultFg,
          defaultBg: canvasBg,
        );
        if (cols.bg != null) {
          if (runBg == cols.bg && cell.col == runEndCol) {
            runEndCol = cell.col + cell.width;
          } else {
            flushBg();
            runBg = cols.bg;
            runStartCol = cell.col;
            runEndCol = cell.col + cell.width;
          }
        } else {
          flushBg();
        }
      }
      flushBg();

      // 1b. 选区高亮
      if (selNorm != null && gRow >= selNorm.start.row && gRow <= selNorm.end.row) {
        final sc = gRow == selNorm.start.row ? selNorm.start.col : 0;
        final ec = gRow == selNorm.end.row ? selNorm.end.col : buffer.cols;
        if (ec > sc) {
          bgPaint.color = selColor;
          canvas.drawRect(Rect.fromLTWH(padH + sc * cellWidth, y, (ec - sc) * cellWidth, lineHeight), bgPaint);
        }
      }

      // 1c. 查找匹配高亮
      final rowMatches = matchesByRow[gRow];
      if (rowMatches != null) {
        for (final (sc, ec, active) in rowMatches) {
          bgPaint.color = active ? const Color(0x99F97316) : const Color(0x4DF59E0B);
          canvas.drawRect(Rect.fromLTWH(padH + sc * cellWidth, y, (ec - sc) * cellWidth, lineHeight), bgPaint);
        }
      }

      // 1d. 单元格字形、无隙方块元素 (`U+2580..U+259F`) 与下划线
      final curAtRow = buffer.scrollOffset == 0 && s.cursorVisible && gRow == buffer.history.length + s.cursorRow;
      final solidBlockCursor = curAtRow && focused && cursorBlinkOn && s.cursorShape == 'block';

      var i = 0;
      while (i < cells.length) {
        final cell = cells[i];
        final underBlockCursor = solidBlockCursor && s.cursorCol >= cell.col && s.cursorCol < cell.col + cell.width;
        final code = cell.text.runes.first;

        if (code >= 0x2580 && code <= 0x259F && cell.text.length == 1) {
          final resolved = ziTermResolveColors(
            fgCode: cell.fg,
            bgCode: cell.bg,
            attrs: cell.attrs,
            defaultFg: defaultFg,
            defaultBg: canvasBg,
          );
          _paintBlockElement(canvas, code, padH + cell.col * cellWidth, y, cell.width * cellWidth, lineHeight, underBlockCursor ? canvasBg : resolved.fg, bgPaint);
          i++;
          continue;
        }

        // 宽字符、非 ASCII 或处于块光标下的单格独立精确对齐绘制，纯 ASCII 同样式连续批绘
        final isAscii = cell.width == 1 && cell.text.length == 1 && code >= 0x20 && code <= 0x7E;
        if (!isAscii || underBlockCursor) {
          if (cell.text != ' ' || cell.isUnderline) {
            final resolved = ziTermResolveColors(
              fgCode: cell.fg,
              bgCode: cell.bg,
              attrs: cell.attrs,
              defaultFg: defaultFg,
              defaultBg: canvasBg,
            );
            final fg = underBlockCursor ? canvasBg : resolved.fg;
            _paintTextRun(canvas, cell.text, padH + cell.col * cellWidth, y, lineHeight, fg, cell.attrs);
          }
          i++;
          continue;
        }

        // 合并同样式连续 ASCII（遇到块光标单元格前截断）
        final runBuf = StringBuffer()..write(cell.text);
        final startCol = cell.col;
        var expectedNextCol = cell.col + 1;
        var j = i + 1;
        while (j < cells.length) {
          final next = cells[j];
          final nCode = next.text.runes.first;
          final nAscii = next.width == 1 && next.text.length == 1 && nCode >= 0x20 && nCode <= 0x7E;
          final nCursor = solidBlockCursor && s.cursorCol == next.col;
          if (!nAscii ||
              nCursor ||
              next.col != expectedNextCol ||
              next.fg != cell.fg ||
              next.bg != cell.bg ||
              next.attrs != cell.attrs) {
            break;
          }
          runBuf.write(next.text);
          expectedNextCol++;
          j++;
        }
        final runStr = runBuf.toString();
        if (runStr.trim().isNotEmpty || cell.isUnderline) {
          final resolved = ziTermResolveColors(
            fgCode: cell.fg,
            bgCode: cell.bg,
            attrs: cell.attrs,
            defaultFg: defaultFg,
            defaultBg: canvasBg,
          );
          _paintTextRun(canvas, runStr, padH + startCol * cellWidth, y, lineHeight, resolved.fg, cell.attrs);
        }
        i = j;
      }
    }

    // 2. 绘制焦点/失焦光标与方块反色字形重绘
    if (buffer.scrollOffset == 0 && s.cursorVisible && s.cursorRow >= 0 && s.cursorRow < maxVisibleRows) {
      final cx = padH + s.cursorCol.clamp(0, math.max(0, buffer.cols - 1)) * cellWidth;
      final cy = padV + s.cursorRow * lineHeight;
      final cursorColor = palette.brand;
      final curLine = buffer.lineAtGlobalRow(buffer.history.length + s.cursorRow);
      final curCells = curLine != null ? ziTermSplitLineCells(curLine) : const <ZiTermCell>[];
      ZiTermCell? curCell;
      for (final c in curCells) {
        if (s.cursorCol >= c.col && s.cursorCol < c.col + c.width) {
          curCell = c;
          break;
        }
      }
      final cursorW = (curCell?.width ?? 1) * cellWidth;

      if (!focused) {
        final outline = Paint()
          ..style = PaintingStyle.stroke
          ..strokeWidth = 1.1
          ..color = cursorColor.withValues(alpha: 0.72);
        canvas.drawRect(Rect.fromLTWH(cx + 0.5, cy + 0.5, cursorW - 1.0, lineHeight - 1.0), outline);
      } else if (cursorBlinkOn) {
        // 细竖线光标：空 cell（行尾流式输出处）用 1.6px 圆头竖条替代整格实心方块；
        // 压在字符上时保留块形语义但降透明度，字符仍以底色重绘。
        void slimBar() {
          canvas.drawRRect(
            RRect.fromRectAndRadius(Rect.fromLTWH(cx + 0.3, cy + 2.5, 1.6, lineHeight - 5.0), const Radius.circular(0.8)),
            Paint()..color = cursorColor.withValues(alpha: 0.85),
          );
        }

        switch (s.cursorShape) {
          case 'bar':
            slimBar();
          case 'underline':
            canvas.drawRect(Rect.fromLTWH(cx, cy + lineHeight - 2.4, cursorW, 1.6), Paint()..color = cursorColor.withValues(alpha: 0.85));
          default:
            if (curCell == null || curCell.text.trim().isEmpty) {
              slimBar();
            } else {
              canvas.drawRect(Rect.fromLTWH(cx, cy, cursorW, lineHeight), Paint()..color = cursorColor.withValues(alpha: 0.5));
              _paintTextRun(canvas, curCell.text, padH + curCell.col * cellWidth, cy, lineHeight, canvasBg, curCell.attrs);
            }
        }
      }
    }

    // 3. IME 原位组字浮层（位于光标处并限制不溢出右侧）
    if (imeComposing.isNotEmpty) {
      final tp = TextPainter(
        text: TextSpan(
          text: imeComposing,
          style: ZiTypography.mono(
            fontSize: fontSize,
            height: 1.0,
            color: defaultFg,
          ).copyWith(decoration: TextDecoration.underline, decorationColor: palette.brand),
        ),
        textDirection: TextDirection.ltr,
      )..layout();
      final maxLeft = math.max(padH, size.width - tp.width - padH - 6);
      final left = (padH + s.cursorCol * cellWidth).clamp(padH, maxLeft);
      final top = padV + s.cursorRow.clamp(0, math.max(0, maxVisibleRows - 1)) * lineHeight;
      final pill = Rect.fromLTWH(left - 2, top, tp.width + 6, lineHeight);
      canvas.drawRRect(
        RRect.fromRectAndRadius(pill, const Radius.circular(3)),
        Paint()..color = const Color(0xEE1E2430),
      );
      canvas.drawRRect(
        RRect.fromRectAndRadius(pill, const Radius.circular(3)),
        Paint()
          ..style = PaintingStyle.stroke
          ..strokeWidth = 1.0
          ..color = palette.brand.withValues(alpha: 0.78),
      );
      tp.paint(canvas, Offset(left + 1, top + (lineHeight - tp.height) * 0.5));
      tp.dispose();
    }

    // 4. 极简右侧回滚条滑块
    if (buffer.maxScroll > 0) {
      final total = math.max(1, buffer.totalRows);
      final thumbH = math.max(22.0, (maxVisibleRows / total) * (size.height - 8.0));
      final frac = 1.0 - (buffer.scrollOffset / buffer.maxScroll);
      final trackH = math.max(1.0, size.height - 8.0 - thumbH);
      final top = 4.0 + frac * trackH;
      canvas.drawRRect(
        RRect.fromRectAndRadius(Rect.fromLTWH(size.width - 5.5, top, 3.5, thumbH), const Radius.circular(2)),
        Paint()..color = const Color(0x55FFFFFF),
      );
    }
  }

  void _paintTextRun(Canvas canvas, String text, double x, double y, double lineH, Color fg, int attrs) {
    final bold = (attrs & 0x01) != 0;
    final italic = (attrs & 0x04) != 0;
    final underline = (attrs & 0x08) != 0;
    final tp = TextPainter(
      text: TextSpan(
        text: text,
        style: ZiTypography.mono(
          fontSize: fontSize,
          height: 1.0,
          fontWeight: bold ? FontWeight.w700 : FontWeight.w400,
          color: fg,
        ).copyWith(
          fontStyle: italic ? FontStyle.italic : FontStyle.normal,
          decoration: underline ? TextDecoration.underline : null,
          decorationColor: fg,
        ),
      ),
      textDirection: TextDirection.ltr,
    )..layout();
    tp.paint(canvas, Offset(x, y + (lineH - tp.height) * 0.5));
    tp.dispose();
  }

  void _paintBlockElement(Canvas canvas, int code, double x, double y, double w, double h, Color fg, Paint paint) {
    paint.color = fg;
    void r(double fx, double fy, double fw, double fh) {
      canvas.drawRect(Rect.fromLTWH(x + fx * w, y + fy * h, fw * w + 0.3, fh * h + 0.3), paint);
    }
    if (code == 0x2580) { r(0, 0, 1, 0.5); }
    else if (code >= 0x2581 && code <= 0x2588) {
      final frac = (code - 0x2580) / 8.0;
      r(0, 1.0 - frac, 1.0, frac);
    } else if (code >= 0x2589 && code <= 0x258F) {
      final frac = (0x2590 - code) / 8.0;
      r(0, 0, frac, 1.0);
    } else if (code == 0x2590) { r(0.5, 0, 0.5, 1.0); }
    else if (code == 0x2591) { paint.color = fg.withValues(alpha: fg.a * 0.25); r(0, 0, 1, 1); }
    else if (code == 0x2592) { paint.color = fg.withValues(alpha: fg.a * 0.50); r(0, 0, 1, 1); }
    else if (code == 0x2593) { paint.color = fg.withValues(alpha: fg.a * 0.75); r(0, 0, 1, 1); }
    else if (code == 0x2594) { r(0, 0, 1, 0.125); }
    else if (code == 0x2595) { r(0.875, 0, 0.125, 1); }
    else { _paintTextRun(canvas, String.fromCharCode(code), x, y, h, fg, 0); }
  }

  @override
  bool shouldRepaint(covariant _ZiTerminalGridPainter old) =>
      old.paintVersion != paintVersion ||
      old.screen != screen ||
      old.scrollOffset != scrollOffset ||
      old.selection != selection ||
      old.focused != focused ||
      old.cursorBlinkOn != cursorBlinkOn ||
      old.imeComposing != imeComposing ||
      old.fontSize != fontSize ||
      old.findMatches.length != findMatches.length ||
      old.activeFindIdx != activeFindIdx ||
      old.palette.presetId != palette.presetId;
}
