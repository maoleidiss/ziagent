import 'package:flutter/widgets.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';

import 'ui_palette.dart';

class ZiPendingItem {
  const ZiPendingItem({
    required this.id,
    this.requestId,
    required this.text,
    required this.mode, // steer | queue
    required this.serverConfirmed,
    this.attachments = const [],
    this.modes = const [],
  });

  final String id;
  final String? requestId;
  final String text;
  final String mode;
  final bool serverConfirmed;
  final List<DisplayAttachment> attachments;
  final List<String> modes;
}

/// 跨端共享 Steer / Queue 待发输入气泡（支持立刻转插队与撤回）。
class ZiPendingInputBubble extends StatelessWidget {
  const ZiPendingInputBubble({
    super.key,
    required this.item,
    required this.palette,
    this.maxWidth = 340,
    this.onPromote,
    this.onRecall,
    this.steerLabel = '插队中',
    this.queueLabel = '排队中',
    this.promoteLabel = '插队发送',
    this.recallLabel = '撤回',
    this.bubbleDecoration,
    this.textStyle,
    this.textWrapper,
    this.aboveBubble,
    this.modePillsBuilder,
    this.statusBadgeBuilder,
    this.actionChipBuilder,
  });

  final ZiPendingItem item;
  final ZiUiPalette palette;
  final double maxWidth;
  final VoidCallback? onPromote;
  final VoidCallback? onRecall;
  final String steerLabel, queueLabel, promoteLabel, recallLabel;
  final BoxDecoration? bubbleDecoration;
  final TextStyle? textStyle;
  final Widget Function(Widget child)? textWrapper;
  final Widget? aboveBubble;
  final Widget? Function(List<String> modes)? modePillsBuilder;
  final Widget Function(bool isSteer, String label)? statusBadgeBuilder;
  final Widget Function(String label, bool accent, VoidCallback onTap)?
      actionChipBuilder;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final isSteer = item.mode == 'steer';
    final statusLabel = isSteer ? steerLabel : queueLabel;
    final hasText = item.text.trim().isNotEmpty;
    // steer 为中途插入的投递方式，不是内容标签：任何端都不做徽标呈现。
    final visibleModes = [for (final m in item.modes) if (m.trim().toLowerCase() != 'steer') m];
    final modePills = visibleModes.isNotEmpty ? modePillsBuilder?.call(visibleModes) : null;
    final effectiveStyle = textStyle ??
        TextStyle(
          fontSize: 14,
          height: 1.5,
          color: p.fg.withValues(alpha: 0.90),
        );
    final textWidget = Text(item.text, style: effectiveStyle);
    // 模式标签以 WidgetSpan 行内混排在正文起始处（与输入栏一致）：
    // 折行后正文回到左边缘，不单独占一行/一列。
    final richWidget = Text.rich(
      TextSpan(
        children: [
          if (modePills != null)
            WidgetSpan(
              alignment: PlaceholderAlignment.middle,
              child: Padding(padding: const EdgeInsets.only(right: 6), child: modePills),
            ),
          TextSpan(text: item.text, style: effectiveStyle),
        ],
      ),
      style: effectiveStyle,
    );
    final bubbleContent = (modePills != null)
        ? (textWrapper != null ? textWrapper!(richWidget) : richWidget)
        : (textWrapper != null ? textWrapper!(textWidget) : textWidget);
    return Padding(
      padding: const EdgeInsets.only(top: 6, bottom: 14),
      child: Align(
        alignment: Alignment.centerRight,
        child: ConstrainedBox(
          constraints: BoxConstraints(maxWidth: maxWidth),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.end,
            children: [
              if (aboveBubble != null) ...[
                aboveBubble!,
                if (hasText || modePills != null) const SizedBox(height: 6),
              ],
              if (hasText || modePills != null || aboveBubble == null)
                Container(
                  padding:
                      const EdgeInsets.symmetric(horizontal: 14, vertical: 10),
                  decoration: bubbleDecoration ??
                      BoxDecoration(
                        color: p.surfaceElevated
                            .withValues(alpha: p.isDark ? 0.80 : 0.92),
                        borderRadius: const BorderRadius.only(
                          topLeft: Radius.circular(18),
                          topRight: Radius.circular(18),
                          bottomLeft: Radius.circular(18),
                          bottomRight: Radius.circular(6),
                        ),
                        border: Border.all(
                            color: isSteer
                                ? p.brand.withValues(alpha: 0.48)
                                : p.borderSoft),
                      ),
                  child: bubbleContent,
                ),
              const SizedBox(height: 5),
              Wrap(
                spacing: 6,
                runSpacing: 4,
                crossAxisAlignment: WrapCrossAlignment.center,
                children: [
                  if (statusLabel.isNotEmpty && statusBadgeBuilder != null)
                    statusBadgeBuilder!(isSteer, statusLabel)
                  else if (statusLabel.isNotEmpty)
                    Container(
                      padding: const EdgeInsets.symmetric(
                          horizontal: 8, vertical: 2),
                      decoration: BoxDecoration(
                        color: isSteer ? p.brandSoft : p.surfaceSubtle,
                        borderRadius: BorderRadius.circular(999),
                        border: Border.all(
                          color: isSteer
                              ? p.brand.withValues(alpha: 0.35)
                              : p.borderSubtle,
                        ),
                      ),
                      child: Text(
                        statusLabel,
                        style: TextStyle(
                          fontSize: 10.6,
                          fontWeight: FontWeight.w600,
                          color: isSteer ? p.brand : p.fgMuted,
                        ),
                      ),
                    ),
                  if (item.serverConfirmed && !isSteer && onPromote != null)
                    actionChipBuilder != null
                        ? actionChipBuilder!(promoteLabel, true, onPromote!)
                        : GestureDetector(
                            onTap: onPromote,
                            child: Container(
                              padding: const EdgeInsets.symmetric(
                                  horizontal: 8, vertical: 2),
                              decoration: BoxDecoration(
                                color: p.brandSoft,
                                borderRadius: BorderRadius.circular(999),
                                border: Border.all(
                                    color: p.brand.withValues(alpha: 0.35)),
                              ),
                              child: Text(
                                promoteLabel,
                                style: TextStyle(
                                    fontSize: 10.6,
                                    fontWeight: FontWeight.w600,
                                    color: p.brand),
                              ),
                            ),
                          ),
                  if (item.serverConfirmed && onRecall != null)
                    actionChipBuilder != null
                        ? actionChipBuilder!(recallLabel, false, onRecall!)
                        : GestureDetector(
                            onTap: onRecall,
                            child: Container(
                              padding: const EdgeInsets.symmetric(
                                  horizontal: 8, vertical: 2),
                              decoration: BoxDecoration(
                                color: p.surfaceSubtle,
                                borderRadius: BorderRadius.circular(999),
                                border: Border.all(color: p.borderSubtle),
                              ),
                              child: Text(
                                recallLabel,
                                style: TextStyle(
                                    fontSize: 10.6,
                                    fontWeight: FontWeight.w500,
                                    color: p.fgMuted),
                              ),
                            ),
                          ),
                ],
              ),
            ],
          ),
        ),
      ),
    );
  }
}
