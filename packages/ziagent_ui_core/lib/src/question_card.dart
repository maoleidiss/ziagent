import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';

import 'motion_widgets.dart';
import 'ui_palette.dart';

/// 跨端共享 `ask_user_question` 交互卡片（单选/多选 + 自定义补充回答 + 跳过）。
/// - 默认移动端即时单选模式；设 `confirmSubmit: true` 启用桌面端内联「其他」输入 + 显式「提交回答」确认模式。
class ZiQuestionCard extends StatefulWidget {
  const ZiQuestionCard({
    super.key,
    required this.question,
    required this.palette,
    required this.onAnswer,
    this.onAnswerDetailed,
    this.onSkip,
    this.confirmSubmit = false,
    this.cardWrapper,
    this.headerIcon,
    this.customInputBuilder,
    this.editableContextMenuBuilder,
    this.editableSelectionControls,
  });

  final QuestionView question;
  final ZiUiPalette palette;
  final ValueChanged<List<String>> onAnswer;
  final void Function(String answer, bool isCustomOnly)? onAnswerDetailed;
  final VoidCallback? onSkip;
  final bool confirmSubmit;
  final Widget Function(Widget child)? cardWrapper;
  final Widget? headerIcon;
  final Widget Function(
    TextEditingController controller,
    FocusNode focusNode,
    bool active,
    ValueChanged<String> onChanged,
    ValueChanged<String> onSubmitted,
  )? customInputBuilder;
  final EditableTextContextMenuBuilder? editableContextMenuBuilder;
  final TextSelectionControls? editableSelectionControls;

  @override
  State<ZiQuestionCard> createState() => _ZiQuestionCardState();
}

class _ZiQuestionCardState extends State<ZiQuestionCard> {
  final Set<String> _selected = {};
  late final TextEditingController _customCtrl = TextEditingController();
  late final FocusNode _customFocus = FocusNode();
  bool _showCustom = false;
  bool _customSelected = false;

  @override
  void initState() {
    super.initState();
    _customFocus.addListener(_onCustomFocus);
  }

  void _onCustomFocus() {
    if (_customFocus.hasFocus && !_customSelected && mounted) {
      setState(() {
        _customSelected = true;
        if (!widget.question.multiSelect) _selected.clear();
      });
    }
  }

  @override
  void dispose() {
    _customFocus.removeListener(_onCustomFocus);
    _customCtrl.dispose();
    _customFocus.dispose();
    super.dispose();
  }

  void _toggle(String label) {
    if (!widget.question.multiSelect && !widget.confirmSubmit) {
      if (widget.onAnswerDetailed != null) {
        widget.onAnswerDetailed!(label, false);
      } else {
        widget.onAnswer([label]);
      }
      return;
    }
    if (_customFocus.hasFocus && !widget.question.multiSelect) {
      _customFocus.unfocus();
    }
    setState(() {
      if (widget.question.multiSelect) {
        if (!_selected.remove(label)) _selected.add(label);
      } else {
        _customSelected = false;
        _selected
          ..clear()
          ..add(label);
      }
    });
  }

  void _submit() {
    final custom = _customCtrl.text.trim();
    final useCustom = custom.isNotEmpty &&
        (_customSelected || _selected.isEmpty || widget.question.multiSelect || !widget.confirmSubmit);
    final answers = <String>[
      if (widget.question.multiSelect || !useCustom || !widget.confirmSubmit) ..._selected,
      if (useCustom) custom,
    ];
    if (answers.isEmpty) return;
    final customOnly = useCustom && _selected.isEmpty;
    if (widget.onAnswerDetailed != null) {
      widget.onAnswerDetailed!(answers.join(', '), customOnly);
    } else {
      widget.onAnswer(answers);
    }
    _selected.clear();
    _customCtrl.clear();
    _customSelected = false;
  }

  Widget _indicator(bool selected, bool multi, ZiUiPalette p) => Container(
        width: 15,
        height: 15,
        alignment: Alignment.center,
        decoration: BoxDecoration(
          shape: multi ? BoxShape.rectangle : BoxShape.circle,
          borderRadius: multi ? BorderRadius.circular(4) : null,
          color: multi && selected ? p.brand : const Color(0x00000000),
          border: Border.all(
            color: selected ? p.brand : p.fgMuted.withValues(alpha: 0.65),
            width: 1.6,
          ),
        ),
        child: selected
            ? (multi
                ? Text('✓', style: TextStyle(fontSize: 10, height: 1, fontWeight: FontWeight.w800, color: p.resolvedBrandOn))
                : Container(
                    width: 7,
                    height: 7,
                    decoration: BoxDecoration(shape: BoxShape.circle, color: p.brand),
                  ))
            : null,
      );

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final q = widget.question;
    final customActive = _customSelected || _customCtrl.text.trim().isNotEmpty;
    final canSubmit = _selected.isNotEmpty || _customCtrl.text.trim().isNotEmpty;

