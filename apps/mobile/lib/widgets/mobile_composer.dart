import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math' as math;

import 'package:file_selector/file_selector.dart';
import 'package:flutter/foundation.dart' show ValueListenable;
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart'
    show
        ZiContextRingPainter,
        ZiImageMediaCodec,
        ZiInlineSlashTag,
        ziClassifyAttachmentSpec,
        ziClassifyFileAttachment,
        ziDecodeTextBytes;

import '../net/android_shell_channel.dart';
import '../theme/mobile_theme.dart';
import 'mobile_glass_motion.dart';
import 'mobile_icon.dart';

class _ZiMobileSelectionControls extends TextSelectionControls {
  _ZiMobileSelectionControls(this.color, this.palette);
  final Color color;
  final ZiMobilePalette palette;

  @override
  Size getHandleSize(double textLineHeight) => const Size(16, 16);

  @override
  Offset getHandleAnchor(TextSelectionHandleType type, double textLineHeight) => switch (type) {
        TextSelectionHandleType.left => const Offset(16, 0),
        TextSelectionHandleType.right => const Offset(0, 0),
        TextSelectionHandleType.collapsed => const Offset(8, 0),
      };

  @override
  Widget buildHandle(BuildContext context, TextSelectionHandleType type, double textLineHeight, [VoidCallback? onTap]) {
    final radius = switch (type) {
      TextSelectionHandleType.left => const BorderRadius.only(
          topLeft: Radius.circular(8), bottomLeft: Radius.circular(8), bottomRight: Radius.circular(8)),
      TextSelectionHandleType.right => const BorderRadius.only(
          topRight: Radius.circular(8), bottomLeft: Radius.circular(8), bottomRight: Radius.circular(8)),
      TextSelectionHandleType.collapsed => BorderRadius.circular(8),
    };
    return SizedBox(
      width: 16,
      height: 16,
      child: DecoratedBox(decoration: BoxDecoration(color: color, borderRadius: radius)),
    );
  }

  @override
  Widget buildToolbar(
    BuildContext context,
    Rect globalEditableRegion,
    double textLineHeight,
    Offset selectionMidpoint,
    List<TextSelectionPoint> endpoints,
    TextSelectionDelegate delegate,
    ValueListenable<ClipboardStatus>? clipboardStatus,
    Offset? lastSecondaryTapDownPosition,
  ) {
    // 玻璃工具栏（剪切/复制/粘贴/全选）：由框架按选区中点定位，这里只返回内容本身。
    final state = delegate as EditableTextState;
    final p = palette;
    final val = state.textEditingValue;
    final hasSel = !val.selection.isCollapsed;
    final hasText = val.text.isNotEmpty;
    final btns = <(String, VoidCallback)>[
      if (hasSel) ('剪切', () => state.cutSelection(SelectionChangedCause.toolbar)),
      if (hasSel) ('复制', () => state.copySelection(SelectionChangedCause.toolbar)),
      ('粘贴', () => state.pasteText(SelectionChangedCause.toolbar)),
      if (hasText && !(val.selection.baseOffset == 0 && val.selection.extentOffset == val.text.length))
        ('全选', () => state.selectAll(SelectionChangedCause.toolbar)),
    ];
    if (btns.isEmpty) return const SizedBox.shrink();
    return TextFieldTapRegion(
      child: ZiLiquidGlass(
        palette: p,
        isSheet: true,
        borderRadius: BorderRadius.circular(14),
        padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 4),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            for (var i = 0; i < btns.length; i++) ...[
              if (i > 0) Container(width: 0.5, height: 16, color: p.borderSoft),
              ZiSpringTap(
                onTap: btns[i].$2,
                pressDelta: 0.06,
                child: Padding(
                  padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
                  child: Text(
                    btns[i].$1,
                    style: TextStyle(
                      fontSize: 12.6,
                      fontWeight: FontWeight.w600,
                      color: p.fg,
                      decoration: TextDecoration.none,
                    ),
                  ),
                ),
              ),
            ],
          ],
        ),
      ),
    );
  }
}

/// 移动端统一输入框：EditableText 原生选择链（长按选词/拖拽手柄走框架内置识别器，位于渲染层最深处，
/// 不再经外层手势构建器转发，避免被祖先点按识别器抢占）；手柄与菜单样式保持品牌风格；
/// 外层 ZiBlockShellSwipe 让扇形切页/抽屉横滑在输入区让路。
class ZiMobileEditableField extends StatelessWidget {
  const ZiMobileEditableField({
    super.key,
    required this.palette,
    required this.controller,
    required this.focusNode,
    required this.style,
    this.placeholder,
    this.placeholderStyle,
    this.strutStyle,
    this.minLines,
    this.maxLines = 1,
    this.keyboardType,
    this.textInputAction,
    this.onChanged,
    this.onSubmitted,
    this.padding = EdgeInsets.zero,
    this.alignment = Alignment.centerLeft,
  });

  final ZiMobilePalette palette;
  final TextEditingController controller;
  final FocusNode focusNode;
  final TextStyle style;
  final String? placeholder;
  final TextStyle? placeholderStyle;
  final StrutStyle? strutStyle;
  final int? minLines;
  final int? maxLines;
  final TextInputType? keyboardType;
  final TextInputAction? textInputAction;
  final ValueChanged<String>? onChanged;
  final ValueChanged<String>? onSubmitted;
  final EdgeInsetsGeometry padding;
  final AlignmentGeometry alignment;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final effPlaceholderStyle =
        placeholderStyle ?? style.copyWith(color: p.fgMuted, fontWeight: FontWeight.w400);
    final kbType = keyboardType ?? (maxLines == 1 ? TextInputType.text : TextInputType.multiline);
    return ZiBlockShellSwipe(
      child: Padding(
        padding: padding,
        child: Stack(
          alignment: alignment,
          children: [
            if (placeholder != null && placeholder!.isNotEmpty)
              IgnorePointer(
                child: ValueListenableBuilder<TextEditingValue>(
                  valueListenable: controller,
                  builder: (_, val, _) => val.text.isEmpty
                      ? Text(
                          placeholder!,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          strutStyle: strutStyle,
                          style: effPlaceholderStyle,
                        )
                      : const SizedBox.shrink(),
                ),
              ),
            EditableText(
              controller: controller,
              focusNode: focusNode,
              minLines: minLines,
              maxLines: maxLines,
              strutStyle: strutStyle,
              keyboardType: kbType,
              textInputAction: textInputAction,
              onChanged: onChanged,
              onSubmitted: onSubmitted,
              style: style,
              cursorColor: p.brand,
              backgroundCursorColor: p.brandSoft,
              selectionColor: p.brandSoft,
              selectionControls: _ZiMobileSelectionControls(p.brand, p),
              enableInteractiveSelection: true,
              keyboardAppearance: p.isDark ? Brightness.dark : Brightness.light,
            ),
          ],
        ),
      ),
    );
  }
}

