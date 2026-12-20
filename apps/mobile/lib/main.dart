import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart' show ziTrimMarkdownCache;

import 'net/android_shell_channel.dart';
import 'state/mobile_state.dart';
import 'theme/mobile_theme.dart';
import 'widgets/mobile_glass_motion.dart';
import 'widgets/nav_dock_and_stage.dart';
import 'widgets/view_home.dart';
import 'widgets/view_moments.dart';
import 'widgets/view_sessions.dart';
import 'widgets/view_settings.dart';

void main() {
  WidgetsFlutterBinding.ensureInitialized();
  runApp(const ProviderScope(child: ZiAgentMobileApp()));
}

class ZiAgentMobileApp extends ConsumerStatefulWidget {
  const ZiAgentMobileApp({super.key});

  @override
  ConsumerState<ZiAgentMobileApp> createState() => _ZiAgentMobileAppState();
}

class _ZiAgentMobileAppState extends ConsumerState<ZiAgentMobileApp>
    with WidgetsBindingObserver {
  final GlobalKey<NavigatorState> _navKey = GlobalKey<NavigatorState>();
  bool _isForeground = true;

  @override
  void initState() {
    super.initState();
    PaintingBinding.instance.imageCache.maximumSize = 60;
    PaintingBinding.instance.imageCache.maximumSizeBytes = 24 << 20;
    WidgetsBinding.instance.addObserver(this);
    unawaited(AndroidShellChannel.setUiForeground(true));
    if (!AndroidShellChannel.isAndroid) {
      unawaited(ref.read(mobileTransportProvider).driver.setUiActive(true));
    }
    AndroidShellChannel.setLaunchActionListener((action) {
      unawaited(ref.read(mobileProvider.notifier).applyLaunchAction(action));
    });
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.inactive || !mounted) return;
    final fg = state == AppLifecycleState.resumed;
    final changed = fg != _isForeground;
    if (changed) {
      setState(() => _isForeground = fg);
      unawaited(AndroidShellChannel.setUiForeground(fg));
      if (!AndroidShellChannel.isAndroid) {
        unawaited(ref.read(mobileTransportProvider).driver.setUiActive(fg));
      }
    }
    if (changed && !fg) {
      PaintingBinding.instance.imageCache.clear();
      PaintingBinding.instance.imageCache.clearLiveImages();
      ziTrimMarkdownCache();
      ref.read(mobileProvider.notifier).trimMemoryCaches();
    }
    if (fg) {
      if (changed) unawaited(ref.read(mobileProvider.notifier).onAppResumed());
      unawaited(
        AndroidShellChannel.consumePendingLaunchAction().then((act) {
          if (act != null && mounted) {
            return ref.read(mobileProvider.notifier).applyLaunchAction(act);
          }
          return null;
        }),
      );
    }
  }

  @override
  void didHaveMemoryPressure() {
    PaintingBinding.instance.imageCache.clear();
    PaintingBinding.instance.imageCache.clearLiveImages();
    ziTrimMarkdownCache();
    ref.read(mobileProvider.notifier).trimMemoryCaches();
  }

  @override
  Future<bool> didPopRoute() async {
    if (!mounted) return false;
    final nav = _navKey.currentState;
    if (nav == null) return false;
    return nav.maybePop();
  }

  @override
  void dispose() {
    AndroidShellChannel.setLaunchActionListener(null);
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final p = ZiMobilePalette.white;

    return TickerMode(
      enabled: _isForeground,
      child: WidgetsApp(
        navigatorKey: _navKey,
        color: p.brand,
        title: 'ZiAgent',
        debugShowCheckedModeBanner: false,
        locale: const Locale('zh', 'CN'),
        supportedLocales: const [Locale('zh', 'CN'), Locale('en', 'US')],
        pageRouteBuilder: <T>(RouteSettings settings, WidgetBuilder builder) =>
            PageRouteBuilder<T>(
              settings: settings,
              transitionDuration: Duration.zero,
              reverseTransitionDuration: Duration.zero,
              pageBuilder: (context, _, _) => builder(context),
            ),
        builder: (context, child) => Directionality(
          textDirection: TextDirection.ltr,
          child: DefaultSelectionStyle(
            selectionColor: p.brandSoft,
            cursorColor: p.brand,
            child: DefaultTextStyle(
              style: TextStyle(
                fontSize: 14,
                color: p.fg,
                decoration: TextDecoration.none,
              ),
              child: child ?? const _ZiMobileHomeShell(),
            ),
          ),
        ),
        home: const _ZiMobileHomeShell(),
      ),
    );
  }
}

class _ZiMobileHomeShell extends ConsumerStatefulWidget {
  const _ZiMobileHomeShell();

  @override
  ConsumerState<_ZiMobileHomeShell> createState() => _ZiMobileHomeShellState();
}

class _ZiMobileHomeShellState extends ConsumerState<_ZiMobileHomeShell> {
  final ZiMobileBackRegistry _backRegistry = ZiMobileBackRegistry();
  DateTime? _lastExitBackAt;
  ZiMobileResponsive? _cachedR;
  List<Widget>? _cachedPanes;

