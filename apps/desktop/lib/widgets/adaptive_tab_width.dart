import 'dart:math' as math;

import 'package:flutter/widgets.dart';

/// 桌面端标签自适应宽度：按标题实测宽度在 [minWidth, maxWidth] 内分配，
/// 替代旧的「可用宽度均分、再夹到上限」固定宽度做法（短标题被撑满、
/// 长标题挤占短标题的应有空间）。
///
/// 分配规则（availableWidth 应已扣掉标签间距）：
/// 1. 每枚标签的期望宽度 = clamp(实测宽度, minWidth, maxWidth)；
/// 2. 期望总宽放得下时按期望宽排布（标题多短就多窄）；
/// 3. 放不下但最小总宽放得下时，按超出部分比例收缩（长标题仍比短标题宽），
///    收缩后的标题由标签内部的单行 ellipsis 截断显示；
/// 4. 最小总宽也放不下时：可滚动容器（allowMinOverflow）保持期望宽横向滚动，
///    不可滚动容器等比缩到可用宽度（允许低于最小宽，属最后兜底）。

/// 以给定渲染样式实测单行标题宽度（与标签内 Text 的字体/字重/缩放保持一致）。
double ziMeasureTabTextWidth(String title, TextStyle style, TextScaler textScaler) {
  if (title.isEmpty) return 0;
  final tp = TextPainter(
    text: TextSpan(text: title, style: style),
    textDirection: TextDirection.ltr,
    textScaler: textScaler,
    maxLines: 1,
  )..layout();
  final w = tp.width;
  tp.dispose();
  return w;
}

/// 总宽受限时的有效最小标签宽：放不下 n×[minWidth] 时把最小宽降到「可用宽/n」，
/// 使 [ziAdaptiveTabWidths] 收缩分支把标签均分占满可用宽、全部可见（标题省略号截断）；
/// 硬地板 48px（图标+关闭钮预留之外至少容一个省略号），低于地板才由 allowMinOverflow 滚动兜底。
double ziEffectiveTabMinWidth({required double minWidth, required double availableWidth, required int tabCount}) {
  if (tabCount <= 0 || !availableWidth.isFinite) return minWidth;
  return math.min(minWidth, math.max(48.0, availableWidth / tabCount));
}

/// 按 [naturalWidths]（每枚标签扣除间距后的完整内容宽）计算自适应标签宽度列表。
List<double> ziAdaptiveTabWidths({
  required List<double> naturalWidths,
  required double availableWidth,
  required double minWidth,
  required double maxWidth,
  bool allowMinOverflow = false,
}) {
  if (naturalWidths.isEmpty) return const [];
  final lo = minWidth < 0 ? 0.0 : minWidth;
  final hi = maxWidth < lo ? lo : maxWidth;
  double clampW(double v) => v < lo ? lo : (v > hi ? hi : v);

  final desired = [for (final w in naturalWidths) clampW(w)];
  var sumDesired = 0.0;
  for (final w in desired) {
    sumDesired += w;
  }
  if (!availableWidth.isFinite || availableWidth <= 0 || sumDesired <= availableWidth) {
    return desired;
  }
  final sumMin = lo * desired.length;
  if (sumMin <= availableWidth) {
    final excess = sumDesired - sumMin;
    if (excess <= 0) return desired;
    final k = (availableWidth - sumMin) / excess;
    return [for (final w in desired) lo + (w - lo) * k];
  }
  if (allowMinOverflow) return desired;
  final k = sumDesired > 0 ? availableWidth / sumDesired : 0.0;
  return [for (final w in desired) w * k];
}
