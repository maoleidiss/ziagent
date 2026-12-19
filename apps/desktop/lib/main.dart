import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import 'l10n/strings.g.dart';
import 'platform/window_bridge.dart';
import 'services/desktop_logger.dart';
import 'state/workbench_state.dart';
import 'theme/icons.g.dart';
import 'theme/zi_theme.dart';
import 'widgets/selectable_area.dart';
import 'widgets/workbench_shell.dart';

Future<void> main(List<String> args) async {
  runZonedGuarded(
    () {
      WidgetsFlutterBinding.ensureInitialized();
      // 全局兜底：任何子树构建抛错时用温和占位替换该子树，绝不再用 release 默认的
      // 纯灰 ErrorWidget 整片盖住内容区（2026-12-12 多次灰屏的最终呈现形式）。
      // 错误本身仍经 FlutterError.onError 记录到桌面日志，这里只换呈现。
      ErrorWidget.builder = (FlutterErrorDetails details) => const ZiErrorPlaceholder();
      DesktopLogger.installGlobalHooks();
      // 低内存 SwiftShader 基线：收敛 Dart 图片缓存与 Skia 软光栅资源预算（主窗 16 MB / 副窗 12 MB）。
      PaintingBinding.instance.imageCache.maximumSizeBytes = 12 * 1024 * 1024;
      PaintingBinding.instance.imageCache.maximumSize = 48;
      unawaited(ZiWindowBridge.init(args));
      runApp(const ProviderScope(child: ZiAgentDesktopApp()));
    },
    (Object err, StackTrace st) {
      DesktopLogger.error('zone', 'Uncaught zone error', err, st);
    },
  );
}

/// 统一处理 `Ctrl + 滚轮` 全局缩放，利用原始事件去重防止在嵌套监听器间重复触发。
abstract final class ZiZoomDispatcher {
  static PointerEvent? _lastSignal;

  static void applyZoom(WidgetRef ref, {double? delta, bool reset = false}) {
    final prefsNotifier = ref.read(themePrefsProvider.notifier);
    final changed = reset
        ? prefsNotifier.resetFontScale()
        : prefsNotifier.adjustFontScale(delta ?? 0.0);
    if (changed) {
      final prefs = ref.read(themePrefsProvider);
      ref.read(workbenchProvider.notifier).showToast(
            reset
                ? ZiStrings.tr(prefs.language, 'general.fontScale.resetToast')
                : ZiStrings.tr(prefs.language, 'general.fontScale.toast', {
                    'pct': (prefs.fontScale * 100).round(),
                  }),
          );
    }
  }

  static void handlePointerSignal(PointerSignalEvent event, WidgetRef ref) {
    if (event is! PointerScrollEvent) return;
    if (!HardwareKeyboard.instance.isControlPressed) return;
    if (event.scrollDelta.dy.abs() < 0.5) return;
    final raw = event.original ?? event;
    if (identical(raw, _lastSignal)) return;
    _lastSignal = raw;
    applyZoom(ref, delta: event.scrollDelta.dy < 0 ? 0.05 : -0.05);
  }
}

class _ZiCtrlZoomScrollPhysics extends ScrollPhysics {
  const _ZiCtrlZoomScrollPhysics({super.parent});

  @override
  _ZiCtrlZoomScrollPhysics applyTo(ScrollPhysics? ancestor) =>
      _ZiCtrlZoomScrollPhysics(parent: buildParent(ancestor));

  @override
  bool shouldAcceptUserOffset(ScrollMetrics position) {
    if (HardwareKeyboard.instance.isControlPressed) return false;
    return super.shouldAcceptUserOffset(position);
  }
}

class _ZiCtrlZoomScrollBehavior extends ScrollBehavior {
  const _ZiCtrlZoomScrollBehavior();

  @override
  ScrollPhysics getScrollPhysics(BuildContext context) =>
      _ZiCtrlZoomScrollPhysics(parent: super.getScrollPhysics(context));

  @override
  Widget buildScrollbar(
    BuildContext context,
    Widget child,
    ScrollableDetails details,
  ) => child;
}

