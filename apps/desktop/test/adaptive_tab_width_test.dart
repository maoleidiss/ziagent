import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:ziagent_desktop/widgets/adaptive_tab_width.dart';

void main() {
  List<double> widths(List<double> natural, double space, {bool scroll = false, double min = 96}) =>
      ziAdaptiveTabWidths(naturalWidths: natural, availableWidth: space, minWidth: min, maxWidth: 210, allowMinOverflow: scroll);

  for (final (label, natural, space, scroll, expected) in const <(String, List<double>, double, bool, List<double>)>[
    ('clamp both ends', [40, 500], 2000, false, [96, 210]),
    ('ample space', [120, 150, 96], 1000, false, [120, 150, 96]),
    ('equal squeeze', [300, 300], 300, false, [150, 150]),
    ('scrollable overflow', [200, 200], 100, true, [200, 200]),
    ('non-scrollable fallback', [200, 200], 100, false, [50, 50]),
    ('empty strip', [], 100, false, []),
    ('unbounded', [120], double.infinity, false, [120]),
  ]) {
    test('tab allocation: $label', () {
      expect(widths(natural, space, scroll: scroll), orderedEquals(expected.map((w) => closeTo(w, 0.001))));
    });
  }

  test('longer titles keep more of the remaining space under squeeze', () {
    final result = widths([210, 120], 264);
    expect(result[0], greaterThan(result[1]));
    expect(result[0] + result[1], closeTo(264, 0.001));
    expect(result[1], greaterThanOrEqualTo(96));
  });

  test('minimum adapts to available width without hiding ten tabs', () {
    double min(double space, [int count = 10]) => ziEffectiveTabMinWidth(minWidth: 96, availableWidth: space, tabCount: count);
    expect([min(2000), min(100, 0), min(double.infinity), min(700), min(400)], [96, 96, 96, 70, 48]);
    final result = widths(List.filled(10, 200), 700, scroll: true, min: min(700));
    expect(result, hasLength(10));
    expect(result, everyElement(closeTo(70, 0.001)));
    expect(result.reduce((a, b) => a + b), closeTo(700, 0.001));
  });

  test('title measurement respects real text width', () {
    const style = TextStyle(fontSize: 11.6, fontWeight: FontWeight.w600);
    double measure(String text) => ziMeasureTabTextWidth(text, style, TextScaler.noScaling);
    expect(measure('你好'), greaterThan(0));
    expect(measure('你好问候开场啊'), greaterThan(measure('你好')));
    expect(measure(''), 0);
  });
}
