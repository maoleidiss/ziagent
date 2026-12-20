import 'dart:async';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/gestures.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:super_drag_and_drop/super_drag_and_drop.dart';

import '../l10n/strings.g.dart';
import '../protocol/ipc_client.dart';
import '../state/workbench_state.dart';
import '../platform/window_bridge.dart';
import 'drag_out_attachment.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'adaptive_tab_width.dart';
import 'agent_chat_view.dart';
import 'conversation_pane.dart';
import 'group_chat_view.dart';
import 'preview_pane.dart';
import 'preview_tab_bar.dart' show ziPreviewTabIcon;
import 'zi_controls.dart';

/// 会话重命名小对话框（顶部标签与分屏标签共用）：小卡片 + 输入框，提交后由调用方落库。
void showZiRenameSessionDialog({
  required BuildContext context,
  required ZiDesignPalette palette,
  required ZiThemePrefs prefs,
  required String initialTitle,
  required ValueChanged<String> onSubmit,
}) {
  final overlay = Overlay.maybeOf(context);
  if (overlay == null) return;
  final en = prefs.language == 'en';
  final ctrl = TextEditingController(text: initialTitle);
  final focus = FocusNode();
  late OverlayEntry entry;
  void close() {
    if (entry.mounted) entry.remove();
    ctrl.dispose();
    focus.dispose();
  }

  void submit() {
    final t = ctrl.text.trim();
    if (t.isEmpty) return;
    close();
    onSubmit(t);
  }

  entry = OverlayEntry(
    builder: (_) => Stack(
      children: [
        Positioned.fill(
          child: GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTap: close,
            child: Container(color: palette.ink.withValues(alpha: 0.18)),
          ),
        ),
        Center(
          child: ziPopupMenuCard(
            palette: palette,
            prefs: prefs,
            width: 300,
            children: [
              Padding(
                padding: const EdgeInsets.fromLTRB(12, 10, 12, 4),
                child: Align(
                  alignment: Alignment.centerLeft,
                  child: Text(en ? 'Rename session' : '重命名会话', style: TextStyle(fontSize: 12.5, fontWeight: FontWeight.w600, color: palette.ink)),
                ),
              ),
              Padding(
                padding: const EdgeInsets.fromLTRB(12, 4, 12, 8),
                child: ZiTextFieldBox(controller: ctrl, focusNode: focus, palette: palette, onSubmitted: (_) => submit()),
              ),
              Padding(
                padding: const EdgeInsets.fromLTRB(12, 0, 12, 10),
                child: Row(
                  mainAxisAlignment: MainAxisAlignment.end,
                  children: [
                    ZiHoverTap(onTap: close, builder: (_, _, _) => Padding(padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4), child: Text(en ? 'Cancel' : '取消', style: TextStyle(fontSize: 12, color: palette.muted)))),
                    const SizedBox(width: 8),
                    ZiHoverTap(onTap: submit, builder: (_, _, _) => Padding(padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4), child: Text(en ? 'Save' : '保存', style: TextStyle(fontSize: 12, fontWeight: FontWeight.w600, color: palette.brand)))),
                  ],
                ),
              ),
            ],
          ),
        ),
      ],
    ),
  );
  overlay.insert(entry);
  WidgetsBinding.instance.addPostFrameCallback((_) {
    if (entry.mounted) focus.requestFocus();
  });
}

/// 通用标签右键液态玻璃菜单（单屏顶栏与分屏独立标签栏共享）：
/// 支持「在新窗口中打开」「向右/向下分屏打开」「关闭标签」「关闭其他标签」。
void showZiTabContextMenu({
  required BuildContext context,
  required Offset globalPosition,
  required ZiDesignPalette palette,
  required ZiThemePrefs prefs,
  VoidCallback? onOpenNewWindow,
  VoidCallback? onSplitRight,
  VoidCallback? onSplitDown,
  VoidCallback? onClose,
  VoidCallback? onCloseOthers,
  VoidCallback? onCloseTabsToRight,
  VoidCallback? onCopyPath,
  VoidCallback? onRevealPath,
  VoidCallback? onCopySessionId,
  VoidCallback? onRenameSession,
  VoidCallback? onCopyWorkspacePath,
  bool pinned = false,
  VoidCallback? onTogglePin,
}) {
  final overlay = Overlay.maybeOf(context);
  if (overlay == null) return;
  final en = prefs.language == 'en';
  const menuW = 196.0;
  final itemCount =
      (onTogglePin != null ? 1 : 0) +
      (onOpenNewWindow != null ? 1 : 0) +
      (onSplitRight != null ? 1 : 0) +
      (onSplitDown != null ? 1 : 0) +
      (onClose != null ? 1 : 0) +
      (onCloseOthers != null ? 1 : 0) +
      (onCloseTabsToRight != null ? 1 : 0) +
      (onCopyPath != null ? 1 : 0) +
      (onRevealPath != null ? 1 : 0) +
      (onCopySessionId != null ? 1 : 0) +
      (onRenameSession != null ? 1 : 0) +
      (onCopyWorkspacePath != null ? 1 : 0);
  final estH = itemCount * 32.0 + 24.0;
  final pos = ziComputeOverlayMenuPosition(
    overlay: overlay,
    globalPosition: globalPosition,
    menuWidth: menuW,
    menuHeight: estH,
  );
  final left = pos.offset.dx;
  final top = pos.offset.dy;

  late OverlayEntry entry;
  void close() {
    if (entry.mounted) entry.remove();
  }

  Widget item(String icon, String label, VoidCallback fn, {bool danger = false}) =>
      ziCompactMenuRow(palette, icon, label, () {
        close();
        fn();
      }, danger: danger);

  entry = OverlayEntry(
    builder: (_) => Stack(
      children: [
        Positioned.fill(
          child: GestureDetector(
            behavior: HitTestBehavior.translucent,
            onTap: close,
            onSecondaryTap: close,
          ),
        ),
        Positioned(
          left: left,
          top: top,
          child: ZiPopoverSpringEntrance(
            isOpen: true,
            alignment: Alignment.topLeft,
            initialOffset: const Offset(0, -4),
            child: ziPopupMenuCard(
              palette: palette,
              prefs: prefs,
              width: menuW,
              children: [
                if (onTogglePin != null)
                  item('pin', pinned ? (en ? 'Unpin Tab' : '取消置顶') : (en ? 'Pin Tab' : '置顶'), onTogglePin),
                if (onCopySessionId != null)
                  item('copy', ZiStrings.tr(prefs.language, 'sidebar.menu.copyIds'), onCopySessionId),
                if (onRenameSession != null)
                  item('pencil', ZiStrings.tr(prefs.language, 'sidebar.menu.rename'), onRenameSession),
                if (onCopyWorkspacePath != null)
                  item('folder', en ? 'Copy Workspace Path' : '复制工作区路径', onCopyWorkspacePath),
                if (onCopySessionId != null || onRenameSession != null || onCopyWorkspacePath != null) ziMenuDivider(palette),
                if (onOpenNewWindow != null)
                  item('up-right', en ? 'Open in New Window' : '在新窗口中打开', onOpenNewWindow),
                if (onSplitRight != null || onSplitDown != null) ziMenuDivider(palette),
                if (onSplitRight != null)
                  item('panel', en ? 'Split Right' : '向右分屏打开', onSplitRight),
                if (onSplitDown != null)
                  item('down', en ? 'Split Down' : '向下分屏打开', onSplitDown),
                if (onClose != null || onCloseOthers != null) ziMenuDivider(palette),
                if (onClose != null)
                  item('close', en ? 'Close Tab' : '关闭标签', onClose),
                if (onCloseOthers != null)
                  item('trash', en ? 'Close Other Tabs' : '关闭其他标签', onCloseOthers, danger: true),
                if (onCloseTabsToRight != null)
                  item('right', en ? 'Close Tabs to Right' : '关闭右侧标签', onCloseTabsToRight),
                if (onCopyPath != null || onRevealPath != null) ziMenuDivider(palette),
                if (onCopyPath != null)
                  item('copy', en ? 'Copy Path' : '复制文件路径', onCopyPath),
                if (onRevealPath != null)
                  item('folder-locate', en ? 'Reveal in Folder' : '在文件夹中定位', onRevealPath),
              ],
            ),
          ),
        ),
      ],
    ),
  );
  overlay.insert(entry);
}

/// 工作区主视图：
/// - 单屏模式：紧凑融于顶栏，保持零多余栏高 + 顶部活动标签无缝毛玻璃桥接
/// - 多分屏模式（自适应最多 3 列 × 2 行 = 6 窗格）：每个窗格自动显示独立标签栏（标签仅换位、标签右侧空白处拖拽整窗、右键向右/向下分屏与新窗口打开）
class ZiSplitWorkspace extends ConsumerStatefulWidget {
  const ZiSplitWorkspace({
    super.key,
    required this.sidebarVisible,
    required this.previewLayout,
    required this.inGroupChat,
    required this.palette,
    required this.prefs,
    required this.convPaneKey,
    this.slotTabBarKeys,
    this.slotActiveTabKeys,
    this.bridgeLeft,
    this.bridgeRight,
    this.onBridgeNeedsMeasure,
  });

  final bool sidebarVisible;
  final ({bool visible, bool expanded, double fraction}) previewLayout;
  final bool inGroupChat;
  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final GlobalKey convPaneKey;
  /// 槽位标签栏 GlobalKey 注册表（外层 shell 持有，标题行与窗格内共用同一批键，
  /// 使跨窗 hover 命中测试在标签栏位于标题行时仍能找到）。
  final Map<SplitSlot, GlobalKey>? slotTabBarKeys;
  final Map<SplitSlot, GlobalKey>? slotActiveTabKeys;
  final double? bridgeLeft;
  final double? bridgeRight;
  final VoidCallback? onBridgeNeedsMeasure;

  /// Pure-Dart structural plan for the 3x2 split grid; guarantees `Expanded` is used ONLY when a Row/Column has >= 2 panes.
  static List<({int col, List<int> rows, bool expandedCol, bool expandedRows})> describeGridFlexPlan(SplitGridState split) {
    final cols = split.activeColumns;
    return [
      for (final c in cols)
        (
          col: c,
          rows: split.activeRows(c),
          expandedCol: cols.length > 1,
          expandedRows: split.activeRows(c).length > 1,
        ),
    ];
  }

