import 'dart:async';

import 'package:flutter/gestures.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../platform/window_bridge.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';

/// 主题级选区高亮色（确保五套主题下文字选区清晰可见）。
Color ziSelectionColor(ZiDesignPalette p) {
  if (p.presetId == 'pureWhite') return const Color(0x3818191D);
  if (p.presetId == 'pureBlack') return const Color(0x4DFFFFFF);
  return p.brand.withValues(alpha: p.isDark ? 0.34 : 0.26);
}

/// 向下游共享当前桌面主题色板、语言与轻提示回调，免去每个选区/输入框重复传参。
class ZiDesktopThemeScope extends InheritedWidget {
  const ZiDesktopThemeScope({
    super.key,
    required this.palette,
    required this.language,
    this.onToast,
    required super.child,
  });

  final ZiDesignPalette palette;
  final String language;
  final ValueChanged<String>? onToast;

  static ZiDesktopThemeScope? maybeOf(BuildContext context) =>
      context.dependOnInheritedWidgetOfExactType<ZiDesktopThemeScope>();

  static ({ZiDesignPalette palette, String language, ValueChanged<String>? onToast}) resolve(
    BuildContext context,
  ) {
    final scope = maybeOf(context);
    if (scope != null) {
      return (palette: scope.palette, language: scope.language, onToast: scope.onToast);
    }
    return (palette: ZiDesignPalette.light, language: 'zh-CN', onToast: null);
  }

  @override
  bool updateShouldNotify(covariant ZiDesktopThemeScope oldWidget) =>
      palette != oldWidget.palette || language != oldWidget.language;
}

/// 桌面端隐藏触摸水滴手柄并启用 `contextMenuBuilder` 的选区控制器。
class ZiDesktopSelectionControls extends TextSelectionControls
    with TextSelectionHandleControls {
  @override
  Size getHandleSize(double textLineHeight) => Size.zero;

  @override
  Widget buildHandle(
    BuildContext context,
    TextSelectionHandleType type,
    double textLineHeight, [
    VoidCallback? onTap,
  ]) =>
      const SizedBox.shrink();

  @override
  Offset getHandleAnchor(TextSelectionHandleType type, double textLineHeight) =>
      Offset.zero;
}

final TextSelectionControls ziDesktopSelectionControls = ZiDesktopSelectionControls();

typedef ZiContextMenuAction = ({
  String icon,
  String label,
  String? shortcut,
  bool enabled,
  VoidCallback? onPressed,
});

/// 主题自适应文本选区 / 输入框浮层菜单（支持垂直右键菜单与水平拖选浮条）。
class ZiTextContextMenu extends StatelessWidget {
  const ZiTextContextMenu({
    super.key,
    required this.anchors,
    required this.actions,
    this.horizontal = false,
    this.preferAbove = false,
    this.tapGroupId,
    this.onTapOutside,
  });

  final TextSelectionToolbarAnchors anchors;
  final List<ZiContextMenuAction> actions;
  final bool horizontal;
  final bool preferAbove;
  final Object? tapGroupId;
  final VoidCallback? onTapOutside;

