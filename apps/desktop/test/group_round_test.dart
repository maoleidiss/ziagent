import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:ziagent_desktop/protocol/models.dart';
import 'package:ziagent_desktop/state/workbench_state.dart';
import 'package:ziagent_desktop/theme/design_tokens.g.dart';
import 'package:ziagent_desktop/theme/zi_theme.dart';
import 'package:ziagent_desktop/widgets/group_create_modal.dart';
import 'package:ziagent_desktop/widgets/group_round_input.dart';
import 'package:ziagent_desktop/widgets/zi_controls.dart';

class _InMemoryWorkbench extends WorkbenchNotifier {
  _InMemoryWorkbench(this.initial);
  final WorkbenchState initial;
  @override
  WorkbenchState build() => initial;
}

Widget _app(Widget child) => WidgetsApp(
  color: ZiDesignPalette.ice.paper,
  builder: (_, _) => Overlay(initialEntries: [OverlayEntry(builder: (_) => Center(child: child))]),
);

void main() {
  const lead = BotRefView(name: 'lead');
  const group = GroupRecordView(id: 'g', name: 'test', members: [lead, BotRefView(name: 'peer')], coordinator: lead);

  test('missing limits default to 999, explicit settings and group records survive', () {
    expect(const BotGlobalSettingsView().defaultGroupRoundLimit, 999);
    expect(group.autoRoundLimit, 999);
    expect(BotGlobalSettingsView.fromMap({}).defaultGroupRoundLimit, 999);
    expect(GroupRecordView.fromMap({}).autoRoundLimit, 999);
    for (final n in [2, 8, 32, 77, 999]) {
      expect(BotGlobalSettingsView.fromMap({'default_group_round_limit': n}).defaultGroupRoundLimit, n);
      expect(GroupRecordView.fromMap({'auto_round_limit': n}).autoRoundLimit, n);
      expect(parseGroupRoundLimit('$n'), n);
    }
    for (final input in ['', ' ', '-1', '1', '1000', '2.3', '0xff', '8k']) {
      expect(parseGroupRoundLimit(input), isNull, reason: input);
    }
  });

  testWidgets('global limit: invalid values never submit and valid edits save explicitly', (tester) async {
    final saved = <int>[];
    await tester.pumpWidget(_app(ZiGroupRoundInput(initialValue: 32, palette: ZiDesignPalette.ice, en: true, onSave: saved.add)));
    final field = find.byType(EditableText);
    await tester.enterText(field, '1000');
    await tester.pump();
    expect(find.text('Enter an integer from 2 to 999'), findsOneWidget);
    expect(tester.widget<ZiButton>(find.byType(ZiButton)).enabled, isFalse);
    await tester.testTextInput.receiveAction(TextInputAction.done);
    expect(saved, isEmpty);
    await tester.enterText(field, '77');
    await tester.pump();
    expect(saved, isEmpty);
    await tester.testTextInput.receiveAction(TextInputAction.done);
    expect(saved, [77]);
    await tester.enterText(field, '999');
    await tester.pump();
    await tester.tap(find.text('Save'));
    expect(saved, [77, 999]);
  });

  for (final edit in [false, true]) {
    testWidgets('${edit ? 'edit' : 'create'}: loads the right limit, blocks invalid changes', (tester) async {
      final record = GroupRecordView.fromMap({...group.toJson(), 'auto_round_limit': 42});
      final wb = WorkbenchState(
        bots: const [BotSummaryView(name: 'lead', scope: 'global'), BotSummaryView(name: 'peer', scope: 'global')],
        botSettings: const BotGlobalSettingsView(defaultGroupRoundLimit: 75),
        groupModalEditId: edit ? record.id : null,
        groups: [GroupSummaryView(group: record)],
      );
      await tester.pumpWidget(ProviderScope(overrides: [workbenchProvider.overrideWith(() => _InMemoryWorkbench(wb))],
        child: _app(const ZiGroupCreateModal(palette: ZiDesignPalette.ice, prefs: ZiThemePrefs(language: 'zh')))));
      final field = find.descendant(of: find.byType(ZiGroupRoundInput), matching: find.byType(EditableText));
      expect(tester.widget<EditableText>(field).controller.text, edit ? '42' : '75');
      bool enabled() => tester.widget<ZiButton>(find.widgetWithText(ZiButton, edit ? '保存群设置' : '创建群聊')).enabled;
      expect(enabled(), isTrue);
      await tester.enterText(field, '2.5');
      await tester.pump();
      expect(find.text('请输入 2–999 的整数'), findsOneWidget);
      expect(enabled(), isFalse);
      await tester.enterText(field, '2');
      await tester.pump();
      expect(enabled(), isTrue);
    });
  }
}