  void _handleRootBack() {
    if (_backRegistry.dispatchBack()) {
      _lastExitBackAt = null;
      return;
    }
    if (MediaQuery.viewInsetsOf(context).bottom > 0) {
      FocusManager.instance.primaryFocus?.unfocus();
      _lastExitBackAt = null;
      return;
    }
    final st = ref.read(mobileProvider);
    final notifier = ref.read(mobileProvider.notifier);
    if (st.tab != MobileTab.sessions) {
      _lastExitBackAt = null;
      notifier.setTab(MobileTab.sessions);
      return;
    }
    final now = DateTime.now();
    if (_lastExitBackAt != null &&
        now.difference(_lastExitBackAt!) <= const Duration(seconds: 2)) {
      _lastExitBackAt = null;
      unawaited(SystemNavigator.pop());
      return;
    }
    _lastExitBackAt = now;
    notifier.showToast('再按一次退出 ZiAgent Mobile');
  }

  @override
  Widget build(BuildContext context) {
    final shellSlice = ref.watch(
      mobileProvider.select(
        (s) => (
          s.tab,
          s.drawerOpen,
          s.auraIntensity,
          s.glassBoost,
          s.momentsSubTab,
          s.ziAvatarSize,
          s.formFactor,
          s.activeSessionId,
          s.catalog,
          s.hostsVault,
          s.drawerOpen
              ? Object.hashAll([
                  for (final e in s.sessions.entries)
                    Object.hash(e.key, e.value.busy, e.value.error != null, e.value.sessionTitle),
                ])
              : 0,
          s.hapticsEnabled,
          s.hideNavDock,
        ),
      ),
    );
    ZiHaptics.enabled = shellSlice.$12;
    final st = ref.read(mobileProvider);
    final notifier = ref.read(mobileProvider.notifier);
    final size = MediaQuery.sizeOf(context);
    final r = ZiMobileResponsive.fromSize(size, baseAvatarSize: shellSlice.$6);
    final padTop = MediaQuery.paddingOf(context).top;
    final nextFactor = r.isSplit ? 'tablet' : 'phone';
    if (shellSlice.$7 != nextFactor) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) notifier.setFormFactor(nextFactor);
      });
    }
    if (_cachedR != r || _cachedPanes == null) {
      _cachedR = r;
      _cachedPanes = [
        ZiViewSessions(responsive: r),
        ZiViewHome(responsive: r),
        ZiViewMoments(responsive: r),
        ZiViewSettings(responsive: r),
      ];
    }

    return ZiBackScope(
      registry: _backRegistry,
      child: PopScope(
        canPop: false,
        onPopInvokedWithResult: (didPop, _) {
          if (!didPop) _handleRootBack();
        },
        child: Stack(
          children: [
            ZiMobilePerspectiveShell(
              state: st,
              responsive: r,
              panes: _cachedPanes!,
              onSelectTab: notifier.setTab,
              onToggleDrawer: notifier.setDrawerOpen,
              onSelectSession: (sid) => unawaited(notifier.selectSession(sid)),
              onOpenSavedSession: (entry) =>
                  unawaited(notifier.openSavedSession(entry)),
              onForkSession: ({open, saved}) =>
                  unawaited(notifier.forkSession(open: open, saved: saved)),
              onCloseSession: (sid) => unawaited(notifier.closeSession(sid)),
              onDeleteSession: (sid) => unawaited(notifier.deleteSession(sid)),
              onDeleteSavedSession: (entry) =>
                  unawaited(notifier.deleteSavedSession(entry)),
              onArchiveSession: ({open, saved}) => unawaited(
                notifier.archiveSession(open: open, saved: saved),
              ),
              onExportSession: ({open, saved}) =>
                  notifier.exportSessionMarkdown(open: open, saved: saved),
              onFetchWorkspaces: notifier.fetchWorkspacesOverview,
              onCreateOrOpenProject: ({
                path,
                parent,
                name,
                createNew = true,
                initGit = true,
                createAgentsMd = true,
              }) =>
                  notifier.createOrOpenProject(
                path: path,
                parent: parent,
                name: name,
                createNew: createNew,
                initGit: initGit,
                createAgentsMd: createAgentsMd,
              ),
              onNewSession: (ws) =>
                  unawaited(notifier.createNewSession(workspace: ws)),
              onSetMomentsSubTab: notifier.setMomentsSubTab,
              onRenameSession: notifier.renameSession,
              onRenameSavedSession: notifier.renameSavedSession,
              onSwitchHost: (hid) => unawaited(notifier.switchHost(hid)),
              onToast: notifier.showToast,
              onDrawerGroupPrefsChanged: notifier.persistDrawerPrefsOnly,
              onOpenBotChat: (scope, name) =>
                  unawaited(notifier.openBotChat(scope, name)),
              onOpenGroupChat: (gid) => unawaited(notifier.openGroupChat(gid)),
              onOpenSettingsSection: notifier.openSettingsSection,
              onConsumeDrawerTabRequest: notifier.consumeDrawerTabRequest,
            ),
            Positioned(
              top: padTop + 14,
              left: 24,
              right: 24,
              child: const _MobileToastOverlay(),
            ),
          ],
        ),
      ),
    );
  }
}

class _MobileToastOverlay extends ConsumerWidget {
  const _MobileToastOverlay();

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final slice = ref.watch(mobileProvider.select((s) => s.toastMessage));
    return ZiAnimatedToast(
      message: slice,
      palette: ZiMobilePalette.white,
    );
  }
}