  @override
  Widget build(BuildContext context) {
    final theme = ZiDesktopThemeScope.resolve(context);
    final p = theme.palette;
    final visibleActions = horizontal ? [for (final a in actions) if (a.enabled) a] : actions;
    if (visibleActions.isEmpty) return const SizedBox.shrink();

    Widget menuCard = Container(
      decoration: BoxDecoration(
        color: p.surface.withValues(alpha: p.isDark ? 0.96 : 0.98),
        borderRadius: BorderRadius.circular(horizontal ? 10 : 12),
        border: Border.all(color: p.glassBorder),
        boxShadow: [
          BoxShadow(
            color: p.isDark ? const Color(0x66000000) : const Color(0x2018100A),
            blurRadius: horizontal ? 14 : 20,
            offset: const Offset(0, 6),
          ),
        ],
      ),
      padding: EdgeInsets.all(horizontal ? 3.5 : 4.5),
      child: horizontal
          ? Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                for (var i = 0; i < visibleActions.length; i++) ...[
                  if (i > 0)
                    Container(
                      width: 1,
                      height: 15,
                      margin: const EdgeInsets.symmetric(horizontal: 2),
                      color: p.line,
                    ),
                  _ContextPillButton(action: visibleActions[i], palette: p),
                ],
              ],
            )
          : IntrinsicWidth(
              child: ConstrainedBox(
                constraints: const BoxConstraints(minWidth: 158, maxWidth: 224),
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    for (final a in visibleActions)
                      _ContextMenuRow(action: a, palette: p),
                  ],
                ),
              ),
            ),
    );

    if (onTapOutside != null) {
      menuCard = TapRegion(
        groupId: tapGroupId,
        onTapOutside: (_) => onTapOutside!(),
        child: TextFieldTapRegion(child: menuCard),
      );
    }

    // 菜单入口可能挂在最近的局部 Overlay 上：必须按最近 Overlay 坐标系换算锚点，直解到根 Overlay 会被局部原点偏移平移（菜单飞走）。
    final overlayRo = (Overlay.maybeOf(context) ?? Overlay.maybeOf(context, rootOverlay: true))?.context.findRenderObject();
    final overlayBox = overlayRo is RenderBox && overlayRo.hasSize ? overlayRo : null;
    final primaryAnchor = overlayBox != null
        ? overlayBox.globalToLocal(anchors.primaryAnchor)
        : anchors.primaryAnchor;
    final secondaryAnchor = anchors.secondaryAnchor != null
        ? (overlayBox != null ? overlayBox.globalToLocal(anchors.secondaryAnchor!) : anchors.secondaryAnchor)
        : null;

    return CustomSingleChildLayout(
      delegate: _ZiContextMenuPositionDelegate(
        primaryAnchor: primaryAnchor,
        secondaryAnchor: secondaryAnchor,
        preferAbove: preferAbove,
      ),
      child: menuCard,
    );
  }
}

class _ContextPillButton extends StatefulWidget {
  const _ContextPillButton({required this.action, required this.palette});

  final ZiContextMenuAction action;
  final ZiDesignPalette palette;

  @override
  State<_ContextPillButton> createState() => _ContextPillButtonState();
}

