part of 'zi_controls.dart';

/// 统一内嵌错误横幅（主对话与子代理对话共用）。
class ZiErrorBanner extends StatelessWidget {
  const ZiErrorBanner({
    super.key,
    required this.message,
    required this.palette,
    this.margin = const EdgeInsets.only(bottom: 14),
    this.padding = const EdgeInsets.symmetric(horizontal: 13, vertical: 10),
    this.radius = 12,
    this.fontSize = 12.6,
    this.actionLabel,
    this.onAction,
  });

  final String message;
  final ZiDesignPalette palette;
  final EdgeInsetsGeometry margin, padding;
  final double radius, fontSize;
  final String? actionLabel;
  final VoidCallback? onAction;

  @override
  Widget build(BuildContext context) => Container(
        margin: margin,
        padding: padding,
        decoration: BoxDecoration(
          color: palette.danger.withValues(alpha: 0.10),
          borderRadius: BorderRadius.circular(radius),
          border: Border.all(color: palette.danger.withValues(alpha: 0.35)),
        ),
        child: Row(
          children: [
            ZiIcon('alert', size: fontSize + 2.2, color: palette.danger),
            const SizedBox(width: 8),
            Expanded(child: Text(message, style: TextStyle(fontSize: fontSize, color: palette.danger))),
            if (actionLabel != null && onAction != null)
              ZiButton(label: actionLabel!, variant: ZiButtonVariant.dangerFill, radius: 8, padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5), palette: palette, onTap: onAction),
          ],
        ),
      );
}

enum ZiEnterKeyAction { ignore, submit, insertNewline }

ZiEnterKeyAction ziClassifyEnterKeyEvent(
  KeyEvent event,
  TextEditingValue value,
  ZiThemePrefs prefs,
) {
  if (event is! KeyDownEvent) return ZiEnterKeyAction.ignore;
  if (event.logicalKey != LogicalKeyboardKey.enter &&
      event.logicalKey != LogicalKeyboardKey.numpadEnter) {
    return ZiEnterKeyAction.ignore;
  }
  if (value.composing.isValid && !value.composing.isCollapsed) {
    return ZiEnterKeyAction.ignore;
  }
  final kb = HardwareKeyboard.instance;
  if (kb.isAltPressed) return ZiEnterKeyAction.ignore;
  final ctrl = kb.isControlPressed || (Platform.isMacOS && kb.isMetaPressed);
  final shift = kb.isShiftPressed;

  final matchesSend = switch (prefs.sendShortcut) {
    'ctrlEnter' => ctrl && !shift,
    'ctrlShiftEnter' => ctrl && shift,
    _ => !ctrl && !shift,
  };
  if (matchesSend) return ZiEnterKeyAction.submit;

  // 默认行为：Enter 发送，Ctrl+Enter / Shift+Enter / Ctrl+Shift+Enter 均换行；
  // 自定义发送键时：Enter 换行，其他非发送组合亦保持显式换行（避免 Windows EditableText 吞掉 Ctrl+Enter）。
  if (!ctrl || !shift || (ctrl && shift) || (ctrl && !shift) || (!ctrl && shift)) {
    return ZiEnterKeyAction.insertNewline;
  }
  return ZiEnterKeyAction.ignore;
}

bool ziInsertNewlineInController(TextEditingController ctrl) {
  final v = ctrl.value;
  final text = v.text;
  final sel = v.selection;
  final start = sel.isValid ? sel.start.clamp(0, text.length) : text.length;
  final end = sel.isValid ? sel.end.clamp(0, text.length) : text.length;
  final nextText = text.replaceRange(start, end, '\n');
  ctrl.value = TextEditingValue(
    text: nextText,
    selection: TextSelection.collapsed(offset: start + 1),
  );
  return true;
}

BoxDecoration ziSidebarRowDecoration(ZiDesignPalette p, bool selected, bool hovered) {
  final hoverFill = p.isDark ? const Color(0x16FFFFFF) : const Color(0x68FFFFFF);
  return BoxDecoration(
    color: selected ? p.selected : (hovered ? hoverFill : hoverFill.withValues(alpha: 0.0)),
    borderRadius: BorderRadius.circular(8),
    border: Border.all(color: selected ? p.glassBorder : p.glassBorder.withValues(alpha: 0.0)),
  );
}

/// 侧边栏统一分组头部（会话时间/项目分组与 Bot 分组共用）。
class ZiSidebarSectionHeader extends StatelessWidget {
  const ZiSidebarSectionHeader({
    super.key,
    required this.icon,
    required this.label,
    required this.count,
    required this.palette,
    this.collapsible = false,
    this.collapsed = false,
    this.showCount = true,
    this.iconSize = 12.0,
    this.fontSize = 11.0,
    this.fontWeight = FontWeight.w600,
    this.iconColor,
    this.textColor,
    this.trailing,
    this.padding = const EdgeInsets.fromLTRB(7, 3, 7, 2),
    this.onToggle,
  });

