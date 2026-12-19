import 'dart:math' as math;

import 'package:flutter/widgets.dart';
import 'package:flutter_svg/flutter_svg.dart';

import '../theme/design_tokens.g.dart';

/// 1:1 Open Design 品牌徽标（统一采用 C2 图标）：保持静态沉稳呈现，不抢夺用户注意力。
class ZiBrandAvatar extends StatelessWidget {
  const ZiBrandAvatar({
    super.key,
    this.size = 26,
  });

  final double size;

  @override
  Widget build(BuildContext context) {
    final dpr = MediaQuery.maybeDevicePixelRatioOf(context) ?? 1.0;
    final cachePx = (size * math.max(2.0, dpr)).ceil();
    return ClipRRect(
      borderRadius: BorderRadius.circular(size * 0.28),
      child: Image.asset(
        'assets/images/ziagent-app.png',
        width: size,
        height: size,
        fit: BoxFit.cover,
        cacheWidth: cachePx,
        cacheHeight: cachePx,
        filterQuality: FilterQuality.high,
      ),
    );
  }
}

/// 1:1 Open Design Rev 28 首页大字标（`482x116` SVG 精确矢量路径，放大居中展示）。
/// 保持输入前后完全一致的字重、字号、色彩与渲染清晰度。
class ZiHomeWordmark extends StatelessWidget {
  const ZiHomeWordmark({
    super.key,
    required this.color,
    this.width = 480,
    this.hasDraft = false,
  });

  final Color color;
  final double width;
  final bool hasDraft;

  static final SvgStringLoader _wordmarkLoader = SvgStringLoader(
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 482 116" fill="#FFFFFF">'
    '${ZiDesignMetrics.homeWordmarkPaths.map((d) => '<path d="$d"/>').join()}'
    '</svg>',
  );

  @override
  Widget build(BuildContext context) {
    return SvgPicture(
      _wordmarkLoader,
      width: width.clamp(220.0, 680.0),
      fit: BoxFit.contain,
      colorFilter: ColorFilter.mode(color, BlendMode.srcIn),
    );
  }
}