    final body = Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Row(
          children: [
            if (widget.headerIcon != null) ...[
              widget.headerIcon!,
              const SizedBox(width: 6),
              Text(
                q.header.isNotEmpty ? q.header : '需要你的确认 (${q.index + 1}/${q.total})',
                style: TextStyle(fontSize: 12.4, fontWeight: FontWeight.w700, color: p.fg),
              ),
            ] else
              Container(
                padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2.5),
                decoration: BoxDecoration(
                  color: p.brandSoft,
                  borderRadius: BorderRadius.circular(999),
                ),
                child: Text(
                  q.header.isNotEmpty ? q.header : '需要你的确认',
                  style: TextStyle(fontSize: 11, fontWeight: FontWeight.w600, color: p.brand),
                ),
              ),
            const Spacer(),
            if (widget.confirmSubmit || q.total > 1) ...[
              ZiHopNumber(text: '${q.index + 1}', style: TextStyle(fontFamily: 'monospace', fontSize: 11, color: p.fgMuted)),
              Text('/', style: TextStyle(fontFamily: 'monospace', fontSize: 11, color: p.fgMuted)),
              ZiHopNumber(text: '${q.total}', style: TextStyle(fontFamily: 'monospace', fontSize: 11, color: p.fgMuted)),
              if (widget.confirmSubmit && widget.onSkip != null) ...[
                const SizedBox(width: 10),
                GestureDetector(
                  onTap: widget.onSkip,
                  child: Text('跳过', style: TextStyle(fontSize: 11.8, color: p.fgMuted)),
                ),
              ],
            ],
            if (!widget.confirmSubmit && q.multiSelect) ...[
              if (q.total > 1) const SizedBox(width: 8),
              Text('可多选', style: TextStyle(fontSize: 11, color: p.fgMuted)),
            ],
          ],
        ),
        const SizedBox(height: 9),
        Text(
          q.questionText,
          style: TextStyle(fontSize: 13.8, fontWeight: FontWeight.w600, height: 1.45, color: p.fg),
        ),
        if (q.options.isNotEmpty) ...[
          const SizedBox(height: 10),
          for (final opt in q.options)
            Padding(
              padding: const EdgeInsets.only(bottom: 6),
              child: GestureDetector(
                behavior: HitTestBehavior.opaque,
                onTap: () => _toggle(opt.label),
                child: MouseRegion(
                  cursor: SystemMouseCursors.click,
                  child: Container(
                    padding: EdgeInsets.symmetric(horizontal: 11, vertical: widget.confirmSubmit ? 8 : 10),
                    decoration: BoxDecoration(
                      color: _selected.contains(opt.label) ? p.brandSoft : p.surface.withValues(alpha: p.isDark ? 0.58 : 0.88),
                      borderRadius: BorderRadius.circular(10.5),
                      border: Border.all(
                        color: _selected.contains(opt.label) ? p.resolvedBrandRing : p.borderSoft,
                      ),
                    ),
                    child: Row(
                      children: [
                        if (widget.confirmSubmit) ...[
                          _indicator(_selected.contains(opt.label), q.multiSelect, p),
                          const SizedBox(width: 9),
                        ],
                        Expanded(
                          child: Column(
                            crossAxisAlignment: CrossAxisAlignment.start,
                            children: [
                              Text(
                                opt.label,
                                style: TextStyle(
                                  fontSize: 13.0,
                                  fontWeight: FontWeight.w600,
                                  color: !widget.confirmSubmit && _selected.contains(opt.label) ? p.brand : p.fg,
                                ),
                              ),
                              if (opt.description.trim().isNotEmpty) ...[
                                const SizedBox(height: 2),
                                Text(
                                  opt.description,
                                  style: TextStyle(fontSize: 11.6, height: 1.35, color: p.fgMuted),
                                ),
                              ],
                            ],
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
              ),
            ),
        ],
        if (widget.confirmSubmit)
          Padding(
            padding: const EdgeInsets.only(bottom: 10),
            child: GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTap: () {
                setState(() {
                  if (q.multiSelect && _customSelected && _customCtrl.text.trim().isEmpty) {
                    _customSelected = false;
                    _customFocus.unfocus();
                  } else {
                    _customSelected = true;
                    if (!q.multiSelect) _selected.clear();
                    _customFocus.requestFocus();
                  }
                });
              },
              child: Container(
                padding: const EdgeInsets.fromLTRB(11, 6, 8, 6),
                decoration: BoxDecoration(
                  color: customActive ? p.brandSoft : p.surface.withValues(alpha: p.isDark ? 0.58 : 0.88),
                  borderRadius: BorderRadius.circular(10),
                  border: Border.all(color: customActive ? p.resolvedBrandRing : p.resolvedLine),
                ),
                child: Row(
                  children: [
                    _indicator(customActive, q.multiSelect, p),
                    const SizedBox(width: 9),
                    Text('其他', style: TextStyle(fontSize: 12.8, fontWeight: FontWeight.w600, color: p.fg)),
                    const SizedBox(width: 10),
                    Expanded(
                      child: widget.customInputBuilder?.call(
                            _customCtrl,
                            _customFocus,
                            customActive,
                            (val) => setState(() {
                              if (val.trim().isNotEmpty) {
                                _customSelected = true;
                                if (!q.multiSelect) _selected.clear();
                              }
                            }),
                            (_) => _submit(),
                          ) ??
                          Container(
                            decoration: BoxDecoration(
                              color: p.resolvedPaper.withValues(alpha: p.isDark ? 0.55 : 0.90),
                              borderRadius: BorderRadius.circular(8),
                              border: Border.all(color: customActive ? p.resolvedBrandRing : p.resolvedLine),
                            ),
                            child: _ZiQuestionEditableInput(
                              palette: p,
                              controller: _customCtrl,
                              focusNode: _customFocus,
                              placeholder: '输入自定义回答…',
                              compact: true,
                              contextMenuBuilder: widget.editableContextMenuBuilder,
                              selectionControls: widget.editableSelectionControls,
                              onChanged: (val) => setState(() {
                                if (val.trim().isNotEmpty) {
                                  _customSelected = true;
                                  if (!q.multiSelect) _selected.clear();
                                }
                              }),
                              onSubmitted: (_) => _submit(),
                            ),
                          ),
                    ),
                  ],
                ),
              ),
            ),
          )
        else if (_showCustom || q.options.isEmpty) ...[
          const SizedBox(height: 4),
          Container(
            decoration: BoxDecoration(
              color: p.surface,
              borderRadius: BorderRadius.circular(11),
              border: Border.all(color: p.borderSoft),
            ),
            child: _ZiQuestionEditableInput(
              palette: p,
              controller: _customCtrl,
              focusNode: _customFocus,
              placeholder: '输入自定义回答…',
              contextMenuBuilder: widget.editableContextMenuBuilder,
              selectionControls: widget.editableSelectionControls,
            ),
          ),
        ],
        if (!widget.confirmSubmit) const SizedBox(height: 10),
        Row(
          children: [
            if (!widget.confirmSubmit && q.options.isNotEmpty && !_showCustom)
              GestureDetector(
                onTap: () {
                  setState(() => _showCustom = true);
                  WidgetsBinding.instance.addPostFrameCallback((_) {
                    if (mounted) _customFocus.requestFocus();
                  });
                },
                child: Text('自定义回复…', style: TextStyle(fontSize: 12, fontWeight: FontWeight.w500, color: p.fgMuted)),
              ),
            const Spacer(),
            if (!widget.confirmSubmit && widget.onSkip != null)
              GestureDetector(
                onTap: widget.onSkip,
                child: Padding(
                  padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
                  child: Text('跳过', style: TextStyle(fontSize: 12.5, color: p.fgMuted)),
                ),
              ),
            if (widget.confirmSubmit || q.multiSelect || _showCustom || q.options.isEmpty)
              GestureDetector(
                onTap: (!widget.confirmSubmit || canSubmit) ? _submit : null,
                child: MouseRegion(
                  cursor: (!widget.confirmSubmit || canSubmit)
                      ? SystemMouseCursors.click
                      : MouseCursor.defer,
                  child: Opacity(
                    opacity: (!widget.confirmSubmit || canSubmit) ? 1.0 : 0.45,
                    child: Container(
                      padding: EdgeInsets.symmetric(horizontal: 14, vertical: widget.confirmSubmit ? 7 : 7),
                      decoration: BoxDecoration(
                        color: p.brand,
                        borderRadius: BorderRadius.circular(widget.confirmSubmit ? 9 : 999),
                      ),
                      child: Text(
                        '提交回答',
                        style: TextStyle(
                          fontSize: 12.4,
                          fontWeight: FontWeight.w600,
                          color: p.resolvedBrandOn,
                        ),
                      ),
                    ),
                  ),
                ),
              ),
          ],
        ),
      ],
    );

    if (widget.cardWrapper != null) return widget.cardWrapper!(body);
    return Container(
      margin: const EdgeInsets.only(bottom: 12),
      padding: const EdgeInsets.all(14),
      decoration: BoxDecoration(
        color: p.surfaceElevated,
        borderRadius: BorderRadius.circular(16),
        border: Border.all(color: p.brand.withValues(alpha: 0.35), width: 1.2),
        
      ),
      child: body,
    );
  }
}

class _ZiQuestionEditableInput extends StatefulWidget {
  const _ZiQuestionEditableInput({
    required this.palette,
    required this.controller,
    required this.focusNode,
    required this.placeholder,
    this.compact = false,
    this.contextMenuBuilder,
    this.selectionControls,
    this.onChanged,
    this.onSubmitted,
  });

  final ZiUiPalette palette;
  final TextEditingController controller;
  final FocusNode focusNode;
  final String placeholder;
  final bool compact;
  final EditableTextContextMenuBuilder? contextMenuBuilder;
  final TextSelectionControls? selectionControls;
  final ValueChanged<String>? onChanged;
  final ValueChanged<String>? onSubmitted;

  @override
  State<_ZiQuestionEditableInput> createState() => _ZiQuestionEditableInputState();
}

class _ZiQuestionEditableInputState extends State<_ZiQuestionEditableInput>
    implements TextSelectionGestureDetectorBuilderDelegate {
  @override
  final GlobalKey<EditableTextState> editableTextKey = GlobalKey<EditableTextState>();

  @override
  bool get forcePressEnabled => false;

  @override
  bool get selectionEnabled => true;

  late final TextSelectionGestureDetectorBuilder _gestureBuilder =
      TextSelectionGestureDetectorBuilder(delegate: this);

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final style = TextStyle(fontSize: widget.compact ? 12.4 : 13.2, height: 1.4, color: p.fg);
    return TextFieldTapRegion(
      child: _gestureBuilder.buildGestureDetector(
        behavior: HitTestBehavior.opaque,
        child: Padding(
          padding: widget.compact
              ? const EdgeInsets.symmetric(horizontal: 10, vertical: 6)
              : const EdgeInsets.symmetric(horizontal: 12, vertical: 9),
          child: Stack(
            alignment: Alignment.topLeft,
            children: [
              IgnorePointer(
                child: ValueListenableBuilder<TextEditingValue>(
                  valueListenable: widget.controller,
                  builder: (_, val, _) => val.text.isEmpty
                      ? Text(
                          widget.placeholder,
                          maxLines: 1,
                          overflow: TextOverflow.ellipsis,
                          style: style.copyWith(color: p.fgMuted),
                        )
                      : const SizedBox.shrink(),
                ),
              ),
              EditableText(
                key: editableTextKey,
                controller: widget.controller,
                focusNode: widget.focusNode,
                minLines: 1,
                maxLines: widget.compact ? 1 : 3,
                keyboardType: widget.compact ? TextInputType.text : TextInputType.multiline,
                textInputAction: widget.compact ? TextInputAction.done : TextInputAction.newline,
                onChanged: widget.onChanged,
                onSubmitted: widget.onSubmitted,
                style: style,
                cursorColor: p.brand,
                backgroundCursorColor: p.brandSoft,
                selectionColor: p.brandSoft,
                selectionControls: widget.selectionControls ?? emptyTextSelectionControls,
                contextMenuBuilder: widget.contextMenuBuilder,
                enableInteractiveSelection: true,
                rendererIgnoresPointer: true,
                keyboardAppearance: p.isDark ? Brightness.dark : Brightness.light,
              ),
            ],
          ),
        ),
      ),
    );
  }
}