  final String icon, label;
  final int count;
  final ZiDesignPalette palette;
  final bool collapsible, collapsed, showCount;
  final double iconSize, fontSize;
  final FontWeight fontWeight;
  final Color? iconColor, textColor;
  final Widget? trailing;
  final EdgeInsetsGeometry padding;
  final VoidCallback? onToggle;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    Widget buildContent(bool hovered) => AnimatedContainer(
          duration: const Duration(milliseconds: 55),
          curve: ZiMotion.out,
          margin: const EdgeInsets.only(bottom: 2, top: 2),
          padding: padding,
          decoration: BoxDecoration(
            color: collapsible && hovered ? p.hover : p.hover.withValues(alpha: 0.0),
            borderRadius: BorderRadius.circular(6),
          ),
          child: Row(
            children: [
              if (collapsible) ...[ziAnimatedChevron(!collapsed, icon: 'down', openTurns: 0.0, closedTurns: -0.25, color: p.muted), const SizedBox(width: 4)],
              ZiIcon(icon, size: iconSize, color: iconColor ?? p.muted.withValues(alpha: 0.88)),
              const SizedBox(width: 6),
              Expanded(
                child: Text(
                  label,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(fontSize: fontSize, fontWeight: fontWeight, color: textColor ?? p.muted.withValues(alpha: 0.88)),
                ),
              ),
              if (showCount) ...[
                const SizedBox(width: 6),
                ZiHopNumber(text: '$count', style: ZiTypography.mono(fontSize: 10.0, fontWeight: FontWeight.w500, color: p.muted.withValues(alpha: 0.72))),
              ],
            ],
          ),
        );

    final mainPart = collapsible
        ? ZiHoverTap(onTap: onToggle, builder: (_, hovered, _) => buildContent(hovered))
        : buildContent(false);
    if (trailing == null) return mainPart;
    return Row(
      children: [
        Expanded(child: mainPart),
        const SizedBox(width: 2),
        trailing!,
      ],
    );
  }
}

/// 统一二次确认按钮对（确认删除 + 取消，用于侧栏会话与设置归档列表）。
class ZiConfirmPair extends StatelessWidget {
  const ZiConfirmPair({
    super.key,
    required this.confirmLabel,
    required this.cancelLabel,
    required this.palette,
    required this.onConfirm,
    required this.onCancel,
    this.confirmVariant = ZiButtonVariant.danger,
    this.expand = false,
    this.fontSize,
    this.buttonPadding,
  });

  final String confirmLabel, cancelLabel;
  final ZiDesignPalette palette;
  final VoidCallback onConfirm, onCancel;
  final ZiButtonVariant confirmVariant;
  final bool expand;
  final double? fontSize;
  final EdgeInsetsGeometry? buttonPadding;

  @override
  Widget build(BuildContext context) {
    final cBtn = ZiButton(label: confirmLabel, variant: confirmVariant, palette: palette, center: expand, fontSize: fontSize, padding: buttonPadding, onTap: onConfirm);
    final xBtn = ZiButton(label: cancelLabel, palette: palette, center: expand, fontSize: fontSize, padding: buttonPadding, onTap: onCancel);
    return Row(
      mainAxisSize: expand ? MainAxisSize.max : MainAxisSize.min,
      children: [expand ? Expanded(child: cBtn) : cBtn, SizedBox(width: expand ? 5 : 6), expand ? Expanded(child: xBtn) : xBtn],
    );
  }
}

/// 统一复制按钮/徽章（代码块、公式块、文稿卡共用，自动管理 Timer 避免悬空延迟）。
class ZiCopyBadge extends StatefulWidget {
  const ZiCopyBadge({
    super.key,
    required this.text,
    required this.toast,
    required this.idleLabel,
    required this.palette,
    this.fontSize = 10.2,
    this.darkSlate = false,
    this.showIcon = false,
    this.pillButton = false,
    this.onCopyToast,
  });

  final String text, toast, idleLabel;
  final ZiDesignPalette palette;
  final double fontSize;
  final bool darkSlate, showIcon, pillButton;
  final ValueChanged<String>? onCopyToast;

  @override
  State<ZiCopyBadge> createState() => _ZiCopyBadgeState();
}