class _ContextPillButtonState extends State<_ContextPillButton> {
  bool _hovered = false;

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final a = widget.action;
    return MouseRegion(
      cursor: a.enabled ? SystemMouseCursors.click : SystemMouseCursors.basic,
      onEnter: (_) => setState(() => _hovered = true),
      onExit: (_) => setState(() => _hovered = false),
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: a.enabled ? a.onPressed : null,
        child: AnimatedContainer(
          duration: const Duration(milliseconds: 70),
          curve: ZiMotion.out,
          padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 5),
          decoration: BoxDecoration(
            color: _hovered && a.enabled ? p.hover : const Color(0x00000000),
            borderRadius: BorderRadius.circular(7),
          ),
          child: Row(
            mainAxisSize: MainAxisSize.min,
            children: [
              ZiIcon(a.icon, size: 12.5, color: _hovered ? p.brand : p.ink),
              const SizedBox(width: 5),
              Text(
                a.label,
                style: TextStyle(
                  fontSize: 11.8,
                  fontWeight: FontWeight.w500,
                  color: p.ink,
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class _ContextMenuRow extends StatefulWidget {
  const _ContextMenuRow({required this.action, required this.palette});

  final ZiContextMenuAction action;
  final ZiDesignPalette palette;

  @override
  State<_ContextMenuRow> createState() => _ContextMenuRowState();
}

class _ContextMenuRowState extends State<_ContextMenuRow> {
  bool _hovered = false;

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final a = widget.action;
    return MouseRegion(
      cursor: a.enabled ? SystemMouseCursors.click : SystemMouseCursors.basic,
      onEnter: (_) => setState(() => _hovered = true),
      onExit: (_) => setState(() => _hovered = false),
      child: GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: a.enabled ? a.onPressed : null,
        child: Opacity(
          opacity: a.enabled ? 1.0 : 0.38,
          child: AnimatedContainer(
            duration: const Duration(milliseconds: 65),
            curve: ZiMotion.out,
            padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 6.5),
            decoration: BoxDecoration(
              color: _hovered && a.enabled ? p.hover : const Color(0x00000000),
              borderRadius: BorderRadius.circular(7.5),
            ),
            child: Row(
              children: [
                ZiIcon(a.icon, size: 13.0, color: _hovered && a.enabled ? p.brand : p.muted),
                const SizedBox(width: 8),
                Expanded(
                  child: Text(
                    a.label,
                    style: TextStyle(
                      fontSize: 12.2,
                      fontWeight: FontWeight.w500,
                      color: p.ink,
                    ),
                  ),
                ),
                if (a.shortcut != null) ...[
                  const SizedBox(width: 14),
                  Text(
                    a.shortcut!,
                    style: ZiTypography.mono(fontSize: 10.2, color: p.muted),
                  ),
                ],
              ],
            ),
          ),
        ),
      ),
    );
  }
}

class _ZiContextMenuPositionDelegate extends SingleChildLayoutDelegate {
  const _ZiContextMenuPositionDelegate({
    required this.primaryAnchor,
    this.secondaryAnchor,
    required this.preferAbove,
  });

  final Offset primaryAnchor;
  final Offset? secondaryAnchor;
  final bool preferAbove;

  @override
  BoxConstraints getConstraintsForChild(BoxConstraints constraints) =>
      BoxConstraints.loose(constraints.biggest);

  @override
  Offset getPositionForChild(Size size, Size childSize) {
    const pad = 8.0;
    final double x;
    double y;
    if (preferAbove) {
      x = (primaryAnchor.dx - childSize.width * 0.5)
          .clamp(pad, (size.width - childSize.width - pad).clamp(pad, size.width));
      final aboveY = primaryAnchor.dy - childSize.height - 8.0;
      if (aboveY >= pad) {
        y = aboveY;
      } else {
        final belowBase = secondaryAnchor?.dy ?? (primaryAnchor.dy + 20.0);
        y = (belowBase + 8.0)
            .clamp(pad, (size.height - childSize.height - pad).clamp(pad, size.height));
      }
    } else {
      x = primaryAnchor.dx + childSize.width + pad <= size.width
          ? primaryAnchor.dx.clamp(pad, size.width)
          : (primaryAnchor.dx - childSize.width)
              .clamp(pad, (size.width - childSize.width - pad).clamp(pad, size.width));
      y = primaryAnchor.dy + childSize.height + pad <= size.height
          ? (primaryAnchor.dy + 2.0).clamp(pad, size.height)
          : (primaryAnchor.dy - childSize.height - 2.0)
              .clamp(pad, (size.height - childSize.height - pad).clamp(pad, size.height));
    }
    return Offset(x, y);
  }

  @override
  bool shouldRelayout(covariant _ZiContextMenuPositionDelegate old) =>
      primaryAnchor != old.primaryAnchor ||
      secondaryAnchor != old.secondaryAnchor ||
      preferAbove != old.preferAbove;
}

/// 构建输入框主题右键菜单（支持 剪切 / 复制 / 粘贴 / 全选）。
Widget ziBuildEditableContextMenu(
  BuildContext context,
  EditableTextState state, {
  Future<void> Function()? onCustomPaste,
  Offset? pointerAnchor,
}) {
  final scope = ZiDesktopThemeScope.resolve(context);
  final en = scope.language == 'en';
  final val = state.textEditingValue;
  final hasSel = val.selection.isValid && !val.selection.isCollapsed;
  final readOnly = state.widget.readOnly;
  final obscure = state.widget.obscureText;
  // 右键菜单跟随鼠标：优先使用最近一次右键按下位置，而非选区/光标位置（否则菜单会飞到光标处）。
  final anchors = pointerAnchor != null
      ? TextSelectionToolbarAnchors(primaryAnchor: pointerAnchor, secondaryAnchor: pointerAnchor + const Offset(0, 24))
      : state.contextMenuAnchors;

  return ZiTextContextMenu(
    anchors: anchors,
    actions: [
      (
        icon: 'scissors',
        label: en ? 'Cut' : '剪切',
        shortcut: 'Ctrl+X',
        enabled: hasSel && !readOnly && !obscure,
        onPressed: () {
          state.cutSelection(SelectionChangedCause.toolbar);
          scope.onToast?.call(en ? 'Cut' : '已剪切');
        },
      ),
      (
        icon: 'copy',
        label: en ? 'Copy' : '复制',
        shortcut: 'Ctrl+C',
        enabled: hasSel && !obscure,
        onPressed: () {
          state.copySelection(SelectionChangedCause.toolbar);
          scope.onToast?.call(en ? 'Copied' : '已复制');
        },
      ),
      (
        icon: 'paste',
        label: en ? 'Paste' : '粘贴',
        shortcut: 'Ctrl+V',
        enabled: !readOnly,
        onPressed: () {
          state.hideToolbar();
          if (onCustomPaste != null) {
            unawaited(onCustomPaste());
          } else {
            unawaited(state.pasteText(SelectionChangedCause.toolbar));
          }
        },
      ),
      (
        icon: 'select-all',
        label: en ? 'Select All' : '全选',
        shortcut: 'Ctrl+A',
        enabled: val.text.isNotEmpty,
        onPressed: () => state.selectAll(SelectionChangedCause.toolbar),
      ),
    ],
  );
}

/// 零 Material 依赖的内容文本选区容器：
/// - 鼠标左键拖选/双击选词/三击选段后弹出紧凑 `复制 | 全选` 浮条；
/// - 鼠标右键呼出适配主题的上下文菜单（支持复制/全选）；
/// - 保留 Ctrl+C / Ctrl+A 快捷键能力。
class ZiSelectableArea extends StatefulWidget {
  const ZiSelectableArea({super.key, required this.child});

  final Widget child;

  @override
  State<ZiSelectableArea> createState() => _ZiSelectableAreaState();
}

class _ZiSelectableAreaState extends State<ZiSelectableArea> {
  final FocusNode _focus = FocusNode(skipTraversal: true);
  final GlobalKey<SelectableRegionState> _regionKey = GlobalKey<SelectableRegionState>();
  final ContextMenuController _dragPopupCtrl = ContextMenuController();
  SelectedContent? _selectedContent;
  ScrollPosition? _scrollPos;
  bool _pendingDragPopup = false;
  Offset? _secondaryPos;
  DateTime? _secondaryAt;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final nextPos = Scrollable.maybeOf(context)?.position;
    if (!identical(_scrollPos, nextPos)) {
      _scrollPos?.removeListener(_dismissDragPopup);
      _scrollPos = nextPos;
      _scrollPos?.addListener(_dismissDragPopup);
    }
  }

  @override
  void dispose() {
    _scrollPos?.removeListener(_dismissDragPopup);
    _dragPopupCtrl.remove();
    _focus.dispose();
    super.dispose();
  }

  void _dismissDragPopup() {
    if (_dragPopupCtrl.isShown) _dragPopupCtrl.remove();
  }

  Offset? _recentSecondaryPos() {
    final at = _secondaryAt;
    final pos = _secondaryPos;
    if (at == null || pos == null) return null;
    return DateTime.now().difference(at) <= const Duration(milliseconds: 1500) ? pos : null;
  }

  Future<void> _copySelected(BuildContext ctx, String text, {VoidCallback? after}) async {
    if (text.isEmpty) return;
    await Clipboard.setData(ClipboardData(text: text));
    if (!mounted) return;
    after?.call();
    final scope = ZiDesktopThemeScope.resolve(context);
    scope.onToast?.call(scope.language == 'en' ? 'Copied' : '已复制');
  }

  void _showFloatingSelectionBar(Offset fallbackGlobalPos) {
    if (!mounted) return;
    final text = _selectedContent?.plainText ?? '';
    final regionState = _regionKey.currentState;
    if (text.isEmpty || regionState == null || !regionState.mounted) return;
    final resolvedAnchors = regionState.selectionEndpoints.isNotEmpty
        ? TextSelectionToolbarAnchors.fromSelection(
            renderBox: regionState.context.findRenderObject()! as RenderBox,
            startGlyphHeight: regionState.startGlyphHeight,
            endGlyphHeight: regionState.endGlyphHeight,
            selectionEndpoints: regionState.selectionEndpoints,
          )
        : TextSelectionToolbarAnchors(primaryAnchor: fallbackGlobalPos);
    _dragPopupCtrl.show(
      context: context,
      contextMenuBuilder: (ctx) {
        final scope = ZiDesktopThemeScope.resolve(ctx);
        final en = scope.language == 'en';
        return ZiTextContextMenu(
          anchors: resolvedAnchors,
          horizontal: true,
          preferAbove: true,
          tapGroupId: SelectableRegion,
          onTapOutside: _dismissDragPopup,
          actions: [
            (
              icon: 'copy',
              label: en ? 'Copy' : '复制',
              shortcut: null,
              enabled: true,
              onPressed: () => unawaited(_copySelected(ctx, _selectedContent?.plainText ?? text, after: _dismissDragPopup)),
            ),
            (
              icon: 'select-all',
              label: en ? 'Select All' : '全选',
              shortcut: null,
              enabled: true,
              onPressed: () {
                regionState.selectAll(SelectionChangedCause.toolbar);
                WidgetsBinding.instance.addPostFrameCallback((_) {
                  if (mounted) _showFloatingSelectionBar(fallbackGlobalPos);
                });
              },
            ),
          ],
        );
      },
    );
  }

  Widget _buildRightClickMenu(BuildContext ctx, SelectableRegionState regionState) {
    final scope = ZiDesktopThemeScope.resolve(ctx);
    final en = scope.language == 'en';
    final selected = _selectedContent?.plainText ?? '';
    final captured = _recentSecondaryPos();
    final anchors = captured != null
        ? TextSelectionToolbarAnchors(primaryAnchor: captured, secondaryAnchor: captured + const Offset(0, 24))
        : regionState.contextMenuAnchors;
    return ZiTextContextMenu(
      anchors: anchors,
      actions: [
        (
          icon: 'copy',
          label: en ? 'Copy' : '复制',
          shortcut: 'Ctrl+C',
          enabled: selected.isNotEmpty,
          onPressed: () {
            regionState.hideToolbar();
            unawaited(_copySelected(ctx, selected));
          },
        ),
        (
          icon: 'select-all',
          label: en ? 'Select All' : '全选',
          shortcut: 'Ctrl+A',
          enabled: true,
          onPressed: () {
            regionState.hideToolbar();
            regionState.selectAll(SelectionChangedCause.toolbar);
          },
        ),
      ],
    );
  }

  @override
  Widget build(BuildContext context) {
    if (Overlay.maybeOf(context) == null) return widget.child;
    return Listener(
      behavior: HitTestBehavior.translucent,
      onPointerDown: (ev) {
        if ((ev.buttons & kSecondaryMouseButton) != 0) {
          _secondaryPos = ev.position;
          _secondaryAt = DateTime.now();
        }
        _dismissDragPopup();
        _pendingDragPopup = (ev.buttons & kPrimaryMouseButton) != 0 && ev.kind == PointerDeviceKind.mouse;
        // 划词即抢回选区焦点：否则焦点停在输入框时 Ctrl+C 只会复制输入框空选区（成功率不稳定）。
        if ((ev.buttons & kPrimaryMouseButton) != 0) _focus.requestFocus();
      },
      onPointerUp: (ev) {
        if (!_pendingDragPopup) return;
        _pendingDragPopup = false;
        final pos = ev.position;
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (mounted) _showFloatingSelectionBar(pos);
        });
      },
      onPointerCancel: (_) => _pendingDragPopup = false,
      child: CallbackShortcuts(
        bindings: {
          const SingleActivator(LogicalKeyboardKey.keyC, control: true): () {
            final text = _selectedContent?.plainText ?? '';
            if (text.isEmpty) return;
            unawaited(_copySelected(context, text));
          },
          const SingleActivator(LogicalKeyboardKey.keyA, control: true): () => _regionKey.currentState?.selectAll(SelectionChangedCause.keyboard),
        },
        child: SelectableRegion(
        key: _regionKey,
        focusNode: _focus,
        selectionControls: ziDesktopSelectionControls,
        onSelectionChanged: (content) {
          _selectedContent = content;
          if ((content?.plainText ?? '').isEmpty) _dismissDragPopup();
        },
        contextMenuBuilder: (ctx, regionState) {
          _dismissDragPopup();
          return _buildRightClickMenu(ctx, regionState);
        },
        child: widget.child,
        ),
      ),
    );
  }
}