  /// 计算拖拽在 3×2 网格归一化坐标 `(rx, ry)` 下的目标分屏槽位与高亮区域（供运行时渲染与单测共享）。
  static ({
    SplitSlot slot,
    bool insertRightCol,
    bool insertTopRow,
    bool moveColumn,
    int? insertColumnIndex,
    Rect normRect,
    String label,
  }) resolveDropTargetForGrid(
    SplitGridState sp,
    Offset normPos, {
    required bool en,
    ZiPaneDragPayload? payload,
  }) {
    final rx = normPos.dx.clamp(0.0, 1.0);
    final ry = normPos.dy.clamp(0.0, 1.0);
    final isSlotDrag = payload?.kind == 'slot' && payload?.sourceSlot != null;
    final srcSlot = payload?.sourceSlot;
    final isSoleTabSelf = payload?.kind == 'tab' &&
        srcSlot != null &&
        sp.tabsFor(srcSlot).tabs.length <= 1;
    final cols = sp.hasAnyExtra ? sp.activeColumns : const [0];

    ({
      SplitSlot slot,
      bool insertRightCol,
      bool insertTopRow,
      bool moveColumn,
      int? insertColumnIndex,
      Rect normRect,
      String label,
    }) resolveRowInCol(int c, double x, double cw) {
      final rows = sp.activeRows(c);
      if (rows.length <= 1) {
        if ((isSlotDrag && srcSlot?.col == c) || (isSoleTabSelf && srcSlot.col == c)) {
          return (
            slot: SplitSlot.at(c, 0),
            insertRightCol: false,
            insertTopRow: false,
            moveColumn: false, insertColumnIndex: null,
            normRect: Rect.fromLTWH(x, 0, cw, 1.0),
            label: en ? 'Keep Here' : '保持在当前列',
          );
        }
        if (isSlotDrag && srcSlot != null && srcSlot.col != c && cols.length >= 2 && sp.activeRows(srcSlot.col).length <= 1) {
          if (ry < 0.72) {
            final label = cols.length == 2
                ? (en ? 'Swap Panes' : '互换左右分屏')
                : (c > srcSlot.col
                    ? (en ? 'Reorder Right' : '移至此处自适应排序')
                    : (en ? 'Reorder Left' : '移至此处自适应排序'));
            return (
              slot: SplitSlot.at(c, 0),
              insertRightCol: false,
              insertTopRow: false,
              moveColumn: true, insertColumnIndex: null,
              normRect: Rect.fromLTWH(x, 0, cw, 1.0),
              label: label,
            );
          }
          return (
            slot: SplitSlot.at(c, 1),
            insertRightCol: false,
            insertTopRow: false,
            moveColumn: false, insertColumnIndex: null,
            normRect: Rect.fromLTWH(x, 0.5, cw, 0.5),
            label: en ? 'Split Bottom' : '放到下半分屏',
          );
        }
        final topHalf = ry < 0.50;
        if (topHalf) {
          return (
            slot: SplitSlot.at(c, 0),
            insertRightCol: false,
            insertTopRow: true,
            moveColumn: false, insertColumnIndex: null,
            normRect: Rect.fromLTWH(x, 0, cw, 0.5),
            label: en ? 'Split Top' : '放到上半分屏',
          );
        }
        return (
          slot: SplitSlot.at(c, 1),
          insertRightCol: false,
          insertTopRow: false,
          moveColumn: false, insertColumnIndex: null,
          normRect: Rect.fromLTWH(x, 0.5, cw, 0.5),
          label: en ? 'Split Bottom' : '放到下半分屏',
        );
      }
      final norms = sp.normalizedRowWeights(c, rows);
      var acc = 0.0;
      var rowIdx = rows.length - 1;
      var segStart = acc;
      var segLen = norms.isEmpty ? 1.0 : norms.last;
      for (var i = 0; i < rows.length; i++) {
        final seg = i < norms.length ? norms[i] : 0.0;
        if (ry < acc + seg || i == rows.length - 1) {
          rowIdx = i;
          segStart = acc;
          segLen = seg;
          break;
        }
        acc += seg;
      }
      final targetSlot = SplitSlot.at(c, rows[rowIdx]);
      final String label;
      if (isSlotDrag || isSoleTabSelf) {
        label = srcSlot == targetSlot
            ? (en ? 'Keep Here' : '保持在当前位置')
            : rowIdx == 0
                ? (en ? 'Swap with Top' : '与上方窗格互换')
                : rowIdx == rows.length - 1
                    ? (en ? 'Swap with Bottom' : '与下方窗格互换')
                    : (en ? 'Swap with Middle' : '与中间窗格互换');
      } else {
        label = rowIdx == 0
            ? (en ? 'Drop Top' : '放到上方窗格')
            : rowIdx == rows.length - 1
                ? (en ? 'Drop Bottom' : '放到下方窗格')
                : (en ? 'Drop Middle' : '放到中间窗格');
      }
      return (
      slot: targetSlot,
      insertRightCol: false,
      insertTopRow: false,
      moveColumn: false, insertColumnIndex: null,
      normRect: Rect.fromLTWH(x, segStart, cw, segLen),
      label: label,
      );
    }

    if (cols.length <= 1) {
      final onlyColRows = sp.activeRows(cols[0]);
      final rightThreshold = onlyColRows.length >= 2 ? 0.62 : 0.60;
      if (rx >= rightThreshold) {
        return (
          slot: SplitSlot.tr,
          insertRightCol: false,
          insertTopRow: false,
          moveColumn: false, insertColumnIndex: null,
          normRect: Rect.fromLTWH(onlyColRows.length >= 2 ? 0.55 : 0.50, 0, onlyColRows.length >= 2 ? 0.45 : 0.50, 1),
          label: en ? 'Split Right' : '放到右侧分屏',
        );
      }
      return resolveRowInCol(cols[0], 0.0, 1.0);
    }

    final cWeights = sp.normalizedColWeights(cols);
    // 新增列落点（缝隙插入/左缘/右缘）：仅当还有空列且本次拖拽允许新增列时提供。
    // 历史缺陷：两列时只有缝隙与右缘、没有左缘——最左插入无处可放；且缝宽仅 ±0.10
    // 极窄、光标稍偏便落回窗格本身。现统一为：左缘0.12、双列缝隙±0.12、三列缝隙±0.07、
    // 右缘对称(双列0.86起、三列0.94起)。整窗格拖拽沿用 canAddCol 门禁（源列多行才可
    // 新增列，单行源列仍走 resolveRowInCol 的互换/排序语义，不受影响）。
    final canAddCol = cols.length < 4 &&
        (!isSlotDrag || (srcSlot != null && sp.activeRows(srcSlot.col).length >= 2));
    if (canAddCol) {
      if (rx <= 0.12) {
        return (
          slot: SplitSlot.at(cols.first, 0),
          insertRightCol: false,
          insertTopRow: false,
          moveColumn: false, insertColumnIndex: 0,
          normRect: const Rect.fromLTWH(0, 0, 0.26, 1.0),
          label: en ? 'New Left Column' : '左侧新增第 1 列',
        );
      }
      var seamAcc = 0.0;
      final seamTol = cols.length == 2 ? 0.12 : 0.07;
      for (var i = 0; i < cols.length - 1; i++) {
        seamAcc += cWeights[i];
        if ((rx - seamAcc).abs() <= seamTol) {
          return (
            slot: SplitSlot.at(cols[i + 1], 0),
            insertRightCol: false,
            insertTopRow: false,
            moveColumn: false, insertColumnIndex: i + 1,
            normRect: Rect.fromLTWH((seamAcc - 0.12).clamp(0.0, 0.76), 0, 0.24, 1.0),
            label: en ? 'Insert Column Here' : '在此插入新列',
          );
        }
      }
      final rightEdge = cols.length == 2 ? 0.86 : 0.94;
      if (rx >= rightEdge) {
        return (
          slot: SplitSlot.tr,
          insertRightCol: true,
          insertTopRow: false,
          moveColumn: false, insertColumnIndex: cols.length,
          normRect: Rect.fromLTWH(rightEdge - 0.12, 0, 1.0 - (rightEdge - 0.12), 1.0),
          label: en ? 'New Right Column' : '右侧新增列',
        );
      }
    }

    var xAcc = 0.0;
    for (var i = 0; i < cols.length; i++) {
      final cw = cWeights[i];
      if (rx <= xAcc + cw || i == cols.length - 1) {
        return resolveRowInCol(cols[i], xAcc, cw);
      }
      xAcc += cw;
    }
    return resolveRowInCol(cols.last, 0.67, 0.33);
  }

  @override
  ConsumerState<ZiSplitWorkspace> createState() => ZiSplitWorkspaceState();
}

typedef _SplitDropTarget = ({
  SplitSlot slot,
  bool insertRightCol,
  bool insertTopRow,
  bool moveColumn,
  int? insertColumnIndex,
  Rect normRect,
  String label,
});

class ZiSplitWorkspaceState extends ConsumerState<ZiSplitWorkspace> {
  static const double _kSplitGap = 4.0;
  static const double _kSeamHitSize = 12.0;

  final GlobalKey _splitAreaKey = GlobalKey();
  final Map<SplitSlot, GlobalKey> _paneRepaintKeys = {
    for (final s in SplitSlot.values) s: GlobalKey(),
  };
  final Map<SplitSlot, GlobalKey> _ownSlotTabBarKeys = {
    for (final s in SplitSlot.values) s: GlobalKey(),
  };
  final Map<SplitSlot, GlobalKey> _slotPaneKeys = {for (final s in SplitSlot.values) s: GlobalKey()};
  final Map<SplitSlot, (double, double)> _slotBridges = {};
  bool _bridgeScheduled = false;
  
  Map<SplitSlot, GlobalKey> get _slotTabBarKeys => widget.slotTabBarKeys ?? _ownSlotTabBarKeys;
  final ValueNotifier<_SplitDropTarget?> _dropTarget = ValueNotifier<_SplitDropTarget?>(null);
  final ValueNotifier<ui.Image?> _dragSnapshot = ValueNotifier<ui.Image?>(null);
  final Map<SplitSlot, Offset> _pendingGrabGlobals = {};
  SplitSlot? _crossTabBarHoverSlot;
  SplitSlot? _draggingSlot;
  SplitSlot? _dropHoverSlot;
  Timer? _dragStuckGuard;
  Size _draggingPaneSize = const Size(360, 480);
  Offset _draggingGrabOffset = const Offset(120, 16);
  int _captureSeq = 0;
  String? _activeSeam;
  String? _hoveredSeam;

  @override
  void dispose() {
    _dragStuckGuard?.cancel();
    _dropTarget.dispose();
    final img = _dragSnapshot.value;
    _dragSnapshot.value = null;
    _dragSnapshot.dispose();
    img?.dispose();
    super.dispose();
  }

  void _releaseDragSnapshot() {
    final prev = _dragSnapshot.value;
    if (prev != null) {
      _dragSnapshot.value = null;
      SchedulerBinding.instance.addPostFrameCallback((_) => prev.dispose());
    }
  }

  void _onPanePointerDown(SplitSlot slot, Offset globalPos) {
    _pendingGrabGlobals[slot] = globalPos;
  }

  void _onPaneDragStarted(SplitSlot slot) {
    _captureSeq++;
    final seq = _captureSeq;
    final key = _paneRepaintKeys[slot];
    final ro = key?.currentContext?.findRenderObject();
    Size paneSize = const Size(360, 480);
    Offset grab = const Offset(120, 16);
    if (ro is RenderBox && ro.hasSize) {
      paneSize = ro.size;
      final g = _pendingGrabGlobals[slot];
      if (g != null) {
        final local = ro.globalToLocal(g);
        grab = Offset(
          local.dx.clamp(12.0, math.max(12.0, paneSize.width - 12.0)),
          local.dy.clamp(8.0, math.max(8.0, paneSize.height - 12.0)),
        );
      }
    }
    _releaseDragSnapshot();
    if (mounted) {
      setState(() {
        _draggingSlot = slot;
        _draggingPaneSize = paneSize;
        _draggingGrabOffset = grab;
      });
    }
    // 兜底卫兵：拖拽被取消（松手窗外/系统取消/槽位中途移除）时 onDragEnd 不触发，若无取消回调接入槽位会永久停在 22% 幽灵不透明（灰雾）。20 秒后强制清除同槽拖拽态。
    _dragStuckGuard?.cancel();
    _dragStuckGuard = Timer(const Duration(seconds: 20), () {
      if (mounted && _draggingSlot == slot) _onPaneDragEnded(slot);
    });
    if (ro is RenderRepaintBoundary) {
      final dpr = View.maybeOf(context)?.devicePixelRatio ?? 1.0;
      final ratio = dpr.clamp(1.0, 1.5);
      ro.toImage(pixelRatio: ratio).then((img) {
        if (!mounted || _captureSeq != seq || _draggingSlot != slot) {
          img.dispose();
          return;
        }
        _releaseDragSnapshot();
        _dragSnapshot.value = img;
      }).catchError((_) {});
    }
  }

  void _onPaneDragEnded(SplitSlot slot) {
    _dragStuckGuard?.cancel();
    _dragStuckGuard = null;
    _captureSeq++;
    _pendingGrabGlobals.remove(slot);
    _releaseDragSnapshot();
    if (mounted && _draggingSlot != null) {
      setState(() => _draggingSlot = null);
    }
  }

  /// 外部文件拖放按窗格承接：悬停哪个窗格就高亮哪个，松手加到该窗格对话的附件（预览窗格则打开预览）。
  // 供外壳层拖拽作用域（包住标题栏）转调：标题行单标签整窗格拖拽用。
  void paneDragPointerDown(SplitSlot slot, Offset globalPos) => _onPanePointerDown(slot, globalPos);
  void paneDragStarted(SplitSlot slot) => _onPaneDragStarted(slot);
  void paneDragEnded(SplitSlot slot) => _onPaneDragEnded(slot);
  Widget paneDragFeedback(SplitSlot slot, String title, ZiDesignPalette p) => _buildPaneDragFeedback(slot, title, p);
  
  Future<void> _handleExternalFileDrop(SplitSlot slot, List<String> paths) async {
    if (!mounted) return;
    final wb = ref.read(workbenchProvider);
    final notifier = ref.read(workbenchProvider.notifier);
    final en = widget.prefs.language == 'en';
    if (paths.isEmpty) return;
    final content = wb.paneContentFor(slot);
    if (content?.kind == SplitPaneKind.preview) {
      final hostSid = content!.sessionId ?? wb.activeSessionId;
      for (final p in paths) {
        final mapped = wb.isWslBackend ? ZiBackendPath.toBackendPath(p, targetIsWsl: true, wslDistro: wb.activeWslDistro) : p;
        await notifier.openLocalFilePreview(mapped, sessionId: hostSid);
      }
      notifier.showToast(en ? 'Opened ${paths.length} file(s) in preview' : '已在预览中打开 ${paths.length} 个文件');
      return;
    }
    if (content?.kind == SplitPaneKind.group) {
      notifier.showToast(en ? 'Group chats cannot take attachments yet — drop onto a regular chat pane instead' : '群聊暂不支持附件，请拖到普通对话窗格');
      return;
    }
    final targetSid = content?.sessionId ?? wb.activeSessionId;
    if (targetSid == null || targetSid.isEmpty) {
      notifier.showToast(en ? 'Open a chat first, then drop files here' : '请先打开一个对话，再拖入附件');
      return;
    }
    final items = await PendingLocalAttachment.fromPaths(
      paths,
      prefix: 'drop',
      targetIsWsl: wb.isWslBackend,
      wslDistro: wb.activeWslDistro,
    );
    if (items.isEmpty) {
      notifier.showToast(en ? 'These files could not be added as attachments' : '所选文件无法作为附件添加');
      return;
    }
    notifier.addAttachments(targetSid, items);
    if (content?.kind == SplitPaneKind.session) notifier.focusSplitSlot(slot);
    notifier.showToast(en ? 'Attached ${items.length} file(s)' : '已附加 ${items.length} 个文件');
  }

