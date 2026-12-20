import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:ziagent_desktop/l10n/strings.g.dart';
import 'package:ziagent_desktop/theme/zi_theme.dart';
import 'package:ziagent_desktop/widgets/settings_overlay.dart';
import 'package:ziagent_desktop/state/workbench_state.dart';

class _GuideWorkbench extends WorkbenchNotifier {
  @override
  WorkbenchState build() => const WorkbenchState(
    connected: true, settingsOpen: true, modelGuide: true, settingsSection: 'models',
  );
}

void main() {
  testWidgets('First launch displays the add form and skip returns to chat', (tester) async {
    tester.view.physicalSize = const Size(1280, 1050);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    const prefs = ZiThemePrefs();
    final container = ProviderContainer(overrides: [workbenchProvider.overrideWith(_GuideWorkbench.new)]);
    addTearDown(container.dispose);
    await tester.pumpWidget(UncontrolledProviderScope(container: container, child: WidgetsApp(
      color: const Color(0xff000000),
      builder: (_, _) => ZiSettingsView(palette: prefs.resolvePalette(), prefs: prefs),
    )));
    await tester.pump(const Duration(milliseconds: 400));
    expect(find.text(ZiStrings.tr(prefs.language, 'models.providers.addTitle')), findsOneWidget);
    await tester.tap(find.text(ZiStrings.tr(prefs.language, 'guide.skip')));
    await tester.pump();
    expect(container.read(workbenchProvider).settingsOpen, isFalse);
    expect(container.read(workbenchProvider).modelGuide, isFalse);
    await tester.pumpWidget(const SizedBox());
  });
  const fresh = WorkbenchState(connected: true);
  test('Only an empty normal first launch offers model setup', () {
    expect(fresh.canOfferModelGuide(seen: false, targeted: false), isTrue);
    expect(fresh.canOfferModelGuide(seen: true, targeted: false), isFalse);
    expect(fresh.canOfferModelGuide(seen: false, targeted: true), isFalse);
    for (final state in [
      fresh.copyWith(defaultModel: 'existing'),
      fresh.copyWith(activeBackendId: 'wsl'),
      fresh.copyWith(settingsOpen: true),
      fresh.copyWith(connected: false),
      fresh.copyWith(searchVisible: true),
    ]) {
      expect(state.canOfferModelGuide(seen: false, targeted: false), isFalse);
    }
  });

  test('Model updates keep the guide, skipping or navigating away ends it', () {
    final shown = fresh.copyWith(settingsOpen: true, settingsSection: 'models', modelGuide: true);
    expect(shown.copyWith(adminLoading: true).modelGuide, isTrue);
    expect(shown.copyWith(settingsOpen: false).copyWith(settingsOpen: true).modelGuide, isFalse);
    expect(shown.copyWith(settingsSection: 'general').modelGuide, isFalse);
  });
}
