import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math' as math;

import 'package:file_selector/file_selector.dart';
import 'package:flutter/physics.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart'
    show ZiContextBreakdownPanel, ZiContextRingPainter, ZiImageMediaCodec, ZiLiveElapsedTimer, ZiProviderBadge, ZiSteppedAnimation, ziClassifyAttachmentSpec, ziProviderBadgeSpec;

import '../l10n/strings.g.dart';
import '../platform/window_bridge.dart';
import '../protocol/models.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'effort_slider.dart';
import 'remote_dir_picker.dart';
import 'selectable_area.dart';
import 'zi_controls.dart';

part 'composer_widgets.dart';
part 'composer_popovers.dart';

typedef _SlashCmdSpec = ZiSlashCommandSpec;
const List<_SlashCmdSpec> _slashCommands = ziBuiltinSlashCommands;

enum _ComposerPopover { none, add, context, model, goal }

typedef _ComposerTag = ({
  String id,
  bool fromSessionMode,
  String? sessionModeKey,
  bool fromCmd,
  bool isGoalRunning,
});

final RegExp _goalTokenRe = RegExp(r'(?:^|\s)\/goal(?:\s|$)', caseSensitive: false);
final RegExp _whitespaceRe = RegExp(r'\s');

/// 无拷贝的空白判定（长文本逐键检查避免多次 trim 整段复制）。
bool _isAllComposerWhitespace(String s) {
  for (final r in s.runes) {
    if (r > 0x20 && r != 0xA0 && r != 0x1680 && (r < 0x2000 || r > 0x200A) && r != 0x202F && r != 0x205F && r != 0x3000 && r != 0xFEFF) return false;
  }
  return true;
}

/// 以行内 WidgetSpan 渲染模式标签:标签成为编辑器段落行首的特殊渲染块,与正文同段排版
/// (标签在首行行首、后续折行满宽),不占据单独行。WidgetSpan 在段落索引中占一格,
/// 故纯文本首字符须放真实占位符与之对齐,否则光标整体左偏一格;业务读取走 [text] 剥离后文本。
class _TagSpanController extends TextEditingController {
  Widget? tagSpan;
  static const String sentinel = '\uFFFC';

  @override
  String get text {
    final t = value.text;
    return t.startsWith(sentinel) ? t.substring(1) : t;
  }

  @override
  TextSpan buildTextSpan({required BuildContext context, TextStyle? style, required bool withComposing}) {
    final base = super.buildTextSpan(context: context, style: style, withComposing: withComposing);
    var plain = base.toPlainText();
    if (plain.startsWith(sentinel)) plain = plain.substring(1);
    final tag = tagSpan;
    if (tag == null) {
      return TextSpan(style: style, children: [TextSpan(text: plain, style: style)]);
    }
    return TextSpan(style: style, children: [WidgetSpan(alignment: PlaceholderAlignment.middle, child: tag), TextSpan(text: plain, style: style)]);
  }
}

String _cmdIcon(String cmd) => ziSlashCommandIcon(cmd);

/// 1:1 Open Design 液态玻璃输入区 + 真实悬浮弹簧弹出卡（零布局跳变）+ 双视图滑入切换 + 粒子滑块 + 发送飞行动画。
class ZiComposerBar extends ConsumerStatefulWidget {
  const ZiComposerBar({
    super.key,
    required this.session,
    required this.palette,
    required this.prefs,
    this.isHome = false,
    this.sessionId,
    this.agentMentionName,
    this.focusedAgentId,
  });

  final SessionStateView? session;
  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final bool isHome;
  final String? sessionId;
  final String? agentMentionName;
  /// 非空表示当前在看某个子代理对话:发送直达该子代理(见 _submit),草稿按子代理隔离。
  final String? focusedAgentId;

  /// 供状态与纯布局单测调用的统一内联标签 ID 收集器。
  static List<String> collectInlineTagIds(SessionStateView? s, List<String> activeCmds) =>
      _ZiComposerBarState.collectTagIds(s, activeCmds);

  /// 供纯 Dart 单测核验单行/多行自适应高度测量（避免 `Align` 撑满或错误折行）。
  static ({bool multiline, bool showExpand, double naturalH}) measureAdaptiveLayoutForTest(
    String text, {
    double totalW = 640,
    double viewportH = 800,
    String modelLabel = 'gemini-4-hydrogen',
    List<String> tagIds = const [],
    String lang = 'zh-CN',
    bool isHome = true,
  }) {
    final r = _ZiComposerBarState.computeLayout(
      text,
      totalW,
      viewportH,
      modelLabel: modelLabel,
      tagIds: tagIds,
      lang: lang,
      isHome: isHome,
      wasMultiline: false,
      wasDense: false,
      expanded: false,
    );
    return (multiline: r.multiline, showExpand: r.showExpand, naturalH: r.naturalH);
  }

  @override
  ConsumerState<ZiComposerBar> createState() => _ZiComposerBarState();
}

class _ZiComposerBarState extends ConsumerState<ZiComposerBar> {
  final _TagSpanController _ctrl = _TagSpanController();
  bool _sentinelSyncPending = false;