  Widget _wrapExternalDrop(SplitSlot slot, Widget child, WorkbenchState wb) {
    // 外部拖入与内部拖回统一走 super_drag_and_drop（同一系统注册位）：此前并用的
    // desktop_drop 与之争抢 Windows RegisterDragDrop，外部拖入整窗失效。
    final isHover = _dropHoverSlot == slot;
    void clearHover() {
      if (_dropHoverSlot == slot && mounted) setState(() => _dropHoverSlot = null);
    }

    Future<void> handleDrop(PerformDropEvent event) async {
      clearHover();
      final paths = await ziExtractDroppedFilePaths(event.session.items);
      unawaited(_handleExternalFileDrop(slot, paths));
    }

    void enterHover(DropEvent _) {
      if (_dropHoverSlot != slot && mounted) setState(() => _dropHoverSlot = slot);
    }

    if (!isHover) {
      return DropRegion(
        formats: const [Formats.fileUri, Formats.png],
        hitTestBehavior: HitTestBehavior.opaque,
        onDropEnter: enterHover,
        onDropLeave: (_) => clearHover(),
        onDropOver: (_) => DropOperation.copy,
        onPerformDrop: handleDrop,
        child: child,
      );
    }
    final p = widget.palette;
    final en = widget.prefs.language == 'en';
    final isPreview = wb.paneContentFor(slot)?.kind == SplitPaneKind.preview;
    final label = isPreview ? (en ? 'Release to open in this preview' : '释放以在预览中打开') : (en ? 'Release to attach to this chat' : '释放以添加到此对话');
    return DropRegion(
      formats: const [Formats.fileUri, Formats.png],
      hitTestBehavior: HitTestBehavior.opaque,
      onDropEnter: (_) {},
      onDropLeave: (_) => clearHover(),
      onDropOver: (_) => DropOperation.copy,
      onPerformDrop: handleDrop,
      child: Stack(
        fit: StackFit.expand,
        children: [
          child,
          Positioned.fill(
            child: IgnorePointer(
              child: Container(
                decoration: BoxDecoration(
                  color: p.brandSoft.withValues(alpha: 0.30),
                  borderRadius: BorderRadius.circular(ZiDesignMetrics.paneRadius),
                  border: Border.all(color: p.brand, width: 2),
                ),
                child: Align(
                  alignment: Alignment.topCenter,
                  child: Padding(
                    padding: const EdgeInsets.only(top: 46),
                    child: Container(
                      padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 9),
                      decoration: BoxDecoration(color: p.paper.withValues(alpha: 0.94), borderRadius: BorderRadius.circular(12)),
                      child: Text(label, style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w700, color: p.brand)),
                    ),
                  ),
                ),
              ),
            ),
          ),
        ],
      ),
    );
  }


  Widget _buildPaneDragFeedback(SplitSlot slot, String title, ZiDesignPalette p) {
    const scale = 0.86;
    final w = math.max(160.0, _draggingPaneSize.width * scale);
    final h = math.max(120.0, _draggingPaneSize.height * scale);
    final dx = -(_draggingGrabOffset.dx * scale).clamp(16.0, math.max(16.0, w - 16.0)).toDouble();
    final dy = -(_draggingGrabOffset.dy * scale).clamp(10.0, math.max(10.0, h - 10.0)).toDouble();
    return Transform.translate(
      offset: Offset(dx, dy),
      child: Container(
          width: w,
          height: h,
          decoration: BoxDecoration(
            borderRadius: BorderRadius.circular(ZiDesignMetrics.paneRadius),
            boxShadow: [
              BoxShadow(
                color: p.ink.withValues(alpha: p.isDark ? 0.42 : 0.15),
                blurRadius: 20,
                spreadRadius: 2,
                offset: const Offset(0, 8),
              ),
            ],
          ),
          child: ClipRRect(
            borderRadius: BorderRadius.circular(ZiDesignMetrics.paneRadius),
            child: ValueListenableBuilder<ui.Image?>(
              valueListenable: _dragSnapshot,
              builder: (_, img, _) {
                if (img != null) {
                  return Opacity(
                    opacity: 0.90,
                    child: RawImage(
                      image: img,
                      width: w,
                      height: h,
                      fit: BoxFit.fill,
                      filterQuality: FilterQuality.medium,
                    ),
                  );
                }
                return Container(
                  color: p.surface.withValues(alpha: 0.88),
                  alignment: Alignment.center,
                  child: Container(
                    padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 8),
                    decoration: BoxDecoration(
                      color: p.paper.withValues(alpha: 0.86),
                      borderRadius: BorderRadius.circular(10),
                      border: Border.all(color: p.line),
                    ),
                    child: Text(title, style: TextStyle(fontSize: 12.5, fontWeight: FontWeight.w600, color: p.ink)),
                  ),
                );
              },
            ),
          ),
        ),
    );
  }

  _SplitDropTarget _resolveDropTarget(Offset globalOffset, WorkbenchState wb, [ZiPaneDragPayload? payload]) {
    final ro = _splitAreaKey.currentContext?.findRenderObject();
    final en = widget.prefs.language == 'en';
    if (ro is! RenderBox || !ro.hasSize) {
      return (
        slot: SplitSlot.tr,
        insertRightCol: false,
        insertTopRow: false,
        moveColumn: false, insertColumnIndex: null,
        normRect: const Rect.fromLTWH(0.5, 0, 0.5, 1),
        label: en ? 'Split Right' : '放到右侧分屏',
      );
    }
    final local = ro.globalToLocal(globalOffset);
    final w = math.max(1.0, ro.size.width);
    final h = math.max(1.0, ro.size.height);
    final normPos = Offset((local.dx / w).clamp(0.0, 1.0), (local.dy / h).clamp(0.0, 1.0));
    return ZiSplitWorkspace.resolveDropTargetForGrid(wb.split, normPos, en: en, payload: payload);
  }

  bool _isPointInsideBox(GlobalKey key, Offset globalPos) {
    final ro = key.currentContext?.findRenderObject();
    if (ro is! RenderBox || !ro.hasSize) return false;
    final local = ro.globalToLocal(globalPos);
    return local.dx >= 0 && local.dx <= ro.size.width && local.dy >= 0 && local.dy <= ro.size.height;
  }

  SplitSlot? _hitTestSlotTabBar(Offset globalPos) {
    for (final s in SplitSlot.values) {
      if (_isPointInsideBox(_slotTabBarKeys[s]!, globalPos)) return s;
    }
    return null;
  }

  void _measureSlotBridges() {
    if (!mounted) return;
    final wbNow = ref.read(workbenchProvider);
    final next = <SplitSlot, (double, double)>{};
    for (final col in wbNow.split.activeColumns) {
      final slot = SplitSlot.at(col, 0);
      final chipRo = widget.slotActiveTabKeys?[slot]?.currentContext?.findRenderObject();
      final paneRo = _slotPaneKeys[slot]!.currentContext?.findRenderObject();
      if (chipRo is! RenderBox || !chipRo.hasSize || paneRo is! RenderBox || !paneRo.hasSize) continue;
      final chipTl = chipRo.localToGlobal(Offset.zero);
      final paneTl = paneRo.localToGlobal(Offset.zero);
      final l = (chipTl.dx - paneTl.dx).clamp(0.0, paneRo.size.width);
      final r = (l + chipRo.size.width - 3.0).clamp(0.0, paneRo.size.width);
      if (r > l + 6) next[slot] = (l, r);
    }
    var changed = next.length != _slotBridges.length;
    if (!changed) {
      for (final e in next.entries) {
        final o = _slotBridges[e.key];
        if (o == null || (o.$1 - e.value.$1).abs() > 0.8 || (o.$2 - e.value.$2).abs() > 0.8) { changed = true; break; }
      }
    }
    if (changed && mounted) setState(() { _slotBridges..clear()..addAll(next); });
  }
  
  void _scheduleBridgeMeasure() {
    if (_bridgeScheduled) return;
    _bridgeScheduled = true;
    WidgetsBinding.instance.addPostFrameCallback((_) { _bridgeScheduled = false; _measureSlotBridges(); });
  }
  
  void updateCrossHover(Offset globalPos, Map<String, dynamic> wire) {
    final wb = ref.read(workbenchProvider);
    if (wb.settingsOpen) {
      clearCrossHover();
      return;
    }
    final tabBarSlot = _hitTestSlotTabBar(globalPos);
    if (tabBarSlot != null) {
      if (_dropTarget.value != null) _dropTarget.value = null;
      if (_crossTabBarHoverSlot != tabBarSlot && mounted) {
        setState(() => _crossTabBarHoverSlot = tabBarSlot);
      }
      return;
    }
    if (_crossTabBarHoverSlot != null && mounted) {
      setState(() => _crossTabBarHoverSlot = null);
    }
    if (_isPointInsideBox(_splitAreaKey, globalPos)) {
      final payload = ZiPaneDragPayload.fromWireMap(wire);
      final next = _resolveDropTarget(globalPos, wb, payload);
      if (next != _dropTarget.value) _dropTarget.value = next;
    } else if (_dropTarget.value != null) {
      _dropTarget.value = null;
    }
  }

  void clearCrossHover() {
    if (_dropTarget.value != null) _dropTarget.value = null;
    if (_crossTabBarHoverSlot != null && mounted) {
      setState(() => _crossTabBarHoverSlot = null);
    }
  }

  ({
    SplitSlot slot,
    bool insertRightCol,
    bool insertTopRow,
    int? insertColumnIndex,
    int? insertAtIndex,
    String? previewStoreKey,
  })? resolveCrossDrop(Offset globalPos, Map<String, dynamic> wire) {
    final wb = ref.read(workbenchProvider);
    if (wb.settingsOpen) return null;
    final tabBarSlot = _hitTestSlotTabBar(globalPos);
    if (tabBarSlot != null) {
      final active = wb.paneContentFor(tabBarSlot);
      final isPreviewDrop = wire['kind'] == 'preview_tab' && active?.kind == SplitPaneKind.preview;
      final previewKey = isPreviewDrop ? (active?.previewKey ?? active?.sessionId ?? '_default') : null;
      return (
        slot: tabBarSlot,
        insertRightCol: false,
        insertTopRow: false,
        insertColumnIndex: null,
        insertAtIndex: null,
        previewStoreKey: previewKey,
      );
    }
    if (_isPointInsideBox(_splitAreaKey, globalPos)) {
      final payload = ZiPaneDragPayload.fromWireMap(wire);
      final target = _resolveDropTarget(globalPos, wb, payload);
      return (
        slot: target.slot,
        insertRightCol: target.insertRightCol,
        insertTopRow: target.insertTopRow,
        insertColumnIndex: target.insertColumnIndex,
        insertAtIndex: null,
        previewStoreKey: null,
      );
    }
    return null;
  }

  Widget _buildPaneBody(SplitSlot slot, SplitPaneContent content, WorkbenchState wb, {bool embeddedTabBar = false, BorderRadius? outerRadius}) {
    final p = widget.palette;
    final prefs = widget.prefs;
    return switch (content.kind) {
      SplitPaneKind.group => ZiGroupChatView(palette: p, prefs: prefs, groupId: content.groupId),
      SplitPaneKind.agent => ZiAgentChatView(
          session: content.sessionId != null ? wb.sessions[content.sessionId] : null,
          focusedAgentId: content.agentId,
          palette: p,
          prefs: prefs,
          splitSlot: slot,
        ),
      SplitPaneKind.session => ZiConversationPane(
          key: ValueKey('conv-${slot.name}-${content.sessionId ?? ''}'),
          palette: p,
          prefs: prefs,
          sessionId: content.sessionId,
        ),
      SplitPaneKind.preview => ZiPreviewPane(
          palette: p,
          prefs: prefs,
          sessionId: content.sessionId,
          previewKey: content.previewKey,
          showInternalTabBar: !embeddedTabBar,
          borderRadius: outerRadius ?? const BorderRadius.all(Radius.circular(ZiDesignMetrics.paneRadius)),
          splitSlot: wb.split.hasAnyExtra || wb.split.tr != null || wb.split.br != null ? slot : null,
        ),
    };
  }

  Widget _buildSplitPaneSlot(
    SplitSlot slot,
    SplitPaneContent content,
    WorkbenchState wb, {
    bool showSplitChrome = false,
    BorderRadius? customRadius,
    GlobalKey? panelKey,
    double? bridgeLeft,
    double? bridgeRight,
  }) {
    final notifier = ref.read(workbenchProvider.notifier);
    final p = widget.palette;
    final prefs = widget.prefs;
    final Color? focusBorderColor = null;
    final focusBorderWidth = 1.0;

    if (!showSplitChrome) {
      return KeyedSubtree(
        key: ValueKey('slot-${slot.name}'),
        child: _wrapExternalDrop(
          slot,
          ZiGlassPanel.fromPrefs(
            key: panelKey,
            palette: p,
            prefs: prefs,
            layer: ZiGlassLayer.pane,
            borderRadius: customRadius ?? BorderRadius.circular(ZiDesignMetrics.paneRadius),
            bridgeLeft: bridgeLeft,
            bridgeRight: bridgeRight,
            child: _buildPaneBody(slot, content, wb, outerRadius: customRadius),
          ),
          wb,
        ),
      );
    }

    // 拖拽中源窗格保持完全不透明且可交互：此前以 0.22 幽灵 Opacity+IgnorePointer 罩住整窗，
    // 任一拖拽结束/取消回调遗漏（松手窗外、识别器仲裁取消、拖拽中途开预览重建等）都会让
    // _draggingSlot 永久残留，预览窗格整窗灰雾且不可点击（v0.40.5 修复后外部仍复现）。
    // 现彻底移除该呈现：拖拽反馈由跟随快照承担，源窗格仅保留一条中性描边提示。
    final bool isBeingDragged = _draggingSlot == slot;
    Widget wrapSlotPane(Widget panel) {
      final captured = _wrapExternalDrop(slot, RepaintBoundary(key: _paneRepaintKeys[slot], child: panel), wb);
      if (!isBeingDragged) return captured;
      return Stack(
        fit: StackFit.expand,
        children: [
          captured,
          IgnorePointer(
            child: DecoratedBox(
              decoration: BoxDecoration(
                borderRadius: BorderRadius.circular(ZiDesignMetrics.paneRadius),
                border: Border.all(color: p.line.withValues(alpha: 0.75), width: 1.0),
              ),
            ),
          ),
        ],
      );
    }

    // 标签栏构建已抽到 ZiSlotTabBar（标题行首行段与窗格内非首行共用）；
    // 首行窗格标签栏渲染在标题行（ZiCaptionSplitTabBars），此处仅当 slot.row>0
    // 或非分屏时在窗格内渲染，非首行窗格带的预览展开同步按钮也在 ZiSlotTabBar 内。

    // 分屏外框圆角：整网格外周界直角贯穿窗口边缘，仅网格左上角保留圆角；内缝角保留圆角维持卡片分离感。
    final activeCols = wb.split.activeColumns;
    final activeRowsHere = wb.split.activeRows(slot.col);
    final isFirstCol = activeCols.isEmpty || slot.col == activeCols.first;
    final isLastCol = activeCols.isEmpty || slot.col == activeCols.last;
    final isFirstRowHere = activeRowsHere.isEmpty || slot.row == activeRowsHere.first;
    final isLastRowHere = activeRowsHere.isEmpty || slot.row == activeRowsHere.last;
    const outerCorner = Radius.circular(ZiDesignMetrics.paneRadius);
    // 融合角规则：第一窗格正显示第一个标签且侧栏可见时外角直角融合（圆角切角会透出侧栏底色形成间隙）；
    // 其他标签页、侧栏隐藏时均保留圆角；其余外角保持原规则。
    final tlShowsFirstTab = slot == SplitSlot.tl && content.sessionId != null && content.sessionId == wb.openTabs.firstOrNull;
    final tlCorner = (tlShowsFirstTab && widget.sidebarVisible) ? Radius.zero : outerCorner;
    final slotOuterRadius = BorderRadius.only(
      topLeft: (isFirstCol && isFirstRowHere) ? tlCorner : ((isFirstCol || isFirstRowHere) ? Radius.zero : outerCorner),
      topRight: (isLastCol || isFirstRowHere) ? Radius.zero : outerCorner,
      bottomLeft: (isFirstCol || isLastRowHere) ? Radius.zero : outerCorner,
      bottomRight: (isLastCol || isLastRowHere) ? Radius.zero : outerCorner,
    );
    return KeyedSubtree(
      key: ValueKey('slot-${slot.name}'),
      child: Listener(
        onPointerDown: (_) => notifier.focusSplitSlot(slot),
        child: wrapSlotPane(
          ZiGlassPanel.fromPrefs(
            key: slot.row == 0 ? _slotPaneKeys[slot] : null,
            palette: p,
            prefs: prefs,
            layer: ZiGlassLayer.pane,
            borderRadius: slotOuterRadius,
            borderColor: focusBorderColor,
            borderWidth: focusBorderWidth,
            bridgeLeft: slot.row == 0 ? _slotBridges[slot]?.$1 : null,
            bridgeRight: slot.row == 0 ? _slotBridges[slot]?.$2 : null,
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                if (!(slot.row == 0 && wb.split.hasAnyExtra))
                  ZiSlotTabBar(
                    slot: slot,
                    tabBarKey: _slotTabBarKeys[slot],
                    crossTabBarHovered: _crossTabBarHoverSlot == slot,
                    palette: p,
                    prefs: prefs,
                  ),
                Expanded(child: _buildPaneBody(slot, content, wb, embeddedTabBar: true, outerRadius: slotOuterRadius)),
              ],
            ),
          ),
        ),
      ),
    );
  }

  Widget _buildDropOverlay(_SplitDropTarget target, BoxConstraints box) {
    final p = widget.palette;
    final r = Rect.fromLTWH(
      target.normRect.left * box.maxWidth + 2,
      target.normRect.top * box.maxHeight + 2,
      math.max(24.0, target.normRect.width * box.maxWidth - 4),
      math.max(24.0, target.normRect.height * box.maxHeight - 4),
    );
    return Positioned(
      left: r.left,
      top: r.top,
      width: r.width,
      height: r.height,
      child: AnimatedContainer(
        duration: const Duration(milliseconds: 95),
        curve: ZiMotion.out,
        decoration: BoxDecoration(
          color: p.ink.withValues(alpha: p.isDark ? 0.14 : 0.08),
          borderRadius: BorderRadius.circular(ZiDesignMetrics.paneRadius),
          border: Border.all(color: p.line.withValues(alpha: 0.9), width: 1.0),
        ),
        child: Center(
          child: Container(
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
            decoration: BoxDecoration(
              color: p.surface.withValues(alpha: 0.92),
              borderRadius: BorderRadius.circular(999),
              border: Border.all(color: p.line),
            ),
            child: Text(
              target.label,
              style: TextStyle(fontSize: 11.5, fontWeight: FontWeight.w600, color: p.ink),
            ),
          ),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    _scheduleBridgeMeasure();
    ref.watch(workbenchProvider.select((s) => (
          s.split,
          s.activeSessionId,
          s.activeGroupId,
          s.sessionNames,
          s.previews,
          s.bots,
          s.groups,
          s.sessions.length,
        )));
    final wb = ref.read(workbenchProvider);
    final notifier = ref.read(workbenchProvider.notifier);
    final p = widget.palette;
    final pr = widget.previewLayout;
    final split = wb.split;
    final tl = wb.paneContentFor(SplitSlot.tl);

    if (pr.visible && pr.expanded) {
      final activeSid = wb.activeSessionId ?? '';
      final previewSlot = SplitSlot.values.firstWhere(
        (s) => wb.paneContentFor(s)?.kind == SplitPaneKind.preview && wb.paneContentFor(s)?.sessionId == activeSid,
        orElse: () => SplitSlot.tr,
      );
      return Padding(
        padding: EdgeInsets.fromLTRB(widget.sidebarVisible ? 0 : 4, 0, 0, 0),
        child: _buildSplitPaneSlot(
          previewSlot,
          wb.paneContentFor(previewSlot) ?? SplitPaneContent.preview(activeSid),
          wb,
          showSplitChrome: false,
          customRadius: BorderRadius.only(topLeft: widget.sidebarVisible ? Radius.zero : const Radius.circular(ZiDesignMetrics.paneRadius)),
        ),
      );
    }

    // 内容区外框：仅左上角圆角，右/下直角贯穿窗口边缘（停靠预览与分屏槽位同规则，见 _buildSplitPaneSlot）。
    // 融合角规则：内容区正显示第一个标签且侧栏可见时左上角直角融合；其他标签页保留圆角；侧栏隐藏时保留圆角贴合窗口圆角；
    // 停靠预览打开时，内容区右上/右下与预览区左上/左下这组接缝四角统一圆角（卡片分离感）。
    final firstTabSid = wb.openTabs.firstOrNull;
    final tlShowsFirstTab = firstTabSid != null && (tl?.sessionId ?? wb.activeSessionId) == firstTabSid;
    final seamCorner = const Radius.circular(ZiDesignMetrics.paneRadius);
    final convRadius = BorderRadius.only(
      topLeft: (tlShowsFirstTab && widget.sidebarVisible) ? Radius.zero : seamCorner,
      topRight: pr.visible ? seamCorner : Radius.zero,
      bottomRight: pr.visible ? seamCorner : Radius.zero,
    );

    Widget seamPill({required bool vertical, required bool active}) => SizedBox(
          width: vertical ? _kSplitGap : null,
          height: vertical ? null : _kSplitGap,
          child: Center(
            child: AnimatedContainer(
              duration: const Duration(milliseconds: 110),
              width: vertical ? (active ? 2.5 : 0.0) : (active ? 52.0 : 0.0),
              height: vertical ? (active ? 52.0 : 0.0) : (active ? 2.5 : 0.0),
              decoration: BoxDecoration(
                color: p.brand.withValues(alpha: 0.65),
                borderRadius: BorderRadius.circular(999),
              ),
            ),
          ),
        );

    Widget buildGrid(BoxConstraints box) {
      if (!split.hasAnyExtra) {
        final minConvW = math.min(250.0, box.maxWidth * 0.45);
        final maxPreviewW = math.max(0.0, math.min(box.maxWidth * 0.62, box.maxWidth - minConvW - 8.0));
        final minPreviewW = math.min(220.0, maxPreviewW);
        final previewW = (box.maxWidth * pr.fraction).clamp(minPreviewW, maxPreviewW);
        final tlWidget = tl != null
            ? _buildSplitPaneSlot(
                SplitSlot.tl,
                tl,
                wb,
                customRadius: convRadius,
                panelKey: widget.convPaneKey,
                bridgeLeft: widget.bridgeLeft,
                bridgeRight: widget.bridgeRight,
              )
            : ZiGlassPanel.fromPrefs(
                key: widget.convPaneKey,
                palette: p,
                prefs: widget.prefs,
                layer: ZiGlassLayer.pane,
                borderRadius: convRadius,
                bridgeLeft: widget.bridgeLeft,
                bridgeRight: widget.bridgeRight,
                child: widget.inGroupChat
                    ? ZiGroupChatView(palette: p, prefs: widget.prefs)
                    : ZiConversationPane(palette: p, prefs: widget.prefs),
              );
        final previewWidget = _wrapExternalDrop(
          SplitSlot.tr,
          ZiGlassPanel.fromPrefs(
            palette: p,
            prefs: widget.prefs,
            layer: ZiGlassLayer.pane,
            borderRadius: pr.visible ? BorderRadius.only(topLeft: seamCorner, bottomLeft: seamCorner) : BorderRadius.zero,
            child: ZiPreviewPane(palette: p, prefs: widget.prefs, borderRadius: pr.visible ? BorderRadius.only(topLeft: seamCorner, bottomLeft: seamCorner) : BorderRadius.zero),
          ),
          wb,
        );
        return Row(
          children: [
            Expanded(child: tlWidget),
            Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                if (pr.visible)
                  ZiSplitResizeDivider(
                    palette: p,
                    thickness: _kSplitGap,
                    onDragStart: () => ref.read(workbenchProvider).preview.fraction,
                    onDragAbsolute: (startFrac, totalDx) {
                      final availW = math.max(1.0, box.maxWidth - _kSplitGap);
                      final next = (startFrac - totalDx / availW).clamp(0.22, 0.62);
                      notifier.updatePreview((x) => x.copyWith(fraction: next));
                      widget.onBridgeNeedsMeasure?.call();
                    },
                    onDrag: (dx) {
                      final cur = ref.read(workbenchProvider).preview.fraction;
                      final availW = math.max(1.0, box.maxWidth - _kSplitGap);
                      final next = (cur - dx / availW).clamp(0.22, 0.62);
                      notifier.updatePreview((x) => x.copyWith(fraction: next));
                      widget.onBridgeNeedsMeasure?.call();
                    },
                  )
                else
                  // 预览隐藏时不留缝宽占位：会话区直接贯穿到窗口右边缘（此前 SizedBox(_kSplitGap) 留下右侧背景带）。
                  const SizedBox.shrink(),
                // 停靠预览淡入改为必然收敛的隐式动画（AnimatedOpacity/AnimatedContainer）：
                // 此前 TweenAnimationBuilder(Tween(end:…)) + AlwaysStoppedAnimation(t) 在反复重建下
                // 可能停留在中间透明度形成灰雾；隐式动画每次都精确收敛到目标 1.0/宽度。
                AnimatedContainer(
                  duration: const Duration(milliseconds: 190),
                  curve: ZiMotion.drawer,
                  width: pr.visible ? previewW : 0.0,
                  child: ClipRect(
                    child: OverflowBox(
                      alignment: Alignment.centerLeft,
                      minWidth: previewW,
                      maxWidth: previewW,
                      child: AnimatedOpacity(
                        opacity: pr.visible ? 1.0 : 0.0,
                        duration: const Duration(milliseconds: 190),
                        curve: ZiMotion.drawer,
                        child: previewWidget,
                      ),
                    ),
                  ),
                ),
              ],
            ),
          ],
        );
      }

      if (box.maxWidth < 8 || box.maxHeight < 8) return const SizedBox.shrink();
      final cols = split.activeColumns;
      if (cols.isEmpty) return const SizedBox.shrink();
      final colNorms = split.normalizedColWeights(cols);
      final availW = math.max(1.0, box.maxWidth - math.max(0, cols.length - 1) * _kSplitGap);
      final colWidths = [for (final w in colNorms) availW * w];
      final colLefts = <double>[];
      var xCursor = 0.0;
      for (var ci = 0; ci < cols.length; ci++) {
        colLefts.add(xCursor);
        xCursor += colWidths[ci] + _kSplitGap;
      }

      final seamStrips = <Widget>[];
      final seamOffset = (_kSeamHitSize - _kSplitGap) * 0.5;
      final colEntries = <({int col, double width, Widget body})>[];

      for (var ci = 0; ci < cols.length; ci++) {
        final c = cols[ci];
        final rows = split.activeRows(c);
        final rowNorms = split.normalizedRowWeights(c, rows);
        final availH = math.max(1.0, box.maxHeight - math.max(0, rows.length - 1) * _kSplitGap);
        final rowHeights = [for (final rh in rowNorms) availH * rh];
        var yCursor = 0.0;
        final paneEntries = <({int ri, double height, Widget pane})>[];

        for (var ri = 0; ri < rows.length; ri++) {
          final r = rows[ri];
          final slot = SplitSlot.at(c, r);
          final slotContent = wb.paneContentFor(slot);
          if (slotContent == null) continue;
          paneEntries.add((ri: ri, height: rowHeights[ri], pane: _buildSplitPaneSlot(slot, slotContent, wb, showSplitChrome: true)));
        }
        if (paneEntries.isEmpty) continue;

        final Widget colBody;
        if (paneEntries.length == 1) {
          colBody = paneEntries.first.pane;
        } else {
          final colChildren = <Widget>[];
          for (var pi = 0; pi < paneEntries.length; pi++) {
            final entry = paneEntries[pi];
            final ri = entry.ri;
            colChildren.add(pi == paneEntries.length - 1 ? Expanded(child: entry.pane) : SizedBox(height: entry.height, child: entry.pane));
            if (pi < paneEntries.length - 1) {
              final seamId = 'row-$c-$ri';
              colChildren.add(seamPill(vertical: false, active: _activeSeam == seamId || _hoveredSeam == seamId));
              final seamTop = yCursor + entry.height;
              const minFrac = 0.14;
              seamStrips.add(
                Positioned(
                  key: ValueKey('seam-$seamId'),
                  left: colLefts[ci],
                  top: (seamTop - seamOffset).clamp(0.0, math.max(0.0, box.maxHeight - _kSeamHitSize)),
                  width: colWidths[ci],
                  height: _kSeamHitSize,
                  child: _SplitSeamHitStrip(
                    vertical: false,
                    onHoverChanged: (h) {
                      final next = h ? seamId : (_hoveredSeam == seamId ? null : _hoveredSeam);
                      if (next != _hoveredSeam) setState(() => _hoveredSeam = next);
                    },
                    onDragStateChanged: (d) {
                      final next = d ? seamId : (_activeSeam == seamId ? null : _activeSeam);
                      if (next != _activeSeam) setState(() => _activeSeam = next);
                    },
                    readStartRatio: () => ref.read(workbenchProvider).split.normalizedRowWeights(c)[ri],
                    onDragFromStart: (startFrac, totalDy) {
                      final spNow = ref.read(workbenchProvider).split;
                      final activeNow = spNow.activeRows(c);
                      if (ri + 1 >= activeNow.length) return;
                      final norms = spNow.normalizedRowWeights(c, activeNow);
                      final pairSum = norms[ri] + norms[ri + 1];
                      final nextA = (startFrac + totalDy / availH).clamp(minFrac, math.max(minFrac, pairSum - minFrac)).toDouble();
                      final nextB = pairSum - nextA;
                      final updated = List<double>.of(norms)
                        ..[ri] = nextA
                        ..[ri + 1] = nextB;
                      final full = [0.34, 0.33, 0.33];
                      for (var k = 0; k < activeNow.length; k++) {
                        full[activeNow[k]] = updated[k];
                      }
                      notifier.setSplitRowWeights(c, full);
                    },
                  ),
                ),
              );
            }
            yCursor += entry.height + _kSplitGap;
          }
          colBody = Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: colChildren);
        }
        colEntries.add((col: c, width: colWidths[ci], body: colBody));
      }

      if (colEntries.isEmpty) return const SizedBox.shrink();
      final Widget baseGrid;
      if (colEntries.length == 1) {
        baseGrid = colEntries.first.body;
      } else {
        final colWidgets = <Widget>[];
        for (var ci = 0; ci < colEntries.length; ci++) {
          final entry = colEntries[ci];
          colWidgets.add(ci == colEntries.length - 1 ? Expanded(child: entry.body) : SizedBox(width: entry.width, child: entry.body));
          if (ci < colEntries.length - 1) {
            final seamId = 'col-$ci';
            colWidgets.add(seamPill(vertical: true, active: _activeSeam == seamId || _hoveredSeam == seamId));
            final seamLeft = colLefts[ci] + entry.width;
            const minFrac = 0.14;
            seamStrips.add(
              Positioned(
                key: ValueKey('seam-$seamId'),
                left: (seamLeft - seamOffset).clamp(0.0, math.max(0.0, box.maxWidth - _kSeamHitSize)),
                top: 0,
                bottom: 0,
                width: _kSeamHitSize,
                child: _SplitSeamHitStrip(
                  vertical: true,
                  onHoverChanged: (h) {
                    final next = h ? seamId : (_hoveredSeam == seamId ? null : _hoveredSeam);
                    if (next != _hoveredSeam) setState(() => _hoveredSeam = next);
                  },
                  onDragStateChanged: (d) {
                    final next = d ? seamId : (_activeSeam == seamId ? null : _activeSeam);
                    if (next != _activeSeam) setState(() => _activeSeam = next);
                  },
                  readStartRatio: () => ref.read(workbenchProvider).split.normalizedColWeights()[ci],
                  onDragFromStart: (startFrac, totalDx) {
                    final spNow = ref.read(workbenchProvider).split;
                    final activeNow = spNow.activeColumns;
                    if (ci + 1 >= activeNow.length) return;
                    final norms = spNow.normalizedColWeights(activeNow);
                    final pairSum = norms[ci] + norms[ci + 1];
                    final nextA = (startFrac + totalDx / availW).clamp(minFrac, math.max(minFrac, pairSum - minFrac)).toDouble();
                    final nextB = pairSum - nextA;
                    final updated = List<double>.of(norms)
                      ..[ci] = nextA
                      ..[ci + 1] = nextB;
                    final full = List<double>.of(spNow.colWeights);
                    while (full.length < 4) {
                      full.add(0.34);
                    }
                    for (var k = 0; k < activeNow.length; k++) {
                      full[activeNow[k]] = updated[k];
                    }
                    notifier.setSplitColWeights(full);
                  },
                ),
              ),
            );
          }
        }
        baseGrid = Row(crossAxisAlignment: CrossAxisAlignment.stretch, children: colWidgets);
      }
      return Stack(
        fit: StackFit.expand,
        children: [
          Positioned.fill(child: baseGrid),
          ...seamStrips,
        ],
      );
    }

    return ZiSplitPaneDragScope(
      onPointerDown: _onPanePointerDown,
      onDragStarted: _onPaneDragStarted,
      onDragEnded: _onPaneDragEnded,
      buildFeedback: _buildPaneDragFeedback,
      child: Padding(
        padding: EdgeInsets.fromLTRB(widget.sidebarVisible ? 0 : 4, 0, 0, 0),
        child: DragTarget<ZiPaneDragPayload>(
          onWillAcceptWithDetails: (d) => true,
          onMove: (details) {
            final next = _resolveDropTarget(details.offset, ref.read(workbenchProvider), details.data);
            if (next != _dropTarget.value) _dropTarget.value = next;
          },
          onLeave: (_) {
            if (_dropTarget.value != null) _dropTarget.value = null;
          },
          onAcceptWithDetails: (details) {
            final target = _dropTarget.value ?? _resolveDropTarget(details.offset, ref.read(workbenchProvider), details.data);
            _dropTarget.value = null;
            unawaited(
              notifier.dropToSplitSlot(
                target.slot,
                details.data,
                insertRightCol: target.insertRightCol,
                insertTopRow: target.insertTopRow,
                moveColumn: target.moveColumn,
                insertColumnIndex: target.insertColumnIndex,
              ),
            );
          },
          builder: (context, _, _) => LayoutBuilder(
            key: _splitAreaKey,
            builder: (context, box) => Stack(
              fit: StackFit.expand,
              children: [
                buildGrid(box),
                Positioned.fill(
                  child: IgnorePointer(
                    child: ValueListenableBuilder<_SplitDropTarget?>(
                      valueListenable: _dropTarget,
                      builder: (_, target, _) => target == null
                          ? const SizedBox.shrink()
                          : Stack(fit: StackFit.expand, children: [_buildDropOverlay(target, box)]),
                    ),
                  ),
                ),
              ],
            ),
          ),
        ),
      ),
    );
  }
}

