import 'dart:async';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/rendering.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart'
    show ZiBotAvatar, ZiHopNumber, ZiRadialSpinner;

import '../state/mobile_state.dart';
import '../theme/mobile_theme.dart';
import 'mobile_composer.dart';
import 'mobile_glass_motion.dart';
import 'mobile_icon.dart';

part 'nav_dock_pill.dart';
part 'project_create_sheet.dart';
part 'session_drawer.dart';

class _FanSpec {
  const _FanSpec({
    required this.isWide,
    required this.pivotR,
    required this.stepDeg,
    required this.scale,
    required this.spread,
    required this.shrinkMul,
  });

  final bool isWide;
  final double pivotR;
  final double stepDeg;
  final double scale;
  final double spread;
  final double shrinkMul;

  factory _FanSpec.fromSize(Size sz) {
    final cw = sz.width > 0 ? sz.width : 390.0;
    final ch = sz.height > 0 ? sz.height : 796.0;
    if (cw > 640) {
      return _FanSpec(
        isWide: true,
        pivotR: math.max(ch * 2.55, cw * 1.73).roundToDouble(),
        stepDeg: 17.0,
        scale: 0.80,
        spread: (cw * 0.42).roundToDouble(),
        shrinkMul: 2.8,
      );
    }
    return _FanSpec(
      isWide: false,
      pivotR: math.max(ch * 1.35, cw * 1.05).roundToDouble(),
      stepDeg: 25.0,
      scale: 0.86,
      spread: 0.0,
      shrinkMul: 2.1,
    );
  }

  Matrix4 matrixFor(double deg, double sc) {
    final rad = deg * math.pi / 180.0;
    final tx = spread != 0 ? (deg / stepDeg) * spread : 0.0;
    return Matrix4.identity()
      ..translateByDouble(tx, pivotR, 0, 1)
      ..rotateZ(rad)
      ..translateByDouble(0, -pivotR, 0, 1)
      ..scaleByDouble(sc, sc, 1, 1);
  }
}

/// 舞台晨光底（借鉴参考包「玻璃压在明亮壁纸上」：静态极光渐变只绘一次并由 RepaintBoundary 缓存，
/// 玻璃面改透出底色发亮，而不是压在纯白/灰底上发灰发黑；零每帧开销）。
class _StageAuroraBackground extends StatelessWidget {
  const _StageAuroraBackground();

  static Widget _glow(double size, Color c) => Container(
        width: size,
        height: size,
        decoration: BoxDecoration(
          shape: BoxShape.circle,
          gradient: RadialGradient(colors: [c, c.withValues(alpha: 0)]),
        ),
      );

  @override
  Widget build(BuildContext context) {
    return SizedBox.expand(
      child: RepaintBoundary(
        child: Stack(
          fit: StackFit.expand,
          children: [
            const DecoratedBox(
              decoration: BoxDecoration(
                gradient: LinearGradient(
                  begin: Alignment.topCenter,
                  end: Alignment.bottomCenter,
                  colors: [Color(0xFFFFFFFF), Color(0xFFE9F1FF), Color(0xFFFFE9D2)],
                ),
              ),
            ),
            Positioned(top: -130, right: -90, child: _glow(340, const Color(0xFFF26422).withValues(alpha: 0.26))),
            Positioned(bottom: -150, left: -100, child: _glow(360, const Color(0xFF2563EB).withValues(alpha: 0.22))),
            Positioned(top: 140, left: -150, child: _glow(260, const Color(0xFF7DD3FC).withValues(alpha: 0.16))),
          ],
        ),
      ),
    );
  }
}
class ZiMobilePerspectiveShell extends StatefulWidget {
  const ZiMobilePerspectiveShell({
    super.key,
    required this.state,
    required this.responsive,
    required this.panes,
    required this.onSelectTab,
    required this.onToggleDrawer,
    required this.onSelectSession,
    required this.onNewSession,
    required this.onSetMomentsSubTab,
    this.onOpenSavedSession,
    this.onForkSession,
    this.onCloseSession,
    this.onDeleteSession,
    this.onDeleteSavedSession,
    this.onArchiveSession,
    this.onExportSession,
    this.onFetchWorkspaces,
    this.onCreateOrOpenProject,
    this.onRenameSession,
    this.onRenameSavedSession,
    this.onSwitchHost,
    this.onToast,
    this.onDrawerGroupPrefsChanged,
    this.onOpenBotChat,
    this.onOpenGroupChat,
    this.onOpenSettingsSection,
    this.onConsumeDrawerTabRequest,
  });

  final MobileAppState state;
  final ZiMobileResponsive responsive;
  final List<Widget> panes;
  final ValueChanged<MobileTab> onSelectTab;
  final ValueChanged<bool> onToggleDrawer;
  final ValueChanged<String> onSelectSession;
  final ValueChanged<String?> onNewSession;
  final ValueChanged<String> onSetMomentsSubTab;
  final ValueChanged<SavedSessionEntry>? onOpenSavedSession;
  final void Function({SessionSummary? open, SavedSessionEntry? saved})?
      onForkSession;
  final ValueChanged<String>? onCloseSession;
  final ValueChanged<String>? onDeleteSession;
  final ValueChanged<SavedSessionEntry>? onDeleteSavedSession;
  final void Function({SessionSummary? open, SavedSessionEntry? saved})?
      onArchiveSession;
  final Future<String?> Function(
      {SessionSummary? open, SavedSessionEntry? saved})? onExportSession;
  final Future<
      ({
        String defaultWorkspace,
        String defaultParent,
        List<Map<Object?, Object?>> workspaces,
      })?> Function()? onFetchWorkspaces;
  final Future<bool> Function({
    String? path,
    String? parent,
    String? name,
    bool createNew,
    bool initGit,
    bool createAgentsMd,
  })? onCreateOrOpenProject;
  final Future<void> Function(String sessionId, String title)? onRenameSession;
  final Future<void> Function(SavedSessionEntry entry, String title)?
      onRenameSavedSession;
  final ValueChanged<String>? onSwitchHost;
  final ValueChanged<String>? onToast;
  final void Function(String mode, Map<String, bool> expanded)?
      onDrawerGroupPrefsChanged;
  final void Function(String scope, String name)? onOpenBotChat;
  final ValueChanged<String>? onOpenGroupChat;
  final ValueChanged<String>? onOpenSettingsSection;
  final VoidCallback? onConsumeDrawerTabRequest;

  @override
  State<ZiMobilePerspectiveShell> createState() =>
      _ZiMobilePerspectiveShellState();
}