/// 输入栏内联模式标签（已激活的策略模式）：id 为模式名小写，label 为展示名。
typedef ZiMobileInlineTag = ({String id, String label, VoidCallback onRemove});

/// 1:1 复刻 Open Design 原型悬浮液态琉璃胶囊输入栏 (`pill-composer`)：
/// - `ZiLiquidGlass` 透光底座 + 聚焦 1.5px 悬浮微升 (`composerBgFocus`)
/// - 长文本溢出检测 + 右上角 `expand/collapse` 圆钮 + 向上滑拉手势无级展开 (`maxHeight: 48vh`)
/// - 展开后自动折行：上方多行文本区 + 下方左 `+` 附件 / 右 `sparkle` 思考强度 & 发送/停止按钮
class ZiMobilePillComposer extends StatefulWidget {
  const ZiMobilePillComposer({
    super.key,
    required this.palette,
    required this.controller,
    required this.focusNode,
    required this.placeholder,
    required this.busy,
    required this.onSend,
    this.onStop,
    this.onChanged,
    this.onPickAttachment,
    this.attachMenuOpen = false,
    this.hasAttachments = false,
    this.hasDock = false,
    this.showMentionButton = false,
    this.mentionOpen = false,
    this.onToggleMention,
    this.showModelEffort = true,
    this.modelSheetOpen = false,
    this.onToggleModelSheet,
    this.activeModelLabel,
    this.contextPct,
    this.inlineTags = const [],
    this.asyncMode = 'steer',
    this.sendOnEnter = true,
    this.auraIntensity = 1.0,
  });

  final ZiMobilePalette palette;
  final TextEditingController controller;
  final FocusNode focusNode;
  final String placeholder;
  final bool busy;
  final VoidCallback onSend;
  final VoidCallback? onStop;
  final ValueChanged<String>? onChanged;
  final VoidCallback? onPickAttachment;
  final bool attachMenuOpen;
  final bool hasAttachments;
  final bool hasDock;
  final bool showMentionButton;
  final bool mentionOpen;
  final VoidCallback? onToggleMention;
  final bool showModelEffort;
  final bool modelSheetOpen;
  final VoidCallback? onToggleModelSheet;
  final String? activeModelLabel;
  final double? contextPct;
  final List<ZiMobileInlineTag> inlineTags;
  final String asyncMode;
  final bool sendOnEnter;
  final double auraIntensity;

  @override
  State<ZiMobilePillComposer> createState() => _ZiMobilePillComposerState();
}

class _ZiMobilePillComposerState extends State<ZiMobilePillComposer> {
  final GlobalKey _fieldSlotKey = GlobalKey();
  bool _expanded = false;
  bool _focused = false;
  bool _lastMultiline = false;
  double _pullOffset = 0;
  String? _cachedMeasureText;
  double _cachedMeasureW = -1;
  bool _cachedMeasureExpanded = false;
  bool _cachedMultiline = false;
  bool _cachedShowExpand = false;

  @override
  void initState() {
    super.initState();
    widget.focusNode.addListener(_onFocusChanged);
    widget.controller.addListener(_onTextChanged);
  }