class _ZiEditableGestureBuilder extends TextSelectionGestureDetectorBuilder {
  _ZiEditableGestureBuilder({required super.delegate, this.onBeforeInteract});

  final VoidCallback? onBeforeInteract;

  @override
  void onTapDown(TapDragDownDetails details) {
    onBeforeInteract?.call();
    super.onTapDown(details);
  }

  @override
  void onDragSelectionStart(TapDragStartDetails details) {
    onBeforeInteract?.call();
    super.onDragSelectionStart(details);
  }

  @override
  void onSecondaryTap() {
    if (!delegate.selectionEnabled) return;
    onBeforeInteract?.call();
    if (!editableText.widget.focusNode.hasFocus) {
      renderEditable.selectPosition(cause: SelectionChangedCause.tap);
      editableText.requestKeyboard();
    }
    editableText.hideToolbar();
    editableText.showToolbar();
  }
}

/// 统一桌面交互输入框：支持鼠标点击定位、拖选、双击选词、三击选段与主题化右键编辑菜单。
class ZiInteractiveEditableText extends StatefulWidget {
  const ZiInteractiveEditableText({
    super.key,
    required this.controller,
    required this.focusNode,
    required this.style,
    required this.cursorColor,
    required this.backgroundCursorColor,
    this.selectionColor,
    this.locale,
    this.strutStyle,
    this.maxLines = 1,
    this.minLines,
    this.expands = false,
    this.obscureText = false,
    this.readOnly = false,
    this.showCursor = true,
    this.cursorWidth = 2.0,
    this.cursorRadius,
    this.paintCursorAboveText = false,
    this.keyboardType,
    this.textInputAction,
    this.inputFormatters,
    this.onChanged,
    this.onSubmitted,
    this.onBeforeInteract,
    this.onCustomPaste,
    this.containerBuilder,
    this.editableKey,
  });