enum _DragMode { none, drawer, fan, momentsTab }

class _FanCardPose {
  const _FanCardPose({
    required this.deg,
    required this.scale,
    required this.opacity,
    required this.zOrder,
  });
  final double deg;
  final double scale;
  final double opacity;
  final int zOrder;
}

const List<(MobileTab tab, String icon, String label)> _tabs = [
  (MobileTab.sessions, 'chat', '会话'),
  (MobileTab.home, 'home', '个人智能'),
  (MobileTab.moments, 'moments', '动态'),
  (MobileTab.settings, 'settings', '设置'),
];

const double _navItemStep = 40.0;
const double _navMaxY = _navItemStep * 3;
const double _navTrayOffset = 44.0;
const double _navItemHalf = 18.0;

class _ZiMobilePerspectiveShellState extends State<ZiMobilePerspectiveShell>
    with TickerProviderStateMixin {
  void _mutate(VoidCallback fn) => setState(fn);

  final GlobalKey _stageKey = GlobalKey();
  final GlobalKey _dockKey = GlobalKey();
  final GlobalKey _drawerStackKey = GlobalKey();

  // ── 抽屉状态与搜索/分组/重命名 ──
  // 分组模式真源在 MobileAppState.drawerGroupMode（持久化），仅展开态在本地缓存即时反馈。
  String _drawerSearch = '';
  bool _groupExpandedSeeded = false;
  String? _groupModeLocal;
  Timer? _drawerPrefsPersistTimer;
  // 抽屉会话项缓存：目录/会话表/搜索变化才重算，分组切换不再全量重算。
  SessionCatalog? _drawerCacheCatalog;
  Map<String, SessionStateView>? _drawerCacheSessions;
  String? _drawerCacheSearch;
  String? _drawerCacheActiveSid;
  List<_DrawerSessionItem>? _drawerItemsCache;
  String _drawerTab = 'sessions'; // sessions | bots
  bool _groupMenuOpen = false;
  String? _sessionMenuId;
  _DrawerSessionItem? _lastSessionMenuItem;
  String? _confirmDeleteSessionId;
  double _sessionMenuAnchorY = 108.0;
  bool _sessionMenuFromBottom = false;
  String? _renamingSessionId;
  bool _projectSheetOpen = false;
  final Map<String, bool> _groupExpanded = {};
  // 置顶会话键（行 idKey 集合）：本地偏好持久化，与桌面置顶分组语义一致。
  Set<String> _pinnedSessionKeys = {};
  bool _pinnedSeeded = false;
  int _drawerCachePinnedHash = 0;
  String? _lastTrackedActiveSid;
  late final AnimationController _drawerSpin = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 1000),
  );
  late final TextEditingController _searchCtrl = TextEditingController();
  late final FocusNode _searchFocus = FocusNode();
  late final TextEditingController _renameCtrl = TextEditingController();
  late final FocusNode _renameFocus = FocusNode();
  late final AnimationController _drawerCtrl = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 360),
    reverseDuration: const Duration(milliseconds: 260),
    value: (widget.state.drawerOpen && widget.state.tab == MobileTab.sessions)
        ? 1.0
        : 0.0,
  );

  // ── 右上角弹簧胶囊导航（长按 185ms / 滑动滑移切页） ──
  bool _dockOpen = false;
  bool _navScrubbing = false;
  bool _navPressActive = false;
  int? _navPointerId;
  bool _navStartedOnTrigger = false;
  bool _navWasOpenAtDown = false;
  bool _navHasEnteredTray = false;
  double _navStartX = 0;
  double _navStartY = 0;
  double _navLastClientY = 0;
  double _navDockTopY = 0;
  double _navTargetY = 0;
  double _navRenderY = 0;
  double _navVel = 0;
  double _navLensScaleX = 1;
  double _navLensScaleY = 1;
  int _navLastHighlightIdx = 0;
  int _navStartIdx = 0;
  int _navEnterStartUs = 0;
  int _navLastTickUs = 0;
  Timer? _navHoldTimer;
  Timer? _navAutoCloseTimer;
  Ticker? _navScrubTicker;
  int _suppressDockTapUntilUs = 0;
  late final AnimationController _navReleaseCtrl = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 300),
  );
  double _relStartY = 0, _relOverY = 0, _relEndY = 0;
  double _relStartSx = 1, _relStartSy = 1;

  // ── 5 页 GPU 扇形过渡与横滑手势 ──
  late final AnimationController _fanCtrl = AnimationController(
    vsync: this,
    duration: const Duration(milliseconds: 520),
    value: 1.0,
  );
  bool _fanFlying = false;
  bool _blurSuspended = false;
  bool _fanProgrammaticQuick = false;
  int _fanFromIdx = 0;
  int _fanToIdx = 0;
  int _fanWarmupGen = 0;
  double _fanBackdropOp = 0.0;
  Map<int, _FanCardPose> _fanReleaseSnapshot = const {};
  MobileTab? _pendingShellSwitchTab;
  Timer? _pendingDrawerToFanTimer;

  VoidCallback? _unregTopBack;
  VoidCallback? _unregDrawerBack;
  ZiMobileBackRegistry? _boundBackRegistry;

  // ── 横向拖拽手势仲裁（抽屉 / 扇形切页 / 动态⇄笔记） ──
  bool _dragActive = false;
  bool _dragLocked = false;
  bool _dragRejected = false;
  _DragMode _dragMode = _DragMode.none;
  int? _dragPointerId;
  Offset _dragStart = Offset.zero;
  double _dragProgress = 0;
  int _fanSwipeFromIdx = 0;
  int _fanSwipeToIdx = 0;
  int _fanDirSign = 1;
  int _momentsStartTab = 0;
  bool _drawerOpenAtStart = false;
  final List<({double x, int tMs})> _velSamples = [];
  final ValueNotifier<double?> _momentsSwipeFrac = ValueNotifier(null);
  final ValueNotifier<int> _scrubTickNotifier = ValueNotifier(0);

  int _indexOfTab(MobileTab tab) {
    final i = _tabs.indexWhere((t) => t.$1 == tab);
    return i < 0 ? 0 : i;
  }

  Size get _stageSize {
    final rb = _stageKey.currentContext?.findRenderObject() as RenderBox?;
    if (rb != null && rb.hasSize) return rb.size;
    return Size(widget.responsive.width, widget.responsive.height);
  }

  @override
  void initState() {
    super.initState();
    final idx = _indexOfTab(widget.state.tab);
    _fanFromIdx = idx;
    _fanToIdx = idx;
    _navLastHighlightIdx = idx;
    _navRenderY = idx * _navItemStep;
    _navTargetY = _navRenderY;
    _fanCtrl.addStatusListener((status) {
      if (status == AnimationStatus.completed && _fanFlying) {
        setState(() {
          _fanFlying = false;
          _fanProgrammaticQuick = false;
          _fanBackdropOp = 0.0;
          _fanReleaseSnapshot = const {};
          _blurSuspended = true;
        });
        final gen = ++_fanWarmupGen;
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (!mounted || gen != _fanWarmupGen || _fanFlying || _navScrubbing) {
            return;
          }
          setState(() => _blurSuspended = false);
        });
      }
    });
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final reg = ZiBackScope.maybeOf(context);
    if (!identical(reg, _boundBackRegistry)) {
      _unregTopBack?.call();
      _unregDrawerBack?.call();
      _boundBackRegistry = reg;
      if (reg != null) {
        _unregTopBack = reg.register(_handleTopOverlayBack, priority: 100);
        _unregDrawerBack = reg.register(_handleDrawerBack, priority: 30);
      }
    }
  }

  bool _handleTopOverlayBack() {
    if (!mounted) return false;
    if (_projectSheetOpen) {
      FocusManager.instance.primaryFocus?.unfocus();
      setState(() => _projectSheetOpen = false);
      return true;
    }
    if (_navScrubbing) {
      _finishNavScrub(cancelled: true);
      return true;
    }
    if (_dockOpen && !widget.state.drawerOpen) {
      setState(() => _dockOpen = false);
      return true;
    }
    if (_sessionMenuId != null || _renamingSessionId != null || _groupMenuOpen) {
      setState(() {
        _sessionMenuId = null;
        _confirmDeleteSessionId = null;
        _renamingSessionId = null;
        _groupMenuOpen = false;
      });
      return true;
    }
    return false;
  }

  bool _handleDrawerBack() {
    if (!mounted) return false;
    if (widget.state.tab == MobileTab.sessions && widget.state.drawerOpen) {
      widget.onToggleDrawer(false);
      return true;
    }
    return false;
  }

  @override
  void didUpdateWidget(covariant ZiMobilePerspectiveShell oldWidget) {
    super.didUpdateWidget(oldWidget);
    final shouldDrawerOpen =
        widget.state.drawerOpen && widget.state.tab == MobileTab.sessions;
    final wasDrawerOpen = oldWidget.state.drawerOpen &&
        oldWidget.state.tab == MobileTab.sessions;
    if (shouldDrawerOpen != wasDrawerOpen && !_dragLocked) {
      if (shouldDrawerOpen) {
        _drawerCtrl.animateTo(1.0, curve: ZiMobileMotion.drawer);
        if (!_dockOpen) {
          _dockOpen = true;
        }
      } else {
        _drawerCtrl.animateBack(0.0, curve: ZiMobileMotion.out);
        if (_searchFocus.hasFocus || _renameFocus.hasFocus) {
          FocusManager.instance.primaryFocus?.unfocus();
        }
        _groupMenuOpen = false;
        _sessionMenuId = null;
        _lastSessionMenuItem = null;
        _confirmDeleteSessionId = null;
        _renamingSessionId = null;
        if (_dockOpen && !_navScrubbing) {
          _dockOpen = false;
        }
      }
    }

    if (widget.state.hideNavDock && _dockOpen) {
      _dockOpen = false;
    }
    if (widget.state.tab != oldWidget.state.tab) {
      final nextIdx = _indexOfTab(widget.state.tab);
      if (_pendingShellSwitchTab == widget.state.tab) {
        _pendingShellSwitchTab = null;
      } else if (!_navScrubbing) {
        // 外部跳转（如从动态点击「深聊」回到个人智能、委派跳转、或程序化切换）
        _startQuickCenterTransition(_fanToIdx, nextIdx);
      }
      if (!_navScrubbing) {
        _navLastHighlightIdx = nextIdx;
        _navRenderY = nextIdx * _navItemStep;
        _navTargetY = _navRenderY;
      }
    }
  }

  @override
  void dispose() {
    _unregTopBack?.call();
    _unregDrawerBack?.call();
    _drawerPrefsPersistTimer?.cancel();
    _navHoldTimer?.cancel();
    _navAutoCloseTimer?.cancel();
    _pendingDrawerToFanTimer?.cancel();
    _navScrubTicker?.dispose();
    _drawerCtrl.dispose();
    _drawerSpin.dispose();
    _navReleaseCtrl.dispose();
    _fanCtrl.dispose();
    _searchCtrl.dispose();
    _searchFocus.dispose();
    _renameCtrl.dispose();
    _renameFocus.dispose();
    _momentsSwipeFrac.dispose();
    _scrubTickNotifier.dispose();
    super.dispose();
  }

  void _startQuickCenterTransition(int fromIdx, int toIdx) {
    if (fromIdx == toIdx) return;
    _fanWarmupGen++;
    _fanProgrammaticQuick = true;
    _fanFlying = true;
    _blurSuspended = true;
    _fanFromIdx = fromIdx;
    _fanToIdx = toIdx;
    _fanReleaseSnapshot = const {};
    _fanCtrl.duration = const Duration(milliseconds: 240);
    _fanCtrl.forward(from: 0.0);
  }

  void _runInteractiveFanTransition(int fromIdx, int toIdx) {
    if (fromIdx == toIdx) return;
    final diff = (toIdx - fromIdx).abs();
    final ms = diff == 1 ? 480 : (diff == 2 ? 540 : 590);
    final gen = ++_fanWarmupGen;
    setState(() {
      _fanProgrammaticQuick = false;
      _fanFlying = true;
      _blurSuspended = true;
      _fanFromIdx = fromIdx;
      _fanToIdx = toIdx;
      _fanReleaseSnapshot = const {};
      _fanCtrl.duration = Duration(milliseconds: ms);
      _fanCtrl.value = 0.0;
    });
    // 两帧 GPU 预热：首帧先让目标页 RepaintBoundary 光栅化就位，次帧启动扇形平滑过渡
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || gen != _fanWarmupGen || !_fanFlying) return;
      _fanCtrl.forward(from: 0.0);
    });
  }

  void _switchToTab(MobileTab targetTab) {
    final fromIdx = _indexOfTab(widget.state.tab);
    final toIdx = _indexOfTab(targetTab);
    _pendingDrawerToFanTimer?.cancel();
    setState(() {
      _dockOpen = false;
      _groupMenuOpen = false;
      _sessionMenuId = null;
    });
    if (targetTab == widget.state.tab) {
      if (widget.state.drawerOpen) widget.onToggleDrawer(false);
      return;
    }
    FocusManager.instance.primaryFocus?.unfocus();
    if (widget.state.drawerOpen) {
      widget.onToggleDrawer(false);
      _pendingDrawerToFanTimer = Timer(const Duration(milliseconds: 95), () {
        if (!mounted) return;
        _pendingShellSwitchTab = targetTab;
        _runInteractiveFanTransition(fromIdx, toIdx);
        widget.onSelectTab(targetTab);
      });
      return;
    }
    _pendingShellSwitchTab = targetTab;
    _runInteractiveFanTransition(fromIdx, toIdx);
    widget.onSelectTab(targetTab);
  }

  // ── 右上角弹簧胶囊手势与物理模拟 ──────────────────────────────────────────

  double _mapFingerToIndicatorY(double globalY) {
    final raw = (globalY - _navDockTopY - _navTrayOffset) - _navItemHalf;
    if (raw < 0) return math.max(-24.0, raw * 0.42);
    if (raw > _navMaxY) {
      return _navMaxY + math.min(24.0, (raw - _navMaxY) * 0.42);
    }
    return raw;
  }

  bool _hitBlocksShellSwipe(Offset globalPos, int viewId) {
    final result = HitTestResult();
    WidgetsBinding.instance.hitTestInView(result, globalPos, viewId);
    for (final entry in result.path) {
      final t = entry.target;
      if ((t is ZiShellSwipeBlockRenderObject && t.enabled) ||
          t is RenderEditable) {
        return true;
      }
    }
    return false;
  }

  int _dragViewId = 0;

  void _onStagePointerDown(PointerDownEvent e) {
    if (widget.state.hideNavDock ||
        _fanFlying ||
        _navScrubbing ||
        (_dockOpen && !widget.state.drawerOpen)) {
      return;
    }
    _dragActive = true;
    _dragLocked = false;
    _dragRejected = false;
    _dragMode = _DragMode.none;
    _dragPointerId = e.pointer;
    _dragViewId = e.viewId;
    _dragStart = e.position;
    _drawerOpenAtStart =
        widget.state.drawerOpen && widget.state.tab == MobileTab.sessions;
    _dragProgress = _drawerOpenAtStart ? 1.0 : 0.0;
    _fanSwipeFromIdx = _indexOfTab(widget.state.tab);
    _fanSwipeToIdx = _fanSwipeFromIdx;
    _momentsStartTab = widget.state.momentsSubTab == 'notes' ? 1 : 0;
    _velSamples
      ..clear()
      ..add((x: e.position.dx, tMs: e.timeStamp.inMilliseconds));
  }

  void _onStagePointerMove(PointerMoveEvent e) {
    if (!_dragActive || _dragRejected || e.pointer != _dragPointerId) return;
    final dx = e.position.dx - _dragStart.dx;
    final dy = e.position.dy - _dragStart.dy;

    if (!_dragLocked) {
      if (dy.abs() > 9 && dy.abs() >= dx.abs() * 0.9) {
        _dragRejected = true;
        _dragActive = false;
        return;
      }
      if (dx.abs() <= 10 || dx.abs() <= dy.abs() * 1.25) return;
      if (_hitBlocksShellSwipe(_dragStart, _dragViewId)) {
        _dragRejected = true;
        _dragActive = false;
        return;
      }

      final tab = widget.state.tab;
      if (_drawerOpenAtStart && dx < 0) {
        _dragMode = _DragMode.drawer;
      } else if (!_drawerOpenAtStart && tab == MobileTab.sessions && dx > 0) {
        _dragMode = _DragMode.drawer;
      } else if (!_drawerOpenAtStart &&
          tab == MobileTab.moments &&
          ((widget.state.momentsSubTab == 'posts' && dx < 0) ||
              (widget.state.momentsSubTab == 'notes' && dx > 0))) {
        _dragMode = _DragMode.momentsTab;
      } else if (!_drawerOpenAtStart) {
        final step = dx > 0 ? -1 : 1;
        var nextIdx = _fanSwipeFromIdx + step;
        if (nextIdx >= _tabs.length && _fanSwipeFromIdx == _tabs.length - 1) {
          nextIdx = 0;
        }
        if (nextIdx < 0 || nextIdx >= _tabs.length) {
          _dragRejected = true;
          _dragActive = false;
          return;
        }
        _dragMode = _DragMode.fan;
        _fanDirSign = dx >= 0 ? 1 : -1;
        _fanSwipeToIdx = nextIdx;
      } else {
        _dragRejected = true;
        _dragActive = false;
        return;
      }

      setState(() {
        _dragLocked = true;
        if (_dragMode == _DragMode.fan) {
          FocusManager.instance.primaryFocus?.unfocus();
          _fanFlying = true;
          _blurSuspended = true;
        }
      });
    }

    final nowMs = e.timeStamp.inMilliseconds;
    _velSamples.add((x: e.position.dx, tMs: nowMs));
    while (_velSamples.length > 2 && _velSamples.first.tMs < nowMs - 90) {
      _velSamples.removeAt(0);
    }

    final stSize = _stageSize;
    final vw = stSize.width > 0 ? stSize.width : 390.0;

    if (_dragMode == _DragMode.momentsTab) {
      final p = _momentsStartTab == 0
          ? (-dx / math.max(200.0, vw)).clamp(0.0, 1.0)
          : (dx / math.max(200.0, vw)).clamp(0.0, 1.0);
      _dragProgress = p;
      _momentsSwipeFrac.value = _momentsStartTab == 0 ? p : (1.0 - p);
      return;
    }

    if (_dragMode == _DragMode.drawer) {
      final dw = widget.responsive.drawerWidth;
      final p = _drawerOpenAtStart
          ? (1.0 + dx / dw).clamp(0.0, 1.0)
          : (dx / dw).clamp(0.0, 1.0);
      _dragProgress = p;
      _drawerCtrl.value = p;
      return;
    }

    if (_dragMode == _DragMode.fan) {
      final nextSign = dx >= 0 ? 1 : -1;
      if (nextSign != _fanDirSign) {
        var cand = _fanSwipeFromIdx + (nextSign > 0 ? -1 : 1);
        if (cand >= _tabs.length && _fanSwipeFromIdx == _tabs.length - 1) {
          cand = 0;
        }
        if (cand >= 0 && cand < _tabs.length) {
          _fanDirSign = nextSign;
          _fanSwipeToIdx = cand;
        }
      }
      final p = ((dx * _fanDirSign) / (vw * 0.62)).clamp(0.0, 1.0);
      _dragProgress = p;
      _fanBackdropOp = math.min(1.0, p * 1.45);
      _scrubTickNotifier.value++;
    }
  }

  void _onStagePointerEnd(PointerEvent e, {required bool cancelled}) {
    if (!_dragActive || e.pointer != _dragPointerId) return;
    _dragActive = false;
    _dragPointerId = null;

    if (!_dragLocked) return;

    var vx = 0.0;
    if (_velSamples.length >= 2) {
      final f = _velSamples.first;
      final l = _velSamples.last;
      if (l.tMs > f.tMs) {
        vx = (l.x - f.x) / (l.tMs - f.tMs); // px per ms
      }
    }

    final mode = _dragMode;
    final p = _dragProgress;

    setState(() {
      _dragLocked = false;
      _dragMode = _DragMode.none;
    });

    if (mode == _DragMode.momentsTab) {
      _momentsSwipeFrac.value = null;
      if (cancelled) return;
      final flickFwd = _momentsStartTab == 0 ? (vx < -0.26) : (vx > 0.26);
      final flickBack = _momentsStartTab == 0 ? (vx > 0.26) : (vx < -0.26);
      final complete = flickFwd || (!flickBack && p >= 0.28);
      final nextTab = complete
          ? (_momentsStartTab == 0 ? 'notes' : 'posts')
          : (_momentsStartTab == 0 ? 'posts' : 'notes');
      if (complete) ZiHaptics.light();
      widget.onSetMomentsSubTab(nextTab);
      return;
    }

    if (mode == _DragMode.drawer) {
      final shouldOpen =
          !cancelled && (vx > 0.30 ? true : (vx < -0.30 ? false : p >= 0.36));
      if (shouldOpen != _drawerOpenAtStart) {
        ZiHaptics.light();
      }
      if (shouldOpen) {
        _drawerCtrl.animateTo(1.0, curve: ZiMobileMotion.drawer);
        setState(() => _dockOpen = true);
        if (!widget.state.drawerOpen) widget.onToggleDrawer(true);
      } else {
        _drawerCtrl.animateBack(0.0, curve: ZiMobileMotion.out);
        if (_searchFocus.hasFocus || _renameFocus.hasFocus) {
          FocusManager.instance.primaryFocus?.unfocus();
        }
        setState(() => _dockOpen = false);
        if (widget.state.drawerOpen) widget.onToggleDrawer(false);
      }
      return;
    }

    if (mode == _DragMode.fan) {
      final flickMatch =
          (_fanDirSign > 0 && vx > 0.28) || (_fanDirSign < 0 && vx < -0.28);
      final flickOpp =
          (_fanDirSign > 0 && vx < -0.28) || (_fanDirSign < 0 && vx > 0.28);
      final complete =
          !cancelled && (flickMatch || (!flickOpp && p >= 0.34));
      final spec = _FanSpec.fromSize(_stageSize);
      final scFromNow = 1.0 -
          (1.0 - spec.scale) * math.min(1.0, p * spec.shrinkMul);
      final degFromNow = _fanDirSign * spec.stepDeg * p;
      final opFromNow =
          math.max(0.18, 1.0 - math.max(0.0, (p - 0.55) / 0.45) * 0.82);
      final degToNow = -_fanDirSign * spec.stepDeg * (1.0 - p);
      final scToNow = spec.scale +
          (1.0 - spec.scale) * math.max(0.0, (p - 0.72) / 0.28) * 0.45;
      final opToNow = 0.88 + 0.12 * math.min(1.0, p * 2.0);

      final snap = <int, _FanCardPose>{
        _fanSwipeFromIdx: _FanCardPose(
          deg: degFromNow,
          scale: scFromNow,
          opacity: opFromNow,
          zOrder: complete ? 24 : 26,
        ),
        _fanSwipeToIdx: _FanCardPose(
          deg: degToNow,
          scale: scToNow,
          opacity: opToNow,
          zOrder: complete ? 26 : 24,
        ),
      };
      final durMs = complete
          ? math
              .max(spec.isWide ? 270 : 240,
                  math.min(420, (400 * (1.0 - p * 0.42)).round()))
          : math.max(200, math.min(320, (220 + p * 120).round()));

      final targetIdx = complete ? _fanSwipeToIdx : _fanSwipeFromIdx;
      if (complete) ZiHaptics.light();
      setState(() {
        _fanReleaseSnapshot = snap;
        _fanFromIdx = _fanSwipeFromIdx;
        _fanToIdx = targetIdx;
        _fanProgrammaticQuick = false;
        _fanFlying = true;
        _blurSuspended = true;
      });
      _fanCtrl.duration = Duration(milliseconds: durMs);
      _fanCtrl.forward(from: 0.0);

      if (complete) {
        final nextTab = _tabs[_fanSwipeToIdx].$1;
        _pendingShellSwitchTab = nextTab;
        widget.onSelectTab(nextTab);
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.state.palette;
    final r = widget.responsive;
    final activeIdx = _indexOfTab(widget.state.tab);
    final padTop = MediaQuery.paddingOf(context).top;

    return ZiFanStageScope(
      isFanFlying: _fanFlying || _navScrubbing || (_dragLocked && _dragMode == _DragMode.fan),
      suspendGlassBlur: _blurSuspended ||
          _fanFlying ||
          _navScrubbing ||
          (_dragLocked && _dragMode == _DragMode.fan),
      momentsSwipeFraction: _momentsSwipeFrac,
      glassBoost: widget.state.glassBoost,
      glassParams: widget.state.glassParams,
      child: Stack(
        children: [
          const _StageAuroraBackground(),
          // 主舞台（含 3D 透视抽屉形变 + 5 页 GPU 扇形堆叠 + 实时横滑仲裁）
          AnimatedBuilder(
            animation: Listenable.merge(
                [_drawerCtrl, _fanCtrl, _scrubTickNotifier]),
            builder: (context, _) {
              final dp = _drawerCtrl.value;
              final isDrawerOpen = dp > 0.005;
              final stageMatrix = Matrix4.identity();
              if (dp > 0.001) {
                if (r.isSplit) {
                  stageMatrix
                    ..setEntry(3, 2, 1.0 / 1150.0)
                    ..translateByDouble(-12.0 * dp, 0, 0, 1)
                    ..rotateY((18.5 * dp) * math.pi / 180.0)
                    ..scaleByDouble(1.0 - 0.15 * dp, 1.0 - 0.15 * dp, 1, 1);
                } else {
                  stageMatrix
                    ..setEntry(3, 2, 1.0 / 760.0)
                    ..translateByDouble(r.width * 0.12 * dp, 0, 0, 1)
                    ..rotateY((34.0 * dp) * math.pi / 180.0);
                }
              }

              return Stack(
                children: [
                  Transform(
                    alignment: Alignment.centerRight,
                    transform: stageMatrix,
                    child: DecoratedBox(
                      decoration: BoxDecoration(
                        gradient: LinearGradient(
                          begin: Alignment.topCenter,
                          end: Alignment.bottomCenter,
                          colors: [p.bg.withValues(alpha: 0.96), const Color(0xFFF2F6FF).withValues(alpha: 0.93)],
                        ),
                        borderRadius: BorderRadius.circular(22.0 * dp),
                      ),
                      child: ClipRRect(
                        borderRadius: BorderRadius.circular(22.0 * dp),
                        clipBehavior:
                            dp > 0.01 ? Clip.antiAlias : Clip.none,
                        child: Listener(
                          behavior: HitTestBehavior.translucent,
                          onPointerDown: _onStagePointerDown,
                          onPointerMove: _onStagePointerMove,
                          onPointerUp: (e) =>
                              _onStagePointerEnd(e, cancelled: false),
                          onPointerCancel: (e) =>
                              _onStagePointerEnd(e, cancelled: true),
                          child: SizedBox.expand(
                            key: _stageKey,
                            child: Stack(
                              children: [
                                _buildFanBackdrop(p),
                                IgnorePointer(
                                  ignoring: _dragLocked || isDrawerOpen,
                                  child: MediaQuery.removeViewInsets(
                                    context: context,
                                    removeBottom:
                                        isDrawerOpen || widget.state.drawerOpen,
                                    child: _buildFanPanes(activeIdx),
                                  ),
                                ),
                                if (isDrawerOpen)
                                  Positioned.fill(
                                    child: GestureDetector(
                                      behavior: HitTestBehavior.opaque,
                                      onTap: () => widget.onToggleDrawer(false),
                                      child: Container(
                                        color: p.fg
                                            .withValues(alpha: 0.045 * dp),
                                      ),
                                    ),
                                  ),
                              ],
                            ),
                          ),
                        ),
                      ),
                    ),
                  ),
                ],
              );
            },
          ),
          // 左侧 3D 会话历史抽屉（独立 AnimatedBuilder + child 复用，拖拽 60/120fps 期间零重建列表）
          Positioned(
            left: 0,
            top: 0,
            bottom: 0,
            width: r.drawerWidth,
            child: AnimatedBuilder(
              animation: _drawerCtrl,
              child: RepaintBoundary(child: _buildSessionDrawer(p, r)),
              builder: (_, drawerChild) {
                final dp = _drawerCtrl.value;
                if (dp <= 0.004) return const SizedBox.shrink();
                return Opacity(
                  opacity: math.min(1.0, dp * 1.45),
                  child: Transform(
                    alignment: Alignment.centerLeft,
                    transform: r.isSplit
                        ? (Matrix4.identity()
                          ..setEntry(3, 2, 1.0 / 920.0)
                          ..translateByDouble((dp - 1.0) * r.drawerWidth * 1.02, 0, 0, 1)
                          ..rotateY((-22.0 * (1.0 - dp)) * math.pi / 180.0)
                          ..scaleByDouble(0.86 + 0.14 * dp, 0.86 + 0.14 * dp, 1, 1))
                        : (Matrix4.identity()
                          ..translateByDouble((dp - 1.0) * r.drawerWidth, 0, 0, 1)),
                    child: drawerChild,
                  ),
                );
              },
            ),
          ),
          // 右上角液态琉璃 5 页导航（点击展开 / 长按 185ms 弹簧滑动实时切页）
          if (_dockOpen && !widget.state.drawerOpen && !widget.state.hideNavDock)
            Positioned.fill(
              child: GestureDetector(
                behavior: HitTestBehavior.translucent,
                onTap: () => setState(() => _dockOpen = false),
              ),
            ),
          Positioned(
            top: padTop + 4,
            right: 8,
            child: IgnorePointer(
              ignoring: widget.state.hideNavDock,
              child: AnimatedOpacity(
                opacity: widget.state.hideNavDock ? 0.0 : 1.0,
                duration: const Duration(milliseconds: 180),
                curve: ZiMobileMotion.out,
                child: AnimatedScale(
                  scale: widget.state.hideNavDock ? 0.9 : 1.0,
                  duration: const Duration(milliseconds: 220),
                  curve: ZiMobileMotion.out,
                  child: AnimatedBuilder(
                    animation: Listenable.merge([_drawerCtrl, _scrubTickNotifier]),
                    builder: (_, _) => _buildNavDock(p, activeIdx),
                  ),
                ),
              ),
            ),
          ),
          if (_projectSheetOpen)
            Positioned.fill(
              child: _ZiMobileProjectCreateSheet(
                palette: p,
                responsive: r,
                auraIntensity: widget.state.auraIntensity,
                onFetchWorkspaces: widget.onFetchWorkspaces,
                onSubmit: ({
                  String? path,
                  String? parent,
                  String? name,
                  bool createNew = true,
                  bool initGit = true,
                  bool createAgentsMd = true,
                }) async {
                  final ok = await widget.onCreateOrOpenProject?.call(
                        path: path,
                        parent: parent,
                        name: name,
                        createNew: createNew,
                        initGit: initGit,
                        createAgentsMd: createAgentsMd,
                      ) ??
                      false;
                  if (ok && mounted) {
                    setState(() {
                      _projectSheetOpen = false;
                      _groupModeLocal = 'project';
                    });
                    _persistDrawerPrefs();
                  }
                  return ok;
                },
                onClose: () => setState(() => _projectSheetOpen = false),
                onToast: widget.onToast,
              ),
            ),
        ],
      ),
    );
  }

  Widget _buildFanBackdrop(ZiMobilePalette p) {
    var op = 0.0;
    if (_navScrubbing || (_dragLocked && _dragMode == _DragMode.fan)) {
      op = _fanBackdropOp;
    } else if (_fanFlying && !_fanProgrammaticQuick) {
      final t = _fanCtrl.value;
      if (_fanReleaseSnapshot.isNotEmpty) {
        op = _fanBackdropOp * (1.0 - Curves.easeOut.transform(t));
      } else {
        if (t < 0.22) {
          op = Curves.easeOut.transform(t / 0.22);
        } else if (t < 0.76) {
          op = 1.0;
        } else {
          op = 1.0 - Curves.easeInOut.transform((t - 0.76) / 0.24);
        }
      }
    }
    if (op <= 0.005) return const SizedBox.shrink();
    return IgnorePointer(
      child: Opacity(
        opacity: op.clamp(0.0, 1.0),
        child: DecoratedBox(
          decoration: BoxDecoration(
            gradient: RadialGradient(
              center: const Alignment(0, -0.15),
              radius: 1.05,
              colors: [
                p.bgStage.withValues(alpha: 0.78),
                p.bgStage.withValues(alpha: 0.96),
              ],
            ),
          ),
          child: const SizedBox.expand(),
        ),
      ),
    );
  }

  Widget _buildFanPanes(int activeIdx) {
    final spec = _FanSpec.fromSize(_stageSize);
    final poses = <int, _FanCardPose>{};

    if (_navScrubbing) {
      final clampedY = _navRenderY.clamp(0.0, _navMaxY);
      final scrubPos = (clampedY / _navItemStep) +
          ((_navRenderY - clampedY) / _navItemStep) * 0.32;
      final centerSc = spec.isWide ? 0.85 : 0.89;
      for (var i = 0; i < _tabs.length; i++) {
        final dist = (i - scrubPos).abs();
        if (dist <= 1.45) {
          final deg = (i - scrubPos) * spec.stepDeg * _fanBackdropOp;
          final sc = 1.0 -
              (1.0 - (centerSc - (centerSc - spec.scale) * math.min(1.0, dist))) *
                  _fanBackdropOp;
          final op =
              dist <= 0.45 ? 1.0 : math.max(0.0, 1.0 - (dist - 0.45) / 0.95);
          poses[i] = _FanCardPose(
            deg: deg,
            scale: sc,
            opacity: op,
            zOrder: dist < 0.5 ? 26 : (dist < 1.0 ? 24 : 22),
          );
        }
      }
    } else if (_dragLocked && _dragMode == _DragMode.fan) {
      final p = _dragProgress;
      final scFrom =
          1.0 - (1.0 - spec.scale) * math.min(1.0, p * spec.shrinkMul);
      final scTo = spec.scale +
          (1.0 - spec.scale) * math.max(0.0, (p - 0.72) / 0.28) * 0.45;
      final opFrom =
          math.max(0.18, 1.0 - math.max(0.0, (p - 0.55) / 0.45) * 0.82);
      final opTo = 0.88 + 0.12 * math.min(1.0, p * 2.0);
      poses[_fanSwipeFromIdx] = _FanCardPose(
        deg: _fanDirSign * spec.stepDeg * p,
        scale: scFrom,
        opacity: opFrom,
        zOrder: 24,
      );
      poses[_fanSwipeToIdx] = _FanCardPose(
        deg: -_fanDirSign * spec.stepDeg * (1.0 - p),
        scale: scTo,
        opacity: opTo,
        zOrder: 26,
      );
    } else if (_fanFlying) {
      final t = _fanCtrl.value;
      if (_fanProgrammaticQuick) {
        // 外部跳转与单帧测试安全过渡：中心微缩放 + 极轻微角标落位（不移出可视边界）
        final u = ZiMobileMotion.out.transform(t);
        if (_fanFromIdx != _fanToIdx && t < 0.85) {
          final fadeOut = (1.0 - t / 0.85).clamp(0.0, 1.0);
          poses[_fanFromIdx] = _FanCardPose(
            deg: 0,
            scale: 1.0 - 0.04 * (1.0 - fadeOut),
            opacity: fadeOut,
            zOrder: 24,
          );
        }
        poses[_fanToIdx] = _FanCardPose(
          deg: 0,
          scale: 0.96 + 0.04 * u,
          opacity: (0.4 + 0.6 * u).clamp(0.0, 1.0),
          zOrder: 26,
        );
      } else if (_fanReleaseSnapshot.isNotEmpty) {
        // 松手落定动画
        for (final e in _fanReleaseSnapshot.entries) {
          final i = e.key;
          final s = e.value;
          if (i == _fanToIdx) {
            final u = ZiMobileMotion.spring.transform(t);
            final sign = s.deg == 0 ? 1.0 : s.deg.sign;
            final deg = spec.isWide
                ? ui.lerpDouble(s.deg, 0, ZiMobileMotion.out.transform(t))!
                : (t < 0.84
                    ? ui.lerpDouble(
                        s.deg,
                        -sign * 0.42,
                        ZiMobileMotion.spring.transform(t / 0.84),
                      )!
                    : ui.lerpDouble(
                        -sign * 0.42,
                        0,
                        Curves.easeOutCubic.transform((t - 0.84) / 0.16),
                      )!);
            final sc = spec.isWide
                ? ui.lerpDouble(s.scale, 1.0, ZiMobileMotion.out.transform(t))!
                : (t < 0.84
                    ? ui.lerpDouble(s.scale, 1.002, u)!
                    : ui.lerpDouble(
                        1.002,
                        1.0,
                        Curves.easeOutCubic.transform((t - 0.84) / 0.16),
                      )!);
            poses[i] = _FanCardPose(
              deg: deg,
              scale: sc,
              opacity: ui.lerpDouble(s.opacity, 1.0, math.min(1.0, t * 2))!,
              zOrder: 26,
            );
          } else {
            final u = Curves.easeOutCubic.transform(t);
            final rawDiff = i - _fanToIdx;
            final stepOffset = rawDiff.abs() <= 1
                ? rawDiff.toDouble()
                : ((i == _tabs.length - 1 && _fanToIdx == 0)
                    ? -1.0
                    : (s.deg == 0 ? rawDiff.toDouble() : s.deg.sign));
            final endDeg = stepOffset * spec.stepDeg;
            poses[i] = _FanCardPose(
              deg: ui.lerpDouble(s.deg, endDeg, u)!,
              scale: ui.lerpDouble(s.scale, spec.scale, u)!,
              opacity: ui.lerpDouble(s.opacity, 0.0, u)!,
              zOrder: 22,
            );
          }
        }
        if (!poses.containsKey(_fanToIdx)) {
          final u = ZiMobileMotion.spring.transform(t);
          final dirSign = _fanToIdx >= _fanFromIdx ? 1.0 : -1.0;
          poses[_fanToIdx] = _FanCardPose(
            deg: ui.lerpDouble(dirSign * spec.stepDeg, 0, u)!,
            scale: ui.lerpDouble(spec.scale, 1.0, u)!,
            opacity: ui.lerpDouble(0.4, 1.0, u)!,
            zOrder: 26,
          );
        }
      } else {
        // 标准扇形飞跃动画（runFanTransition 1:1 复刻）
        final minIdx = math.min(_fanFromIdx, _fanToIdx);
        final maxIdx = math.max(_fanFromIdx, _fanToIdx);
        final arriveSign = (_fanToIdx - _fanFromIdx) >= 0 ? 1.0 : -1.0;
        final midExpandScale = spec.scale + (1.0 - spec.scale) * 0.22;
        for (var i = minIdx; i <= maxIdx; i++) {
          final startDeg = (i - _fanFromIdx) * spec.stepDeg;
          final endDeg = (i - _fanToIdx) * spec.stepDeg;
          if (i == _fanFromIdx) {
            final double deg;
            final double sc;
            final double op;
            if (t < 0.20) {
              final u = Curves.easeOutCubic.transform(t / 0.20);
              deg = 0;
              sc = ui.lerpDouble(1.0, spec.scale, u)!;
              op = 1.0;
            } else if (t < 0.54) {
              final u = ZiMobileMotion.fanDepart.transform((t - 0.20) / 0.34);
              deg = ui.lerpDouble(0, endDeg * 0.68, u)!;
              sc = spec.scale;
              op = ui.lerpDouble(1.0, 0.96, u)!;
            } else if (t < 0.74) {
              final u = Curves.easeOut.transform((t - 0.54) / 0.20);
              deg = ui.lerpDouble(endDeg * 0.68, endDeg, u)!;
              sc = spec.scale;
              op = ui.lerpDouble(0.96, 0.0, u)!;
            } else {
              deg = endDeg;
              sc = spec.scale;
              op = 0.0;
            }
            poses[i] = _FanCardPose(deg: deg, scale: sc, opacity: op, zOrder: 24);
          } else if (i == _fanToIdx) {
            final double deg;
            final double sc;
            final double op;
            if (t < 0.20) {
              final u = Curves.easeOutCubic.transform(t / 0.20);
              deg = startDeg;
              sc = spec.scale;
              op = ui.lerpDouble(0.94, 1.0, u)!;
            } else if (t < 0.50) {
              final u = const Cubic(0.34, 0.02, 0.22, 1.0)
                  .transform((t - 0.20) / 0.30);
              deg = ui.lerpDouble(
                  startDeg, arriveSign * spec.stepDeg * 0.10, u)!;
              sc = ui.lerpDouble(spec.scale, midExpandScale, u)!;
              op = 1.0;
            } else if (t < 0.86) {
              final u = ZiMobileMotion.fanArrive.transform((t - 0.50) / 0.36);
              deg = ui.lerpDouble(
                  arriveSign * spec.stepDeg * 0.10, -arriveSign * 0.38, u)!;
              sc = ui.lerpDouble(midExpandScale, 1.002, u)!;
              op = 1.0;
            } else {
              final u = Curves.easeOutCubic.transform((t - 0.86) / 0.14);
              deg = ui.lerpDouble(-arriveSign * 0.38, 0.0, u)!;
              sc = ui.lerpDouble(1.002, 1.0, u)!;
              op = 1.0;
            }
            poses[i] = _FanCardPose(deg: deg, scale: sc, opacity: op, zOrder: 26);
          } else {
            final double deg;
            final double op;
            if (t < 0.20) {
              deg = startDeg;
              op = ui.lerpDouble(0.9, 0.96, t / 0.20)!;
            } else if (t < 0.60) {
              final u = ZiMobileMotion.fanDepart.transform((t - 0.20) / 0.40);
              deg = ui.lerpDouble(startDeg, (startDeg + endDeg) * 0.5, u)!;
              op = ui.lerpDouble(0.96, 0.92, u)!;
            } else if (t < 0.75) {
              final u = Curves.easeOut.transform((t - 0.60) / 0.15);
              deg = ui.lerpDouble((startDeg + endDeg) * 0.5, endDeg, u)!;
              op = ui.lerpDouble(0.92, 0.0, u)!;
            } else {
              deg = endDeg;
              op = 0.0;
            }
            poses[i] = _FanCardPose(
                deg: deg, scale: spec.scale, opacity: op, zOrder: 22);
          }
        }
      }
    } else {
      poses[activeIdx] =
          const _FanCardPose(deg: 0, scale: 1.0, opacity: 1.0, zOrder: 26);
    }

    final orderedIndices = List<int>.generate(_tabs.length, (i) => i)
      ..sort((a, b) {
        final za = poses[a]?.zOrder ?? 0;
        final zb = poses[b]?.zOrder ?? 0;
        return za.compareTo(zb);
      });

    return Stack(
      children: [
        for (final i in orderedIndices)
          _buildSinglePane(i, poses[i], spec),
      ],
    );
  }

  Widget _buildSinglePane(int idx, _FanCardPose? pose, _FanSpec spec) {
    final visible = pose != null && pose.opacity > 0.005;
    final p = widget.state.palette;
    final cardMode = (_fanFlying || _navScrubbing ||
            (_dragLocked && _dragMode == _DragMode.fan)) &&
        !_fanProgrammaticQuick;
    final op = visible ? pose.opacity.clamp(0.0, 1.0) : 1.0;
    final tf = (visible &&
            (pose.deg.abs() > 0.01 || (pose.scale - 1.0).abs() > 0.001))
        ? spec.matrixFor(pose.deg, pose.scale)
        : Matrix4.identity();

    // 保持恒定层深（常驻 Transform + Opacity + RepaintBoundary），避免落地刹那拆装渲染节点引发卡顿；
    // 飞行期改用轻量化细边框 + 12px 小半径阴影替代 34px 全屏模糊，锁稳 90fps。
    final Widget content = Transform(
      alignment: Alignment.center,
      transform: tf,
      child: Opacity(
        opacity: op,
        child: DecoratedBox(
          decoration: BoxDecoration(
            color: p.bg,
            borderRadius: BorderRadius.circular(cardMode ? 24 : 0),
            border: cardMode
                ? Border.all(color: p.borderSoft, width: 0.75)
                : null,
          ),
          child: ClipRRect(
            borderRadius: BorderRadius.circular(cardMode ? 24 : 0),
            clipBehavior: cardMode ? Clip.antiAlias : Clip.none,
            child: RepaintBoundary(
              child: widget.panes[idx],
            ),
          ),
        ),
      ),
    );

    return Positioned.fill(
      key: ValueKey('fan_pane_$idx'),
      child: TickerMode(
        enabled: TickerMode.valuesOf(context).enabled && visible,
        child: Offstage(
          offstage: !visible,
          child: ExcludeFocus(
            excluding: !visible,
            child: content,
          ),
        ),
      ),
    );
  }

}