  /// value 首字符占位符与标签存在性同步(帧后执行,避免构建期改控制器)。
  void _scheduleSentinelSync() {
    if (_sentinelSyncPending) return;
    _sentinelSyncPending = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _sentinelSyncPending = false;
      if (!mounted) return;
      final want = _ctrl.tagSpan != null;
      final v = _ctrl.value;
      // 组字进行中禁止改写控制器：占位符同步会平移选区/组字范围并可能吞掉正在组字的字符，推迟到下一帧重试。
      final compNow = v.composing;
      if (compNow.isValid && !compNow.isCollapsed) {
        // 组字期间不改写控制器：等组字结束后由 onChanged 再同步一次，
        // 避免每帧平移选区/组字范围反而吞掉正在组字的字符。
        return;
      }
      final has = v.text.startsWith(_TagSpanController.sentinel);
      if (has == want) return;
      final newText = want ? '${_TagSpanController.sentinel}${v.text}' : v.text.substring(1);
      int shift(int o) => want ? o + 1 : (o > 0 ? o - 1 : 0);
      final sel = v.selection;
      final comp = v.composing;
      _ctrl.value = TextEditingValue(
        text: newText,
        selection: sel.isValid
            ? TextSelection(baseOffset: shift(sel.baseOffset).clamp(0, newText.length), extentOffset: shift(sel.extentOffset).clamp(0, newText.length), affinity: sel.affinity, isDirectional: sel.isDirectional)
            : TextSelection.collapsed(offset: newText.length),
        composing: comp.isValid ? TextRange(start: shift(comp.start).clamp(0, newText.length), end: shift(comp.end).clamp(0, newText.length)) : comp,
      );
    });
  }
  final FocusNode _focus = FocusNode();
  final GlobalKey<EditableTextState> _editorKey = GlobalKey<EditableTextState>();
  final LayerLink _composerLink = LayerLink();
  final Object _tapGroup = Object();

  String? _boundSessionId;
  bool _expanded = false;
  bool _wasDense = false;
  bool _lastMultiline = false;
  _ComposerPopover _popover = _ComposerPopover.none;
  bool _contextPinned = false;
  Timer? _contextCloseTimer;
  bool _modelCatalogView = false;
  final Set<String> _collapsedProviders = <String>{};
  bool _windowFocused = ZiWindowBridge.isFocused;
  late final AppLifecycleListener _lifecycle;
  StreamSubscription<bool>? _focusSub;
  int _slashIndex = 0;
  int _sendAnimSeq = 0;
  bool _lastEmpty = true;
  String _prevCleanVal = '';
  String? _layoutMemoKey;
  ({bool multiline, bool showExpand, bool isDense, double expandedMax, double naturalH})? _layoutMemo;
  bool _divertingLongInsert = false;
  bool _lastTrimEmpty = true;
  bool _lastSlash = false;
  bool _lastShowExpand = false;
  bool _lastGoalMatch = false;
  double _lastBoxW = 640.0;
  double _lastViewportH = 800.0;
  String _lastModelLabel = '';
  String _lastLang = 'zh-CN';
  TextScaler _lastTextScaler = TextScaler.noScaling;

  @override
  void initState() {
    super.initState();
    _focus.addListener(_onComposerFocusChanged);
    _lifecycle = AppLifecycleListener(
      onResume: () {
        if (!Platform.isWindows) _setWindowFocused(true);
      },
      onInactive: () => _setWindowFocused(false),
      onHide: () => _setWindowFocused(false),
      onPause: () => _setWindowFocused(false),
    );
    _focusSub = ZiWindowBridge.onFocusChanged.listen(_setWindowFocused);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && !ref.read(workbenchProvider).settingsOpen) _focus.requestFocus();
    });
  }

  void _onComposerFocusChanged() {
    if (mounted) setState(() {});
  }

  void _ensureEditorFocus() {
    ZiWindowBridge.markFocused();
    if (!_windowFocused) _setWindowFocused(true);
    if (!_focus.hasFocus) _focus.requestFocus();
  }

  void _setWindowFocused(bool focused) {
    if (_windowFocused == focused || !mounted) return;
    setState(() => _windowFocused = focused);
  }

  @override
  void dispose() {
    _focus.removeListener(_onComposerFocusChanged);
    _focusSub?.cancel();
    _lifecycle.dispose();
    _contextCloseTimer?.cancel();
    _ctrl.dispose();
    _focus.dispose();
    super.dispose();
  }

  void _syncDraft(String? sid, String draft, bool settingsOpen) {
    if (sid == _boundSessionId) return;
    _boundSessionId = sid;
    _expanded = false;
    _wasDense = false;
    _lastMultiline = false;
    _lastShowExpand = false;
    _lastEmpty = draft.isEmpty;
    _lastTrimEmpty = draft.trim().isEmpty;
    _lastSlash = draft.startsWith('/') && !draft.contains(_whitespaceRe);
    _lastGoalMatch = _goalTokenRe.hasMatch(draft.trim());
    _slashIndex = 0;
    _popover = _ComposerPopover.none;
    _contextPinned = false;
    _modelCatalogView = false;
    if (_ctrl.text != draft) {
      _ctrl.value = TextEditingValue(text: draft, selection: TextSelection.collapsed(offset: draft.length));
    }
    _prevCleanVal = draft;
    if (!settingsOpen) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && !ref.read(workbenchProvider).settingsOpen) _focus.requestFocus();
      });
    }
  }

  void _closeAllPopovers() {
    _contextCloseTimer?.cancel();
    if (_popover == _ComposerPopover.none) return;
    setState(() {
      _popover = _ComposerPopover.none;
      _contextPinned = false;
      _modelCatalogView = false;
    });
  }

  void _togglePopover(_ComposerPopover target) {
    _contextCloseTimer?.cancel();
    final next = _popover == target ? _ComposerPopover.none : target;
    setState(() {
      _popover = next;
      _contextPinned = false;
      _modelCatalogView = false;
    });
  }
  void _onContextHoverEnter() {
    _contextCloseTimer?.cancel();
    if (_popover != _ComposerPopover.context && _popover != _ComposerPopover.model) {
      setState(() => _popover = _ComposerPopover.context);
    }
  }

  void _onContextHoverLeave() {
    if (_contextPinned) return;
    _contextCloseTimer?.cancel();
    _contextCloseTimer = Timer(const Duration(milliseconds: 180), () {
      if (mounted && !_contextPinned && _popover == _ComposerPopover.context) {
        setState(() {
          _popover = _ComposerPopover.none;
        });
      }
    });
  }


  String? _effectiveSessionId([WorkbenchState? wb]) =>
      widget.sessionId ?? widget.session?.sessionId ?? wb?.activeSessionId ?? ref.read(workbenchProvider).activeSessionId;

  /// 草稿键:子代理对话用独立键,与主会话草稿互不覆盖。
  String? _draftKey([WorkbenchState? wb]) {
    final sid = _effectiveSessionId(wb);
    final aid = widget.focusedAgentId;
    if (sid == null || aid == null || aid.isEmpty) return sid;
    return '$sid@@agent:$aid';
  }

  Future<bool> _handleClipboardPaste({bool fastText = false}) async {
    final sid = _effectiveSessionId();
    if (sid == null) {
      ref.read(workbenchProvider.notifier).showToast('尚未连接 ZiAgent 守护进程');
      return false;
    }
    // 键盘粘贴快速通道：纯文字非空时媒体探测限时 300ms，超时按纯文本放行，不干等大图探测。
    ClipboardMediaPayload? payload;
    if (fastText) {
      String? peek;
      try { peek = (await Clipboard.getData(Clipboard.kTextPlain))?.text; } catch (_) {}
      if (peek != null && peek.isNotEmpty) {
        try { payload = await ZiWindowBridge.readClipboardMedia().timeout(const Duration(milliseconds: 300)); }
        on TimeoutException { return false; }
        if (payload.pngBytes == null && payload.bmpBytes == null && payload.filePaths.isEmpty) return false;
      }
    }
    payload ??= await ZiWindowBridge.readClipboardMedia();
    final rawImg = payload.pngBytes ?? payload.bmpBytes;
    if (rawImg != null && rawImg.isNotEmpty) {
      final norm = await ZiImageMediaCodec.normalize(
        rawImg,
        fileName: payload.pngBytes != null ? '剪贴板截图.png' : '剪贴板截图.bmp',
      );
      if (!mounted) return true;
      if (norm == null) {
        ref.read(workbenchProvider.notifier).showToast('剪贴板图片格式无效，请重新截图后再试');
        return true;
      }
      ref.read(workbenchProvider.notifier).addAttachments(sid, [
        PendingLocalAttachment(
          id: 'clip-${DateTime.now().microsecondsSinceEpoch}',
          title: norm.fileName,
          kind: 'image',
          mediaType: norm.mediaType,
          base64Data: base64Encode(norm.bytes),
          imageBytes: norm.bytes,
        ),
      ]);
      ref.read(workbenchProvider.notifier).showToast('已粘贴剪贴板图片');
      return true;
    }
    if (payload.filePaths.isNotEmpty) {
      final wb = ref.read(workbenchProvider);
      final list = await PendingLocalAttachment.fromPaths(
        payload.filePaths,
        prefix: 'pick',
        targetIsWsl: wb.isWslBackend,
        wslDistro: wb.activeWslDistro,
      );
      if (list.isNotEmpty) {
        ref.read(workbenchProvider.notifier).addAttachments(sid, list);
        return true;
      }
    }
    // 超长纯文本一次性粘贴:收纳为顶部附件(粘贴瞬间快照,不进入输入框;之后敲的字只留在输入框,不并入附件)。
    try {
      final clip = await Clipboard.getData(Clipboard.kTextPlain);
      final pasted = clip?.text ?? '';
      if (ziIsLongPastedText(pasted)) {
        if (_removeSelectionForPaste()) {
          ref.read(workbenchProvider.notifier).setDraft(_draftKey() ?? sid, _ctrl.text);
        }
        ref.read(workbenchProvider.notifier).addAttachments(sid, [PendingLocalAttachment.pastedText(pasted)]);
        if (mounted) ref.read(workbenchProvider.notifier).showToast('已将粘贴的长文本收纳为附件');
        return true;
      }
    } catch (_) {}
    return false;
  }

  /// 全路径大段插入收纳：计算相对上次文本的新插入段，达阈值则从控制器摘除并返回插入原文。
  /// 覆盖工具栏粘贴/拖放/输入法大段插入/远程发送等绕过 Ctrl+V 专属路径的入口。
  String? _tryDivertLongInsert(String cleanVal, bool hasSentinel) {
    final prev = _prevCleanVal;
    final minLen = math.min(prev.length, cleanVal.length);
    var start = 0;
    while (start < minLen && prev.codeUnitAt(start) == cleanVal.codeUnitAt(start)) {
      start++;
    }
    var endPrev = prev.length;
    var endNew = cleanVal.length;
    while (endPrev > start && endNew > start && prev.codeUnitAt(endPrev - 1) == cleanVal.codeUnitAt(endNew - 1)) {
      endPrev--;
      endNew--;
    }
    bool isHigh(int u) => u >= 0xD800 && u <= 0xDBFF;
    bool isLow(int u) => u >= 0xDC00 && u <= 0xDFFF;
    if (start > 0 && start < cleanVal.length && isHigh(cleanVal.codeUnitAt(start - 1)) && isLow(cleanVal.codeUnitAt(start))) start--;
    if (endNew > start && endNew < cleanVal.length && isHigh(cleanVal.codeUnitAt(endNew - 1)) && isLow(cleanVal.codeUnitAt(endNew))) endNew++;
    final inserted = cleanVal.substring(start, endNew);
    if (inserted.runes.length < ziPastedLongTextThreshold) return null;
    final kept = cleanVal.substring(0, start) + cleanVal.substring(endNew);
    final off = hasSentinel ? 1 : 0;
    final sel = _ctrl.value.selection;
    var collapsed = start + off;
    if (sel.isValid) {
      final s0 = sel.start - off;
      collapsed = (s0 <= start ? s0 : (s0 >= endNew ? s0 - inserted.length : start)) + off;
    }
    _divertingLongInsert = true;
    try {
      _ctrl.value = TextEditingValue(text: (hasSentinel ? _TagSpanController.sentinel : '') + kept, selection: TextSelection.collapsed(offset: collapsed.clamp(0, kept.length + off)));
    } finally {
      _divertingLongInsert = false;
    }
    return inserted;
  }

  /// 粘贴长文本收纳时仅移除被选中的原文,光标停在原位,后续输入照常进入输入框。
  bool _removeSelectionForPaste() {
    final v = _ctrl.value;
    final sel = v.selection;
    if (!sel.isValid || sel.isCollapsed) return false;
    final start = sel.start.clamp(0, v.text.length);
    final end = sel.end.clamp(0, v.text.length);
    if (end <= start) return false;
    _ctrl.value = TextEditingValue(
      text: v.text.replaceRange(start, end, ''),
      selection: TextSelection.collapsed(offset: start),
    );
    return true;
  }

  Future<void> _pasteFromClipboard() async {
    final handled = await _handleClipboardPaste();
    if (handled || !mounted) return;
    final st = _editorKey.currentState;
    if (st != null && st.mounted) {
      await st.pasteText(SelectionChangedCause.keyboard);
    }
  }

  Future<void> _addPickedPaths(List<String> paths) async {
    final sid = _effectiveSessionId();
    if (sid == null) {
      ref.read(workbenchProvider.notifier).showToast('尚未连接 ZiAgent 守护进程');
      return;
    }
    final wb = ref.read(workbenchProvider);
    final list = await PendingLocalAttachment.fromPaths(
      paths,
      prefix: 'pick',
      targetIsWsl: wb.isWslBackend,
      wslDistro: wb.activeWslDistro,
    );
    if (list.isNotEmpty) ref.read(workbenchProvider.notifier).addAttachments(sid, list);
  }

  Future<void> _pickAttachments() async {
    _closeAllPopovers();
    final files = await openFiles(acceptedTypeGroups: const [XTypeGroup(label: 'Attachments')]);
    if (files.isNotEmpty) await _addPickedPaths(files.map((f) => f.path).toList());
  }

  void _submit() {
    final wb = ref.read(workbenchProvider);
    final notifier = ref.read(workbenchProvider.notifier);
    final sid = _effectiveSessionId(wb);
    if (sid == null) {
      notifier.showToast('尚未连接 ZiAgent 守护进程');
      return;
    }
    final focusedAgentId = widget.focusedAgentId;
    if (focusedAgentId != null && focusedAgentId.isNotEmpty && (wb.attachments[sid]?.isEmpty ?? true)) {
      // 子代理直达:文本直接投递给当前查看的子代理,不经主会话转发;被拒(已归档/临时任务结束)才回退提及路径。
      final rawText = _ctrl.text;
      if (rawText.trim().isEmpty) return;
      if (!notifier.hasClient) {
        notifier.showToast('尚未连接 ZiAgent 守护进程');
        return;
      }
      final dk = _draftKey(wb);
      if (dk != null) notifier.setDraft(dk, '');
      _ctrl.clear();
      _lastEmpty = true;
      _lastTrimEmpty = true;
      _lastSlash = false;
      _lastShowExpand = false;
      _lastGoalMatch = false;
      setState(() {
        _expanded = false;
        _lastMultiline = false;
        _sendAnimSeq++;
      });
      _closeAllPopovers();
      unawaited(
        notifier
            .sendAgentMessage(rawText, agentId: focusedAgentId, sessionId: sid, mode: widget.prefs.asyncInputMode)
            .then((ok) {
          if (!ok && mounted) {
            // 直达被拒(临时子代理已结束/已归档):不悄悄改投主会话(那正是用户感知到的共用输入框),
            // 而是把原文留在本子代理输入框并明确提示,是否重派由用户在主会话决定。
            _ctrl.value = TextEditingValue(text: rawText, selection: TextSelection.collapsed(offset: rawText.length));
            if (dk != null) notifier.setDraft(dk, rawText);
            notifier.showToast('该子代理已结束，消息未直达此子代理（原文已保留）：请在主会话重新派发，或打开其他子代理标签');
          }
        }),
      );
      return;
    }
    final cmds = wb.activeCommands[sid] ?? const <String>[];
    final mention = (widget.agentMentionName ?? '').trim();
    final text = mention.isNotEmpty && !_ctrl.text.trimLeft().startsWith(mention) ? '$mention ${_ctrl.text}' : _ctrl.text;
    if (text.trim().isEmpty && cmds.isEmpty && (wb.attachments[sid]?.isEmpty ?? true)) return;
    if (!notifier.hasClient) {
      notifier.showToast('尚未连接 ZiAgent 守护进程');
      return;
    }
    _ctrl.clear();
    _prevCleanVal = '';
    _lastEmpty = true;
    _lastTrimEmpty = true;
    _lastSlash = false;
    _lastShowExpand = false;
    _lastGoalMatch = false;
    setState(() {
      _expanded = false;
      _lastMultiline = false;
      _sendAnimSeq++;
    });
    _closeAllPopovers();
    unawaited(
      notifier
          .submitMessage(
            text,
            cmds: cmds,
            mode: widget.prefs.asyncInputMode,
            sessionId: sid,
          )
          .then((ok) {
        if (!ok && mounted && _effectiveSessionId() == sid) {
          // 发送失败：submitMessage 已把文本/附件恢复到状态草稿，但输入框控制器已被先行清空，
          // 必须回填到控制器用户才看得见（此前只恢复后台草稿，输入框为空 = 用户感知的吞字）。
          final restored = ref.read(workbenchProvider).drafts[sid] ?? '';
          if (_ctrl.text.isEmpty && restored.isNotEmpty) {
            _ctrl.value = TextEditingValue(text: restored, selection: TextSelection.collapsed(offset: restored.length));
          }
          setState(() {});
          _focus.requestFocus();
        }
      }),
    );
  }

  void _applySlashPick(String? sid, _SlashCmdSpec spec, WorkbenchNotifier notifier) {
    // 子代理直达模式下斜杠命令不作用于主会话:忽略(普通文本仍直达子代理)。
    if (widget.focusedAgentId != null) return;
    if (spec.id == 'normal') {
      if (sid != null) {
        notifier.clearActiveCommands(sid);
        if (widget.session?.modes.isNotEmpty == true) {
          notifier.setStrategyMode('normal', true, sessionId: sid);
        }
      }
      _ctrl.clear();
      if (sid != null) notifier.setDraft(sid, '');
    } else if (sid != null) {
      notifier.addActiveCommand(sid, spec.id);
      _ctrl.clear();
      notifier.setDraft(sid, '');
    }
    _prevCleanVal = '';
    _lastEmpty = true;
    _lastTrimEmpty = true;
    _lastSlash = false;
    _lastShowExpand = false;
    _lastGoalMatch = false;
    setState(() => _slashIndex = 0);
  }

  List<_ComposerTag> _collectInlineTags(SessionStateView? s, List<String> activeCmds) {
    final out = <_ComposerTag>[];
    final seen = <String>{};
    for (final cmd in activeCmds) {
      // 代理已融合进全局（Plan/最高档/模型自主），不再有常驻代理胶囊。
      if (cmd == 'swarm') continue;
      if (seen.add(cmd)) {
        out.add((
          id: cmd,
          fromSessionMode: false,
          sessionModeKey: null,
          fromCmd: true,
          isGoalRunning: false,
        ));
      }
    }
    return out;
  }

  void _removeInlineTag(_ComposerTag tag, String? sid, WorkbenchNotifier notifier) {
    if (sid == null) return;
    if (tag.fromCmd) notifier.removeActiveCommand(sid, tag.id);
    if (tag.sessionModeKey != null) {
      notifier.setStrategyMode(tag.id, false, sessionId: sid);
    } else if (tag.isGoalRunning) {
      if (_popover == _ComposerPopover.goal) _closeAllPopovers();
      notifier.clearGoal(sessionId: sid);
    }
  }

  String _tagTooltip(_ComposerTag tag, SessionStateView? s, String lang) {
    final en = lang == 'en';
    if (tag.id == 'plan') {
      return en ? 'Plan mode (read-only) · Click to remove' : '计划模式（只读输出方案）· 点击移除';
    }
    return en ? 'Click to remove /${tag.id}' : '点击移除 /${tag.id}';
  }

  static List<String> collectTagIds(SessionStateView? s, List<String> activeCmds) {
    final seen = <String>{};
    final out = <String>[];
    for (final cmd in activeCmds) {
      if (cmd == 'swarm') continue;
      if (seen.add(cmd)) out.add(cmd);
    }
    return out;
  }

  static double _inlineTagsBlockWidth(List<String> tagIds, String lang, TextScaler textScaler) {
    if (tagIds.isEmpty) return 0.0;
    final pillStyle = ZiTypography.ui(
      fontSize: 13.5,
      height: 1.18,
      fontWeight: FontWeight.w600,
      lang: lang,
    );
    var total = 0.0;
    for (var i = 0; i < tagIds.length; i++) {
      if (i > 0) total += 5.0;
      final label = ziSlashTagLabel(tagIds[i], lang);
      final textW = _layoutWidth(label, pillStyle, textScaler);
      // 7.5*2 padding + 13.8 icon + 4.5 icon gap + subpixel slack
      total += 15.0 + 13.8 + 4.5 + textW + 1.7;
    }
    // 4px gap to editor + 16px slack so hovering inline tag 'x' never forces wrap
    return total + 20.0;
  }

  static ({bool multiline, bool showExpand, bool isDense, double expandedMax, double naturalH}) computeLayout(
    String text,
    double totalW,
    double viewportH, {
    required String modelLabel,
    required List<String> tagIds,
    required String lang,
    required bool isHome,
    required bool wasMultiline,
    required bool wasDense,
    required bool expanded,
    TextScaler textScaler = TextScaler.noScaling,
  }) {
    const collapsedMax = 148.0;
    final expandedMax = math.max(collapsedMax + 80.0, math.min(480.0, viewportH * 0.56));
    final outerH = (isHome ? 14.0 : 10.0) + 2.0;
    const fixedBlock = (26.0 + 5.0) + (24.0 + 2.0) + (4.0 + 26.0) + (10.0 + 5.0);
    final maxModelW = totalW < 480 ? (totalW - 220.0).clamp(24.0, 220.0) : 220.0;
    final modelTextW = math.min(maxModelW, _layoutWidth(modelLabel, ZiTypography.ui(fontSize: 11.8, fontWeight: FontWeight.w500, lang: lang), textScaler));
    final modelBlock = modelTextW + 27.0;
    final rawAvailSingle = totalW - outerH - fixedBlock - modelBlock - 3.0;
    final tagsBlock = _inlineTagsBlockWidth(tagIds, lang, textScaler);
    final availSingle = math.max(0.0, rawAvailSingle - tagsBlock);

    if (text.isEmpty) {
      final squeezeMulti = rawAvailSingle < 96.0;
      return (multiline: squeezeMulti, showExpand: false, isDense: false, expandedMax: expandedMax, naturalH: 34.0);
    }

    final locale = ZiTypography.appLocale(lang);
    const singleFontSize = 13.5;
    const singleLineH = 1.32;
    const multiFontSize = 13.5;
    const multiLineH = 1.45;
    var multiline = text.contains('\n') || rawAvailSingle < 96.0;
    if (!multiline && text.isNotEmpty) {
      // 超长单行粘贴必然溢出行宽：超阈值用字符级宽度估算直接判多行，省去整段 shaping（大文本可达数秒）。
      if (text.length > 512) {
        multiline = text.length * singleFontSize * 0.62 >= availSingle - 4.0;
      } else {
      final singleStyle = ZiTypography.ui(fontSize: singleFontSize, height: singleLineH, lang: lang).copyWith(leadingDistribution: TextLeadingDistribution.even);
      final tp = TextPainter(
        text: TextSpan(text: text, style: singleStyle),
        textDirection: TextDirection.ltr,
        locale: locale,
        maxLines: 1,
        strutStyle: StrutStyle.fromTextStyle(singleStyle, forceStrutHeight: true),
        textScaler: textScaler,
      )..layout(maxWidth: math.max(16.0, availSingle));
      final didExceed = tp.didExceedMaxLines;
      final w = tp.width;
      tp.dispose();
      multiline = didExceed || w >= (wasMultiline ? availSingle - 12.0 : availSingle - 4.0);
      }
    }
    if (!multiline) {
      return (multiline: false, showExpand: false, isDense: false, expandedMax: expandedMax, naturalH: 34.0);
    }

    if (text.length > 512) {
      // 超长文本跳过整段 TextPainter（粘贴瞬间这是拉高卡顿的主因）：
      // 按换行数 + 字符宽度逐段估算行数给出自然高度，框内滚动查看全文。
      final availW = math.max(80.0, totalW - (expanded ? 62.0 : 40.0) - tagsBlock);
      var estLines = 1.0;
      // 按全角/半角分别累计估算宽度：CJK 与代理对约 1em，ASCII 约 0.55em，
      // 比整段 TextPainter 便宜数个数量级（逐键都会走这里）。
      var segW = 0.0;
      void flushSeg() {
        estLines += math.max(0.0, (segW - availW) / availW);
        segW = 0;
      }
      for (final cu in text.codeUnits) {
        if (cu == 10) {
          flushSeg();
          estLines += 1.0;
        } else if (cu >= 0xD800) {
          segW += multiFontSize * 0.5;
        } else if ((cu >= 0x1100 && cu <= 0x11FF) || (cu >= 0x2E80 && cu <= 0xA4CF) || (cu >= 0xAC00 && cu <= 0xD7A3) || (cu >= 0xF900 && cu <= 0xFAFF) || (cu >= 0xFE30 && cu <= 0xFE6F) || (cu >= 0xFF00 && cu <= 0xFF60) || (cu >= 0xFFE0 && cu <= 0xFFE6)) {
          segW += multiFontSize;
        } else {
          segW += multiFontSize * 0.55;
        }
      }
      flushSeg();
      final estH = (estLines * multiFontSize * multiLineH + 10.0).clamp(34.0, expandedMax);
      return (multiline: true, showExpand: estH > collapsedMax + 2.0, isDense: false, expandedMax: expandedMax, naturalH: estH);
    }

    double measureMultiH(bool withExpandPad) {
      final multiStyle = ZiTypography.ui(fontSize: multiFontSize, height: multiLineH, lang: lang).copyWith(leadingDistribution: TextLeadingDistribution.even);
      final tp = TextPainter(
        text: TextSpan(text: text, style: multiStyle),
        textDirection: TextDirection.ltr,
        locale: locale,
        strutStyle: StrutStyle.fromTextStyle(multiStyle, forceStrutHeight: true),
        textScaler: textScaler,
      )..layout(maxWidth: math.max(80.0, totalW - (withExpandPad ? 62.0 : 40.0) - tagsBlock));
      final h = tp.height + 10.0;
      tp.dispose();
      return h;
    }

    final naturalH = measureMultiH(expanded);
    final allowExpanded = expanded && naturalH > collapsedMax - 12.0;
    final showExpand = allowExpanded || naturalH > collapsedMax + 2.0;
    final finalNaturalH = naturalH;
    return (multiline: true, showExpand: showExpand, isDense: false, expandedMax: expandedMax, naturalH: finalNaturalH);
  }

  static double _layoutWidth(String text, TextStyle style, TextScaler textScaler) {
    final tp = TextPainter(
      text: TextSpan(text: text, style: style),
      textDirection: TextDirection.ltr,
      maxLines: 1,
      textScaler: textScaler,
    )..layout();
    final w = tp.width;
    tp.dispose();
    return w;
  }

  ({bool multiline, bool showExpand, bool isDense, double expandedMax, double naturalH}) _layoutMemoized(
    String text,
    double totalW,
    double viewportH, {
    required String modelLabel,
    required List<_ComposerTag> tags,
    required String lang,
    TextScaler textScaler = TextScaler.noScaling,
  }) {
    final tagIds = [for (final t in tags) t.id];
    final key = '${text.length}:${text.hashCode}:$totalW:$viewportH:$modelLabel:${tagIds.join(',')}:$lang:${textScaler.scale(1)}:$_expanded:$_lastMultiline:$_wasDense';
    final cached = _layoutMemo;
    if (_layoutMemoKey == key && cached != null) return cached;
    final res = computeLayout(
      text,
      totalW,
      viewportH,
      modelLabel: modelLabel,
      tagIds: tagIds,
      lang: lang,
      isHome: widget.isHome,
      wasMultiline: _lastMultiline,
      wasDense: _wasDense,
      expanded: _expanded,
      textScaler: textScaler,
    );
    _layoutMemoKey = key;
    _layoutMemo = res;
    return res;
  }

  ({bool multiline, bool showExpand, bool isDense, double expandedMax, double naturalH}) _measureComposerLayout(
    String text,
    double totalW,
    double viewportH, {
    required String modelLabel,
    required List<_ComposerTag> tags,
    required String lang,
    TextScaler textScaler = TextScaler.noScaling,
  }) {
    final res = _layoutMemoized(
      text,
      totalW,
      viewportH,
      modelLabel: modelLabel,
      tags: tags,
      lang: lang,
      textScaler: textScaler,
    );
    _lastMultiline = res.multiline;
    _wasDense = res.isDense;
    return res;
  }

  @override
  Widget build(BuildContext context) {
    final sid = widget.sessionId ??
        widget.session?.sessionId ??
        ref.watch(workbenchProvider.select((s) => s.activeSessionId));
    final activeCmds = ref.watch(
      workbenchProvider.select((s) => sid != null ? (s.activeCommands[sid] ?? const <String>[]) : const <String>[]),
    );
    final atts = ref.watch(
      workbenchProvider.select((s) => sid != null ? (s.attachments[sid] ?? const <PendingLocalAttachment>[]) : const <PendingLocalAttachment>[]),
    );
    final settingsOpen = ref.watch(workbenchProvider.select((s) => s.settingsOpen));
    final draftKey = _draftKey();
    ref.listen<String>(
      workbenchProvider.select((s) => draftKey != null ? (s.drafts[draftKey] ?? '') : ''),
      (_, nextDraft) {
        // 本地输入已同步进入状态；远端只更新值，不抢走其他窗格的焦点。
        if (_ctrl.text != nextDraft) {
          _ctrl.value = TextEditingValue(
            text: nextDraft,
            selection: TextSelection.collapsed(offset: nextDraft.length),
          );
          _prevCleanVal = nextDraft;
          _lastEmpty = nextDraft.isEmpty;
          _lastTrimEmpty = nextDraft.trim().isEmpty;
          _lastSlash = nextDraft.startsWith('/') && !nextDraft.contains(_whitespaceRe);
          _lastGoalMatch = _goalTokenRe.hasMatch(nextDraft.trim());
          if (mounted) {
            setState(() {
              _slashIndex = 0;
              if (nextDraft.isEmpty) _expanded = false;
            });
          }
        }
      },
    );
    _syncDraft(draftKey, draftKey != null ? (ref.read(workbenchProvider).drafts[draftKey] ?? '') : '', settingsOpen);
    final notifier = ref.read(workbenchProvider.notifier);
    final s = widget.session;
    final defaultModel = ref.watch(workbenchProvider.select((w) => w.defaultModel));
    final defaultCatalog = ref.watch(workbenchProvider.select((w) => w.defaultModelCatalog));
    ref.watch(workbenchProvider.select((w) => w.defaultProviders));
    ref.watch(workbenchProvider.select((w) => w.modelCatalogRevision));
    final effectiveModel = (s?.model.trim().isNotEmpty == true) ? s!.model : defaultModel;
    final effectiveCatalog = (s != null && s.modelCatalog.isNotEmpty) ? s.modelCatalog : defaultCatalog;
    final p = widget.palette;
    final lang = widget.prefs.language;

    final tags = _collectInlineTags(s, activeCmds);
    final activeIds = {for (final t in tags) t.id};
    final hasNonNormalTag = tags.any((t) => t.id != 'normal');

    final showSlash = _ctrl.text.startsWith('/') && !_ctrl.text.contains(_whitespaceRe);
    final slashMatches = showSlash
        ? _slashCommands.where((c) {
            if (c.id != 'normal' && activeIds.contains(c.id)) return false;
            if (hasNonNormalTag && !c.combinable) return false;
            return '/${c.id}'.startsWith(_ctrl.text.toLowerCase());
          }).toList()
        : const <_SlashCmdSpec>[];

    final canSend = _ctrl.text.trim().isNotEmpty || activeCmds.isNotEmpty || atts.isNotEmpty;
    final busy = s?.busy == true;
    final isGoalActive = activeIds.contains('goal') || _goalTokenRe.hasMatch(_ctrl.text.trim());
    final leftActive = _popover == _ComposerPopover.add ||
        (_popover == _ComposerPopover.goal && s?.goal != null && sid != null) ||
        slashMatches.isNotEmpty;
    final rightActive = _popover == _ComposerPopover.model || _popover == _ComposerPopover.context;

    return TapRegion(
      groupId: _tapGroup,
      onTapOutside: (_) => _closeAllPopovers(),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          LayoutBuilder(
            builder: (context, box) {
              final viewportH = MediaQuery.sizeOf(context).height;
              final textScaler = MediaQuery.textScalerOf(context);
              final modelLabel = _shortModelName(effectiveModel, catalog: effectiveCatalog, modelReference: s?.modelReference);
              _lastBoxW = box.maxWidth;
              _lastViewportH = viewportH;
              _lastModelLabel = modelLabel;
              _lastLang = lang;
              _lastTextScaler = textScaler;
              final metrics = _measureComposerLayout(
                _ctrl.text,
                box.maxWidth,
                viewportH,
                modelLabel: modelLabel,
                tags: tags,
                lang: lang,
                textScaler: textScaler,
              );
              _lastShowExpand = metrics.showExpand;
              final multiline = metrics.multiline;
              if (!multiline && _expanded) {
                WidgetsBinding.instance.addPostFrameCallback((_) {
                  if (mounted && _expanded) setState(() => _expanded = false);
                });
              }
              final hasHeaderStrip = atts.isNotEmpty;
              final outerPadding = (multiline || hasHeaderStrip)
                  ? EdgeInsets.zero
                  : (widget.isHome ? const EdgeInsets.fromLTRB(7, 5, 7, 5) : const EdgeInsets.fromLTRB(5, 4, 5, 4));
              final targetRadius = (multiline || hasHeaderStrip) ? 20.0 : 24.0;

              final composerCard = CompositedTransformTarget(
                link: _composerLink,
                child: TweenAnimationBuilder<double>(
                  tween: Tween<double>(end: targetRadius),
                  duration: const Duration(milliseconds: 220),
                  curve: ZiMotion.out,
                  builder: (_, animRadius, glassChild) => ZiGlassPanel.fromPrefs(
                    palette: p,
                    prefs: widget.prefs,
                    layer: ZiGlassLayer.composer,
                    radius: animRadius,
                    elevated: true,
                    padding: EdgeInsets.zero,
                    child: glassChild!,
                  ),
                  child: _ComposerSpringSurface(
                    child: Padding(
                      padding: outerPadding,
                      child: Focus(
                        onKeyEvent: (_, event) => _handleKeyEvent(event, slashMatches, sid, tags, notifier),
                        child: _buildComposerInner(
                          multiline: multiline,
                          showExpand: metrics.showExpand,
                          isDense: metrics.isDense,
                          expandedMax: metrics.expandedMax,
                          maxModelWidth: box.maxWidth < 480 ? (box.maxWidth - 220.0).clamp(24.0, 220.0) : 220.0,
                          availWidth: box.maxWidth,
                          isGoal: isGoalActive,
                          tags: tags,
                          atts: atts,
                          sid: sid,
                          s: s,
                          effectiveModel: effectiveModel,
                          p: p,
                          lang: lang,
                          busy: busy,
                          canSend: canSend,
                          notifier: notifier,
                        ),
                      ),
                    ),
                  ),
                ),
              );

              return ZiAnchoredPopover(
                isOpen: leftActive,
                link: _composerLink,
                attachTarget: false,
                tapGroupId: _tapGroup,
                wrapOuterTapRegion: false,
                targetAnchor: Alignment.topLeft,
                followerAnchor: Alignment.bottomLeft,
                offset: const Offset(0, -10),
                initialOffset: const Offset(-4, 6),
                popoverBuilder: (_) => switch (_popover) {
                  _ComposerPopover.add => _buildAddFlyout(s, sid, p),
                  _ComposerPopover.goal when s?.goal != null && sid != null => _buildGoalPopover(s!.goal!, sid, p),
                  _ => _buildSlashPopover(slashMatches, sid, p, notifier),
                },
                child: ZiAnchoredPopover(
                  isOpen: rightActive,
                  link: _composerLink,
                  attachTarget: false,
                  tapGroupId: _tapGroup,
                  wrapOuterTapRegion: false,
                  barrierDismissible: _popover == _ComposerPopover.model || (_popover == _ComposerPopover.context && _contextPinned),
                  onBarrierTap: _closeAllPopovers,
                  targetAnchor: Alignment.topRight,
                  followerAnchor: Alignment.bottomRight,
                  offset: const Offset(4, -10),
                  initialOffset: const Offset(6, 8),
                  popoverBuilder: (_) => _popover == _ComposerPopover.model
                      ? _buildModelPopover(s, effectiveModel, effectiveCatalog, p)
                      : _buildContextPopover(s, effectiveModel, effectiveCatalog, p),
                  child: composerCard,
                ),
              );
            },
          ),
        ],
      ),
    );
  }

  KeyEventResult _handleKeyEvent(
    KeyEvent event,
    List<_SlashCmdSpec> slashMatches,
    String? sid,
    List<_ComposerTag> tags,
    WorkbenchNotifier notifier,
  ) {
    if (event is! KeyDownEvent) return KeyEventResult.ignored;
    if (!_windowFocused) _ensureEditorFocus();
    final ctrlDown = HardwareKeyboard.instance.isControlPressed;
    final composing = _ctrl.value.composing.isValid && !_ctrl.value.composing.isCollapsed;
    if (ctrlDown && event.logicalKey == LogicalKeyboardKey.keyV) {
      unawaited(_pasteFromClipboard());
      return KeyEventResult.handled;
    }
    if (slashMatches.isNotEmpty) {
      if (event.logicalKey == LogicalKeyboardKey.arrowDown) {
        setState(() => _slashIndex = (_slashIndex + 1) % slashMatches.length);
        return KeyEventResult.handled;
      }
      if (event.logicalKey == LogicalKeyboardKey.arrowUp) {
        setState(() => _slashIndex = (_slashIndex - 1 + slashMatches.length) % slashMatches.length);
        return KeyEventResult.handled;
      }
      if (!composing &&
          (event.logicalKey == LogicalKeyboardKey.tab ||
              event.logicalKey == LogicalKeyboardKey.enter ||
              event.logicalKey == LogicalKeyboardKey.numpadEnter)) {
        final pick = slashMatches[_slashIndex % slashMatches.length];
        _applySlashPick(sid, pick, notifier);
        return KeyEventResult.handled;
      }
      if (event.logicalKey == LogicalKeyboardKey.escape) {
        if (widget.session?.busy == true && sid != null) {
          notifier.cancelActiveTurn(sessionId: sid);
          return KeyEventResult.handled;
        }
        _ctrl.clear();
        return KeyEventResult.handled;
      }
    }
    if (event.logicalKey == LogicalKeyboardKey.escape) {
      if (_popover != _ComposerPopover.none) {
        _closeAllPopovers();
        return KeyEventResult.handled;
      }
      if (widget.session?.busy == true && sid != null) {
        notifier.cancelActiveTurn(sessionId: sid);
        return KeyEventResult.handled;
      }
      _closeAllPopovers();
      return KeyEventResult.handled;
    }
    if (event.logicalKey == LogicalKeyboardKey.backspace && _ctrl.text.isEmpty && sid != null) {
      final removable = tags.where((t) => t.fromCmd || t.sessionModeKey != null).toList();
      if (removable.isNotEmpty) {
        _removeInlineTag(removable.last, sid, notifier);
        return KeyEventResult.handled;
      }
    }
    switch (ziClassifyEnterKeyEvent(event, _ctrl.value, widget.prefs)) {
      case ZiEnterKeyAction.submit:
        _submit();
        return KeyEventResult.handled;
      case ZiEnterKeyAction.insertNewline:
        final st = _editorKey.currentState;
        if (st != null && st.mounted) {
          final v = _ctrl.value;
          final sel = v.selection;
          final start = sel.isValid ? sel.start.clamp(0, v.text.length) : v.text.length;
          final end = sel.isValid ? sel.end.clamp(0, v.text.length) : v.text.length;
          st.userUpdateTextEditingValue(
            TextEditingValue(
              text: v.text.replaceRange(start, end, '\n'),
              selection: TextSelection.collapsed(offset: start + 1),
            ),
            SelectionChangedCause.keyboard,
          );
        } else {
          ziInsertNewlineInController(_ctrl);
        }
        if (sid != null) {
          notifier.setDraft(_draftKey() ?? sid, _ctrl.text);
        }
        setState(() => _slashIndex = 0);
        return KeyEventResult.handled;
      case ZiEnterKeyAction.ignore:
        return KeyEventResult.ignored;
    }
  }

  Widget _buildInlineTag(
    _ComposerTag tag,
    String? sid,
    SessionStateView? s,
    ZiDesignPalette p,
    String lang,
    WorkbenchNotifier notifier, {
    bool compactInline = false,
  }) {
    final label = ziSlashTagLabel(tag.id, lang);
    final tooltip = _tagTooltip(tag, s, lang);
    return _InlineSlashTag(
      key: ValueKey('mode-tag-${tag.id}'),
      icon: _cmdIcon(tag.id),
      label: label,
      tooltip: tooltip,
      palette: p,
      lang: lang,
      compactInline: compactInline,
      onTap: tag.isGoalRunning
          ? () => _togglePopover(_ComposerPopover.goal)
          : () {
              _removeInlineTag(tag, sid, notifier);
              _focus.requestFocus();
            },
      onRemove: () {
        _removeInlineTag(tag, sid, notifier);
        _focus.requestFocus();
      },
    );
  }

  Widget _buildComposerInner({
    required bool multiline,
    required bool showExpand,
    required bool isDense,
    required double expandedMax,
    required double maxModelWidth,
    required double availWidth,
    required bool isGoal,
    required List<_ComposerTag> tags,
    required List<PendingLocalAttachment> atts,
    required String? sid,
    required SessionStateView? s,
    required String effectiveModel,
    required ZiDesignPalette p,
    required String lang,
    required bool busy,
    required bool canSend,
    required WorkbenchNotifier notifier,
  }) {
    final addBtn = _ComposerAddButton(
      open: _popover == _ComposerPopover.add,
      palette: p,
      onTap: () => _togglePopover(_ComposerPopover.add),
    );

    final pillWidgets = <Widget>[
      for (final tag in tags) _buildInlineTag(tag, sid, s, p, lang, notifier, compactInline: !multiline),
    ];
    final Widget? cmdPills = pillWidgets.isEmpty
        ? null
        : Row(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.center,
            children: [
              for (var i = 0; i < pillWidgets.length; i++) ...[
                if (i > 0) const SizedBox(width: 5),
                pillWidgets[i],
              ],
            ],
          );
    // 标签挂到控制器 span 首位:随正文同段渲染,编辑区保持满宽,不再行外拼排。
    _ctrl.tagSpan = cmdPills;
    _scheduleSentinelSync();

    final endActions = SizedBox(
      height: 34,
      child: Row(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.center,
        children: [
          _ContextRingButton(
            session: s,
            palette: p,
            active: _popover == _ComposerPopover.context,
            onHoverEnter: _onContextHoverEnter,
            onHoverExit: _onContextHoverLeave,
            onTap: () {
              if (_popover == _ComposerPopover.context && _contextPinned) {
                _closeAllPopovers();
              } else {
                setState(() {
                  _contextCloseTimer?.cancel();
                  _popover = _ComposerPopover.context;
                  _modelCatalogView = false;
                  _contextPinned = true;
                });
              }
            },
          ),
          const SizedBox(width: 2),
          _ModelTriggerButton(
            modelName: _shortModelName(
              effectiveModel,
              catalog: ref.read(workbenchProvider).effectiveCatalogFor(s),
              modelReference: s?.modelReference,
            ),
            palette: p,
            active: _popover == _ComposerPopover.model,
            maxLabelWidth: maxModelWidth,
            onTap: () => _togglePopover(_ComposerPopover.model),
          ),
          const SizedBox(width: 4),
          _SendOrStopButton(
            stopMode: busy && !canSend,
            isGoal: isGoal,
            enabled: busy || canSend,
            sendAnimSeq: _sendAnimSeq,
            palette: p,
            onTap: (busy && !canSend) ? () => notifier.cancelActiveTurn(sessionId: sid) : _submit,
          ),
        ],
      ),
    );

    const editorFontSize = 13.5;
    final editorLineH = multiline ? 1.45 : 1.32;
    final editorPad = multiline
        ? EdgeInsets.fromLTRB(12, 8, showExpand ? 34 : 12, 1)
        : (cmdPills != null ? const EdgeInsets.fromLTRB(4, 0, 5, 0) : const EdgeInsets.symmetric(horizontal: 6));
    // 空文本时占位文字须让过行首标签宽度,避免与标签重叠(编辑器本体padding不变)。
    final placeholderPad = cmdPills == null
        ? editorPad
        : editorPad.add(EdgeInsets.only(left: _inlineTagsBlockWidth([for (final t in tags) t.id], lang, MediaQuery.textScalerOf(context)) + 4));
    final editorStyle = ZiTypography.ui(fontSize: editorFontSize, height: editorLineH, color: p.ink, lang: lang).copyWith(
      leadingDistribution: TextLeadingDistribution.even,
      fontWeight: FontWeight.w500,
    );
    final editorStrut = StrutStyle.fromTextStyle(editorStyle, forceStrutHeight: true);
    final editorLocale = ZiTypography.appLocale(lang);
    final maxEditorH = multiline ? ((_expanded && showExpand) ? expandedMax : 148.0) : 34.0;

    final editorField = ConstrainedBox(
      constraints: BoxConstraints(minHeight: 34, maxHeight: maxEditorH),
      child: Stack(
        alignment: multiline ? Alignment.topLeft : Alignment.centerLeft,
        children: [
          if (_ctrl.text.isEmpty)
            Positioned.fill(
              child: IgnorePointer(
                child: Padding(
                  padding: placeholderPad,
                  child: Align(
                    alignment: multiline ? Alignment.topLeft : Alignment.centerLeft,
                    child: Text(
                      busy
                          ? ZiStrings.tr(lang, widget.prefs.asyncInputMode == 'queue' ? 'composer.placeholderQueue' : 'composer.placeholderSteer')
                          : ZiStrings.tr(lang, 'composer.placeholder'),
                      maxLines: 1, overflow: TextOverflow.ellipsis, strutStyle: editorStrut, style: editorStyle.copyWith(color: p.muted.withValues(alpha: 0.80)),
                    ),
                  ),
                ),
              ),
            ),
          RepaintBoundary(
            child: ZiInteractiveEditableText(
              editableKey: _editorKey,
              controller: _ctrl,
              focusNode: _focus,
              maxLines: null,
              keyboardType: TextInputType.multiline,
              textInputAction: TextInputAction.newline,
              style: editorStyle,
              locale: editorLocale,
              strutStyle: editorStrut,
              showCursor: _windowFocused,
              cursorWidth: 2.0,
              cursorRadius: const Radius.circular(1.0),
              paintCursorAboveText: true,
              cursorColor: p.brand,
              backgroundCursorColor: p.brandSoft,
              onBeforeInteract: _ensureEditorFocus,
              onCustomPaste: () async {
                final handled = await _handleClipboardPaste(fastText: true);
                if (!handled && mounted) {
                  final st = _editorKey.currentState;
                  if (st != null && st.mounted) {
                    await st.pasteText(SelectionChangedCause.toolbar);
                  }
                }
              },
              containerBuilder: (_, editable) => ConstrainedBox(
                constraints: BoxConstraints(minHeight: 34),
                child: Align(
                  alignment: multiline ? Alignment.topLeft : Alignment.centerLeft,
                  heightFactor: 1.0,
                  child: SingleChildScrollView(
                    padding: editorPad,
                    physics: multiline ? null : const NeverScrollableScrollPhysics(),
                    child: editable,
                  ),
                ),
              ),
              onChanged: (val) {
                if (!_windowFocused) _ensureEditorFocus();
                // value 首字符是标签占位符(与段落索引对齐),业务逻辑一律用剥离后的纯文本。
                final hasSentinel = val.startsWith(_TagSpanController.sentinel);
                final cleanVal = hasSentinel ? val.substring(1) : val;
                final composingNow = _ctrl.value.composing.isValid && !_ctrl.value.composing.isCollapsed;
                // 先算高度立刻请求重建：框体长高不被后面的收纳/标签扫描拖住（长文本门槛逻辑不动）。
                final earlyLayout = _layoutMemoized(cleanVal, _lastBoxW, _lastViewportH, modelLabel: _lastModelLabel, tags: tags, lang: _lastLang, textScaler: _lastTextScaler);
                if (!composingNow && earlyLayout.multiline != _lastMultiline) setState(() => _slashIndex = 0);
                if (!hasSentinel && tags.isNotEmpty && !_sentinelSyncPending && sid != null && !composingNow) {
                  // 光标在标签后退格删掉了占位符:同步删最后一个标签(与空文本退格删标签语义一致)。
                  _removeInlineTag(tags.last, sid, notifier);
                }
                if (cleanVal.startsWith('/') && _popover != _ComposerPopover.none) {
                  _closeAllPopovers();
                }
                // 全路径大段插入收纳（工具栏粘贴/拖放/输入法/远程均经此变更入口）：达阈值即把插入段摘为附件。
                if (!_divertingLongInsert && !composingNow && sid != null && cleanVal.length >= ziPastedLongTextThreshold) {
                  final diverted = _tryDivertLongInsert(cleanVal, hasSentinel);
                  if (diverted != null) {
                    notifier.addAttachments(sid, [PendingLocalAttachment.pastedText(diverted)]);
                    if (mounted) notifier.showToast('已将粘贴的长文本收纳为附件');
                    notifier.setDraft(_draftKey() ?? sid, _ctrl.text);
                    _prevCleanVal = cleanVal;
                    return;
                  }
                }
                if (sid != null) {
                  final hasSingleCmd = (ref.read(workbenchProvider).activeCommands[sid] ?? const <String>[]) 
                      .any((c) => !ziIsCombinableSlash(c));
                  final stripped = ziStripLeadingSlashTags(cleanVal, allowControlCommand: !hasSingleCmd);
                  if (stripped.cmds.isNotEmpty && !composingNow) {
                    for (final c in stripped.cmds) {
                      if (c == 'normal') {
                        notifier.clearActiveCommands(sid);
                        if (s?.modes.isNotEmpty == true) {
                          notifier.setStrategyMode('normal', true, sessionId: sid);
                        }
                      } else {
                        notifier.addActiveCommand(sid, c);
                      }
                    }
                    _ctrl.value = TextEditingValue(text: stripped.rest, selection: TextSelection.collapsed(offset: stripped.rest.length));
                    notifier.setDraft(_draftKey() ?? sid, stripped.rest);
                    _lastEmpty = stripped.rest.isEmpty;
                    _lastTrimEmpty = stripped.rest.trim().isEmpty;
                    _lastSlash = stripped.rest.startsWith('/') && !stripped.rest.contains(_whitespaceRe);
                    _lastGoalMatch = _goalTokenRe.hasMatch(stripped.rest.trim());
                    _prevCleanVal = stripped.rest;
                    setState(() => _slashIndex = 0);
                    return;
                  }
                  notifier.setDraft(_draftKey() ?? sid, cleanVal);
                  if (!cleanVal.startsWith('/') && cleanVal.trim().isNotEmpty) {
                    notifier.preconnectModel(sid);
                  }
                }
                final nowEmpty = cleanVal.isEmpty;
                final nowTrimEmpty = cleanVal.length <= 4096 ? cleanVal.trim().isEmpty : _isAllComposerWhitespace(cleanVal);
                final nowSlash = cleanVal.startsWith('/') && !cleanVal.contains(' ') && !cleanVal.contains('\n') && !cleanVal.contains('\t') && !cleanVal.contains('\r');
                final nowGoal = _goalTokenRe.hasMatch(cleanVal);
                final nextLayout = _layoutMemoized(
                  cleanVal,
                  _lastBoxW,
                  _lastViewportH,
                  modelLabel: _lastModelLabel,
                  tags: tags,
                  lang: _lastLang,
                  textScaler: _lastTextScaler,
                );
                final needsRebuild = nowEmpty != _lastEmpty ||
                    nowTrimEmpty != _lastTrimEmpty ||
                    nowSlash ||
                    _lastSlash ||
                    nowGoal != _lastGoalMatch ||
                    nextLayout.multiline != _lastMultiline ||
                    nextLayout.showExpand != _lastShowExpand ||
                    nextLayout.isDense != _wasDense ||
                    (nowEmpty && _expanded);
                _lastEmpty = nowEmpty;
                _lastTrimEmpty = nowTrimEmpty;
                _lastSlash = nowSlash;
                _lastGoalMatch = nowGoal;
                _prevCleanVal = cleanVal;
                if (!composingNow && _ctrl.tagSpan != null) _scheduleSentinelSync();
                if (needsRebuild) {
                  setState(() {
                    _slashIndex = 0;
                    if (nowEmpty) _expanded = false;
                  });
                }
              },
            ),
          ),
          if (multiline && showExpand)
            Positioned(
              right: 8,
              top: 6,
              child: ZiCrossfadeEntrance(
                offsetY: 0,
                duration: const Duration(milliseconds: 150),
                child: ZiIconButton(
                  icon: _expanded ? 'composer-collapse' : 'composer-expand',
                  size: 24,
                  iconSize: 13,
                  radius: 7,
                  idleBackground: p.surface.withValues(alpha: 0.55),
                  palette: p,
                  onTap: () => setState(() => _expanded = !_expanded),
                ),
              ),
            ),
        ],
      ),
    );

    final Widget endActionsBar = availWidth < 240.0
        ? ConstrainedBox(
            constraints: BoxConstraints(maxWidth: math.max(0.0, availWidth - (multiline ? 48.0 : 88.0))),
            child: FittedBox(fit: BoxFit.scaleDown, alignment: Alignment.centerRight, child: endActions),
          )
        : endActions;

    final Widget? attachmentStrip = (atts.isNotEmpty && sid != null)
        ? Padding(
            padding: EdgeInsets.fromLTRB(10, 9, 10, multiline ? 4 : 5),
            child: _buildAttachmentShelf(sid, atts, p),
          )
        : null;
    if (multiline) {
      // 标签不再单独占一行:与加号、编辑器同处首行内联呈现,随输入一起折行。
      return Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          ?attachmentStrip,
          editorField,
          Padding(
            padding: const EdgeInsets.fromLTRB(8, 1, 7, 5),
            child: SizedBox(
              height: 34,
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.center,
                // 加号固定在底部行左侧(与单行布局一致),不漂到文本行。
                children: [SizedBox(height: 34, child: Center(child: addBtn)), const Spacer(), endActionsBar],
              ),
            ),
          ),
        ],
      );
    }

    final singleRow = SizedBox(
      height: 34,
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.center,
        children: [
          SizedBox(height: 34, child: Center(child: addBtn)),
          const SizedBox(width: 5),
          Expanded(child: editorField),
          const SizedBox(width: 5),
          endActionsBar,
        ],
      ),
    );
    if (attachmentStrip == null) return singleRow;
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        attachmentStrip,
        Padding(
          padding: const EdgeInsets.fromLTRB(6, 2, 6, 5),
          child: singleRow,
        ),
      ],
    );
  }

  Widget _buildAttachmentShelf(String sid, List<PendingLocalAttachment> atts, ZiDesignPalette p) {
    final notifier = ref.read(workbenchProvider.notifier);
    final imgIds = [for (final a in atts) if (a.kind == 'image' && a.imageBytes != null) a.id];
    // 多附件折行自适应（最多三行，超出在货架内纵向滚动），不再横向溢出看不见。
    return ConstrainedBox(
      constraints: const BoxConstraints(maxHeight: 284),
      child: SingleChildScrollView(
        clipBehavior: Clip.none,
        child: Wrap(
          spacing: 8,
          runSpacing: 8,
          children: [
            for (var i = 0; i < atts.length; i++)
              ZiCrossfadeEntrance(
                key: ValueKey('att-${atts[i].id}'),
                offsetY: 4,
                duration: const Duration(milliseconds: 160),
                child: atts[i].kind == 'image' && atts[i].imageBytes != null
                    ? _ImageAttachmentThumb(
                        att: atts[i],
                        palette: p,
                        lang: widget.prefs.language,
                        orderIndex: imgIds.indexOf(atts[i].id) + 1,
                        totalImages: imgIds.length,
                        onRemove: () => notifier.removeAttachment(sid, atts[i].id),
                      )
                    : _FileAttachmentChip(att: atts[i], palette: p, lang: widget.prefs.language, onRemove: () => notifier.removeAttachment(sid, atts[i].id)),
              ),
          ],
        ),
      ),
    );
  }



  ZiGlassPanel _popoverBox(ZiDesignPalette p, {required double width, double radius = 15, EdgeInsetsGeometry padding = const EdgeInsets.all(5), required Widget child}) =>
      ZiGlassPanel.fromPrefs(palette: p, prefs: widget.prefs, layer: ZiGlassLayer.popover, radius: radius, elevated: true, padding: padding, child: SizedBox(width: width, child: child));

  void _updateState(VoidCallback fn) => setState(fn);

  String _shortModelName(String? raw, {List<ModelCatalogEntry> catalog = const [], String? modelReference}) {
    final target = (modelReference != null && modelReference.trim().isNotEmpty) ? modelReference.trim() : (raw ?? '').trim();
    if (target.isEmpty) return '选择模型';
    final resolved = ziResolveCatalogEntry(catalog, target);
    if (resolved != null) { final label = resolved.preferredLabel; return label.length > 28 ? '${label.substring(0, 27)}…' : label; }
    final fallback = (raw ?? '').trim(), short = ziShortModelId(fallback.isNotEmpty ? fallback : target), s = short.isNotEmpty ? short : target;
    return s.length > 28 ? '${s.substring(0, 27)}…' : s;
  }
}