/// 分屏后的每窗格独立标签栏：
/// 仅在分屏模式（>=2 窗格或显式单槽）出现，支持独立切换、独立 `+` 新建、拖拽换位/移入它窗格与右键新窗口打开。
/// 分屏模式顶栏内嵌的 TL 窗格标签栏：与单屏一样把首窗格标签放进窗口顶栏，回收顶部空间。
/// 标题行内的分屏标签段：首行每个活跃列的标签栏按其窗格几何定位在最顶行，
/// 与下方窗格左右对齐（图一布局）。非首行窗格的标签栏仍在窗格内（见 ZiSlotTabBar
/// 在 _buildSplitPaneSlot 中的用法）。几何与 buildGrid 共用同一套列宽公式：
/// 工作区内边距左 sidebarShown?0:4、右4、列间隙4，availW 按归一化列宽分配。
class ZiCaptionSplitTabBars extends ConsumerWidget {
  const ZiCaptionSplitTabBars({
    super.key,
    required this.palette,
    required this.prefs,
    required this.totalWidth,
    required this.leadingWidth,
    required this.sidebarShown,
    this.slotTabBarKeys,
    this.activeTabKeys,
  });

  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final double totalWidth;
  final double leadingWidth;
  final bool sidebarShown;
  final Map<SplitSlot, GlobalKey>? slotTabBarKeys;
  final Map<SplitSlot, GlobalKey>? activeTabKeys;

