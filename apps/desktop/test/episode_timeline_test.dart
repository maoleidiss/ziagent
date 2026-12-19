import 'dart:io';
import 'dart:ui' as ui;

import 'package:flutter/widgets.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:ziagent_desktop/protocol/models.dart';
import 'package:ziagent_desktop/state/workbench_state.dart';
import 'package:ziagent_desktop/theme/design_tokens.g.dart';
import 'package:ziagent_desktop/theme/zi_theme.dart';
import 'package:ziagent_desktop/widgets/conversation_pane.dart';
import 'package:ziagent_desktop/widgets/episode_projection.dart';
import 'package:ziagent_desktop/widgets/interaction_mode_rail.dart';
import 'package:ziagent_desktop/widgets/rich_markdown.dart';
import 'package:ziagent_desktop/widgets/selectable_area.dart';
import 'package:ziagent_desktop/widgets/zi_controls.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart' show ZiLineDiffView;

const _ref = ArtifactRef(id: 'summary', mediaType: 'text/plain', bytes: 9300, sha256: 'ab');
const _stage = '先核对时间线的布局和点击区域。\n再检查不同宽度下的文件面板。';
const _answer = '验证已完成，活动和文件可以独立浏览。\n原有对话仍可随时切回。';
final _summary = '时间线应保留每一轮请求的上下文。\n\n${'按实际发生顺序排列活动。' * 220}原文末尾';
final _question = DisplayItem(
  kind: 'user',
  text: '请检查时间线交互，并验证不同窗口宽度下的布局',
  messageId: 'm1',
  sentMs: DateTime(2026, 12, 18, 16, 51).millisecondsSinceEpoch,
);
const _first = DisplayItem(
  kind: 'tool',
  name: 'bash',
  callId: 'c1',
  presentation: ToolPresentationView(action: '运行', summary: '检查桌面端的静态分析结果'),
  arguments: {'command': 'dart analyze lib', 'intent_summary': '检查桌面端的静态分析结果'},
  result: '{"job":{"exit_code":0},"output":"No issues found!"}',
);
const _second = DisplayItem(
  kind: 'tool',
  name: 'bash',
  callId: 'c2',
  presentation: ToolPresentationView(action: '运行', summary: '验证桌面端时间线和历史记录'),
  elapsedMs: 81700,
  arguments: {'command': 'flutter test --no-pub', 'intent_summary': '验证桌面端时间线和历史记录'},
  result: '{"job":{"exit_code":0},"output":"Running timeline tests…\\n[ok] Load message history\\n[ok] Open a single activity\\n[ok] Preserve the selection\\n\\nAll tests passed!"}',
);
const _divider = DisplayItem(kind: 'user', text: '__ZIAGENT_COMPACTED__');
const _change = DisplayItem(
  kind: 'tool',
  name: 'edit',
  callId: 'e1',
  presentation: ToolPresentationView(action: '修改', summary: '调整时间线详情与文件列表间距'),
  result: 'ok',
  arguments: {'intent_summary': '调整时间线详情与文件列表间距'},
  changes: [
    FileDiffView(
      path: 'lib/episode_timeline.dart',
      kind: 'modified',
      added: 17,
      removed: 5,
      hunks: [
        DiffHunkView(
          oldStart: 34,
          oldCount: 1,
          newStart: 34,
          newCount: 1,
          lines: [
            DiffLineView(kind: 'removed', text: 'const gap = 6.0;'),
            DiffLineView(kind: 'added', text: 'const gap = 16.0;'),
          ],
        ),
      ],
    ),
    FileDiffView(path: 'lib/episode_detail.dart', kind: 'created', added: 9, removed: 0),
  ],
);
ZiEpisode _make({int extra = 0}) => buildZiEpisodes(
  ziGroupDisplayTurns([
    _question,
    const DisplayItem(kind: 'assistant', text: _stage, isMilestone: true),
    const DisplayItem(kind: 'reasoning_summary', text: '时间线应保留每一轮请求的上下文。', textArtifact: _ref),
    _first,
    _change,
    _second,
    for (var i = 0; i < extra; i++)
      DisplayItem(kind: 'tool', name: 'read', callId: 'n$i', arguments: {'path': 'lib/view$i.dart'}, result: 'content $i'),
    const DisplayItem(kind: 'assistant', text: _answer),
  ]),
).single;