class _ZiCopyBadgeState extends State<ZiCopyBadge> {
  bool _copied = false;
  Timer? _timer;

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  void _copy() {
    Clipboard.setData(ClipboardData(text: widget.text));
    setState(() => _copied = true);
    widget.onCopyToast?.call(widget.toast);
    _timer?.cancel();
    _timer = Timer(const Duration(milliseconds: 1200), () {
      if (mounted) setState(() => _copied = false);
    });
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    if (widget.pillButton) {
      return ZiButton(
        label: _copied ? '已复制 ✓' : widget.idleLabel,
        fontSize: widget.fontSize,
        variant: _copied ? ZiButtonVariant.primary : ZiButtonVariant.soft,
        padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 3.5),
        palette: p,
        onTap: _copy,
      );
    }
    final fg = widget.darkSlate
        ? (_copied ? const Color(0xFF86EFAC) : (p.presetId == 'pureBlack' ? const Color(0xFFE5E5E5) : const Color(0xFFE2E8F0)))
        : (_copied ? p.success : p.muted);
    return ZiHoverTap(
      pressScale: 0.94,
      hoverScale: 1.03,
      onTap: _copy,
      builder: (_, hovered, _) => AnimatedContainer(
        duration: const Duration(milliseconds: 65),
        curve: ZiMotion.out,
        padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
        decoration: BoxDecoration(
          color: widget.darkSlate
              ? (_copied ? const Color(0x4016A34A) : (hovered ? const Color(0x22FFFFFF) : const Color(0x00FFFFFF)))
              : (_copied ? const Color(0x2E16A34A) : p.surface),
          borderRadius: BorderRadius.circular(5),
          border: Border.all(
            color: widget.darkSlate ? (_copied ? const Color(0x804ADE80) : const Color(0x28FFFFFF)) : (_copied ? p.success : p.line),
          ),
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            if (widget.showIcon) ...[ZiIcon(_copied ? 'check' : 'copy', size: 11.5, color: fg), const SizedBox(width: 4)],
            Text(
              _copied ? '已复制 ✓' : widget.idleLabel,
              style: ZiTypography.mono(fontSize: widget.fontSize, fontWeight: widget.darkSlate ? FontWeight.w500 : FontWeight.w600, color: fg),
            ),
          ],
        ),
      ),
    );
  }
}

class ZiSettingsPageHead extends StatelessWidget {
  const ZiSettingsPageHead({super.key, required this.title, required this.palette, this.badge, this.bottomPadding = 24});

  final String title;

  final ZiDesignPalette palette;
  final Widget? badge;
  final double bottomPadding;

  @override
  Widget build(BuildContext context) => Padding(
        padding: EdgeInsets.only(bottom: bottomPadding),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Row(
              children: [
                Text(title, style: TextStyle(fontSize: 24, fontWeight: FontWeight.w600, letterSpacing: -0.6, height: 1.3, color: palette.ink)),
                if (badge != null) ...[const SizedBox(width: 10), badge!],
              ],
            ),

          ],
        ),
      );
}

class ZiSettingsGroup extends StatelessWidget {
  const ZiSettingsGroup({super.key, required this.title, this.description, this.headTrailing, required this.palette, required this.rows});

  final String title;
  final String? description;
  final Widget? headTrailing;
  final ZiDesignPalette palette;
  final List<Widget> rows;

  @override
  Widget build(BuildContext context) => Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(children: [Expanded(child: Text(title, style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w600, color: palette.ink))), ?headTrailing]),
          if (description != null) ...[const SizedBox(height: 4), Text(description!, style: TextStyle(fontSize: 12, height: 1.55, color: palette.muted))],
          const SizedBox(height: 10),
          Container(decoration: ziTopLineDeco(palette), child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: rows)),
        ],
      );
}

class ZiSettingsRow extends StatelessWidget {
  const ZiSettingsRow({super.key, required this.title, required this.subtitle, required this.palette, required this.trailing, this.narrowBreakpoint = 560});

  final String title, subtitle;
  final ZiDesignPalette palette;
  final Widget trailing;
  final double narrowBreakpoint;

  @override
  Widget build(BuildContext context) => Container(
        constraints: const BoxConstraints(minHeight: 58),
        padding: const EdgeInsets.symmetric(vertical: 11),
        decoration: ziBottomLineDeco(palette),
        child: LayoutBuilder(
          builder: (context, box) {
            final info = Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Text(title, style: TextStyle(fontSize: 13, fontWeight: FontWeight.w600, height: 1.4, color: palette.ink)),
                const SizedBox(height: 2),
                Text(subtitle, style: TextStyle(fontSize: 12, height: 1.45, color: palette.muted)),
              ],
            );
            if (box.maxWidth < narrowBreakpoint) {
              return Column(crossAxisAlignment: CrossAxisAlignment.start, children: [info, const SizedBox(height: 10), Align(alignment: Alignment.centerRight, child: trailing)]);
            }
            return Row(
              children: [
                Expanded(child: info),
                const SizedBox(width: 16),
                ConstrainedBox(
                  constraints: BoxConstraints(maxWidth: math.max(160.0, box.maxWidth * 0.64)),
                  child: trailing,
                ),
              ],
            );
          },
        ),
      );
}

class _ZiSlopPointerState extends MultiDragPointerState {
  _ZiSlopPointerState(super.initialPosition, super.kind, super.gestureSettings, this.minDistance);
  final double minDistance;

  @override
  void checkForResolutionAfterMove() {
    if (pendingDelta!.distance > math.max(minDistance, computeHitSlop(kind, gestureSettings))) {
      resolve(GestureDisposition.accepted);
    }
  }

