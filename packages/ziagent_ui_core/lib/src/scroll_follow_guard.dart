import 'package:flutter/widgets.dart';

/// 统一外层列表自动跟底/上滑暂停监听（严格 `n.depth == 0`，隔离内部横向滚动与非用户布局偏移）。
class ZiScrollFollowGuard extends StatelessWidget {
  const ZiScrollFollowGuard({super.key, required this.isProgrammatic, required this.onState, required this.child});
  final bool Function() isProgrammatic;
  final void Function(bool? follow, double? distFromBottom) onState;
  final Widget child;

  @override
  Widget build(BuildContext context) => NotificationListener<ScrollNotification>(
    onNotification: (n) {
      if (n.depth != 0 || n.metrics.axis != Axis.vertical || isProgrammatic()) return false;
      if (n is ScrollUpdateNotification && (n.scrollDelta ?? 0) != 0) {
        final dist = n.metrics.extentAfter;
        // Even a single pixel away suspends following. A resize alone isn't user input.
        onState(dist <= 0, dist);
      }
      return false;
    },
    child: child,
  );
}

void ziJumpScrollToBottom(
  ScrollController ctrl,
  void Function(bool active) setProgrammatic, {
  bool force = false,
}) {
  if (!ctrl.hasClients) return;
  final max = ctrl.position.maxScrollExtent;
  if (!force && max == ctrl.offset) return;
  setProgrammatic(true);
  try {
    ctrl.jumpTo(max);
  } finally {
    setProgrammatic(false);
  }
}

final Expando<bool> _scheduledScrollJumps = Expando<bool>('zi_scroll_jump_scheduled');

void ziScheduleJumpToBottom({
  required bool Function() isActive,
  required ScrollController ctrl,
  required void Function(bool active) setProgrammatic,
  int settlePass = 0,
}) {
  if (settlePass == 0 && _scheduledScrollJumps[ctrl] == true) return;
  _scheduledScrollJumps[ctrl] = true;
  WidgetsBinding.instance.addPostFrameCallback((_) {
    _scheduledScrollJumps[ctrl] = false;
    if (!isActive() || !ctrl.hasClients) return;
    ziJumpScrollToBottom(ctrl, setProgrammatic);
    if (settlePass < 2 && (ctrl.position.maxScrollExtent - ctrl.offset).abs() > 2.0) {
      ziScheduleJumpToBottom(
        isActive: isActive,
        ctrl: ctrl,
        setProgrammatic: setProgrammatic,
        settlePass: settlePass + 1,
      );
    }
  });
}
