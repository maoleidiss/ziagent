import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../theme/design_tokens.g.dart';
import '../theme/zi_theme.dart';
import 'zi_controls.dart';

/// 通用 `Ctrl+F` 浮动/嵌入式查找条（复用于代码、Markdown、表格、PDF 与 Hex 视图）。
class ZiPreviewFindBar extends StatefulWidget {
  const ZiPreviewFindBar({
    super.key,
    required this.palette,
    required this.language,
    required this.controller,
    required this.focusNode,
    required this.matchIndex,
    required this.matchCount,
    required this.caseSensitive,
    required this.onToggleCase,
    required this.onPrev,
    required this.onNext,
    required this.onClose,
    this.onChanged,
  });

  final ZiDesignPalette palette;
  final String language;
  final TextEditingController controller;
  final FocusNode focusNode;
  final int matchIndex;
  final int matchCount;
  final bool caseSensitive;
  final VoidCallback onToggleCase;
  final VoidCallback onPrev;
  final VoidCallback onNext;
  final VoidCallback onClose;
  final ValueChanged<String>? onChanged;

  @override
  State<ZiPreviewFindBar> createState() => _ZiPreviewFindBarState();
}

class _ZiPreviewFindBarState extends State<ZiPreviewFindBar> {
  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final en = widget.language == 'en';
    final hasQuery = widget.controller.text.isNotEmpty;
    final status = !hasQuery
        ? ''
        : (widget.matchCount == 0
            ? (en ? '0 / 0' : '无匹配')
            : '${widget.matchIndex + 1} / ${widget.matchCount}');

    return Focus(
      onKeyEvent: (_, ev) {
        if (ev is KeyDownEvent) {
          if (ev.logicalKey == LogicalKeyboardKey.escape) {
            widget.onClose();
            return KeyEventResult.handled;
          }
          if (ev.logicalKey == LogicalKeyboardKey.enter) {
            if (HardwareKeyboard.instance.isShiftPressed) {
              widget.onPrev();
            } else {
              widget.onNext();
            }
            return KeyEventResult.handled;
          }
        }
        return KeyEventResult.ignored;
      },
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
        decoration: BoxDecoration(
          color: p.surface.withValues(alpha: p.isDark ? 0.65 : 0.90),
          border: Border(bottom: BorderSide(color: p.line)),
        ),
        child: Row(
          children: [
            Expanded(
              child: ZiTextFieldBox(
                controller: widget.controller,
                focusNode: widget.focusNode,
                palette: p,
                radius: 7,
                padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 4),
                backgroundColor: p.shell.withValues(alpha: 0.72),
                style: ZiTypography.mono(fontSize: 11.6, color: p.ink),
                placeholder: en ? 'Find in preview… (Enter / Esc)' : '在当前预览中查找…（Enter 下一个 / Esc 关闭）',
                onChanged: widget.onChanged,
                onSubmitted: (_) => widget.onNext(),
              ),
            ),
            if (status.isNotEmpty) ...[
              const SizedBox(width: 8),
              Text(
                status,
                style: ZiTypography.mono(
                  fontSize: 10.8,
                  color: widget.matchCount == 0 ? p.warn : p.muted,
                ),
              ),
            ],
            const SizedBox(width: 6),
            ZiHoverTap(
              onTap: widget.onToggleCase,
              builder: (_, hovered, _) => Container(
                padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 3),
                decoration: BoxDecoration(
                  color: widget.caseSensitive ? p.brandSoft : (hovered ? p.hover : null),
                  borderRadius: BorderRadius.circular(5),
                  border: Border.all(
                    color: widget.caseSensitive ? p.brand.withValues(alpha: 0.45) : p.line,
                    width: 0.6,
                  ),
                ),
                child: Text(
                  'Aa',
                  style: ZiTypography.mono(
                    fontSize: 10.8,
                    fontWeight: FontWeight.w700,
                    color: widget.caseSensitive ? p.brand : p.muted,
                  ),
                ),
              ),
            ),
            const SizedBox(width: 4),
            ZiIconButton(
              icon: 'up',
              palette: p,
              size: 24,
              iconSize: 12.5,
              radius: 6,
              enabled: widget.matchCount > 0,
              tooltip: en ? 'Previous match (Shift+Enter)' : '上一个 (Shift+Enter)',
              onTap: widget.matchCount > 0 ? widget.onPrev : null,
            ),
            ZiIconButton(
              icon: 'down',
              palette: p,
              size: 24,
              iconSize: 12.5,
              radius: 6,
              enabled: widget.matchCount > 0,
              tooltip: en ? 'Next match (Enter)' : '下一个 (Enter)',
              onTap: widget.matchCount > 0 ? widget.onNext : null,
            ),
            ZiIconButton(
              icon: 'close',
              palette: p,
              size: 24,
              iconSize: 12.0,
              radius: 6,
              tooltip: en ? 'Close (Esc)' : '关闭 (Esc)',
              onTap: widget.onClose,
            ),
          ],
        ),
      ),
    );
  }
}
