import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:webview_windows/webview_windows.dart';
import 'package:ziagent_desktop/platform/window_bridge.dart';
import 'package:ziagent_desktop/state/workbench_state.dart';
import 'package:ziagent_desktop/theme/zi_theme.dart';
import 'package:ziagent_desktop/widgets/preview_views.dart';

class _Theme extends ThemePrefsNotifier {
  @override
  ZiThemePrefs build() => const ZiThemePrefs(language: 'en');
}

class _Workbench extends WorkbenchNotifier {
  @override
  WorkbenchState build() => const WorkbenchState();

  int starts = 0;
  final stops = <String?>[];
  @override
  Future<void> previewServeStop([String? root]) async => stops.add(root);

  final server = Completer<({String baseUrl, String root})?>();

  @override
  Future<({String baseUrl, String root})?> previewServeStart(String root) {
    starts++;
    return server.future;
  }
}

const _url = 'https://example.org/play';
const _open = 'Open in Default Browser';
const _webChannel = 'io.jns.webview.win';

Widget _view(_Workbench wb, {String url = _url, String? path, bool hidden = false}) {
  final tab = PreviewTabState(id: '1', tab: PreviewTabKind.browser, browserUrl: url, filePath: path);
  return ProviderScope(
    overrides: [themePrefsProvider.overrideWith(_Theme.new), workbenchProvider.overrideWith(() => wb)],
    child: WidgetsApp(
      color: const Color(0xff000000),
      builder: (context, child) => ZiWebPreviewView(
        preview: PreviewState(tabs: [tab], activeTabId: tab.id),
        palette: const ZiThemePrefs().resolvePalette(),
        occluded: hidden,
      ),
    ),
  );
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final messenger = TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  void mock(String channel, Future<Object?> Function(MethodCall) handler) {
    messenger.setMockMethodCallHandler(MethodChannel(channel), handler);
  }

  // The plugin awaits EventChannel.cancel on the root zone before dispose.
  Future<void> drainDisposal(WidgetTester tester) async {
    await tester.runAsync(() => Future<void>.delayed(Duration.zero));
    await tester.pump();
  }

  test('GPU opt-in requires a separate web or game preview window', () {
    for (final args in [
      ['--gpu-preview'],
      ['--open-preview=browser', '--gpu-preview'],
      ['--new-window', '--open-preview=text', '--gpu-preview'],
    ]) {
      expect(ZiLaunchConfig.parse(args).gpuPreview, isFalse);
    }
    for (final kind in ['browser', 'game']) {
      final args = ['--new-window', '--open-preview=$kind'];
      expect(ZiLaunchConfig.parse(args).isWebPreviewWindow, isTrue);
      expect(ZiLaunchConfig.parse(args).gpuPreview, isFalse);
      expect(ZiLaunchConfig.parse([...args, '--gpu-preview']).gpuPreview, isTrue);
    }
  });

  testWidgets('spawn forwards web and game targets without injecting GPU flags', (tester) async {
    final calls = <Object?>[];
    mock('ziagent/window', (call) async {
      calls.add(call.arguments);
      return true;
    });
    for (final kind in ['browser', 'game']) {
      final args = ['--new-window', '--open-preview=$kind', '--preview-spec=sample.json'];
      expect(await ZiWindowBridge.spawnNewWindow(args, record: false), isTrue);
      expect(calls.last, args);
    }
  }, skip: !Platform.isWindows);

  testWidgets('a stalled server falls back to the local file, without restarting on tab switches', (tester) async {
    final wb = _Workbench();
    final path = File('example game.html').absolute.path;
    Widget local({bool hidden = false}) => _view(wb, url: '', path: path, hidden: hidden);
    String? launched;
    mock('plugins.flutter.io/url_launcher', (call) async {
      launched = call.arguments['url'] as String;
      return true;
    });
    await tester.pumpWidget(local(hidden: true));
    await tester.pump(const Duration(minutes: 1));
    expect(wb.starts, 0);
    await tester.pumpWidget(local());
    await tester.pump();
    expect(wb.starts, 1);
    await tester.pump(const Duration(seconds: 9));
    expect(find.text(_open), findsOneWidget);
    await tester.tap(find.text(_open));
    await tester.pump();
    expect(launched, Uri.file(path).toString());
    wb.server.complete((baseUrl: 'http://localhost:30885', root: File(path).parent.path));
    await tester.pump();
    expect(wb.stops, [File(path).parent.path]);
    await tester.pumpWidget(local(hidden: true));
    await tester.pumpWidget(local());
    await tester.pump(const Duration(minutes: 1));
    expect(wb.starts, 1);
  });

  testWidgets('initialization timeout, late completion and runtime errors do not loop', (tester) async {
    final wb = _Workbench();
    final hung = Completer<Object?>();
    final disposed = <int>[];
    var attempts = 0;
    mock(_webChannel, (call) async {
      if (call.method == 'initializeEnvironment') {
        expect(call.arguments['additionalArguments'], '--disable-gpu');
      } else if (call.method == 'initialize') {
        if (++attempts == 1) return hung.future;
        throw PlatformException(code: 'unsupported_platform');
      } else if (call.method == 'dispose') {
        disposed.add(call.arguments as int);
      }
      return null;
    });
    mock('$_webChannel/12/events', (_) async => null);
    await tester.pumpWidget(_view(wb, hidden: true));
    await tester.pump(const Duration(minutes: 1));
    expect(attempts, 0);
    await tester.pumpWidget(_view(wb));
    await tester.pump();
    expect(attempts, 1);
    await tester.pump(const Duration(seconds: 16));
    expect(find.text('Page failed to load'), findsOneWidget);
    expect(find.text(_open), findsOneWidget);
    hung.complete({'textureId': 12});
    await tester.pumpAndSettle();
    await drainDisposal(tester);
    expect(disposed, [12]);
    await tester.pump(const Duration(minutes: 1));
    expect(attempts, 1);
    await tester.pumpWidget(_view(wb, url: '$_url/2'));
    await tester.pumpAndSettle();
    expect(find.text('Page failed to load'), findsOneWidget);
    await tester.pump(const Duration(minutes: 1));
    expect(attempts, 2);
  });

  testWidgets('navigation completion keeps a working game alive; a later navigation timeout releases it', (
    tester,
  ) async {
    final wb = _Workbench();
    var disposed = 0;
    mock(_webChannel, (call) async {
      if (call.method == 'initialize') return {'textureId': 21};
      if (call.method == 'dispose') disposed++;
      return null;
    });
    mock('$_webChannel/21', (_) async => null);
    mock('$_webChannel/21/events', (_) async => null);
    Future<void> navigation(LoadingState state) async {
      await messenger.handlePlatformMessage(
        '$_webChannel/21/events',
        const StandardMethodCodec().encodeSuccessEnvelope({'type': 'loadingStateChanged', 'value': state.index}),
        null,
      );
      await tester.pump();
    }

    await tester.pumpWidget(_view(wb));
    await tester.pumpAndSettle();
    await navigation(LoadingState.navigationCompleted);
    await tester.pump(const Duration(minutes: 1));
    expect(find.byType(Webview), findsOneWidget);
    expect(disposed, 0);
    await navigation(LoadingState.loading);
    await tester.pump(const Duration(seconds: 16));
    expect(find.text('Page failed to load'), findsOneWidget);
    await tester.pumpAndSettle();
    await drainDisposal(tester);
    expect(disposed, 1);
  });
}