  @override
  void didUpdateWidget(covariant ZiMobilePillComposer oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.focusNode != widget.focusNode) {
      oldWidget.focusNode.removeListener(_onFocusChanged);
      widget.focusNode.addListener(_onFocusChanged);
    }
    if (oldWidget.controller != widget.controller) {
      oldWidget.controller.removeListener(_onTextChanged);
      widget.controller.addListener(_onTextChanged);
      _onTextChanged();
    }
    if (widget.modelSheetOpen && !oldWidget.modelSheetOpen && _expanded) {
      _expanded = false;
    }
  }

  @override
  void dispose() {
    widget.focusNode.removeListener(_onFocusChanged);
    widget.controller.removeListener(_onTextChanged);
    super.dispose();
  }

  void _onFocusChanged() {
    if (mounted) setState(() => _focused = widget.focusNode.hasFocus);
  }

  void _onTextChanged() {
    if (widget.controller.text.trim().isEmpty &&
        (_expanded || _lastMultiline) &&
        mounted) {
      setState(() {
        _expanded = false;
        _lastMultiline = false;
      });
    }
  }

  void _handleSend() {
    if (_expanded || _lastMultiline) {
      setState(() {
        _expanded = false;
        _lastMultiline = false;
      });
    }
    ZiHaptics.light();
    widget.onSend();
  }

  Widget _buildInputField(
    ZiMobilePalette p,
    double maxH, {
    required bool multiline,
    required bool showExpand,
  }) {
    const lineStyle = TextStyle(fontSize: 15, height: 1.4);
    const strut = StrutStyle(fontSize: 15, height: 1.4, forceStrutHeight: true);
    return ConstrainedBox(
      constraints: BoxConstraints(minHeight: multiline ? 44 : 34, maxHeight: maxH),
      child: ZiMobileEditableField(
        key: _fieldSlotKey,
        palette: p,
        controller: widget.controller,
        focusNode: widget.focusNode,
        minLines: 1,
        maxLines: multiline ? null : 4,
        strutStyle: strut,
        placeholder: widget.placeholder,
        placeholderStyle: lineStyle.copyWith(color: p.fgMuted),
        style: lineStyle.copyWith(color: p.fg),
        padding: multiline
            ? EdgeInsets.fromLTRB(6, 6.5, showExpand ? 38 : 6, 6.5)
            : const EdgeInsets.fromLTRB(4, 6.5, 4, 6.5),
        alignment: multiline ? Alignment.topLeft : Alignment.centerLeft,
        textInputAction: widget.sendOnEnter ? TextInputAction.send : TextInputAction.newline,
        onChanged: widget.onChanged,
        onSubmitted: (_) {
          if (widget.sendOnEnter && widget.controller.text.trim().isNotEmpty) _handleSend();
        },
      ),
    );
  }

  Widget _buildMentionBtn(ZiMobilePalette p) => ZiSpringTap(
        onTap: widget.onToggleMention,
        auraIntensity: widget.auraIntensity,
        pressDelta: 0.10,
        child: AnimatedContainer(
          duration: const Duration(milliseconds: 180),
          width: 34,
          height: 34,
          decoration: BoxDecoration(
            shape: BoxShape.circle,
            color: widget.mentionOpen ? p.brandSoft : p.composerBtnBg,
            border: Border.all(color: widget.mentionOpen ? p.brandRing : p.glassEdge, width: 1),
          ),
          alignment: Alignment.center,
          child: Text('@', style: TextStyle(fontSize: 15, fontWeight: FontWeight.w700, color: widget.mentionOpen ? p.brand : p.fgSecondary)),
        ),
      );

  Widget _buildAttachBtn(ZiMobilePalette p) => ZiSpringTap(
        onTap: widget.onPickAttachment,
        auraIntensity: widget.auraIntensity,
        pressDelta: 0.10,
        child: AnimatedContainer(
          duration: const Duration(milliseconds: 180),
          width: 34,
          height: 34,
          decoration: BoxDecoration(
            color: widget.attachMenuOpen ? p.brandSoft : p.composerBtnBg,
            shape: BoxShape.circle,
            border: Border.all(color: widget.attachMenuOpen ? p.brandRing : p.glassEdge, width: 1),
          ),
          child: Center(
            child: AnimatedRotation(
              turns: widget.attachMenuOpen ? 0.125 : 0,
              duration: const Duration(milliseconds: 220),
              curve: ZiMobileMotion.spring,
              child: ZiMobileIcon('plus', size: 17, color: widget.attachMenuOpen ? p.brand : p.fg),
            ),
          ),
        ),
      );

  Widget _buildModelTriggerBtn(ZiMobilePalette p, {bool showLabel = false}) {
    final pct = widget.contextPct;
    // 与桌面 _ContextRingButton 对齐：圆环常显（>80 红 / >55 琥珀 / >25 品牌 / 其余淡色），不再 50% 以下隐藏。
    final hasRing = pct != null;
    final ringCol = (pct ?? 0) > 80
        ? const Color(0xFFEF4444)
        : ((pct ?? 0) > 55 ? p.warnAmber : ((pct ?? 0) > 25 ? p.brand : p.fgSecondary.withValues(alpha: 0.62)));
    final label = widget.activeModelLabel?.trim() ?? '';
    final iconNode = SizedBox(
      width: 28,
      height: 28,
      child: Stack(
        alignment: Alignment.center,
        children: [
          if (hasRing)
            CustomPaint(
              size: const Size.square(26),
              painter: ZiContextRingPainter(
                pct: pct,
                trackColor: p.borderSubtle,
                ringColor: ringCol,
                strokeWidth: 1.7,
              ),
            ),
          ZiMobileIcon('sparkle', size: hasRing ? 15.5 : 18, color: widget.modelSheetOpen ? p.brand : p.fgSecondary),
        ],
      ),
    );
    return ZiSpringTap(
      onTap: () {
        if (_expanded) setState(() => _expanded = false);
        widget.onToggleModelSheet?.call();
      },
      auraIntensity: widget.auraIntensity,
      pressDelta: 0.10,
      child: AnimatedContainer(
        duration: const Duration(milliseconds: 180),
        height: 34,
        constraints: BoxConstraints(minWidth: 34, maxWidth: showLabel && label.isNotEmpty ? 168 : 34),
        padding: showLabel && label.isNotEmpty ? const EdgeInsets.fromLTRB(6, 0, 9, 0) : EdgeInsets.zero,
        decoration: BoxDecoration(
          borderRadius: BorderRadius.circular(999),
          color: widget.modelSheetOpen
              ? p.brandSoft
              : (showLabel && label.isNotEmpty ? p.surfaceSubtle.withValues(alpha: 0.65) : const Color(0x00000000)),
          border: showLabel && label.isNotEmpty
              ? Border.all(color: widget.modelSheetOpen ? p.brandRing : p.borderSubtle, width: 0.6)
              : null,
        ),
        alignment: Alignment.center,
        child: showLabel && label.isNotEmpty
            ? Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  iconNode,
                  const SizedBox(width: 4),
                  Flexible(
                    child: Text(
                      label,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(fontSize: 11.4, fontWeight: FontWeight.w600, color: widget.modelSheetOpen ? p.brand : p.fgSecondary),
                    ),
                  ),
                ],
              )
            : iconNode,
      ),
    );
  }

  Widget _buildSendBtn(ZiMobilePalette p) => ValueListenableBuilder<TextEditingValue>(
        valueListenable: widget.controller,
        builder: (_, val, _) {
          final hasText = val.text.trim().isNotEmpty || widget.hasAttachments;
          final showStop = widget.busy && !hasText && widget.onStop != null;
          return ZiSpringTap(
            onTap: showStop ? () { ZiHaptics.medium(); widget.onStop?.call(); } : (hasText ? _handleSend : null),
            auraIntensity: widget.auraIntensity,
            pressDelta: 0.11,
            child: AnimatedContainer(
              duration: const Duration(milliseconds: 180),
              width: 34,
              height: 34,
              decoration: BoxDecoration(
                shape: BoxShape.circle,
                color: showStop ? p.brand : (hasText ? p.fg : p.composerBtnBg),
              ),
              child: Center(
                child: showStop
                    ? Container(width: 11, height: 11, decoration: BoxDecoration(color: p.onBrand, borderRadius: BorderRadius.circular(2.5)))
                    : ZiMobileIcon('send', size: 15, color: hasText ? p.bg : p.fgMuted),
              ),
            ),
          );
        },
      );

  Widget _buildExpandBtn(ZiMobilePalette p, bool expanded) => ZiSpringTap(
        onTap: () => setState(() => _expanded = !_expanded),
        pressDelta: 0.10,
        child: Container(
          width: 28,
          height: 28,
          decoration: BoxDecoration(
            shape: BoxShape.circle,
            color: p.composerBtnBg,
            border: Border.all(color: p.glassEdge, width: 1),
          ),
          child: Center(
            child: ZiMobileIcon(
              expanded ? 'composer-collapse' : 'composer-expand',
              size: 13.5,
              color: p.fgSecondary,
            ),
          ),
        ),
      );

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final amp = widget.auraIntensity.clamp(0.25, 1.4);
    final size = MediaQuery.sizeOf(context);
    final viewInsetsBottom = MediaQuery.viewInsetsOf(context).bottom;
    final pad = MediaQuery.paddingOf(context);
    final visibleH = size.height - viewInsetsBottom - pad.top - pad.bottom;
    final reserved = 128.0 + (widget.hasAttachments ? 76.0 : 0.0) + (widget.hasDock ? 40.0 : 0.0) + 66.0;
    final availMaxH = (visibleH - reserved).clamp(52.0, 340.0);
    final expandedMaxH = math.min((size.height * 0.48).clamp(150.0, 340.0), availMaxH);
    const double collapsedMaxH = 150.0;
    const lineStyle = TextStyle(fontSize: 15, height: 1.4);
    const strut = StrutStyle(fontSize: 15, height: 1.4, forceStrutHeight: true);
    final locale = Localizations.maybeLocaleOf(context);

    return ZiBlockShellSwipe(
      child: ValueListenableBuilder<TextEditingValue>(
        valueListenable: widget.controller,
        builder: (_, val, _) => LayoutBuilder(
          builder: (_, box) {
            final totalW = box.maxWidth.isFinite ? box.maxWidth : 340.0;
            final txt = val.text;
            final leftBtnsW = (widget.onPickAttachment != null ? 40.0 : 0.0) +
                (widget.showMentionButton ? 40.0 : 0.0);
            final rightBtnsW = 4.0 + (widget.showModelEffort ? 38.0 : 0.0) + 34.0;
            final availSingle = math.max(56.0, totalW - 12.0 - leftBtnsW - rightBtnsW - 8.0);

            bool multiline;
            bool showExpand;
            if (_cachedMeasureText == txt &&
                (_cachedMeasureW - totalW).abs() < 0.5 &&
                _cachedMeasureExpanded == _expanded) {
              multiline = _cachedMultiline;
              showExpand = _cachedShowExpand;
            } else {
              multiline = txt.contains('\n');
              if (!multiline && txt.isNotEmpty) {
                final tpSingle = TextPainter(
                  text: TextSpan(text: txt, style: lineStyle),
                  strutStyle: strut,
                  textDirection: TextDirection.ltr,
                  locale: locale,
                  maxLines: 1,
                )..layout(maxWidth: availSingle);
                multiline = tpSingle.didExceedMaxLines ||
                    tpSingle.width >= (_lastMultiline ? availSingle - 10.0 : availSingle - 2.0);
                tpSingle.dispose();
              }
              _lastMultiline = multiline;
              showExpand = false;
              if (multiline) {
                final tpMulti = TextPainter(
                  text: TextSpan(text: txt, style: lineStyle),
                  strutStyle: strut,
                  textDirection: TextDirection.ltr,
                  locale: locale,
                )..layout(maxWidth: math.max(80.0, totalW - 16.0 - 12.0));
                final naturalH = tpMulti.height + 13.0;
                tpMulti.dispose();
                showExpand = (_expanded && naturalH > collapsedMaxH - 16.0) ||
                    naturalH > collapsedMaxH - 4.0;
              }
              _cachedMeasureText = txt;
              _cachedMeasureW = totalW;
              _cachedMeasureExpanded = _expanded;
              _cachedMultiline = multiline;
              _cachedShowExpand = showExpand;
            }
            final isExpanded = multiline && _expanded && showExpand;
            // 输入框填充统一抬至近不透：半透明填充会让聊天文字透出叠成灰影。
            final composerFill = _focused ? p.composerBgFocus : p.composerBg;
            final composerFillSolid =
                composerFill.a >= 0.94 ? composerFill : composerFill.withValues(alpha: 0.94);

            return AnimatedContainer(
              duration: const Duration(milliseconds: 280),
              curve: ZiMobileMotion.spring,
              // 悬浮感只靠这一道贴边软影（落在不透明页面上，不压玻璃面，不发黑）。
              decoration: BoxDecoration(
                borderRadius: BorderRadius.circular(multiline ? 22 : 24),
                boxShadow: [
                  BoxShadow(color: const Color(0xFF111215).withValues(alpha: p.isDark ? 0.35 : 0.10), blurRadius: 18, offset: const Offset(0, 6)),
                ],
              ),
              transform: _focused
                  ? (Matrix4.identity()..translateByDouble(0, -1.5 * amp, 0, 1)..scaleByDouble(1.0 + 0.005 * amp, 1.0 + 0.005 * amp, 1, 1))
                  : Matrix4.identity(),
              transformAlignment: Alignment.center,
              child: ZiLiquidGlass(
                palette: p,
                borderRadius: BorderRadius.circular(multiline ? 22 : 24),
                scope: GlassScope.composer,
                backgroundOverride: composerFillSolid,
                edgeColorOverride: _focused ? p.composerGlassRing : p.glassEdge,
                padding: multiline ? const EdgeInsets.fromLTRB(8, 8, 8, 6) : const EdgeInsets.all(6),
                child: Stack(
                  clipBehavior: Clip.none,
                  children: [
                    Column(
                      mainAxisSize: MainAxisSize.min,
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        if (widget.inlineTags.isNotEmpty)
                          Padding(
                            padding: const EdgeInsets.fromLTRB(10, 8, 10, 6),
                            child: Wrap(
                              spacing: 6,
                              runSpacing: 6,
                              children: [for (final t in widget.inlineTags) ZiInlineSlashTag(label: t.label, foreground: p.brand, background: p.brandSoft, onRemove: t.onRemove)],
                            ),
                          ),
                    if (multiline)
                      Column(
                        mainAxisSize: MainAxisSize.min,
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: [
                          _buildInputField(p, isExpanded ? expandedMaxH : collapsedMaxH, multiline: true, showExpand: showExpand),
                          const SizedBox(height: 6),
                          Row(children: [
                            if (widget.onPickAttachment != null) _buildAttachBtn(p),
                            if (widget.onPickAttachment != null && widget.showMentionButton) const SizedBox(width: 6),
                            if (widget.showMentionButton) _buildMentionBtn(p),
                            const Spacer(),
                            if (widget.showModelEffort) ...[_buildModelTriggerBtn(p, showLabel: true), const SizedBox(width: 4)],
                            _buildSendBtn(p),
                          ]),
                        ],
                      )
                    else
                      Row(
                        crossAxisAlignment: CrossAxisAlignment.end,
                        children: [
                          if (widget.onPickAttachment != null) ...[_buildAttachBtn(p), const SizedBox(width: 6)],
                          if (widget.showMentionButton) ...[_buildMentionBtn(p), const SizedBox(width: 6)],
                          Expanded(child: _buildInputField(p, collapsedMaxH, multiline: false, showExpand: false)),
                          const SizedBox(width: 4),
                          if (widget.showModelEffort) ...[_buildModelTriggerBtn(p), const SizedBox(width: 4)],
                          _buildSendBtn(p),
                        ],
                      ),
                      ],
                    ),
                    if (showExpand) ...[
                      Positioned(
                        top: -2, left: 48, right: 48, height: 16,
                        child: GestureDetector(
                          behavior: HitTestBehavior.opaque,
                          onVerticalDragUpdate: (d) {
                            _pullOffset += d.delta.dy;
                            if (!_expanded && _pullOffset < -20) {
                              ZiHaptics.light();
                              setState(() { _expanded = true; _pullOffset = 0; });
                            } else if (_expanded && _pullOffset > 24) {
                              setState(() { _expanded = false; _pullOffset = 0; });
                            }
                          },
                          onVerticalDragEnd: (_) => _pullOffset = 0,
                          child: Center(
                            child: Container(
                              width: 28,
                              height: 3,
                              decoration: BoxDecoration(color: p.borderStrong.withValues(alpha: 0.7), borderRadius: BorderRadius.circular(999)),
                            ),
                          ),
                        ),
                      ),
                      Positioned(top: 2, right: 2, child: _buildExpandBtn(p, isExpanded)),
                    ],
                  ],
                ),
              ),
            );
          },
        ),
      ),
    );
  }
}