  @override
  void accepted(GestureMultiDragStartCallback starter) => starter(initialPosition);
}

class _ZiSlopMultiDragGestureRecognizer extends MultiDragGestureRecognizer {
  _ZiSlopMultiDragGestureRecognizer({required this.minDistance, super.debugOwner, super.allowedButtonsFilter});
  final double minDistance;

  @override
  MultiDragPointerState createNewPointerState(PointerDownEvent event) =>
      _ZiSlopPointerState(event.position, event.kind, gestureSettings, minDistance);

  @override
  String get debugDescription => 'zi_slop_multidrag';
}

/// 桌面端抗误触零延迟拖拽：移动超过 [dragDistance]（默认 8px）即刻启动拖拽，
/// 避免鼠标轻微抖动取消单击/三点菜单/关闭按钮，同时消除长按等待延迟感。
class ZiDraggable<T extends Object> extends Draggable<T> {
  const ZiDraggable({
    super.key,
    required super.child,
    required super.feedback,
    super.data,
    super.axis,
    super.childWhenDragging,
    super.feedbackOffset,
    super.dragAnchorStrategy = pointerDragAnchorStrategy,
    super.maxSimultaneousDrags,
    super.onDragStarted,
    super.onDragUpdate,
    super.onDraggableCanceled,
    super.onDragEnd,
    super.onDragCompleted,
    super.ignoringFeedbackSemantics,
    super.ignoringFeedbackPointer,
    super.allowedButtonsFilter,
    super.hitTestBehavior,
    super.rootOverlay,
    this.dragDistance = 8.0,
  });

  final double dragDistance;

  @override
  MultiDragGestureRecognizer createRecognizer(GestureMultiDragStartCallback onStart) =>
      _ZiSlopMultiDragGestureRecognizer(
        minDistance: dragDistance,
        debugOwner: this,
        allowedButtonsFilter: allowedButtonsFilter,
      )..onStart = onStart;
}

Widget ziDragGhost(String label, ZiDesignPalette p) => Transform.translate(
      offset: const Offset(10, 10),
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
        decoration: BoxDecoration(
          color: p.surface.withValues(alpha: 0.94),
          borderRadius: BorderRadius.circular(9),
          border: Border.all(color: p.brandRing),
        ),
        child: Text(label, style: TextStyle(fontSize: 12, fontWeight: FontWeight.w600, color: p.ink)),
      ),
    );

/// 工作区分屏整窗拖拽上下文：供各分屏标签栏与预览顶栏向 `ZiSplitWorkspace` 汇报抓手坐标并渲染实时整窗跟随快照。
class ZiSplitPaneDragScope extends InheritedWidget {
  const ZiSplitPaneDragScope({
    super.key,
    required this.onPointerDown,
    required this.onDragStarted,
    required this.onDragEnded,
    required this.buildFeedback,
    required super.child,
  });

  final void Function(SplitSlot slot, Offset globalPos) onPointerDown;
  final void Function(SplitSlot slot) onDragStarted;
  final void Function(SplitSlot slot) onDragEnded;
  final Widget Function(SplitSlot slot, String title, ZiDesignPalette palette) buildFeedback;

  static ZiSplitPaneDragScope? maybeOf(BuildContext context) =>
      context.dependOnInheritedWidgetOfExactType<ZiSplitPaneDragScope>();

  @override
  bool updateShouldNotify(ZiSplitPaneDragScope oldWidget) =>
      onPointerDown != oldWidget.onPointerDown ||
      onDragStarted != oldWidget.onDragStarted ||
      onDragEnded != oldWidget.onDragEnded ||
      buildFeedback != oldWidget.buildFeedback;
}

/// 跨窗口标签页拖拽状态追踪器：
/// 鼠标在源窗口内显示 Flutter 轻量幻影，拖出源窗口后自动切换为 Windows 顶层玻璃浮窗胶囊并探测目标 ZiAgent 窗口。
class ZiCrossWindowDragHelper {
  final ValueNotifier<bool> outsideSource = ValueNotifier<bool>(false);
  bool _active = false;
  bool _updateInFlight = false;
  int _lastUpdateMs = 0;
  StreamSubscription<void>? _captureLostSub;

  void start({
    required String payloadJson,
    required String title,
    required bool dark,
    required bool en,
  }) {
    if (!Platform.isWindows) return;
    _active = true;
    outsideSource.value = false;
    _lastUpdateMs = 0;
    _captureLostSub?.cancel();
    _captureLostSub = ZiWindowBridge.onCrossTabCaptureLost.listen((_) {
      _active = false;
      outsideSource.value = false;
    });
    unawaited(ZiWindowBridge.beginCrossWindowDrag(
      payloadJson: payloadJson,
      title: title,
      dark: dark,
      en: en,
    ));
  }