  static List<({SplitSlot slot, double left, double width})> segmentsFor(
    SplitGridState sp, {
    required double totalWidth,
    required double leadingWidth,
    required bool sidebarShown,
  }) {
    const gap = 4.0;
    final padL = sidebarShown ? 0.0 : 4.0;
    final cols = sp.activeColumns;
    if (cols.isEmpty || totalWidth <= 0) return const [];
    final norms = sp.normalizedColWeights(cols);
    final availW = math.max(0.0, totalWidth - padL - 4.0 - gap * (cols.length - 1));
    var x = padL - leadingWidth;
    final out = <({SplitSlot slot, double left, double width})>[];
    for (var i = 0; i < cols.length; i++) {
      final w = availW * norms[i];
      if (sp.activeRows(cols[i]).contains(0)) {
        // left 钳到 >=0：侧栏收起时首段会与左侧按钮区重叠的那部分被裁掉，
        // 与过去 TL 标签在按钮之后起排的行为一致；其余段保持与窗格绝对对齐。
        out.add((slot: SplitSlot.at(cols[i], 0), left: math.max(0.0, x), width: w));
      }
      x += w + gap;
    }
    return out;
  }

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final sp = ref.watch(workbenchProvider.select((s) => s.split));
    final segs = segmentsFor(
      sp,
      totalWidth: totalWidth,
      leadingWidth: leadingWidth,
      sidebarShown: sidebarShown,
    );
    if (segs.isEmpty) return const SizedBox.shrink();
    return LayoutBuilder(builder: (context, box) {
      // 分段几何与窗格严格对齐（segmentsFor 按整行宽计算）；仅最后一段右侧
      // 截断到可用右缘（扣掉标题栏右侧按钮区），内部边界绝不漂移。
      final maxSegRight = box.maxWidth.isFinite ? box.maxWidth : double.infinity;
    return Stack(
      children: [
        for (var si = 0; si < segs.length; si++)
          Positioned(
            left: segs[si].left,
            top: 0,
            width: si == segs.length - 1 ? math.max(0.0, math.min(segs[si].width, maxSegRight - segs[si].left)) : segs[si].width,
            height: 32,
            child: ZiSlotTabBar(
              slot: segs[si].slot,
              tabBarKey: slotTabBarKeys?[segs[si].slot],
              activeTabKey: activeTabKeys?[segs[si].slot],
              windowDragOnBlank: true,
              palette: palette,
              prefs: prefs,
            ),
          ),
      ],
    );
    });
  }
}