  final TextEditingController controller;
  final FocusNode focusNode;
  final TextStyle style;
  final Color cursorColor, backgroundCursorColor;
  final Color? selectionColor;
  final Locale? locale;
  final StrutStyle? strutStyle;
  final int? maxLines, minLines;
  final bool expands, obscureText, readOnly, showCursor, paintCursorAboveText;
  final double cursorWidth;
  final Radius? cursorRadius;
  final TextInputType? keyboardType;
  final TextInputAction? textInputAction;
  final List<TextInputFormatter>? inputFormatters;
  final ValueChanged<String>? onChanged, onSubmitted;
  final VoidCallback? onBeforeInteract;
  final Future<void> Function()? onCustomPaste;
  final Widget Function(BuildContext context, Widget editable)? containerBuilder;
  final GlobalKey<EditableTextState>? editableKey;

  @override
  State<ZiInteractiveEditableText> createState() => _ZiInteractiveEditableTextState();
}

class _ZiInteractiveEditableTextState extends State<ZiInteractiveEditableText>
    implements TextSelectionGestureDetectorBuilderDelegate {
  final GlobalKey<EditableTextState> _internalKey = GlobalKey<EditableTextState>();
  Offset? _secondaryPos;
  DateTime? _secondaryAt;
  StreamSubscription<String>? _remoteCharSub;

  @override
  void initState() {
    super.initState();
    // 键盘布局漂移接管：runner 已吞掉引擎错位翻译并把正确字符送回，
    // 焦点在本输入框时按当前选区插入（仅布局漂移期触发，正常输入不受影响）。
    _remoteCharSub = ZiWindowBridge.onRemoteKeyboardChar.listen(_insertRemoteChar);
  }

  @override
  void dispose() {
    _remoteCharSub?.cancel();
    super.dispose();
  }

  void _insertRemoteChar(String ch) {
    if (!mounted || !widget.focusNode.hasFocus || widget.readOnly || ch.isEmpty) return;
    final v = widget.controller.value;
    final sel = v.selection.isValid ? v.selection : TextSelection.collapsed(offset: v.text.length);
    final start = sel.start.clamp(0, v.text.length);
    final end = sel.end.clamp(0, v.text.length);
    final next = TextEditingValue(
      text: v.text.replaceRange(start, end, ch),
      selection: TextSelection.collapsed(offset: start + ch.length),
      composing: TextRange.empty,
    );
    final st = editableTextKey.currentState;
    if (st != null && st.mounted) {
      st.userUpdateTextEditingValue(next, SelectionChangedCause.keyboard);
    } else {
      widget.controller.value = next;
    }
  }
  late final _ZiEditableGestureBuilder _gestureBuilder = _ZiEditableGestureBuilder(
    delegate: this,
    onBeforeInteract: () => widget.onBeforeInteract?.call(),
  );

  @override
  GlobalKey<EditableTextState> get editableTextKey => widget.editableKey ?? _internalKey;

  @override
  bool get forcePressEnabled => false;

  @override
  bool get selectionEnabled => true;

  Offset? _recentSecondaryPos() {
    final at = _secondaryAt;
    final pos = _secondaryPos;
    if (at == null || pos == null) return null;
    return DateTime.now().difference(at) <= const Duration(milliseconds: 1500) ? pos : null;
  }

  @override
  Widget build(BuildContext context) {
    final scope = ZiDesktopThemeScope.resolve(context);
    final hasOverlay = Overlay.maybeOf(context) != null;
    final selColor = widget.selectionColor ?? ziSelectionColor(scope.palette);
    final effectiveStyle = widget.style.leadingDistribution == null
        ? widget.style.copyWith(leadingDistribution: TextLeadingDistribution.even)
        : widget.style;
    final effectiveStrut = widget.strutStyle ??
        StrutStyle.fromTextStyle(effectiveStyle, forceStrutHeight: true);
    final editable = EditableText(
      key: editableTextKey,
      controller: widget.controller,
      focusNode: widget.focusNode,
      obscureText: widget.obscureText,
      readOnly: widget.readOnly,
      maxLines: widget.maxLines,
      minLines: widget.minLines,
      expands: widget.expands,
      keyboardType: widget.keyboardType,
      textInputAction: widget.textInputAction,
      inputFormatters: widget.inputFormatters,
      style: effectiveStyle,
      locale: widget.locale ?? effectiveStyle.locale,
      strutStyle: effectiveStrut,
      showCursor: widget.showCursor,
      cursorWidth: widget.cursorWidth,
      cursorRadius: widget.cursorRadius,
      paintCursorAboveText: widget.paintCursorAboveText,
      cursorColor: widget.cursorColor,
      backgroundCursorColor: widget.backgroundCursorColor,
      selectionColor: selColor,
      selectionControls: ziDesktopSelectionControls,
      enableInteractiveSelection: true,
      rendererIgnoresPointer: true,
      keyboardAppearance: scope.palette.isDark ? Brightness.dark : Brightness.light,
      contextMenuBuilder: hasOverlay
          ? (ctx, state) => ziBuildEditableContextMenu(
                ctx,
                state,
                onCustomPaste: widget.onCustomPaste,
                pointerAnchor: _recentSecondaryPos(),
              )
          : null,
      onChanged: widget.onChanged,
      onSubmitted: widget.onSubmitted,
    );

    final child = widget.containerBuilder != null
        ? widget.containerBuilder!(context, editable)
        : editable;

    return MouseRegion(
      cursor: SystemMouseCursors.text,
      child: Listener(
        behavior: HitTestBehavior.translucent,
        onPointerDown: (ev) {
          if ((ev.buttons & kSecondaryMouseButton) != 0) {
            _secondaryPos = ev.position;
            _secondaryAt = DateTime.now();
          }
        },
        child: _gestureBuilder.buildGestureDetector(
          behavior: HitTestBehavior.translucent,
          child: child,
        ),
      ),
    );
  }
}