class _Prefs extends ThemePrefsNotifier {
  @override
  ZiThemePrefs build() => const ZiThemePrefs();
  @override
  void update(ZiThemePrefs Function(ZiThemePrefs) transform) => state = transform(state);
}

class _TestState extends WorkbenchNotifier {
  int reads = 0;
  @override
  WorkbenchState build() => const WorkbenchState();
  @override
  Future<String?> readTimelineText(String sessionId, ArtifactRef ref) async {
    reads++;
    return ref.uri == _ref.uri
        ? _summary
        : ref.id == 'log'
        ? _second.result
        : null;
  }
}

const _capture = String.fromEnvironment('ZI_TIMELINE_SCREENSHOTS');
const _boundary = ValueKey('shot');
Future<void> _snapshot(WidgetTester t, String name) async {
  if (_capture.isEmpty) return;
  await t.runAsync(() async {
    final surface = t.renderObject<RenderRepaintBoundary>(find.byKey(_boundary));
    final image = await surface.toImage(pixelRatio: 1.5);
    final data = (await image.toByteData(format: ui.ImageByteFormat.png))!;
    image.dispose();
    final out = File('$_capture/$name.png');
    await out.parent.create(recursive: true);
    await out.writeAsBytes(data.buffer.asUint8List());
  });
}