  void update() {
    if (!_active || _updateInFlight || !Platform.isWindows) return;
    final now = DateTime.now().millisecondsSinceEpoch;
    if (now - _lastUpdateMs < 16) return;
    _lastUpdateMs = now;
    _updateInFlight = true;
    ZiWindowBridge.updateCrossWindowDrag().then((res) {
      _updateInFlight = false;
      if (_active && outsideSource.value != res.outside) {
        outsideSource.value = res.outside;
      }
    }).catchError((_) {
      _updateInFlight = false;
    });
  }

  Future<void> finish({
    required bool wasAcceptedLocally,
    required Future<void> Function() onDetachTransferred,
    required Future<void> Function() onTearOffNewWindow,
  }) async {
    if (!_active) {
      outsideSource.value = false;
      return;
    }
    _active = false;
    _captureLostSub?.cancel();
    _captureLostSub = null;
    final wasOutside = outsideSource.value;
    outsideSource.value = false;
    if (!Platform.isWindows) return;
    final dragId = '${DateTime.now().microsecondsSinceEpoch}';
    final commit = !wasAcceptedLocally;
    final ackCompleter = commit ? Completer<bool>() : null;
    StreamSubscription<CrossTabAckEvent>? ackSub;
    if (ackCompleter != null) {
      ackSub = ZiWindowBridge.onCrossTabAck.listen((ev) {
        if (ev.dragId == dragId && !ackCompleter.isCompleted) {
          ackCompleter.complete(ev.ok);
        }
      });
    }
    try {
      final res = await ZiWindowBridge.endCrossWindowDrag(commit: commit, dragId: dragId);
      if (commit && res.droppedOnTarget && ackCompleter != null) {
        final ok = await ackCompleter.future.timeout(const Duration(milliseconds: 2200), onTimeout: () => false);
        if (ok) {
          await onDetachTransferred();
        }
      } else if (commit && (res.outside || wasOutside)) {
        await onTearOffNewWindow();
      }
    } finally {
      await ackSub?.cancel();
    }
  }

  void dispose() {
    if (_active && Platform.isWindows) {
      _active = false;
      unawaited(ZiWindowBridge.endCrossWindowDrag(commit: false, dragId: ''));
    }
    _captureLostSub?.cancel();
    _captureLostSub = null;
    outsideSource.dispose();
  }
}

Widget ziMenuDivider(ZiDesignPalette p) => ziDivider(p, margin: const EdgeInsets.symmetric(vertical: 4, horizontal: 6));

Widget ziCompactMenuRow(ZiDesignPalette p, String icon, String label, VoidCallback onTap, {bool danger = false}) => ZiMenuRow(
      icon: icon, iconSize: 13, label: label, danger: danger,
      fontSize: 12.2, fontWeight: FontWeight.w400,
      padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 6), radius: 7,
      palette: p, onTap: onTap,
    );

Widget ziPopupMenuCard({required ZiDesignPalette palette, required ZiThemePrefs prefs, required double width, required List<Widget> children}) =>
    ZiGlassPanel.fromPrefs(
      palette: palette, prefs: prefs, layer: ZiGlassLayer.popover,
      radius: 13, elevated: true, padding: const EdgeInsets.all(4),
      child: SizedBox(width: width, child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: children)),
    );

Widget ziConfirmDeleteMenuRow(
  ZiDesignPalette p, {
  required String confirmLabel,
  required String cancelLabel,
  required VoidCallback onConfirm,
  required VoidCallback onCancel,
  ZiButtonVariant confirmVariant = ZiButtonVariant.danger,
  double? fontSize,
  EdgeInsetsGeometry? buttonPadding,
}) =>
    Padding(
      padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 2),
      child: ZiConfirmPair(
        confirmLabel: confirmLabel, cancelLabel: cancelLabel, confirmVariant: confirmVariant,
        expand: true, fontSize: fontSize, buttonPadding: buttonPadding, palette: p, onConfirm: onConfirm, onCancel: onCancel,
      ),
    );