/// 输入栏底部状态行（独立于输入栏本体，由外层决定宽度边界）：
/// 会话视图下以整个内容区左右为界，首页只居中呈现工作目录。
/// 费用数据依赖用量报告，挂载时与每轮结束时主动刷新（报告原只在打开用量设置页时加载）。
class ZiComposerStatusRow extends ConsumerStatefulWidget {
  const ZiComposerStatusRow({super.key, required this.palette, required this.prefs, this.sessionId, this.isHome = false, this.focusedAgentId});

  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final String? sessionId;
  final String? focusedAgentId;
  final bool isHome;

  @override
  ConsumerState<ZiComposerStatusRow> createState() => _ZiComposerStatusRowState();
}

class _ZiComposerStatusRowState extends ConsumerState<ZiComposerStatusRow> {
  String? _draggingTelemetryId;
  ProviderSubscription<bool?>? _busySub;

  String? get _sid => widget.sessionId ?? ref.read(workbenchProvider).activeSessionId;

  @override
  void initState() {
    super.initState();
    _subscribeBusy();
    if (widget.prefs.showBottomBar && widget.prefs.showBottomCost && !widget.isHome) {
      WidgetsBinding.instance.addPostFrameCallback((_) => _refreshCost());
    }
  }

  void _subscribeBusy() {
    final sid = _sid;
    _busySub = ref.listenManual<bool?>(
      workbenchProvider.select((s) {
        final a = sid != null ? s.sessions[sid] : s.activeSession;
        return a?.busy;
      }),
      (prev, next) {
        if (prev == true && next == false) _refreshCost();
      },
    );
  }

