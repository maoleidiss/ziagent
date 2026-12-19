import 'package:flutter/widgets.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart';

import '../protocol/models.dart';
import '../theme/design_tokens.g.dart';

export 'package:ziagent_ui_core/ziagent_ui_core.dart' show ZiBotAvatar;

/// 桌面端群聊组合头像（桥接 `ZiDesignPalette` 至跨端共享 `ZiGroupAvatarBase`）。
class ZiGroupAvatar extends StatelessWidget {
  const ZiGroupAvatar({
    super.key,
    required this.avatars,
    required this.palette,
    this.size = 34,
    this.busy = false,
  });

  final List<BotAvatarSpec> avatars;
  final ZiDesignPalette palette;
  final double size;
  final bool busy;

  @override
  Widget build(BuildContext context) => ZiGroupAvatarBase(
        avatars: avatars,
        haloColor: palette.paper,
        size: size,
        busy: busy,
      );
}