class ZiMobilePendingAttachment {
  const ZiMobilePendingAttachment({
    required this.label,
    required this.kind,
    this.mediaType,
    this.base64,
    this.bytes,
    this.localPath,
    this.inlineText,
    this.sizeBytes,
  });

  final String label;
  final String kind; // image | text | document | audio | video | file
  final String? mediaType;
  final String? base64;
  final Uint8List? bytes;
  final String? localPath;
  final String? inlineText;
  final int? sizeBytes;

  Map<String, Object?> toDraftMap() => {
        'label': label,
        'kind': kind,
        if (mediaType != null) 'media_type': mediaType,
        if (base64 != null) 'base64': base64,
        if (bytes != null) 'bytes': bytes,
        if (localPath != null) 'local_path': localPath,
        if (inlineText != null) 'text': inlineText,
        if (sizeBytes != null) 'size_bytes': sizeBytes,
      };

  factory ZiMobilePendingAttachment.fromDraftMap(Map<Object?, Object?> m) => ZiMobilePendingAttachment(
        label: m['label']?.toString() ?? 'file',
        kind: m['kind']?.toString() ?? 'file',
        mediaType: m['media_type']?.toString(),
        base64: m['base64']?.toString(),
        bytes: m['bytes'] is Uint8List ? m['bytes'] as Uint8List : null,
        localPath: m['local_path']?.toString(),
        inlineText: m['text']?.toString(),
        sizeBytes: m['size_bytes'] is num ? (m['size_bytes'] as num).toInt() : null,
      );
}