/// 单个分屏槽位的标签栏：标题行首行段与窗格内非首行共用同一构建
/// （原 ZiCaptionTlTabBar 仅 TL 一槽，现泛化到任意槽位）。
class ZiSlotTabBar extends ConsumerStatefulWidget {
  const ZiSlotTabBar({
    super.key,
    required this.slot,
    required this.palette,
    required this.prefs,
    this.tabBarKey,
    this.activeTabKey,
    this.crossTabBarHovered = false,
    this.windowDragOnBlank = false,
  });

  final SplitSlot slot;
  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final GlobalKey? tabBarKey;
  final GlobalKey? activeTabKey;
  final bool crossTabBarHovered;
  final bool windowDragOnBlank;

  @override
  ConsumerState<ZiSlotTabBar> createState() => _ZiSlotTabBarState();
}

class _ZiSlotTabBarState extends ConsumerState<ZiSlotTabBar> {

  static (String icon, String title, bool busy, bool hasError, bool unreadDone) _describeContent(
    WorkbenchState wb,
    SplitPaneContent content,
    String lang,
  ) {
    final en = lang == 'en';
    return switch (content.kind) {
      SplitPaneKind.session => (
          'chat',
          content.sessionId != null ? wb.displayTitleFor(content.sessionId!, lang) : (en ? 'Chat' : '会话'),
          content.sessionId != null && (wb.sessions[content.sessionId]?.busy == true),
          content.sessionId != null && (wb.sessions[content.sessionId]?.error != null),
          content.sessionId != null && wb.unreadDoneSids.contains(content.sessionId) && content.sessionId != wb.activeSessionId,
        ),
      SplitPaneKind.group => (
          'skill',
          wb.groupViews[content.groupId]?.group.name ?? (en ? 'Group' : '群聊'),
          wb.groupViews[content.groupId]?.activeMembers.any((m) => m.running) == true,
          false,
          false,
        ),
      SplitPaneKind.agent => () {
          final subs = content.sessionId != null ? (wb.sessions[content.sessionId]?.subagents ?? const []) : const [];
          final match = subs.cast<dynamic>().firstWhere((a) => a.agentId == content.agentId, orElse: () => null);
          final label = (match?.name as String?) ?? (content.title.isNotEmpty ? content.title : (en ? 'Subagent' : '子代理'));
          return ('activity', label, match?.busy == true, false, false);
        }(),
      SplitPaneKind.preview => () {
          final storeKey = content.previewKey ?? content.sessionId ?? '';
          final pr = storeKey.isNotEmpty ? wb.previews[storeKey] : null;
          final byIdTab = (content.previewTabId != null && content.previewTabId!.isNotEmpty && pr != null)
              ? pr.tabs.cast<PreviewTabState?>().firstWhere((t) => t?.id == content.previewTabId, orElse: () => null)
              : null;
          final activeTab = byIdTab ?? ((pr != null && pr.tabs.isNotEmpty) ? pr.activeTab : null);
          final tab = content.previewTab ?? activeTab?.tab ?? PreviewTabKind.terminal;
          final ic = activeTab?.tab == PreviewTabKind.group
              ? 'skill'
              : ziPreviewTabIcon(tab, officeFormat: activeTab?.officeFormat);
          final fallback = switch (tab) {
            PreviewTabKind.terminal => en ? 'Terminal' : '终端',
            PreviewTabKind.browser => en ? 'Browser' : '浏览器',
            PreviewTabKind.office => en ? 'Document' : '文档',
            PreviewTabKind.image => en ? 'Image' : '图片',
            PreviewTabKind.text => en ? 'Code' : '代码',
            PreviewTabKind.group => en ? 'Group' : '群任务',
            PreviewTabKind.agent => en ? 'Subagent' : '子代理',
          };
          final lb = (activeTab != null && activeTab.title.isNotEmpty)
              ? activeTab.title
              : (content.title.isNotEmpty ? content.title : fallback);
          return (ic, lb, false, false, false);
        }(),
    };
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final prefs = widget.prefs;
    // Ignore settings, usage and transport ticks unrelated to the tab strip.
    ref.watch(workbenchProvider.select((w) => (
      w.split, w.openTabs, w.activeSessionId, w.activeGroupId, w.previews,
      w.sessions, w.groupViews, w.unreadDoneSids, w.pinnedSessionKeys,
      w.bots, w.botSessionKeys, w.hibernatedTitles, w.knownSessionTitles,
      w.sessionNames, w.savedSessions, w.freshNewSessionIds, w.sessionWorkspaces, w.workspace,
    )));
    final wb = ref.read(workbenchProvider);
    final notifier = ref.read(workbenchProvider.notifier);
    final slot = widget.slot;
    final slotTabs = wb.paneTabsFor(slot);
    final content = slotTabs.active;
    if (content == null) {
      return const SizedBox.shrink();
    }
    final rawTabs = slotTabs.tabs;
    final barTabs = <SplitPaneContent>[];
    final barRawIndex = <int>[];
    final barPreviewTabId = <String?>[];
    final barPreviewStoreKey = <String?>[];
    final seenPreviewStores = <String>{};
    for (var i = 0; i < rawTabs.length; i++) {
      final raw = rawTabs[i];
      if (raw.kind == SplitPaneKind.preview) {
        final storeKey = raw.previewKey ?? raw.sessionId;
        if (storeKey != null && !seenPreviewStores.add(storeKey)) continue;
        final pr = storeKey != null ? wb.previews[storeKey] : null;
        final eff = pr?.effectiveTabs ?? const [PreviewTabState(id: 'tab_0')];
        for (final t in eff) {
          barTabs.add(SplitPaneContent.preview(raw.sessionId ?? storeKey ?? '', tab: t.tab, previewTabId: t.id, previewKey: raw.previewKey, title: t.title));
          barRawIndex.add(i);
          barPreviewTabId.add(t.id);
          barPreviewStoreKey.add(storeKey);
        }
      } else {
        barTabs.add(raw);
        barRawIndex.add(i);
        barPreviewTabId.add(null);
        barPreviewStoreKey.add(null);
      }
    }
    var barActiveIndex = 0;
    if (barTabs.isNotEmpty) {
      final rawActive = rawTabs.isNotEmpty ? rawTabs[slotTabs.safeIndex] : null;
      if (rawActive?.kind == SplitPaneKind.preview) {
        final aStore = rawActive!.previewKey ?? rawActive.sessionId;
        final aTabId = aStore != null ? (wb.previews[aStore]?.activeTabId ?? '') : '';
        var found = -1;
        for (var bi = 0; bi < barPreviewTabId.length; bi++) {
          if (barPreviewTabId[bi] == aTabId) { found = bi; break; }
        }
        final rawMapped = barRawIndex.indexOf(slotTabs.safeIndex);
        barActiveIndex = found >= 0 ? found : (rawMapped >= 0 ? rawMapped : 0);
      } else {
        final rawMapped = barRawIndex.indexOf(slotTabs.safeIndex);
        barActiveIndex = rawMapped >= 0 ? rawMapped : 0;
      }
    }
    PreviewTabState? previewTabAt(int idx) {
      if (idx < 0 || idx >= barPreviewTabId.length) return null;
      final ptid = barPreviewTabId[idx];
      final stk = barPreviewStoreKey[idx];
      if (ptid == null || stk == null) return null;
      for (final t in (wb.previews[stk]?.tabs ?? const <PreviewTabState>[])) {
        if (t.id == ptid) return t;
      }
      return null;
    }
    final activeBarContent = barTabs.isNotEmpty ? barTabs[barActiveIndex.clamp(0, barTabs.length - 1)] : content;
    final activePreviewStoreKey = activeBarContent.kind == SplitPaneKind.preview ? (activeBarContent.previewKey ?? activeBarContent.sessionId) : null;
    final activePreviewState = activePreviewStoreKey != null ? wb.previews[activePreviewStoreKey] : null;
    final colsNow = wb.split.activeColumns;
    final canTogglePreviewNow = slot.col > 0 && (colsNow.isEmpty ? slot.col == 3 : slot.col == colsNow.last);
    return _SplitPaneTabBar(
      key: widget.tabBarKey,
      activeTabKey: widget.activeTabKey,
      windowDragOnBlank: widget.windowDragOnBlank,
      slot: slot,
      wb: wb,
      tabs: barTabs,
      activeIndex: barActiveIndex,
      isFocused: wb.split.focused == slot,
      crossTabBarHovered: widget.crossTabBarHovered,
      canTogglePreview: canTogglePreviewNow,
      activeIsPreview: content.kind == SplitPaneKind.preview,
      palette: p,
      prefs: prefs,
      describe: (c) => _describeContent(wb, c, prefs.language),
      onSelectTab: (idx) {
        if (idx < 0 || idx >= barTabs.length) return;
        final ptid = barPreviewTabId[idx];
        if (ptid != null) {
          notifier.selectPreviewTab(ptid, sessionId: barPreviewStoreKey[idx]);
          if (barRawIndex[idx] != slotTabs.safeIndex) notifier.selectTabInSlot(slot, barRawIndex[idx]);
          notifier.focusSplitSlot(slot);
        } else {
          notifier.selectTabInSlot(slot, barRawIndex[idx]);
        }
      },
      onCloseTab: (idx) {
        if (idx < 0 || idx >= barTabs.length) return;
        final ptid = barPreviewTabId[idx];
        if (ptid != null) {
          notifier.closePreviewTab(ptid, sessionId: barPreviewStoreKey[idx], splitSlot: slot);
        } else {
          unawaited(notifier.closeTabInSlot(slot, barRawIndex[idx]));
        }
      },
      onCloseOthers: (idx) {
        if (idx < 0 || idx >= barTabs.length) return;
        final ptid = barPreviewTabId[idx];
        if (ptid != null) {
          notifier.closeOtherPreviewTabs(ptid, sessionId: barPreviewStoreKey[idx]);
        } else {
          unawaited(notifier.closeOtherTabsInSlot(slot, barRawIndex[idx]));
        }
      },
      onNewChat: () => unawaited(notifier.newSessionInSlot(slot)),
      onOpenPreviewTab: (tab) => notifier.openPreviewTabInSlot(slot, tab: tab),
      onTogglePreview: () => notifier.toggleRightSlotMode(slot),
      onClosePane: () => notifier.closeSplitSlot(slot),
      onDropTab: (payload, insertAt) => unawaited(notifier.dropToSplitSlot(slot, payload, insertAtIndex: (insertAt != null && insertAt >= 0 && insertAt < barRawIndex.length) ? barRawIndex[insertAt] : null)),
      onOpenNewWindow: (idx) {
        final pt = previewTabAt(idx);
        if (pt != null) {
          unawaited(notifier.openPreviewTabInNewWindow(pt, sessionId: barTabs[idx].sessionId, previewStoreKey: barPreviewStoreKey[idx], sourceSlot: slot));
          return;
        }
        if (idx < 0 || idx >= barTabs.length) return;
        unawaited(notifier.openTabInNewWindow(barTabs[idx], sourceSlot: slot, tabIndex: barRawIndex[idx]));
      },
      onSplitRight: (idx) {
        final pt = previewTabAt(idx);
        if (pt != null) {
          unawaited(notifier.splitPreviewTab(pt, right: true, sessionId: barTabs[idx].sessionId, previewStoreKey: barPreviewStoreKey[idx], sourceSlot: slot));
          return;
        }
        if (idx < 0 || idx >= barTabs.length) return;
        notifier.splitRightFrom(slot, barTabs[idx], removeFromSlot: slot, removeFromIndex: barRawIndex[idx]);
      },
      onSplitDown: (idx) {
        final pt = previewTabAt(idx);
        if (pt != null) {
          unawaited(notifier.splitPreviewTab(pt, right: false, sessionId: barTabs[idx].sessionId, previewStoreKey: barPreviewStoreKey[idx], sourceSlot: slot));
          return;
        }
        if (idx < 0 || idx >= barTabs.length) return;
        notifier.splitDownFrom(slot, barTabs[idx], removeFromSlot: slot, removeFromIndex: barRawIndex[idx]);
      },
                  trailingActions: [
                    if (activePreviewStoreKey != null) ...[
                      const SizedBox(width: 2),
                      Padding(
                        padding: const EdgeInsets.only(bottom: 3),
                        child: ZiIconButton(
                          icon: activePreviewState?.expanded == true ? 'collapse' : 'expand',
                          palette: p,
                          size: 22,
                          iconSize: 12.5,
                          radius: 6,
                          tooltip: activePreviewState?.expanded == true ? (prefs.language == 'en' ? 'Restore width' : '还原宽度') : ZiStrings.tr(prefs.language, 'preview.expand'),
                          tooltipBelow: true,
                          onTap: () => notifier.updatePreview((x) => x.copyWith(expanded: !x.expanded), sessionId: activePreviewStoreKey),
                        ),
                      ),
                    ],
                  ],
    );
  }
}