  @override
  void didUpdateWidget(covariant ZiComposerStatusRow oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.sessionId != widget.sessionId) {
      _busySub?.close();
      _subscribeBusy();
    }
  }

  @override
  void dispose() {
    _busySub?.close();
    super.dispose();
  }

  void _refreshCost() {
    if (!mounted || !widget.prefs.showBottomCost) return;
    if (ref.read(workbenchProvider).usageLoading) return;
    unawaited(ref.read(workbenchProvider.notifier).refreshUsage());
  }

  Future<void> _pickWorkdir(String currentDir, ZiDesignPalette p) async {
    final picked = await ziPickBackendDirectory(context, ref, initialDirectory: currentDir, palette: p, prefs: widget.prefs);
    if (!mounted || picked == null || picked.trim().isEmpty) return;
    final dir = picked.trim();
    await ref.read(workbenchProvider.notifier).setDefaultWorkspace(dir);
    if (!mounted) return;
    ref.read(workbenchProvider.notifier).showToast(ZiStrings.tr(widget.prefs.language, 'telemetry.workdirPicked', {'dir': dir}));
  }

  /// 首页（新对话）专用：输入栏正下方居中呈现工作目录，点击选择新对话的开启目录。
  Widget _buildHomeWorkdirRow(String workspace, ZiDesignPalette p) {
    if (!widget.prefs.showBottomWorkdir) return const SizedBox.shrink();
    final dir = workspace.isNotEmpty ? workspace : Directory.current.path;
    final lang = widget.prefs.language;
    final quietMuted = p.muted.withValues(alpha: 0.72);
    final valueInk = p.ink.withValues(alpha: 0.85);
    return Padding(
      padding: const EdgeInsets.only(top: 8),
      child: Center(
        child: ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 520),
          child: ZiHoverTooltip(
            tooltip: ZiStrings.tr(lang, 'telemetry.workdirTooltip', {'dir': dir}),
            palette: p,
            onTap: () => unawaited(_pickWorkdir(dir, p)),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                ZiIcon('folder', size: 12.0, color: quietMuted),
                const SizedBox(width: 5),
                Flexible(child: Text(dir, maxLines: 1, overflow: TextOverflow.ellipsis, style: ZiTypography.mono(fontSize: 11.0, color: valueInk, lang: lang))),
              ],
            ),
          ),
        ),
      ),
    );
  }

  Widget _buildTelemetryRow(String workspace, SessionStateView? s, ZiDesignPalette p, (double?, String?) sessionCost, {required bool hasReport, SubagentView? sub}) {
    final dir = workspace.isNotEmpty ? workspace : Directory.current.path;
    final cache = sub?.cacheHitPercent ?? s?.cacheHitPercent;
    final tps = sub?.tokensPerSecond ?? s?.tokensPerSecond;
    final (costValue, costCurrency) = sessionCost;
    final lang = widget.prefs.language;
    final en = lang == 'en';
    final quietMuted = p.muted.withValues(alpha: 0.72);
    final valueInk = p.ink.withValues(alpha: 0.85);
    final isBotChat = s?.sessionId != null && ref.read(workbenchProvider).botForSession(s!.sessionId) != null;
    final isBusy = (sub?.busy ?? s?.busy) == true;

    Widget statChip(String tooltip, String icon, Color iconColor, Widget valueWidget, {double? maxWidth, VoidCallback? onTap}) {
      final row = Row(mainAxisSize: MainAxisSize.min, children: [ZiIcon(icon, size: 11.0, color: iconColor), const SizedBox(width: 4), Flexible(child: valueWidget)]);
      return ZiHoverTooltip(tooltip: tooltip, palette: p, onTap: onTap, child: maxWidth != null ? ConstrainedBox(constraints: BoxConstraints(maxWidth: maxWidth), child: row) : row);
    }

    String dragLabel(String id) => ZiStrings.tr(lang, 'general.bars.item.$id');

    bool isVisible(String id) => switch (id) {
          'workdir' => widget.prefs.showBottomWorkdir && !isBotChat,
          'elapsed' => widget.prefs.showBottomElapsed && (widget.prefs.bottomElapsedAlways || isBusy),
          'cache' => widget.prefs.showBottomCache,
          'speed' => widget.prefs.showBottomSpeed,
          'compactions' => widget.prefs.showBottomCompactions,
          'tokens' => widget.prefs.showBottomTokens,
          'cost' => widget.prefs.showBottomCost,
          _ => false,
        };

    final costTip = sub != null
        ? (en ? 'Subagent cost is not billed separately yet' : '子代理费用暂不单独结算')
        : costValue != null
        ? (en ? 'Session cost (backend pricing, USD by default)' : '本次会话费用（后台计价，默认美元）')
        : (en ? (hasReport ? 'Session cost (no matching pricing rule)' : 'Session cost (usage not loaded yet)') : (hasReport ? '本次会话费用（未配置匹配单价）' : '本次会话费用（用量未刷新）'));

    Widget? buildChip(String id) => switch (id) {
          'workdir' => statChip(
              ZiStrings.tr(lang, 'telemetry.workdirTooltip', {'dir': dir}),
              'folder',
              quietMuted,
              Text(dir, maxLines: 1, overflow: TextOverflow.ellipsis, style: ZiTypography.mono(fontSize: 10.6, color: valueInk, lang: lang)),
              maxWidth: 360,
              onTap: () => unawaited(_pickWorkdir(dir, p)),
            ),
          'compactions' => statChip(
              en ? 'Session compaction count' : '本次会话历史压缩次数',
              'compact',
              quietMuted,
              ZiHopNumber(
                text: '${sub?.compaction?.summaries ?? s?.compaction?.summaries ?? 0}',
                suffix: en ? 'x' : ' 次',
                style: ZiTypography.mono(fontSize: 10.6, color: valueInk, lang: lang),
              ),
            ),
          'tokens' => statChip(
              en ? 'Session total tokens' : '本次会话总输入 Token',
              'bar-chart',
              quietMuted,
              ZiHopNumber(
                text: ziFmtTokens(sub?.sessionTokens ?? sub?.tokens ?? s?.sessionTokens ?? 0),
                suffix: ' tok',
                style: ZiTypography.mono(fontSize: 10.6, color: valueInk, lang: lang),
              ),
            ),
          'elapsed' => statChip(
              en ? 'Elapsed Run Time' : '本次运行耗时',
              'clock',
              quietMuted,
              ZiLiveElapsedTimer(
                running: isBusy,
                elapsedMs: (sub?.elapsedSecs ?? s?.taskElapsedSecs ?? 0) * 1000,
                runStartedMs: isBusy && sub == null ? s?.runStartedMs : null,
                style: ZiTypography.mono(fontSize: 10.6, color: valueInk, lang: lang),
              ),
            ),
          'cache' => statChip(
              en ? 'Prompt Cache Hit Rate' : 'Prompt 缓存命中率',
              'cache',
              p.brand,
              ZiHopNumber(
                text: cache != null ? cache.toStringAsFixed(2) : '--',
                suffix: cache != null ? '%' : '',
                style: ZiTypography.mono(fontSize: 10.6, color: valueInk, lang: lang),
              ),
            ),
          'speed' => statChip(
              en ? 'Generation Throughput' : '实时生成速率',
              'bolt',
              p.brand,
              ZiHopNumber(
                text: tps != null && tps > 0 ? tps.toStringAsFixed(1) : '--',
                suffix: ' tok/s',
                style: ZiTypography.mono(fontSize: 10.6, color: valueInk, lang: lang),
              ),
            ),
          'cost' => statChip(
              costTip,
              'spark',
              quietMuted,
              costValue != null
                  ? Text(ziFmtCost(costCurrency ?? 'USD', costValue), maxLines: 1, style: ZiTypography.mono(fontSize: 10.6, color: valueInk, lang: lang))
                  : Text('--', style: ZiTypography.mono(fontSize: 10.6, color: valueInk, lang: lang)),
            ),
          _ => null,
        };

    final norm = ZiThemePrefs.normalizeBottomTelemetryLayout(
      widget.prefs.bottomLeftItems,
      widget.prefs.bottomRightItems,
    );
    final leftIds = [for (final id in norm.left) if (isVisible(id)) id];
    final rightIds = [for (final id in norm.right) if (isVisible(id)) id];
    if (leftIds.isEmpty && rightIds.isEmpty && _draggingTelemetryId == null) {
      return const SizedBox.shrink();
    }

    Widget draggableItem(String id, bool inRight) {
      final chip = buildChip(id)!;
      return DragTarget<String>(
        onWillAcceptWithDetails: (d) => d.data.startsWith('telemetry:') && d.data != 'telemetry:$id',
        onAcceptWithDetails: (d) {
          final dragged = d.data.substring('telemetry:'.length);
          ref.read(themePrefsProvider.notifier).update(
                (x) => x.moveBottomTelemetryItem(itemId: dragged, toRight: inRight, beforeId: id),
              );
        },
        builder: (_, cand, _) => AnimatedContainer(
          duration: const Duration(milliseconds: 110),
          decoration: cand.isNotEmpty ? BoxDecoration(borderRadius: BorderRadius.circular(5), border: Border(left: BorderSide(color: p.brandRing, width: 2.0))) : null,
          child: ZiDraggable<String>(
            data: 'telemetry:$id',
            dragDistance: 6.0,
            feedback: ziDragGhost(dragLabel(id), p),
            onDragStarted: () => setState(() => _draggingTelemetryId = id),
            onDragEnd: (_) {
              if (mounted) setState(() => _draggingTelemetryId = null);
            },
            childWhenDragging: Opacity(opacity: 0.35, child: chip),
            child: chip,
          ),
        ),
      );
    }

    Widget buildZone({required bool isRight, required List<String> ids}) => DragTarget<String>(
          onWillAcceptWithDetails: (d) => d.data.startsWith('telemetry:'),
          onAcceptWithDetails: (d) {
            final dragged = d.data.substring('telemetry:'.length);
            ref.read(themePrefsProvider.notifier).update(
                  (x) => x.moveBottomTelemetryItem(itemId: dragged, toRight: isRight),
                );
          },
          builder: (_, cand, _) {
            final highlighted = cand.isNotEmpty;
            if (ids.isEmpty && _draggingTelemetryId != null) {
              return Container(
                padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 1.5),
                decoration: BoxDecoration(
                  color: highlighted ? p.brandSoft.withValues(alpha: 0.45) : p.surface.withValues(alpha: 0.32),
                  borderRadius: BorderRadius.circular(5),
                  border: Border.all(color: highlighted ? p.brandRing : p.line),
                ),
                child: Text(
                  ZiStrings.tr(lang, isRight ? 'general.bars.rightZone' : 'general.bars.leftZone'),
                  style: TextStyle(fontSize: 9.8, color: p.muted),
                ),
              );
            }
            if (ids.isEmpty) return const SizedBox(height: 16);
            return AnimatedContainer(
              duration: const Duration(milliseconds: 100),
              padding: highlighted ? const EdgeInsets.symmetric(horizontal: 3) : EdgeInsets.zero,
              decoration: highlighted ? BoxDecoration(borderRadius: BorderRadius.circular(5), border: Border.all(color: p.brandRing.withValues(alpha: 0.7))) : null,
              child: Wrap(
                alignment: isRight ? WrapAlignment.end : WrapAlignment.start,
                crossAxisAlignment: WrapCrossAlignment.center,
                spacing: 10,
                runSpacing: 4,
                children: [for (final id in ids) draggableItem(id, isRight)],
              ),
            );
          },
        );

    final showDropBoth = _draggingTelemetryId != null;
    final hasLeft = leftIds.isNotEmpty || showDropBoth;
    final hasRight = rightIds.isNotEmpty || showDropBoth;

    return Padding(
      padding: const EdgeInsets.only(top: 4, left: 2, right: 2),
      child: LayoutBuilder(
        builder: (context, box) {
          if (!hasLeft) {
            return Align(alignment: Alignment.centerRight, child: buildZone(isRight: true, ids: rightIds));
          }
          if (!hasRight) {
            return Align(alignment: Alignment.centerLeft, child: buildZone(isRight: false, ids: leftIds));
          }
          return Row(
            crossAxisAlignment: CrossAxisAlignment.center,
            children: [
              Expanded(child: Align(alignment: Alignment.centerLeft, child: buildZone(isRight: false, ids: leftIds))),
              const SizedBox(width: 8),
              ConstrainedBox(
                constraints: BoxConstraints(maxWidth: box.maxWidth * 0.64),
                child: Align(alignment: Alignment.centerRight, child: buildZone(isRight: true, ids: rightIds)),
              ),
            ],
          );
        },
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    if (!widget.prefs.showBottomBar) return const SizedBox.shrink();
    final sid = widget.sessionId;
    ref.watch(workbenchProvider.select((s) {
      final a = sid != null ? s.sessions[sid] : s.activeSession;
      SubagentView? sub;
      final fid = widget.focusedAgentId;
      if (fid != null && a != null) {
        for (final x in a.subagents) {
          if (x.agentId == fid) { sub = x; break; }
        }
      }
      return (
        a?.sessionId,
        a?.busy,
        a?.sessionTokens,
        a?.cacheHitPercent,
        a?.tokensPerSecond,
        a?.runStartedMs,
        a?.taskElapsedSecs,
        a?.compaction?.summaries,
        sid != null ? (s.sessionWorkspaces[sid] ?? '') : '',
        s.workspace,
        s.usageReport?.generatedAtMs,
        sid != null && s.botForSession(sid) != null,
        sub?.busy, sub?.tokens, sub?.sessionTokens, sub?.cacheHitPercent, sub?.tokensPerSecond, sub?.elapsedSecs, sub?.compaction?.status, sub?.compaction?.summaries, sub?.contextTokens,
      );
    }));
    final wb = ref.read(workbenchProvider);
    final sess = sid != null ? wb.sessions[sid] : wb.activeSession;
    final dirWs = (sid != null ? wb.sessionWorkspaces[sid] : null) ?? wb.workspace;
    final p = widget.palette;
    if (widget.isHome) return _buildHomeWorkdirRow(dirWs, p);
    final sub = widget.focusedAgentId != null ? sess?.subagents.where((x) => x.agentId == widget.focusedAgentId).firstOrNull : null;
    final item = sid == null || sub != null ? null : wb.usageReport?.sessions.where((x) => x.sessionId == sid).firstOrNull;
    return _buildTelemetryRow(dirWs, sess, p, (item?.cost, item?.currency), hasReport: sub == null && wb.usageReport != null, sub: sub);
  }
}