/// 构建异常时的局部降级占位：只占出错子树的范围，纸面底色 + 提示文字，
/// 不再是无边框纯灰方块。主题色板不可达时回退浅色默认值。
class ZiErrorPlaceholder extends StatelessWidget {
  const ZiErrorPlaceholder({super.key});

  @override
  Widget build(BuildContext context) {
    final resolved = ZiDesktopThemeScope.resolve(context);
    final p = resolved.palette;
    final en = resolved.language.startsWith('en');
    return ConstrainedBox(
      constraints: const BoxConstraints(minWidth: 120, minHeight: 72),
      child: ColoredBox(
        color: p.paper,
        child: Center(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              ZiIcon('alert', size: 22, color: p.muted),
              const SizedBox(height: 8),
              Text(
                en ? 'This area failed to load' : '此区域显示异常',
                style: TextStyle(fontSize: 12, color: p.muted),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

class ZiAgentDesktopApp extends ConsumerWidget {
  const ZiAgentDesktopApp({super.key});

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final prefs = ref.watch(themePrefsProvider);
    final palette = prefs.resolvePalette();
    final scale = prefs.effectiveRenderScale;

    final appLocale = ZiTypography.appLocale(prefs.language);

    return WidgetsApp(
      color: palette.brand,
      title: 'ZiAgent',
      locale: appLocale,
      supportedLocales: const [Locale('zh', 'CN'), Locale('en', 'US')],
      pageRouteBuilder: <T>(RouteSettings settings, WidgetBuilder builder) =>
          PageRouteBuilder<T>(
            settings: settings,
            transitionDuration: Duration.zero,
            reverseTransitionDuration: Duration.zero,
            pageBuilder: (context, _, _) => builder(context),
          ),
      builder: (context, child) {
        final content = Directionality(
          textDirection: TextDirection.ltr,
          child: ZiDesktopThemeScope(
            palette: palette,
            language: prefs.language,
            onToast: (msg) => ref.read(workbenchProvider.notifier).showToast(msg),
            child: DefaultSelectionStyle(
              selectionColor: ziSelectionColor(palette),
              cursorColor: palette.brand,
              child: DefaultTextStyle(
                style: ZiTypography.ui(
                  fontSize: 14,
                  height: 1.55,
                  color: palette.ink,
                  lang: prefs.language,
                ),
                child: ScrollConfiguration(
                  behavior: const _ZiCtrlZoomScrollBehavior(),
                  child: child ?? const ZiWorkbenchShell(),
                ),
              ),
            ),
          ),
        );

        final scaled = (scale - 1.0).abs() < 0.001
            ? content
            : LayoutBuilder(
                builder: (context, constraints) {
                  final mq = MediaQuery.of(context);
                  final rawW = constraints.maxWidth.isFinite
                      ? constraints.maxWidth
                      : mq.size.width;
                  final rawH = constraints.maxHeight.isFinite
                      ? constraints.maxHeight
                      : mq.size.height;
                  final scaledW = math.max(1.0, rawW / scale);
                  final scaledH = math.max(1.0, rawH / scale);
                  return ClipRect(
                    child: Transform.scale(
                      scale: scale,
                      alignment: Alignment.topLeft,
                      child: OverflowBox(
                        alignment: Alignment.topLeft,
                        minWidth: scaledW,
                        maxWidth: scaledW,
                        minHeight: scaledH,
                        maxHeight: scaledH,
                        child: MediaQuery(
                          data: mq.copyWith(
                            size: Size(scaledW, scaledH),
                            devicePixelRatio: mq.devicePixelRatio * scale,
                            padding: mq.padding / scale,
                            viewPadding: mq.viewPadding / scale,
                            viewInsets: mq.viewInsets / scale,
                          ),
                          child: content,
                        ),
                      ),
                    ),
                  );
                },
              );

        return Listener(
          behavior: HitTestBehavior.translucent,
          onPointerSignal: (event) => ZiZoomDispatcher.handlePointerSignal(event, ref),
          child: scaled,
        );
      },
      home: const ZiWorkbenchShell(),
    );
  }
}