class _SplitPaneTabBar extends StatelessWidget {
  const _SplitPaneTabBar({
    super.key,
    required this.slot,
    required this.wb,
    required this.tabs,
    required this.activeIndex,
    required this.isFocused,
    this.crossTabBarHovered = false,
    required this.canTogglePreview,
    required this.activeIsPreview,
    required this.palette,
    required this.prefs,
    required this.describe,
    required this.onSelectTab,
    required this.onCloseTab,
    required this.onCloseOthers,
    required this.onNewChat,
    required this.onOpenPreviewTab,
    required this.onTogglePreview,
    required this.onClosePane,
    required this.onDropTab,
    required this.onOpenNewWindow,
    required this.onSplitRight,
    required this.onSplitDown,
    this.trailingActions = const [],
    this.windowDragOnBlank = false,
    this.activeTabKey,
  });

  final SplitSlot slot;
  final WorkbenchState wb;
  final List<SplitPaneContent> tabs;
  final int activeIndex;
  final bool isFocused, crossTabBarHovered, canTogglePreview, activeIsPreview;
  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final (String icon, String title, bool busy, bool hasError, bool unreadDone) Function(SplitPaneContent) describe;
  final ValueChanged<int> onSelectTab, onCloseTab, onCloseOthers, onOpenNewWindow, onSplitRight, onSplitDown;
  final VoidCallback onNewChat, onTogglePreview, onClosePane;
  final ValueChanged<PreviewTabKind> onOpenPreviewTab;
  final void Function(ZiPaneDragPayload payload, int? insertAt) onDropTab;
  final List<Widget> trailingActions;
  final GlobalKey? activeTabKey;
  /// 标题行模式：标签之外的空白区拖动窗口（而非整窗格拖拽），双击最大化。
  /// 窗格内模式保持 false，空白区仍是整窗格拖拽起点。
  final bool windowDragOnBlank;

  void _showAddPopover(BuildContext context, Offset pos) {
    final overlay = Overlay.maybeOf(context);
    if (overlay == null) return;
    final en = prefs.language == 'en';
    final menuPos = ziComputeOverlayMenuPosition(
      overlay: overlay,
      globalPosition: pos,
      menuWidth: 170.0,
      menuHeight: 104.0,
    );
    late OverlayEntry entry;
    void close() {
      if (entry.mounted) entry.remove();
    }

    Widget row(String icon, String label, VoidCallback fn) => ziCompactMenuRow(palette, icon, label, () {
          close();
          fn();
        });

    entry = OverlayEntry(
      builder: (_) => Stack(
        children: [
          Positioned.fill(
            child: GestureDetector(behavior: HitTestBehavior.translucent, onTap: close, onSecondaryTap: close),
          ),
          Positioned(
            left: menuPos.offset.dx,
            top: menuPos.offset.dy,
            child: ZiPopoverSpringEntrance(
              isOpen: true,
              alignment: Alignment.topLeft,
              child: ziPopupMenuCard(
                palette: palette,
                prefs: prefs,
                width: 170,
                children: [
                  row('chat', en ? 'New Chat Tab' : '新建对话标签', onNewChat),
                  row('terminal', en ? 'Terminal Tab' : '终端标签', () => onOpenPreviewTab(PreviewTabKind.terminal)),
                  row('globe', en ? 'Browser Tab' : '浏览器标签', () => onOpenPreviewTab(PreviewTabKind.browser)),
                ],
              ),
            ),
          ),
        ],
      ),
    );
    overlay.insert(entry);
  }

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final en = prefs.language == 'en';
    final canClosePane = wb.split.isMultiPane || slot != SplitSlot.tl;
    final canSplitRight = wb.split.activeColumns.length < 4;
    final canSplitDown = wb.split.activeRows(slot.col).length < 3;
    final activeContent = tabs.isNotEmpty ? tabs[activeIndex.clamp(0, tabs.length - 1)] : null;
    final paneTitle = activeContent != null ? describe(activeContent).$2 : (en ? 'Pane' : '窗格');

    return DragTarget<ZiPaneDragPayload>(
      onWillAcceptWithDetails: (d) => d.data.kind != 'slot',
      onAcceptWithDetails: (d) => onDropTab(d.data, null),
      builder: (context, candidates, _) => Container(
        // 与单页标题栏同高(32)并去掉底部分隔线、焦点底色条：标签条透明地贴在窗格
        // 顶部，激活标签底边与窗格内容相连（hideBottomBorder 同款融合），不再像
        // 单独贴了一条。此前 bottom seam 线 + 焦点 surface 条在每列顶部多画一线，
        // 与第一页（标签在标题栏内、无下边线）观感不一致且浪费一行视觉空间。
        height: 32,
        padding: EdgeInsets.fromLTRB(windowDragOnBlank ? 0 : 6, 2, 6, 0),
        decoration: BoxDecoration(
          color: (candidates.isNotEmpty || crossTabBarHovered) ? p.brandSoft.withValues(alpha: 0.34) : p.surface.withValues(alpha: 0.0),
        ),
        child: Row(
          children: [
            Expanded(
              child: LayoutBuilder(
                builder: (context, barBox) {
                  final minDragW = math.min(28.0, barBox.maxWidth * 0.25);
                  final maxTabsW = math.max(0.0, barBox.maxWidth - minDragW);
                  final measureStyle = (context.getInheritedWidgetOfExactType<DefaultTextStyle>()?.style ?? const TextStyle()).merge(const TextStyle(fontSize: 11.6, fontWeight: FontWeight.w600));
                  final textScaler = MediaQuery.textScalerOf(context);
                  // 预留横内边距18+图标12.5+间距6+常驻关闭18.5,置顶另加14.5; 与标题栏标签同为96..210自适应。
                  double naturalFor(int idx) {
                    final c = tabs[idx];
                    final pinned = c.kind == SplitPaneKind.session && c.sessionId != null && wb.pinnedSessionKeys.contains(c.sessionId);
                    return 18 + 12.5 + 6 + (pinned ? 14.5 : 0) + 18.5 + ziMeasureTabTextWidth(describe(c).$2, measureStyle, textScaler);
                  }
                  final naturals = [for (var i = 0; i < tabs.length; i++) naturalFor(i)];
                  final tabsAvail = math.max(0.0, maxTabsW - 25.0 - 3.0 * tabs.length);
                  // 与标题栏一致：放不下 n×96 时有效最小宽降到可用宽/n（地板 48px），标签均分全部可见、不横向滚动藏标签。
                  final effMinW = ziEffectiveTabMinWidth(minWidth: 96.0, availableWidth: tabsAvail, tabCount: tabs.length);
                  final tabWidths = ziAdaptiveTabWidths(naturalWidths: naturals, availableWidth: tabsAvail, minWidth: effMinW, maxWidth: 210, allowMinOverflow: true);
                  return Row(
                    children: [
                      ConstrainedBox(
                        constraints: BoxConstraints(maxWidth: maxTabsW),
                        child: ScrollConfiguration(
                          behavior: ScrollConfiguration.of(context).copyWith(dragDevices: const {PointerDeviceKind.touch}),
                          child: SingleChildScrollView(
                            scrollDirection: Axis.horizontal,
                            child: Row(
                              mainAxisSize: MainAxisSize.min,
                              crossAxisAlignment: CrossAxisAlignment.end,
                              children: [
                                for (var i = 0; i < tabs.length; i++)
                                  _PaneTabChip(
                                    key: (i == activeIndex && activeTabKey != null) ? activeTabKey : ValueKey('${slot.name}:${tabs[i].identityKey}:$i'),
                                    slot: slot,
                                    index: i,
                                    content: tabs[i],
                                    meta: describe(tabs[i]),
                                    active: i == activeIndex,
                                    paneFocused: isFocused,
                                    pinned: tabs[i].kind == SplitPaneKind.session && tabs[i].sessionId != null && wb.pinnedSessionKeys.contains(tabs[i].sessionId),
                                    palette: p,
                                    tabWidth: i < tabWidths.length ? tabWidths[i] : null,
                                    dragWholePane: tabs.length == 1,
                                    prefs: prefs,
                                    onSelect: () => onSelectTab(i),
                                    onClose: () => onCloseTab(i),
                                    onDropBefore: (payload) => onDropTab(payload, i),
                                    onContextMenu: (pos) => showZiTabContextMenu(
                                      context: context,
                                      globalPosition: pos,
                                      palette: p,
                                      prefs: prefs,
                                      onOpenNewWindow: () => onOpenNewWindow(i),
                                      onSplitRight: canSplitRight ? () => onSplitRight(i) : null,
                                      onSplitDown: canSplitDown ? () => onSplitDown(i) : null,
                                      onClose: () => onCloseTab(i),
                                      onCloseOthers: tabs.length > 1 ? () => onCloseOthers(i) : null,
                                      pinned: tabs[i].kind == SplitPaneKind.session && tabs[i].sessionId != null && wb.pinnedSessionKeys.contains(tabs[i].sessionId),
                                      onTogglePin: tabs[i].kind == SplitPaneKind.session && tabs[i].sessionId != null
                                          ? () => ProviderScope.containerOf(context, listen: false).read(workbenchProvider.notifier).toggleSessionPin(tabs[i].sessionId!)
                                          : null,
                                      onCopySessionId: tabs[i].kind == SplitPaneKind.session && tabs[i].sessionId != null
                                          ? () {
                                              final sid2 = tabs[i].sessionId!;
                                              Clipboard.setData(ClipboardData(text: sid2));
                                              ProviderScope.containerOf(context, listen: false)
                                                  .read(workbenchProvider.notifier)
                                                  .showToast(ZiStrings.tr(prefs.language, 'sidebar.copiedIdsToast', {'ids': sid2}));
                                            }
                                          : null,
                                      onRenameSession: tabs[i].kind == SplitPaneKind.session && tabs[i].sessionId != null
                                          ? () => showZiRenameSessionDialog(
                                                context: context,
                                                palette: p,
                                                prefs: prefs,
                                                initialTitle: wb.displayTitleFor(tabs[i].sessionId!, prefs.language),
                                                onSubmit: (t) => unawaited(ProviderScope.containerOf(context, listen: false)
                                                    .read(workbenchProvider.notifier)
                                                    .renameSession(tabs[i].sessionId!, t)),
                                              )
                                          : null,
                                      onCopyWorkspacePath: tabs[i].kind == SplitPaneKind.session && tabs[i].sessionId != null
                                          ? () {
                                              final sid2 = tabs[i].sessionId!;
                                              final ws = wb.sessionWorkspaces[sid2] ?? wb.workspace;
                                              Clipboard.setData(ClipboardData(text: ws));
                                              ProviderScope.containerOf(context, listen: false)
                                                  .read(workbenchProvider.notifier)
                                                  .showToast(prefs.language == 'en' ? 'Workspace path copied' : '已复制工作区路径');
                                            }
                                          : null,
                                    ),
                                  ),
                                const SizedBox(width: 2),
                                Padding(
                                  padding: const EdgeInsets.only(bottom: 3),
                                  child: GestureDetector(
                                    onSecondaryTapUp: (d) => _showAddPopover(context, d.globalPosition),
                                    child: ZiIconButton(
                                      icon: 'plus',
                                      palette: p,
                                      size: 22,
                                      iconSize: 12.0,
                                      radius: 6,
                                      pressScale: 0.92,
                                      onTap: onNewChat,
                                    ),
                                  ),
                                ),
                              ],
                            ),
                          ),
                        ),
                      ),
                      Expanded(
                        child: Builder(
                          builder: (dragCtx) {
                            final dragScope = ZiSplitPaneDragScope.maybeOf(dragCtx);
                            return Listener(
                              behavior: HitTestBehavior.translucent,
                              onPointerDown: (e) {
                                if ((e.buttons & kPrimaryMouseButton) != 0) {
                                  dragScope?.onPointerDown(slot, e.position);
                                }
                              },
                              child: windowDragOnBlank
                                  ? GestureDetector(
                                      behavior: HitTestBehavior.opaque,
                                      onPanStart: (_) => ZiWindowBridge.startDrag(),
                                      onDoubleTap: () => ZiWindowBridge.toggleMaximize(),
                                      child: MouseRegion(
                                        cursor: SystemMouseCursors.move,
                                        child: Container(
                                          height: 30,
                                          color: const Color(0x00000000),
                                        ),
                                      ),
                                    )
                                  : ZiDraggable<ZiPaneDragPayload>(
                                key: ValueKey('pane-drag-${slot.name}'),
                                dragDistance: 20.0,
                                data: ZiPaneDragPayload.slot(slot, title: paneTitle),
                                onDragStarted: () => dragScope?.onDragStarted(slot),
                                onDragEnd: (_) => dragScope?.onDragEnded(slot),
                                onDraggableCanceled: (_, _) => dragScope?.onDragEnded(slot),
                                feedback: Builder(
                                  builder: (_) =>
                                      dragScope?.buildFeedback(slot, paneTitle, p) ?? ziDragGhost(paneTitle, p),
                                ),
                                child: MouseRegion(
                                  cursor: SystemMouseCursors.grab,
                                  child: Container(
                                    height: 30,
                                    color: const Color(0x00000000),
                                  ),
                                ),
                              ),
                            );
                          },
                        ),
                      ),
                    ],
                  );
                },
              ),
            ),
            if (canTogglePreview) ...[
              const SizedBox(width: 4),
              Padding(
                padding: const EdgeInsets.only(bottom: 3),
                child: ZiIconLabelChip(
                  icon: activeIsPreview ? 'chat' : 'panel',
                  label: activeIsPreview ? (en ? 'Chat' : '对话') : (en ? 'Preview' : '预览'),
                  palette: p,
                  onTap: onTogglePreview,
                ),
              ),
            ],
            if (canClosePane) ...[
              const SizedBox(width: 3),
              Padding(
                padding: const EdgeInsets.only(bottom: 3),
                child: ZiIconButton(
                  icon: 'close',
                  palette: p,
                  size: 22,
                  iconSize: 11.5,
                  radius: 6,
                  onTap: onClosePane,
                ),
              ),
            ],
            for (final action in trailingActions) action,
          ],
        ),
      ),
    );
  }
}