Future<Uint8List> _readHeadBytes(File f, {int maxBytes = 8192}) async {
  final raf = await f.open();
  try {
    return await raf.read(maxBytes);
  } finally {
    await raf.close();
  }
}

Future<List<ZiMobilePendingAttachment>> ziPickMobileAttachments(
  String source,
  ValueChanged<String> showToast,
) async {
  try {
    final picked = <({String path, String name, String? mime, int size})>[];
    if (AndroidShellChannel.isAndroid) {
      final res = source == 'camera'
          ? await AndroidShellChannel.capturePhoto()
          : await AndroidShellChannel.pickMedia(mode: source == 'photo' ? 'photo' : 'file', multiple: source != 'camera');
      switch (res.status) {
        case MediaPickStatus.permissionDenied:
          showToast('需要相机权限才能拍照，请授权后重试');
          return const [];
        case MediaPickStatus.permissionPermanentlyDenied:
          showToast('相机权限已被拒绝，请在系统设置中开启');
          return const [];
        case MediaPickStatus.error:
          showToast(res.message ?? '选择附件失败');
          return const [];
        case MediaPickStatus.cancelled || MediaPickStatus.unsupported:
          return const [];
        case MediaPickStatus.ok:
          for (final f in res.files) {
            picked.add((path: f.path, name: f.name, mime: f.mime, size: f.size));
          }
      }
    } else {
      if (source == 'camera') {
        showToast('当前设备不支持系统相机，请从照片或文件选择');
        return const [];
      }
      final groups = source == 'photo'
          ? [XTypeGroup(label: 'image', extensions: ZiImageMediaCodec.candidateImageExtensions.toList())]
          : const [XTypeGroup(label: 'Files')];
      final files = await openFiles(acceptedTypeGroups: groups);
      for (final xf in files) {
        final f = File(xf.path);
        final sz = await f.exists() ? await f.length() : await xf.length();
        picked.add((path: xf.path, name: xf.name, mime: xf.mimeType, size: sz));
      }
    }

    final out = <ZiMobilePendingAttachment>[];
    for (final item in picked) {
      final f = File(item.path);
      if (!await f.exists()) continue;
      final size = item.size > 0 ? item.size : await f.length();
      final head = await _readHeadBytes(f);
      final cls = ziClassifyFileAttachment(item.name, headBytes: head);
      if ((source == 'camera' || source == 'photo') && cls.kind != 'image') {
        showToast('「${item.name}」不是有效图片，请从「文件」中选择');
        continue;
      }
      if (cls.kind == 'image') {
        final sniffed = ZiImageMediaCodec.sniffMime(head);
        const nativeMimes = {'image/jpeg', 'image/png', 'image/webp', 'image/gif'};
        if (sniffed != null && nativeMimes.contains(sniffed) && size > 0 && size <= ZiImageMediaCodec.defaultMaxBytes) {
          out.add(ZiMobilePendingAttachment(
            label: item.name,
            kind: 'image',
            mediaType: sniffed,
            localPath: item.path,
            sizeBytes: size,
          ));
          continue;
        }
        if (size <= ZiImageMediaCodec.maxFallbackBytes) {
          final raw = await f.readAsBytes();
          final norm = await ZiImageMediaCodec.normalize(raw, fileName: item.name);
          if (norm != null) {
            out.add(ZiMobilePendingAttachment(
              label: norm.fileName,
              kind: 'image',
              mediaType: norm.mediaType,
              bytes: norm.bytes,
              localPath: identical(norm.bytes, raw) ? item.path : null,
              sizeBytes: norm.bytes.length,
            ));
            continue;
          }
        }
        if (sniffed == null) {
          if (source == 'photo' || source == 'camera') {
            showToast('无法解析图片「${item.name}」');
            continue;
          }
          out.add(ZiMobilePendingAttachment(label: item.name, kind: 'file', mediaType: item.mime, localPath: item.path, sizeBytes: size));
          continue;
        }
        out.add(ZiMobilePendingAttachment(label: item.name, kind: 'image', mediaType: cls.mediaType ?? item.mime, localPath: item.path, sizeBytes: size));
        continue;
      }
      String? inlineText;
      if (cls.kind == 'text' && size > 0 && size <= 32 * 1024) {
        inlineText = ziDecodeTextBytes(await f.readAsBytes());
      }
      out.add(ZiMobilePendingAttachment(
        label: item.name,
        kind: cls.kind,
        mediaType: cls.mediaType ?? item.mime,
        localPath: item.path,
        inlineText: inlineText,
        sizeBytes: size,
      ));
    }
    return out;
  } catch (e) {
    showToast('读取附件失败：$e');
    return const [];
  }
}