Future<_TestState> _mount(WidgetTester t, ZiEpisode ep, {double width = 1240, double scale = 1, double cap = 330}) async {
  t.view.devicePixelRatio = 1;
  t.view.physicalSize = Size(width, 1300);
  addTearDown(t.view.resetPhysicalSize);
  addTearDown(t.view.resetDevicePixelRatio);
  final fake = _TestState();
  var selected = const ZiEpisodeSelection();
  var open = true;
  const p = ZiDesignPalette.ice;
  await t.pumpWidget(
    ProviderScope(
      overrides: [workbenchProvider.overrideWith(() => fake)],
      child: WidgetsApp(
        color: ZiDesignPalette.ice.paper,
        pageRouteBuilder: <T>(settings, builder) =>
            PageRouteBuilder<T>(settings: settings, pageBuilder: (context, _, _) => builder(context)),
        home: ZiDesktopThemeScope(
          palette: p,
          language: 'zh-CN',
          child: MediaQuery(
            data: MediaQueryData(textScaler: TextScaler.linear(scale)),
            child: Align(
              alignment: Alignment.topLeft,
              child: RepaintBoundary(
                key: _boundary,
                child: ColoredBox(
                  color: p.paper,
                  child: Padding(
                    padding: const EdgeInsets.all(14),
                    child: DefaultTextStyle(
                      style: ZiTypography.ui(fontSize: 14, color: p.ink),
                      child: StatefulBuilder(
                        builder: (_, update) => ZiEpisodeTimelineNode(
                          episode: ep,
                          isFirst: true,
                          isLast: true,
                          sessionId: 's',
                          palette: p,
                          prefs: const ZiThemePrefs(chatViewMode: 'timeline'),
                          heightLimit: cap,
                          expanded: open,
                          selection: selected,
                          onToggle: () => update(() => open = !open),
                          onSelect: (next) => update(() => selected = next),
                          onOpenAgentOverlay: (_, _) {},
                        ),
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    ),
  );
  await t.pumpAndSettle();
  return fake;
}

Finder _row(String key) => find.byKey(ValueKey('activity-$key'));
Finder _button(String icon) => find.byWidgetPredicate((w) => w is ZiIconButton && w.icon == icon);
Future<void> _tap(WidgetTester t, Finder f) async {
  await t.tap(f);
  await t.pumpAndSettle();
  expect(t.takeException(), isNull);
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  if (_capture.isNotEmpty && Platform.isWindows) {
    setUpAll(() async {
      for (final font in {
        'Segoe UI Variable Text': 'msyh.ttc',
        'Microsoft YaHei UI': 'msyh.ttc',
        'Cascadia Mono': 'consola.ttf',
      }.entries) {
        final file = File('${Platform.environment['WINDIR']}/Fonts/${font.value}');
        final loader = FontLoader(font.key)..addFont(Future.value(ByteData.sublistView(file.readAsBytesSync())));
        await loader.load();
      }
    });
  }
  testWidgets('right rail defaults to classic and both clicks round-trip through preferences', (t) async {
    await t.pumpWidget(
      ProviderScope(
        overrides: [themePrefsProvider.overrideWith(_Prefs.new)],
        child: WidgetsApp(
          color: ZiDesignPalette.ice.paper,
          pageRouteBuilder: <T>(settings, builder) =>
              PageRouteBuilder<T>(settings: settings, pageBuilder: (context, _, _) => builder(context)),
          home: Consumer(
            builder: (_, ref, _) => ZiInteractionModeRail(palette: ZiDesignPalette.ice, prefs: ref.watch(themePrefsProvider)),
          ),
        ),
      ),
    );
    ZiThemePrefs current() => t.widget<ZiInteractionModeRail>(find.byType(ZiInteractionModeRail)).prefs;
    expect(current().chatViewMode, 'classic');
    await _tap(t, find.bySemanticsLabel('时间线模式'));
    expect(ZiThemePrefs.fromJsonMap(current().toJsonMap()).chatViewMode, 'timeline');
    await _tap(t, find.bySemanticsLabel('传统模式'));
    expect(current().chatViewMode, 'classic');
  });
  testWidgets('on-demand result replaces the clipped preview and does not leak when switching steps', (t) async {
    final ep = buildZiEpisodes(
      ziGroupDisplayTurns([
        _question,
        const DisplayItem(
          kind: 'tool',
          name: 'bash',
          callId: 'old',
          textArtifact: ArtifactRef(id: 'log', mediaType: 'text/plain', bytes: 9340, sha256: 'ef'),
          result: 'clipped…',
        ),
        _first,
      ]),
    ).single;
    final state = await _mount(t, ep);
    expect(state.reads, 0);
    await _tap(t, _row('tool:old:0'));
    expect(state.reads, 1);
    expect(find.textContaining('All tests passed!'), findsOneWidget);
    expect(find.textContaining('clipped'), findsNothing);
    await _tap(t, _row('tool:c1:0'));
    expect(find.text('No issues found!'), findsOneWidget);
    expect(find.textContaining('All tests passed!'), findsNothing);
  });
  testWidgets('avatar opens the multiline prompt without collapsing its activity list', (t) async {
    const prompt = '请检查时间线\n对照原始布局，不要分组';
    final ep = buildZiEpisodes(ziGroupDisplayTurns([const DisplayItem(kind: 'user', text: prompt), _first])).single;
    await _mount(t, ep);
    expect(find.text('请检查时间线'), findsOneWidget);
    expect(find.text(prompt), findsNothing);
    await _tap(t, find.byKey(ValueKey('message-${ep.id}')));
    expect(find.text(prompt), findsOneWidget);
    expect(_row('tool:c1:0'), findsOneWidget);
    await _tap(t, _button('close'));
    expect(find.text(prompt), findsNothing);
  });
  test('timestamps and lazy text survive the wire, missing legacy fields remain absent', () {
    expect(DisplayItem.fromMap(_question.toJson()).sentMs, _question.sentMs);
    final item = ziEpisodeEvents(_make())[1].item;
    expect(DisplayItem.fromMap(item.toJson()).textArtifact?.uri, _ref.uri);
    expect(DisplayItem.fromMap({'kind': 'user'}).sentMs, isNull);
    expect(DisplayItem.fromMap({'kind': 'assistant'}).textArtifact, isNull);
  });
  test('compaction within one request preserves order, between requests does not take a number', () {
    final eps = buildZiEpisodes(
      ziGroupDisplayTurns([_question, _first, _divider, _second, _divider, const DisplayItem(kind: 'user', text: 'next')]),
    );
    expect(eps.map((e) => e.kind), ['episode', 'divider', 'episode']);
    expect(eps.last.index, 1);
    expect(ziEpisodeEvents(eps.first).map((e) => e.id), ['tool:c1:0', 'divider:0', 'tool:c2:0']);
  });
  test('history, repeated tool names and live calls merge by identity, not batch', () {
    const live = DisplayItem(kind: 'tool', name: 'bash', callId: 'new');
    final events = ziEpisodeEvents(_make(), active: [_first, live], planning: [live], partialThought: 'more', partialText: 'now');
    expect(events.map((e) => e.id), [
      'assistant:0',
      'reasoning_summary:0',
      'tool:c1:0',
      'tool:e1:0',
      'tool:c2:0',
      'assistant:1',
      'reasoning_summary:1',
      'assistant:2',
      'tool:new:0',
    ]);
    expect(events[2].live, isFalse);
    expect(events.last.live, isTrue);
  });
  testWidgets('real click switches only one command, file diff takes two columns and close restores it', (t) async {
    final fake = await _mount(t, _make());
    expect(t.getTopLeft(find.text('16:51')).dx, lessThan(t.getTopLeft(find.text(_question.text)).dx));
    final step = _row('tool:c2:0');
    final before = t.getRect(step);
    expect(find.text('No issues found!'), findsNothing);
    await _tap(t, _row('tool:c1:0'));
    expect(find.text('No issues found!'), findsOneWidget);
    await _tap(t, step);
    expect(find.text('No issues found!'), findsNothing);
    expect(find.textContaining('All tests passed!'), findsOneWidget);
    expect(find.textContaining('exit 0'), findsOneWidget);
    expect(t.getRect(step), before);
    expect(_button('copy'), findsOneWidget);
    await _snapshot(t, 'command');
    await _tap(t, find.text('episode_timeline.dart'));
    expect(step, findsNothing);
    expect(find.textContaining('All tests passed!'), findsNothing);
    expect(t.getSize(find.byType(ZiLineDiffView)).width, greaterThan(before.width * 1.7));
    await _snapshot(t, 'file');
    await _tap(t, _button('close'));
    expect(find.textContaining('All tests passed!'), findsOneWidget);
    await _tap(t, step);
    expect(_button('close'), findsNothing);
    expect(fake.reads, 0);
  });
  testWidgets('stage, public summary and final answer preserve full content and stay single-line in index', (t) async {
    final ep = _make();
    final fake = await _mount(t, ep);
    final thought = _row('reasoning_summary:0');
    final before = t.getRect(thought);
    String text() => t.widget<ZiRichMarkdown>(find.byType(ZiRichMarkdown)).data;
    await _tap(t, _row('assistant:0'));
    expect(text(), _stage);
    await _snapshot(t, 'stage');
    await _tap(t, thought);
    expect(fake.reads, 1);
    expect(text(), _summary);
    expect(t.getRect(thought), before);
    await _tap(t, _row('assistant:1'));
    expect(text(), _answer);
    await _tap(t, find.byKey(ValueKey('head-${ep.id}')));
    expect(thought, findsNothing);
    await _tap(t, find.text(_question.text));
    expect(text(), _answer);
  });
  testWidgets('long activity list scrolls locally, file return keeps the selected position', (t) async {
    await _mount(t, _make(extra: 65), cap: 238);
    final first = _row('assistant:0');
    final header = t.getRect(find.text(_question.text));
    final list = find.ancestor(of: first, matching: find.byType(ListView)).first;
    expect(t.getSize(list).height, 238);
    final last = _row('assistant:1');
    expect(last, findsNothing);
    await t.drag(list, const Offset(0, -3000));
    await t.pumpAndSettle();
    expect(t.getRect(find.text(_question.text)), header);
    await _tap(t, last);
    await _tap(t, find.text('episode_timeline.dart'));
    await _tap(t, _button('close'));
    expect(last.hitTestable(), findsOneWidget);
    await _snapshot(t, 'scroll');
  });
  for (final width in [1030.0, 795.0, 428.0, 324.0]) {
    testWidgets('width $width reflows without overflowing or hiding the selected command', (t) async {
      await _mount(t, _make(), width: width, scale: 1.25);
      await _tap(t, _row('tool:c2:0'));
      expect(find.textContaining('All tests passed!'), findsOneWidget);
      if (width == 1030) {
        expect(
          t.getTopLeft(find.text('episode_timeline.dart')).dx,
          greaterThan(t.getTopLeft(find.textContaining('All tests passed!')).dx),
        );
      }
      await _snapshot(t, 'w${width.toInt()}');
      await _tap(t, find.text('episode_timeline.dart'));
      await _tap(t, _button('close'));
      expect(find.textContaining('All tests passed!'), findsOneWidget);
      await _tap(t, _button('close'));
      expect(_row('tool:c2:0'), findsOneWidget);
    });
  }
}
