import 'package:flutter/widgets.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';

import 'ui_palette.dart';

/// 个人智能后台委派卡片（展示 `delegate_task` 创建或调度出的 Bot/群任务实时进度与跳转）。
class ZiDelegationCard extends StatelessWidget {
  const ZiDelegationCard({
    super.key,
    required this.delegation,
    required this.palette,
    this.onOpenBot,
  });

  final DelegationRecordView delegation;
  final ZiUiPalette palette;
  final VoidCallback? onOpenBot;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final (badgeText, badgeColor) = switch (delegation.status) {
      'done' => ('已完成', p.accentGreen),
      'failed' => ('异常', p.dangerRed),
      'cancelled' => ('已取消', p.fgMuted),
      _ => ('执行中', p.brand),
    };

    return GestureDetector(
      onTap: onOpenBot,
      child: Container(
        margin: const EdgeInsets.only(bottom: 8),
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
        decoration: BoxDecoration(
          color: p.surfaceElevated,
          borderRadius: BorderRadius.circular(14),
          border: Border.all(
            color: delegation.isRunning
                ? p.brand.withValues(alpha: 0.35)
                : p.borderSubtle,
          ),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Row(
              children: [
                Container(
                  padding:
                      const EdgeInsets.symmetric(horizontal: 7, vertical: 2),
                  decoration: BoxDecoration(
                    color: badgeColor.withValues(alpha: 0.14),
                    borderRadius: BorderRadius.circular(999),
                  ),
                  child: Text(
                    badgeText,
                    style: TextStyle(
                      fontSize: 10.5,
                      fontWeight: FontWeight.w600,
                      color: badgeColor,
                    ),
                  ),
                ),
                const SizedBox(width: 8),
                Expanded(
                  child: Text(
                    '委派给 ${delegation.botDisplayName}',
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: TextStyle(
                      fontSize: 12.2,
                      fontWeight: FontWeight.w600,
                      color: p.fg,
                    ),
                  ),
                ),
                if (onOpenBot != null)
                  Text(
                    '查看 Bot ▸',
                    style: TextStyle(
                      fontSize: 11.2,
                      fontWeight: FontWeight.w500,
                      color: p.accentBlue,
                    ),
                  ),
              ],
            ),
            const SizedBox(height: 5),
            Text(
              delegation.title,
              maxLines: 2,
              overflow: TextOverflow.ellipsis,
              style: TextStyle(
                fontSize: 13,
                fontWeight: FontWeight.w500,
                color: p.fgSecondary,
              ),
            ),
            if (delegation.summary != null &&
                delegation.summary!.trim().isNotEmpty) ...[
              const SizedBox(height: 4),
              Text(
                delegation.summary!,
                maxLines: 3,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(
                  fontSize: 11.8,
                  height: 1.4,
                  color: p.fgMuted,
                ),
              ),
            ],
          ],
        ),
      ),
    );
  }
}