class ZiMobileAttachMenu extends StatelessWidget {
  const ZiMobileAttachMenu({
    super.key,
    required this.open,
    required this.palette,
    required this.auraIntensity,
    required this.onPickSource,
    this.showSlashCommands = false,
    this.onInsertSlash,
    this.activeModes = const [],
    this.goalActive = false,
    this.onToggleMode,
  });

  final bool open;
  final ZiMobilePalette palette;
  final double auraIntensity;
  final ValueChanged<String> onPickSource;
  final bool showSlashCommands;
  final ValueChanged<String>? onInsertSlash;
  final List<String> activeModes;
  final bool goalActive;
  final ValueChanged<String>? onToggleMode;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final modes = <(String id, String icon, String label, bool active)>[
      ('plan', 'mode-plan', '方案规划', activeModes.contains('Plan')),
      ('goal', 'mode-goal', '目标驱动', goalActive),
    ];
    return ZiLiquidPopover(
      open: open,
      palette: p,
      auraIntensity: auraIntensity,
      fromBottom: true,
      alignment: Alignment.bottomLeft,
      borderRadius: BorderRadius.circular(20),
      padding: const EdgeInsets.all(8),
      width: showSlashCommands ? 222 : 216,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(children: [
            for (final item in const [('camera', '拍照'), ('photo', '照片'), ('file', '文件')])
              Expanded(
                child: Padding(
                  padding: const EdgeInsets.symmetric(horizontal: 2),
                  child: ZiSpringTap(
                    onTap: () => onPickSource(item.$1),
                    pressDelta: 0.06,
                    child: Container(
                      padding: EdgeInsets.symmetric(vertical: showSlashCommands ? 9 : 10),
                      decoration: BoxDecoration(color: p.tileBg, borderRadius: BorderRadius.circular(12), border: Border.all(color: p.borderSubtle, width: 0.6)),
                      child: Column(mainAxisSize: MainAxisSize.min, children: [
                        ZiMobileIcon(item.$1, size: showSlashCommands ? 18 : 19, color: p.fg),
                        SizedBox(height: showSlashCommands ? 4 : 5),
                        Text(item.$2, style: TextStyle(fontSize: 11.3, fontWeight: FontWeight.w600, color: p.fg)),
                      ]),
                    ),
                  ),
                ),
              ),
          ]),
          if (showSlashCommands && (onToggleMode != null || onInsertSlash != null)) ...[
            Container(height: 0.5, margin: const EdgeInsets.symmetric(vertical: 7, horizontal: 2), color: p.borderSubtle),
            for (final m in modes)
              ZiSpringTap(
                onTap: () {
                  if (onToggleMode != null) {
                    onToggleMode!(m.$1);
                  } else {
                    onInsertSlash?.call('/${m.$1} ');
                  }
                },
                pressDelta: 0.04,
                child: Container(
                  padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 7.5),
                  decoration: BoxDecoration(
                    color: m.$4 ? p.brandSoft : const Color(0x00000000),
                    borderRadius: BorderRadius.circular(11),
                  ),
                  child: Row(children: [
                    ZiMobileIcon(m.$2, size: 15.5, color: m.$4 ? p.brand : p.fgSecondary),
                    const SizedBox(width: 9),
                    Expanded(
                      child: Text(
                        m.$3,
                        style: TextStyle(fontSize: 12.8, fontWeight: m.$4 ? FontWeight.w600 : FontWeight.w500, color: m.$4 ? p.brand : p.fg),
                      ),
                    ),
                    if (m.$4) ZiMobileIcon('check', size: 14, color: p.brand),
                  ]),
                ),
              ),
          ],
        ],
      ),
    );
  }
}

