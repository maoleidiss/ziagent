import 'package:flutter/widgets.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart' show ziSlashCommandIcon, ziSlashTagLabel;
import 'package:ziagent_ui_core/ziagent_ui_core.dart' as ui;

import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'selectable_area.dart';
import 'zi_controls.dart';

export 'package:ziagent_ui_core/ziagent_ui_core.dart' show ZiPendingItem;

class ZiPendingInputBubble extends StatelessWidget {
  const ZiPendingInputBubble({
    super.key,
    required this.item,
    required this.threadWidth,
    required this.palette,
    required this.lang,
    this.aboveBubble,
  });

  final ui.ZiPendingItem item;
  final double threadWidth;
  final ZiDesignPalette palette;
  final String lang;
  final Widget? aboveBubble;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final baseDeco = ziUserBubbleDecoration(p);
    return ui.ZiPendingInputBubble(
      item: item,
      palette: p.toUiPalette(),
      maxWidth: (threadWidth * 0.88).clamp(240.0, 1056.0),
      // 空标签:不显示「即将插入/排队中」徽标(普通发送语义,无需状态徽章);不传回调即不显示插话/撤回按钮。
      steerLabel: '',
      queueLabel: '',
      // 边框与普通用户气泡一致(不为 steer 单独加重描边)。
      bubbleDecoration: baseDeco.copyWith(
        color: (baseDeco.color ?? p.bubble).withValues(alpha: p.isDark ? 0.78 : 0.86),
      ),
      textStyle: ZiTypography.ui(fontSize: 14, height: 1.54, color: p.ink.withValues(alpha: 0.90), lang: lang),
      textWrapper: (child) => ZiSelectableArea(child: child),
      aboveBubble: aboveBubble,
      modePillsBuilder: (modes) => Wrap(
        spacing: 6,
        runSpacing: 4,
        children: [
          for (final cmdName in modes)
            Container(
              padding: const EdgeInsets.symmetric(horizontal: 7.5, vertical: 2.5),
              decoration: BoxDecoration(
                color: p.brandSoft.withValues(alpha: 0.72),
                borderRadius: BorderRadius.circular(8),
                border: Border.all(color: p.brandRing),
              ),
              child: Row(
                mainAxisSize: MainAxisSize.min,
                children: [
                  ZiIcon(ziSlashCommandIcon(cmdName), size: 12.0, color: p.brand),
                  const SizedBox(width: 4),
                  Text(
                    ziSlashTagLabel(cmdName, lang),
                    style: ZiTypography.ui(
                      fontSize: 11.8,
                      height: 1.2,
                      fontWeight: FontWeight.w600,
                      color: p.brand,
                      lang: lang,
                    ),
                  ),
                ],
              ),
            ),
        ],
      ),
    );
  }
}