({Offset offset, Offset initial, bool fitsBelow}) ziComputePopupOffset({
  required BuildContext context,
  required GlobalKey? anchorKey,
  required double menuWidth,
  required double menuHeight,
  Offset? pointerGlobalPos,
  Offset defaultOffset = const Offset(12, 40),
}) {
  const pad = 10.0;
  final overlayRo = Overlay.maybeOf(context)?.context.findRenderObject();
  final overlayBox = overlayRo is RenderBox && overlayRo.hasSize ? overlayRo : null;
  final winSize = overlayBox?.size ?? MediaQuery.sizeOf(context);
  final anchorRo = anchorKey?.currentContext?.findRenderObject();
  if (anchorRo is! RenderBox || !anchorRo.hasSize) return (offset: defaultOffset, initial: const Offset(-6, 0), fitsBelow: true);
  final topLeft = anchorRo.localToGlobal(Offset.zero, ancestor: overlayBox);
  if (pointerGlobalPos != null) {
    final ptr = overlayBox != null ? overlayBox.globalToLocal(pointerGlobalPos) : pointerGlobalPos;
    final below = ptr.dy + menuHeight <= winSize.height - pad;
    final dx = (ptr.dx + 6.0).clamp(pad, math.max(pad, winSize.width - menuWidth - pad)) - topLeft.dx;
    final dy = below
        ? (ptr.dy - topLeft.dy).clamp(-topLeft.dy + pad, winSize.height - menuHeight - pad - topLeft.dy)
        : (ptr.dy - (topLeft.dy + anchorRo.size.height)).clamp(-(topLeft.dy + anchorRo.size.height) + menuHeight + pad, winSize.height - pad - (topLeft.dy + anchorRo.size.height));
    return (offset: Offset(dx, dy.toDouble()), initial: Offset(-4, below ? -4 : 4), fitsBelow: below);
  }
  final below = topLeft.dy + menuHeight <= winSize.height - pad;
  final dx = (topLeft.dx + anchorRo.size.width + 8.0).clamp(pad, math.max(pad, winSize.width - menuWidth - pad)) - topLeft.dx;
  return (offset: Offset(dx, below ? -2.0 : 2.0), initial: Offset(-6, below ? -2.0 : 2.0), fitsBelow: below);
}

/// 将根窗口 `globalPosition` 转换到目标 `Overlay` 局部坐标系并钳制在右下角安全区域，
/// 确保开启全局 `Transform.scale` 后弹窗仍紧贴鼠标右下方出现。
({Offset offset, bool fitsBelow}) ziComputeOverlayMenuPosition({
  required OverlayState overlay,
  required Offset globalPosition,
  required double menuWidth,
  required double menuHeight,
  Offset cursorGap = const Offset(4, 4),
  double edgePad = 8.0,
}) {
  final ro = overlay.context.findRenderObject();
  final box = ro is RenderBox && ro.hasSize ? ro : null;
  final size = box?.size ?? MediaQuery.sizeOf(overlay.context);
  final local = box != null ? box.globalToLocal(globalPosition) : globalPosition;
  final fitsBelow = local.dy + cursorGap.dy + menuHeight <= size.height - edgePad;
  final left = (local.dx + cursorGap.dx)
      .clamp(edgePad, math.max(edgePad, size.width - menuWidth - edgePad))
      .toDouble();
  final top = fitsBelow
      ? (local.dy + cursorGap.dy)
          .clamp(edgePad, math.max(edgePad, size.height - menuHeight - edgePad))
          .toDouble()
      : math.max(edgePad, local.dy - menuHeight - cursorGap.dy).toDouble();
  return (offset: Offset(left, top), fitsBelow: fitsBelow);
}

class ZiAnimatedSearchField extends StatelessWidget {
  const ZiAnimatedSearchField({
    super.key,
    required this.visible,
    required this.controller,
    required this.focusNode,
    required this.palette,
    required this.placeholder,
    required this.onChanged,
    required this.onClear,
    this.height = 31,
    this.backgroundColor,
    this.borderColor,
  });

  final bool visible;
  final TextEditingController controller;
  final FocusNode focusNode;
  final ZiDesignPalette palette;
  final String placeholder;
  final ValueChanged<String> onChanged;
  final VoidCallback onClear;
  final double height;
  final Color? backgroundColor, borderColor;

  @override
  Widget build(BuildContext context) => ZiCollapsible(
        expanded: visible,
        duration: const Duration(milliseconds: 170),
        reverseDuration: const Duration(milliseconds: 140),
        child: Padding(
          padding: const EdgeInsets.fromLTRB(10, 2, 10, 8),
          child: ZiTextFieldBox(
            controller: controller,
            focusNode: focusNode,
            palette: palette,
            height: height,
            padding: const EdgeInsets.symmetric(horizontal: 8),
            leadingIcon: 'search',
            placeholder: placeholder,
            backgroundColor: backgroundColor ?? palette.surface.withValues(alpha: palette.isDark ? 0.45 : 0.62),
            borderColor: borderColor,
            style: TextStyle(fontSize: 12.0, color: palette.ink),
            onChanged: onChanged,
            trailing: controller.text.isNotEmpty ? GestureDetector(onTap: onClear, child: ZiIcon('close', size: 12, color: palette.muted)) : null,
          ),
        ),
      );
}

BoxDecoration ziBottomLineDeco(ZiDesignPalette p, {Color? color, double width = 1.0}) =>
    BoxDecoration(color: color, border: Border(bottom: BorderSide(color: p.line, width: width)));

BoxDecoration ziTopLineDeco(ZiDesignPalette p, {Color? color, double width = 1.0}) =>
    BoxDecoration(color: color, border: Border(top: BorderSide(color: p.line, width: width)));