class ZiMobilePendingStrip extends StatelessWidget {
  const ZiMobilePendingStrip({super.key, required this.items, required this.palette, required this.onRemoveAt});

  final List<ZiMobilePendingAttachment> items;
  final ZiMobilePalette palette;
  final ValueChanged<int> onRemoveAt;

  static Widget _buildFileChip(ZiMobilePendingAttachment item, int index, ZiMobilePalette p, ValueChanged<int> onRemoveAt) {
    final spec = ziClassifyAttachmentSpec(
      kind: item.kind,
      title: item.label,
      mediaType: item.mediaType,
      sizeBytes: item.sizeBytes,
      isPureBlack: false,
    );
    final mappedIcon = switch (spec.icon) { 'image' => 'photo', 'skill' => 'spark', final v? => v, null => null };
    return Container(
      padding: const EdgeInsets.fromLTRB(6, 5, 8, 5),
      decoration: BoxDecoration(color: p.surfaceElevated, borderRadius: BorderRadius.circular(11), border: Border.all(color: p.borderSoft)),
      child: Row(mainAxisSize: MainAxisSize.min, children: [
        Container(
          width: 26,
          height: 26,
          decoration: BoxDecoration(
            borderRadius: BorderRadius.circular(7),
            gradient: LinearGradient(begin: Alignment.topLeft, end: Alignment.bottomRight, colors: spec.colors),
          ),
          child: Center(
            child: mappedIcon != null
                ? ZiMobileIcon(mappedIcon, size: 13, color: const Color(0xFFFFFFFF))
                : Text(spec.tag, style: const TextStyle(fontSize: 8.5, fontWeight: FontWeight.w700, color: Color(0xFFFFFFFF), fontFamily: 'monospace')),
          ),
        ),
        const SizedBox(width: 7),
        ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 170),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Text(item.label, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.5, fontWeight: FontWeight.w600, color: p.fg)),
              Text(spec.sub, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 9.8, color: p.fgMuted)),
            ],
          ),
        ),
        const SizedBox(width: 6),
        GestureDetector(onTap: () => onRemoveAt(index), child: ZiMobileIcon('close', size: 12, color: p.fgMuted)),
      ]),
    );
  }

  Widget _buildImageThumb(ZiMobilePendingAttachment item, int index, int imageOrder, int totalImages, ZiMobilePalette p) {
    Widget fallback() => Center(child: ZiMobileIcon('photo', size: 22, color: p.brand));
    Widget? img;
    if (item.bytes != null && item.bytes!.isNotEmpty) {
      img = Image.memory(item.bytes!, width: 60, height: 60, cacheWidth: 180, fit: BoxFit.cover, errorBuilder: (_, _, _) => fallback());
    } else if (item.localPath != null && item.localPath!.isNotEmpty) {
      img = Image.file(File(item.localPath!), width: 60, height: 60, cacheWidth: 180, fit: BoxFit.cover, errorBuilder: (_, _, _) => fallback());
    } else if (item.base64 != null && item.base64!.isNotEmpty) {
      try {
        img = Image.memory(base64Decode(item.base64!), width: 60, height: 60, cacheWidth: 180, fit: BoxFit.cover, errorBuilder: (_, _, _) => fallback());
      } catch (_) {}
    }
    return SizedBox(
      width: 60,
      height: 60,
      child: Stack(
        clipBehavior: Clip.none,
        children: [
          Container(
            width: 60,
            height: 60,
            decoration: BoxDecoration(color: p.surfaceElevated, borderRadius: BorderRadius.circular(12), border: Border.all(color: p.borderSoft, width: 0.75), ),
            clipBehavior: Clip.antiAlias,
            child: img ?? fallback(),
          ),
          if (totalImages >= 2)
            Positioned(
              left: 4,
              top: 4,
              child: Container(
                padding: const EdgeInsets.symmetric(horizontal: 4.5, vertical: 1),
                decoration: BoxDecoration(color: const Color(0xCC111215), borderRadius: BorderRadius.circular(5)),
                child: Text('图$imageOrder', style: const TextStyle(fontSize: 9.2, fontWeight: FontWeight.w700, color: Color(0xFFFFFFFF), height: 1.1)),
              ),
            ),
          Positioned(
            top: 3,
            right: 3,
            child: GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTap: () => onRemoveAt(index),
              child: Container(
                width: 18,
                height: 18,
                decoration: BoxDecoration(color: const Color(0xB8111215), shape: BoxShape.circle, border: Border.all(color: const Color(0x55FFFFFF), width: 0.6)),
                child: const Center(child: ZiMobileIcon('close', size: 10, color: Color(0xFFFFFFFF))),
              ),
            ),
          ),
        ],
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    if (items.isEmpty) return const SizedBox.shrink();
    final p = palette;
    final imgIdx = [for (var i = 0; i < items.length; i++) if (items[i].kind == 'image') i];
    final fileIdx = [for (var i = 0; i < items.length; i++) if (items[i].kind != 'image') i];
    return Padding(
      padding: const EdgeInsets.only(bottom: 8),
      child: ConstrainedBox(
        constraints: const BoxConstraints(maxHeight: 132),
        child: SingleChildScrollView(
          physics: const BouncingScrollPhysics(),
          child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.start, children: [
            if (imgIdx.isNotEmpty)
              Wrap(
                spacing: 7,
                runSpacing: 7,
                children: [
                  for (var k = 0; k < imgIdx.length; k++)
                    _buildImageThumb(items[imgIdx[k]], imgIdx[k], k + 1, imgIdx.length, p),
                ],
              ),
            if (imgIdx.isNotEmpty && fileIdx.isNotEmpty) const SizedBox(height: 6),
            if (fileIdx.isNotEmpty)
              Wrap(spacing: 6, runSpacing: 6, children: [
                for (final i in fileIdx) _buildFileChip(items[i], i, p, onRemoveAt),
              ]),
          ]),
        ),
      ),
    );
  }
}