class _PaneTabChip extends StatefulWidget {
  const _PaneTabChip({
    super.key, required this.slot, required this.index, required this.content, required this.meta,
    required this.active, required this.paneFocused, required this.palette, required this.prefs,
    required this.onSelect, required this.onClose, required this.onDropBefore, required this.onContextMenu,
    this.pinned = false,
    this.tabWidth,
    this.dragWholePane = false,
  });
  final SplitSlot slot;
  final int index;
  final SplitPaneContent content;
  final (String icon, String title, bool busy, bool hasError, bool unreadDone) meta;
  final bool active, paneFocused;
  final bool pinned;
  final double? tabWidth;
  /// 单标签窗格：拖拽标签即整窗格拖拽（快照跟随），多标签时保持普通标签拖拽。
  final bool dragWholePane;
  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final VoidCallback onSelect, onClose;
  final ValueChanged<ZiPaneDragPayload> onDropBefore;
  final ValueChanged<Offset> onContextMenu;
  @override
  State<_PaneTabChip> createState() => _PaneTabChipState();
}

class _PaneTabChipState extends State<_PaneTabChip> {
  final ZiCrossWindowDragHelper _crossDrag = ZiCrossWindowDragHelper();
  bool _hovered = false, _closeHovered = false, _dragOver = false;

  @override
  void dispose() {
    _crossDrag.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final (icon, title, busy, hasError, unreadDone) = widget.meta;
    // 与普通窗口标签一致：每个标签（含每个预览文件）常驻独立关闭按钮，不依赖 hover。
    final showClose = widget.tabWidth == null || widget.tabWidth! >= 68;
    // 与单页标题栏标签(_SessionTabChip)对齐：激活高30/非激活25、宽96..210按标题自适应、内边距9、
    // 图标12.5/字号11.6。激活标签不再画整圈描边（此前 Border.all 在标签四周多一线，
    // 且与下方底线叠成框），仅留填充面，底边贴齐标签条下沿与窗格内容融合。
    final chip = AnimatedContainer(
      duration: const Duration(milliseconds: 55), curve: ZiMotion.out,
      constraints: BoxConstraints(minWidth: widget.tabWidth ?? 96, maxWidth: widget.tabWidth ?? 210),
      height: widget.active ? 30 : 25,
      margin: EdgeInsets.only(right: 3, bottom: widget.active ? 0 : 4),
      padding: const EdgeInsets.symmetric(horizontal: 9),
      decoration: BoxDecoration(
        color: widget.active ? (p.isDark ? (p.presetId == 'pureBlack' ? const Color(0xFF0E0E0E) : const Color(0xFF0E131D)).withValues(alpha: (0.50 + widget.prefs.frostOpacity * 0.42).clamp(0.38, 0.96)) : p.paper.withValues(alpha: (0.78 + widget.prefs.frostOpacity * 0.20).clamp(0.72, 0.995))) : (_hovered ? p.ink.withValues(alpha: p.isDark ? 0.08 : 0.055) : p.ink.withValues(alpha: 0.0)),
        borderRadius: _dragOver ? null : (widget.active ? const BorderRadius.vertical(top: Radius.circular(8.5)) : BorderRadius.circular(7.5)),
        border: _dragOver ? Border(left: BorderSide(color: p.brand, width: 2)) : null,
      ),
      child: Row(mainAxisSize: MainAxisSize.min, children: [
        if (busy) ZiSpinIcon(size: 12.5, color: p.brand, morph: true) else if (unreadDone && !widget.active && !hasError) GestureDetector(onTap: widget.onSelect, child: Container(width: 9, height: 9, decoration: BoxDecoration(shape: BoxShape.circle, color: p.success))) else ZiIcon(hasError ? 'alert' : icon, size: 12.5, color: hasError ? p.danger : (widget.active ? (widget.paneFocused ? p.brand : p.ink) : p.muted)),
        const SizedBox(width: 6),
        if (widget.pinned) ...[
          ZiIcon('pin', size: 10, color: p.brand),
          const SizedBox(width: 4),
        ],
        Flexible(child: Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.6, fontWeight: widget.active ? FontWeight.w600 : FontWeight.w500, color: widget.active || _hovered ? p.ink : p.muted))),
        if (showClose) ...[
          const SizedBox(width: 4),
          MouseRegion(
            onEnter: (_) => setState(() => _closeHovered = true), onExit: (_) => setState(() => _closeHovered = false),
            child: GestureDetector(onTap: widget.onClose, child: Padding(padding: const EdgeInsets.all(2), child: ZiIcon('close', size: 10.5, color: _closeHovered ? p.ink : p.muted))),
          ),
        ],
      ]),
    );
    final dragScope = ZiSplitPaneDragScope.maybeOf(context);
    final payload = widget.dragWholePane
        ? ZiPaneDragPayload.slot(widget.slot, title: title)
        : ZiPaneDragPayload.tab(widget.slot, widget.index, widget.content, title: title);
    final draggable = ZiDraggable<ZiPaneDragPayload>(
      data: payload,
      dragDistance: widget.dragWholePane ? 20.0 : 8.0,
      onDragStarted: () {
        if (widget.dragWholePane) {
          dragScope?.onDragStarted(widget.slot);
          return;
        }
        final notifier = ProviderScope.containerOf(context, listen: false).read(workbenchProvider.notifier);
        _crossDrag.start(
          payloadJson: notifier.buildCrossDragWireJson(payload),
          title: title,
          dark: p.isDark,
          en: widget.prefs.language == 'en',
        );
      },
      onDragUpdate: (_) {
        if (!widget.dragWholePane) _crossDrag.update();
      },
      onDragEnd: (details) {
        if (widget.dragWholePane) {
          dragScope?.onDragEnded(widget.slot);
          return;
        }
        final notifier = ProviderScope.containerOf(context, listen: false).read(workbenchProvider.notifier);
        unawaited(_crossDrag.finish(
          wasAcceptedLocally: details.wasAccepted,
          onDetachTransferred: () => notifier.detachTransferredTab(payload),
          onTearOffNewWindow: () => notifier.openTabInNewWindow(
            widget.content,
            sourceSlot: widget.slot,
            tabIndex: widget.index,
            detachFromCurrent: true,
          ),
        ));
      },
      feedback: widget.dragWholePane
          ? Builder(
              builder: (_) => dragScope?.buildFeedback(widget.slot, title, p) ?? ziDragGhost(title, p),
            )
          : ValueListenableBuilder<bool>(
              valueListenable: _crossDrag.outsideSource,
              builder: (_, outside, child) => outside ? const SizedBox.shrink() : child!,
              child: ziDragGhost(title, p),
            ),
      child: DragTarget<ZiPaneDragPayload>(
        onWillAcceptWithDetails: (d) =>
            d.data.kind != 'slot' &&
            !(d.data.kind == 'tab' && d.data.sourceSlot == widget.slot && d.data.tabIndex == widget.index),
        onMove: (_) { if (!_dragOver) setState(() => _dragOver = true); },
        onLeave: (_) { if (_dragOver) setState(() => _dragOver = false); },
        onAcceptWithDetails: (d) { setState(() => _dragOver = false); widget.onDropBefore(d.data); },
        builder: (context, _, _) => MouseRegion(
          cursor: widget.dragWholePane ? SystemMouseCursors.grab : SystemMouseCursors.click, onEnter: (_) => setState(() => _hovered = true), onExit: (_) => setState(() => _hovered = false),
          child: GestureDetector(onTap: widget.onSelect, onSecondaryTapUp: (d) => widget.onContextMenu(d.globalPosition), child: chip),
        ),
      ),
    );
    if (!widget.dragWholePane) return draggable;
    return Listener(
      behavior: HitTestBehavior.translucent,
      onPointerDown: (e) {
        if ((e.buttons & kPrimaryMouseButton) != 0) dragScope?.onPointerDown(widget.slot, e.position);
      },
      child: draggable,
    );
  }
}

class _SplitSeamHitStrip extends StatefulWidget {
  const _SplitSeamHitStrip({required this.vertical, required this.onHoverChanged, required this.onDragStateChanged, required this.readStartRatio, required this.onDragFromStart});
  final bool vertical;
  final ValueChanged<bool> onHoverChanged, onDragStateChanged;
  final double Function() readStartRatio;
  final void Function(double startRatio, double totalDelta) onDragFromStart;
  @override
  State<_SplitSeamHitStrip> createState() => _SplitSeamHitStripState();
}

class _SplitSeamHitStripState extends State<_SplitSeamHitStrip> {
  int? _pointerId;
  Offset? _startGlobal;
  double _startRatio = 0.5;
  @override
  Widget build(BuildContext context) {
    final v = widget.vertical;
    return MouseRegion(
      cursor: v ? SystemMouseCursors.resizeColumn : SystemMouseCursors.resizeRow,
      onEnter: (_) => widget.onHoverChanged(true), onExit: (_) => widget.onHoverChanged(false),
      child: Listener(
        behavior: HitTestBehavior.opaque,
        onPointerDown: (e) { if (e.kind == PointerDeviceKind.mouse && (e.buttons & kPrimaryMouseButton) == 0) return; _pointerId = e.pointer; _startGlobal = e.position; _startRatio = widget.readStartRatio(); widget.onDragStateChanged(true); },
        onPointerMove: (e) { if (e.pointer == _pointerId && _startGlobal != null) widget.onDragFromStart(_startRatio, v ? (e.position.dx - _startGlobal!.dx) : (e.position.dy - _startGlobal!.dy)); },
        onPointerUp: (e) { if (e.pointer == _pointerId) { _pointerId = null; _startGlobal = null; widget.onDragStateChanged(false); } },
        onPointerCancel: (e) { if (e.pointer == _pointerId) { _pointerId = null; _startGlobal = null; widget.onDragStateChanged(false); } },
        child: const SizedBox.expand(),
      ),
    );
  }
}

class ZiSplitResizeDivider extends StatefulWidget {
  const ZiSplitResizeDivider({super.key, required this.onDrag, required this.palette, this.vertical = true, this.thickness = 4.0, this.onDragStart, this.onDragAbsolute});
  final ValueChanged<double> onDrag;
  final ZiDesignPalette palette;
  final bool vertical;
  final double thickness;
  final double Function()? onDragStart;
  final void Function(double startValue, double totalDelta)? onDragAbsolute;
  @override
  State<ZiSplitResizeDivider> createState() => _ZiSplitResizeDividerState();
}

class _ZiSplitResizeDividerState extends State<ZiSplitResizeDivider> {
  bool _hovered = false;
  int? _pointerId;
  Offset? _startGlobal;
  double _startValue = 0.0;
  @override
  Widget build(BuildContext context) {
    final v = widget.vertical, active = _hovered || _pointerId != null;
    return MouseRegion(
      cursor: v ? SystemMouseCursors.resizeColumn : SystemMouseCursors.resizeRow,
      onEnter: (_) => setState(() => _hovered = true), onExit: (_) => setState(() => _hovered = false),
      child: Listener(
        behavior: HitTestBehavior.opaque,
        onPointerDown: (e) {
          if (e.kind == PointerDeviceKind.mouse && (e.buttons & kPrimaryMouseButton) == 0) return;
          setState(() { _pointerId = e.pointer; _startGlobal = e.position; _startValue = widget.onDragStart?.call() ?? 0.0; });
        },
        onPointerMove: (e) {
          if (e.pointer != _pointerId) return;
          if (widget.onDragAbsolute != null && _startGlobal != null) { widget.onDragAbsolute!(_startValue, v ? (e.position.dx - _startGlobal!.dx) : (e.position.dy - _startGlobal!.dy)); } else { widget.onDrag(v ? e.delta.dx : e.delta.dy); }
        },
        onPointerUp: (e) { if (e.pointer == _pointerId) setState(() { _pointerId = null; _startGlobal = null; }); },
        onPointerCancel: (e) { if (e.pointer == _pointerId) setState(() { _pointerId = null; _startGlobal = null; }); },
        child: SizedBox(
          width: v ? widget.thickness : null, height: v ? null : widget.thickness,
          child: Center(child: AnimatedContainer(duration: const Duration(milliseconds: 110), width: v ? (active ? 2.5 : 1.0) : (active ? 48 : 0), height: v ? (active ? 48 : 0) : (active ? 2.5 : 1.0), decoration: BoxDecoration(color: widget.palette.brand.withValues(alpha: 0.6), borderRadius: BorderRadius.circular(999)))),
        ),
      ),
    );
  }
}
