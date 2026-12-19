import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:ziagent_desktop/widgets/adaptive_tab_width.dart';

void main() {
  group('ziAdaptiveTabWidths', () {
    test('short titles clamp to min, long titles clamp to max', () {
      final widths = ziAdaptiveTabWidths(
        naturalWidths: const [40, 500],
        availableWidth: 2000,
        minWidth: 96,
        maxWidth: 210,
      );
      expect(widths, [96.0, 210.0]);
    });

    test('fits content width when space is ample', () {
      final widths = ziAdaptiveTabWidths(
        naturalWidths: const [120, 150, 96],
        availableWidth: 1000,
        minWidth: 96,
        maxWidth: 210,
      );
      expect(widths, [120.0, 150.0, 96.0]);
    });

    test('shrinks proportionally above min when space is tight', () {
      final widths = ziAdaptiveTabWidths(
        naturalWidths: const [300, 300],
        availableWidth: 300,
        minWidth: 96,
        maxWidth: 210,
      );
      // desired [210, 210] -> 等比收缩到总宽 300, 每枚 150。
      expect(widths.length, 2);
      expect(widths[0], closeTo(150, 0.001));
      expect(widths[1], closeTo(150, 0.001));
      expect(widths[0] + widths[1], closeTo(300, 0.001));
    });

    test('longer titles keep wider tabs under squeeze', () {
      final widths = ziAdaptiveTabWidths(
        naturalWidths: const [210, 120],
        availableWidth: 264,
        minWidth: 96,
        maxWidth: 210,
      );
      expect(widths[0], greaterThan(widths[1]));
      expect(widths[0] + widths[1], closeTo(264, 0.001));
      expect(widths[1], greaterThanOrEqualTo(96));
    });

    test('scrollable bars keep desired widths beyond available', () {
      final widths = ziAdaptiveTabWidths(
        naturalWidths: const [200, 200],
        availableWidth: 100,
        minWidth: 96,
        maxWidth: 210,
        allowMinOverflow: true,
      );
      expect(widths, [200.0, 200.0]);
    });

    test('non-scrollable bars scale down as last resort', () {
      final widths = ziAdaptiveTabWidths(
        naturalWidths: const [200, 200],
        availableWidth: 100,
        minWidth: 96,
        maxWidth: 210,
      );
      expect(widths, [50.0, 50.0]);
    });

    test('empty and unbounded cases', () {
      expect(
        ziAdaptiveTabWidths(naturalWidths: const [], availableWidth: 100, minWidth: 96, maxWidth: 210),
        isEmpty,
      );
      expect(
        ziAdaptiveTabWidths(
          naturalWidths: const [120],
          availableWidth: double.infinity,
          minWidth: 96,
          maxWidth: 210,
        ),
        [120.0],
      );
    });
  });

  group('ziEffectiveTabMinWidth', () {
    test('ample width keeps the nominal minimum', () {
      expect(ziEffectiveTabMinWidth(minWidth: 96, availableWidth: 2000, tabCount: 10), 96.0);
      expect(ziEffectiveTabMinWidth(minWidth: 96, availableWidth: 100, tabCount: 0), 96.0);
      expect(ziEffectiveTabMinWidth(minWidth: 96, availableWidth: double.infinity, tabCount: 10), 96.0);
    });

    test('tight width drops the minimum to available/n (equal split, floor 48)', () {
      expect(ziEffectiveTabMinWidth(minWidth: 96, availableWidth: 700, tabCount: 10), 70.0);
      expect(ziEffectiveTabMinWidth(minWidth: 96, availableWidth: 400, tabCount: 10), 48.0);
    });

    test('tight bars divide the full width equally instead of scrolling tabs away', () {
      const naturals = [200.0, 200.0, 200.0, 200.0, 200.0, 200.0, 200.0, 200.0, 200.0, 200.0];
      final effMin = ziEffectiveTabMinWidth(minWidth: 96, availableWidth: 700, tabCount: naturals.length);
      final widths = ziAdaptiveTabWidths(
        naturalWidths: naturals,
        availableWidth: 700,
        minWidth: effMin,
        maxWidth: 210,
        allowMinOverflow: true,
      );
      expect(widths.length, 10);
      expect(widths.every((w) => (w - 70.0).abs() < 0.001), isTrue);
      expect(widths.fold<double>(0, (a, b) => a + b), closeTo(700, 0.001));
    });
  });

  group('ziMeasureTabTextWidth', () {
    const style = TextStyle(fontSize: 11.6, fontWeight: FontWeight.w600);
    test('measures longer titles wider, empty is zero', () {
      final short = ziMeasureTabTextWidth('你好', style, TextScaler.noScaling);
      final long = ziMeasureTabTextWidth('你好问候开场啊', style, TextScaler.noScaling);
      expect(short, greaterThan(0));
      expect(long, greaterThan(short));
      expect(ziMeasureTabTextWidth('', style, TextScaler.noScaling), 0);
    });
  });
}