Widget ziSessionStatusGlyph({
  required bool busy,
  required bool hasError,
  required bool active,
  required ZiDesignPalette palette,
  double size = 12.5,
  Animation<double>? turns,
  Widget? identity,
}) {
  if (identity != null && !busy && !hasError) return identity;
  if (identity != null) {
    // 身份图标（Bot 头像/spark/globe 等）保留，忙碌/出错以右下角小徽标叠加，认得出是谁、也看得出状态。
    return Stack(
      clipBehavior: Clip.none,
      children: [
        identity,
        Positioned(
          right: -3,
          bottom: -3,
          child: busy ? ZiSpinIcon(turns: turns, size: 8, color: palette.brand, morph: true) : ZiIcon('alert', size: 8, color: palette.danger),
        ),
      ],
    );
  }
  return busy
      ? ZiSpinIcon(turns: turns, size: size, color: palette.brand, morph: true)
      : ZiIcon(hasError ? 'alert' : 'chat', size: size, color: hasError ? palette.danger : (active ? palette.ink : palette.muted));
}

Widget ziWorkspacePathRow({
  required String path,
  required ZiDesignPalette palette,
  required String chooseLabel,
  required VoidCallback onChoose,
  String? resetLabel,
  VoidCallback? onReset,
  String? chooseIcon,
  Color? badgeColor,
  double spacing = 8,
  bool resetFirst = false,
}) {
  final p = palette;
  final chooseBtn = ZiButton(label: chooseLabel, icon: chooseIcon, palette: p, onTap: onChoose);
  final resetBtn = (resetLabel != null && onReset != null)
      ? ZiButton(label: resetLabel, variant: ZiButtonVariant.link, palette: p, onTap: onReset)
      : null;
  return Wrap(
    spacing: spacing,
    runSpacing: 6,
    crossAxisAlignment: WrapCrossAlignment.center,
    alignment: resetFirst ? WrapAlignment.end : WrapAlignment.start,
    children: [
      ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 260),
        child: ZiBadge(
          label: path,
          color: badgeColor ?? p.muted,
          backgroundColor: p.shell,
          borderColor: p.line,
          fontSize: 11.4,
          fontWeight: FontWeight.w400,
          padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 5),
          radius: 7,
          mono: true,
        ),
      ),
      if (resetFirst && resetBtn != null) resetBtn,
      chooseBtn,
      if (!resetFirst && resetBtn != null) resetBtn,
    ],
  );
}

Widget ziEmptyPanel({
  required ZiDesignPalette palette,
  required String title,
  String? subtitle,
  Widget? leading,
  String? buttonLabel,
  String? buttonIcon,
  VoidCallback? onAction,
  EdgeInsetsGeometry padding = const EdgeInsets.all(24),
  bool card = false,
  bool horizontal = false,
}) {
  final p = palette;
  final textCol = Column(
    mainAxisSize: MainAxisSize.min,
    crossAxisAlignment: horizontal ? CrossAxisAlignment.start : CrossAxisAlignment.center,
    children: [
      Text(title, textAlign: horizontal ? TextAlign.start : TextAlign.center, style: TextStyle(fontSize: 13.0, fontWeight: FontWeight.w600, color: p.ink)),
      if (subtitle != null && subtitle.isNotEmpty) ...[
        const SizedBox(height: 4),
        Text(subtitle, textAlign: horizontal ? TextAlign.start : TextAlign.center, style: TextStyle(fontSize: 11.8, height: 1.5, color: p.muted)),
      ],
      if (buttonLabel != null && onAction != null) ...[
        const SizedBox(height: 12),
        ZiButton(label: buttonLabel, icon: buttonIcon, variant: ZiButtonVariant.primary, palette: p, onTap: onAction),
      ],
    ],
  );
  final body = Padding(
    padding: padding,
    child: horizontal
        ? Row(children: [if (leading != null) ...[leading, const SizedBox(width: 14)], Expanded(child: textCol)])
        : Column(mainAxisSize: MainAxisSize.min, children: [if (leading != null) ...[leading, const SizedBox(height: 10)], textCol]),
  );
  return card ? ZiGlassCard(palette: p, child: body) : Center(child: SingleChildScrollView(child: body));
}

Widget ziModalHeaderRow(ZiDesignPalette p, String title, VoidCallback onClose, {String? subtitle, Widget? leading}) => Row(
      children: [
        if (leading != null) ...[leading, const SizedBox(width: 10)],
        Expanded(
          child: subtitle == null
              ? Text(title, style: TextStyle(fontSize: 16, fontWeight: FontWeight.w700, color: p.ink))
              : Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(title, style: TextStyle(fontSize: 16, fontWeight: FontWeight.w700, color: p.ink)),
                    Text(subtitle, style: TextStyle(fontSize: 11.5, color: p.muted)),
                  ],
                ),
        ),
        ZiIconButton(icon: 'close', palette: p, onTap: onClose),
      ],
    );

