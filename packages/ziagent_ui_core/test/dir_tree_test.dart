import 'package:flutter_test/flutter_test.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart';

void main() {
  group('ziParseDirTree', () {
    test('glyph tree with root joins relative paths and annotations', () {
      final nodes = ziParseDirTree('''
proj/
├── src/
│   ├── main.dart
│   └── util.dart  # 工具函数
└── README.md
''', '');
      expect(nodes, isNotNull);
      expect(nodes!.map((n) => n.depth).toList(), [0, 1, 2, 2, 1]);
      expect(nodes.map((n) => n.relPath).toList(), [
        'proj',
        'proj/src',
        'proj/src/main.dart',
        'proj/src/util.dart',
        'proj/README.md',
      ]);
      expect(nodes[3].annotation, '工具函数');
      expect(nodes.map((n) => n.isDir).toList(), [true, true, false, false, false]);
    });

    test('plain indented path list parses by indent depth', () {
      final nodes = ziParseDirTree('''
proj/
  src/
    main.dart
  README.md
''', 'text');
      expect(nodes, isNotNull);
      expect(nodes!.map((n) => n.depth).toList(), [0, 1, 2, 1]);
      expect(nodes[2].relPath, 'proj/src/main.dart');
    });

    test('windows absolute root is preserved in joined paths', () {
      final nodes = ziParseDirTree(r'''
Z:\ZiAgent\proj
├── lib
│   └── main.dart
└── pubspec.yaml
''', '');
      expect(nodes, isNotNull);
      expect(nodes![2].relPath, 'Z:/ZiAgent/proj/lib/main.dart');
    });

    test('real code and plain prose are not treated as trees', () {
      expect(
        ziParseDirTree('void main() {\n  print(1);\n}', 'dart'),
        isNull,
      );
      expect(
        ziParseDirTree('hello world\nfoo bar baz\nsome plain words here', ''),
        isNull,
      );
      expect(ziParseDirTree('only/one.dart\ntwo.dart', ''), isNull);
    });
  });
}