class _InlineSlashTag extends StatefulWidget {
  const _InlineSlashTag({
    super.key,
    required this.icon,
    required this.label,
    required this.tooltip,
    required this.palette,
    required this.lang,
    required this.onTap,
    required this.onRemove,
    this.compactInline = false,
  });
  final String icon, label, tooltip, lang;
  final ZiDesignPalette palette;
  final VoidCallback onTap, onRemove;
  final bool compactInline;
  @override
  State<_InlineSlashTag> createState() => _InlineSlashTagState();
}

class _InlineSlashTagState extends State<_InlineSlashTag> {
  bool _hovered = false;
  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final compact = widget.compactInline;
    return ZiHoverTooltip(
      tooltip: widget.tooltip, palette: p,
      child: MouseRegion(
        cursor: SystemMouseCursors.click, onEnter: (_) => setState(() => _hovered = true), onExit: (_) => setState(() => _hovered = false),
        child: GestureDetector(
          behavior: HitTestBehavior.opaque, onTap: widget.onTap,
          child: AnimatedContainer(
            duration: const Duration(milliseconds: 110), curve: ZiMotion.out,
            padding: EdgeInsets.symmetric(horizontal: compact ? 7.5 : 8, vertical: compact ? 2.5 : 3.5),
            decoration: BoxDecoration(color: p.brandSoft.withValues(alpha: _hovered ? 1.0 : 0.48), borderRadius: BorderRadius.circular(compact ? 8.5 : 9)),
            child: Row(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.center, children: [
              ZiIcon(widget.icon, size: compact ? 13.8 : 14.5, color: p.brand),
              SizedBox(width: compact ? 4.5 : 5),
              Text(widget.label, style: ZiTypography.ui(fontSize: compact ? 13.5 : 13.8, height: compact ? 1.18 : 1.2, fontWeight: FontWeight.w600, color: p.brand, lang: widget.lang)),
              AnimatedSize(
                duration: const Duration(milliseconds: 110), curve: ZiMotion.out,
                child: _hovered ? Padding(padding: EdgeInsets.only(left: compact ? 4.5 : 5), child: GestureDetector(behavior: HitTestBehavior.opaque, onTap: widget.onRemove, child: ZiIcon('close', size: compact ? 11.0 : 11.5, color: p.brand, strokeWidth: 2.2))) : const SizedBox.shrink(),
              ),
            ]),
          ),
        ),
      ),
    );
  }
}