void ziRestoreComposerDraft(
  TextEditingController ctrl,
  String rawText,
  List<ZiMobilePendingAttachment> draftAtts,
  List<ZiMobilePendingAttachment> targetAtts,
) {
  if (rawText.isNotEmpty) {
    final merged = ctrl.text.isEmpty ? rawText : '$rawText\n${ctrl.text}';
    ctrl.value = TextEditingValue(text: merged, selection: TextSelection.collapsed(offset: merged.length));
  }
  if (draftAtts.isNotEmpty) targetAtts.insertAll(0, draftAtts);
}

/// 移动端输入栏上方活跃策略模式胶囊条（计划模式、切回普通与附件上传进度；探索已内化、代理融合全局，无常驻胶囊）。
class ZiMobileActiveModesBar extends StatelessWidget {
  const ZiMobileActiveModesBar({
    super.key,
    required this.palette,
    required this.modes,
    this.uploadProgress,
    this.onToggleMode,
    this.onResetNormal,
  });

  final ZiMobilePalette palette;
  final List<String> modes;
  final String? uploadProgress;
  final void Function(String mode, bool enabled)? onToggleMode;
  final VoidCallback? onResetNormal;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final hasProgress = uploadProgress != null && uploadProgress!.isNotEmpty;
    final visibleModes = [
      for (final m in modes)
        if (m == 'Plan') m,
    ];
    if (visibleModes.isEmpty && !hasProgress) return const SizedBox.shrink();

    Widget chip(String label, {VoidCallback? onTap, bool highlight = true, bool showClose = false}) => ZiSpringTap(
          onTap: onTap,
          pressDelta: 0.05,
          child: Container(
            padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3.5),
            decoration: BoxDecoration(
              color: highlight ? p.brandSoft : p.surfaceElevated,
              borderRadius: BorderRadius.circular(999),
              border: Border.all(color: highlight ? p.brandRing : p.borderSubtle, width: 0.6),
            ),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                Text(label, style: TextStyle(fontSize: 10.6, fontWeight: FontWeight.w600, color: highlight ? p.brand : p.fgSecondary)),
                if (showClose) ...[const SizedBox(width: 4), ZiMobileIcon('close', size: 10, color: p.brand)],
              ],
            ),
          ),
        );

    return Padding(
      padding: const EdgeInsets.only(bottom: 6),
      child: Wrap(
        spacing: 5,
        runSpacing: 4,
        crossAxisAlignment: WrapCrossAlignment.center,
        children: [
          if (hasProgress) chip(uploadProgress!, highlight: true),
          for (final m in visibleModes) ...[
            chip(
              switch (m) {
                'Plan' => '计划',
                _ => m,
              },
              showClose: onToggleMode != null,
              onTap: onToggleMode == null ? null : () => onToggleMode!(m.toLowerCase(), false),
            ),
          ],
          if (visibleModes.length > 1 && onResetNormal != null)
            chip('切回普通', highlight: false, onTap: onResetNormal),
        ],
      ),
    );
  }
}

/// 移动端 `/` 斜杠命令自动补全条（复用 `ziBuiltinSlashCommands` 单一真源）。
class ZiMobileSlashSuggestions extends StatelessWidget {
  const ZiMobileSlashSuggestions({
    super.key,
    required this.palette,
    required this.controller,
    required this.onSelect,
  });

  final ZiMobilePalette palette;
  final TextEditingController controller;
  final ValueChanged<ZiSlashCommandSpec> onSelect;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return ValueListenableBuilder<TextEditingValue>(
      valueListenable: controller,
      builder: (_, val, _) {
        final raw = val.text.trimLeft();
        if (!raw.startsWith('/') || raw.contains('\n')) return const SizedBox.shrink();
        final firstSpace = raw.indexOf(' ');
        if (firstSpace > 0) return const SizedBox.shrink();
        final q = raw.toLowerCase();
        final matches = [
          for (final spec in ziBuiltinSlashCommands)
            if ('/${spec.id}'.startsWith(q) || spec.descZh.toLowerCase().contains(q.substring(1))) spec,
        ];
        if (matches.isEmpty) return const SizedBox.shrink();
        final shown = matches.take(5).toList(growable: false);
        return Padding(
          padding: const EdgeInsets.only(bottom: 6),
          child: ZiLiquidGlass(
            palette: p,
            isSheet: true,
            borderRadius: BorderRadius.circular(16),
            padding: const EdgeInsets.all(6),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                for (final item in shown)
                  ZiSpringTap(
                    onTap: () => onSelect(item),
                    pressDelta: 0.03,
                    child: Padding(
                      padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 6.5),
                      child: Row(
                        children: [
                          Text('/${item.id}', style: TextStyle(fontFamily: 'monospace', fontSize: 12.2, fontWeight: FontWeight.w700, color: p.brand)),
                          const SizedBox(width: 8),
                          Expanded(
                            child: Text(
                              item.descZh,
                              maxLines: 1,
                              overflow: TextOverflow.ellipsis,
                              style: TextStyle(fontSize: 11.6, color: p.fgSecondary),
                            ),
                          ),
                        ],
                      ),
                    ),
                  ),
              ],
            ),
          ),
        );
      },
    );
  }
}