BoxDecoration ziMutedCardDeco(
  ZiDesignPalette p, {
  double radius = 10,
  Color? color,
  Color? borderColor,
  double darkAlpha = 0.45,
  double lightAlpha = 0.72,
  List<BoxShadow>? boxShadow,
}) =>
    BoxDecoration(
      color: color ?? p.surface.withValues(alpha: p.isDark ? darkAlpha : lightAlpha),
      borderRadius: BorderRadius.circular(radius),
      border: Border.all(color: borderColor ?? p.line),
      boxShadow: boxShadow,
    );

Widget ziAnimatedChevron(
  bool open, {
  String icon = 'chevron',
  double size = 12.0,
  Color? color,
  double openTurns = 0.25,
  double closedTurns = 0.0,
  Duration duration = const Duration(milliseconds: 160),
  Curve curve = ZiMotion.enter,
}) =>
    AnimatedRotation(turns: open ? openTurns : closedTurns, duration: duration, curve: curve, child: ZiIcon(icon, size: size, color: color));

/// 统一居中半透明弹框包装，消除设置页重复的 `showGeneralDialog` 样板。
Future<T?> ziShowCenteredDialog<T>(
  BuildContext context, {
  required String barrierLabel,
  required WidgetBuilder builder,
}) =>
    showGeneralDialog<T>(
      context: context,
      barrierDismissible: true,
      barrierLabel: barrierLabel,
      barrierColor: const Color(0x66000000),
      transitionDuration: const Duration(milliseconds: 185),
      pageBuilder: (ctx, _, _) => Center(child: builder(ctx)),
      transitionBuilder: (_, anim, _, child) {
        final curved = CurvedAnimation(parent: anim, curve: ZiMotion.out, reverseCurve: Curves.easeIn);
        return FadeTransition(
          opacity: curved,
          child: ScaleTransition(
            scale: Tween<double>(begin: 0.945, end: 1.0).animate(curved),
            child: child,
          ),
        );
      },
    );

class ZiModalShell extends StatelessWidget {
  const ZiModalShell({super.key, required this.palette, required this.prefs, required this.maxWidth, required this.maxHeight, required this.padding, required this.onClose, required this.child});

  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final double maxWidth, maxHeight;
  final EdgeInsetsGeometry padding;
  final VoidCallback onClose;
  final Widget child;

  @override
  Widget build(BuildContext context) => SizedBox.expand(
        child: GestureDetector(
          onTap: onClose,
          child: Container(
            color: const Color(0x66000000),
            alignment: Alignment.center,
            padding: const EdgeInsets.all(24),
            child: GestureDetector(
              onTap: () {},
              child: ConstrainedBox(
                constraints: BoxConstraints(maxWidth: maxWidth, maxHeight: maxHeight),
                child: ZiCrossfadeEntrance(
                  offsetY: 10,
                  duration: const Duration(milliseconds: 200),
                  child: ZiGlassPanel.fromPrefs(palette: palette, prefs: prefs, layer: ZiGlassLayer.popover, radius: 18, elevated: true, padding: padding, child: child),
                ),
              ),
            ),
          ),
        ),
      );
}

class ZiSegmentControl<T> extends StatelessWidget {
  const ZiSegmentControl({
    super.key,
    required this.value,
    required this.palette,
    required this.options,
    this.tooltips,
    required this.onChanged,
  });

  final T value;
  final ZiDesignPalette palette;
  final List<(T, String)> options;
  final Map<T, String>? tooltips;
  final ValueChanged<T> onChanged;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return Container(
      padding: const EdgeInsets.all(2.5),
      decoration: BoxDecoration(color: p.shell, borderRadius: BorderRadius.circular(8), border: Border.all(color: p.line)),
      child: Wrap(
        spacing: 2,
        runSpacing: 2,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: [
          for (final (v, label) in options)
            () {
              final chip = ZiHoverTap(
                pressScale: 0.96,
                onTap: () => onChanged(v),
                builder: (_, hovered, _) {
                  final sel = v == value;
                  return AnimatedContainer(
                    duration: const Duration(milliseconds: 150),
                    curve: ZiMotion.out,
                    padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 3.5),
                    decoration: BoxDecoration(
                      color: sel ? p.surface : (hovered ? p.hover : const Color(0x00000000)),
                      borderRadius: BorderRadius.circular(6),
                      border: Border.all(color: sel ? p.line : const Color(0x00000000)),
                    ),
                    child: AnimatedDefaultTextStyle(
                      duration: const Duration(milliseconds: 150),
                      curve: ZiMotion.out,
                      style: TextStyle(fontSize: 11.4, fontWeight: sel ? FontWeight.w600 : FontWeight.w500, color: sel ? p.ink : (hovered ? p.ink : p.muted)),
                      child: Text(label),
                    ),
                  );
                },
              );
              final tip = tooltips?[v]?.trim();
              if (tip == null || tip.isEmpty) return chip;
              return ZiHoverTooltip(
                tooltip: tip,
                palette: p,
                wrapChrome: false,
                maxWidth: 250,
                child: chip,
              );
            }(),
        ],
      ),
    );
  }
}
