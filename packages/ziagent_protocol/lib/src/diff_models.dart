part of 'models.dart';

class DiffLineView {
  const DiffLineView({required this.kind, required this.text});

  /// `'same' | 'added' | 'removed'`
  final String kind;
  final String text;

  static DiffLineView? tryFromDynamic(Object? raw) {
    if (raw is String) {
      if (raw.startsWith('+')) return DiffLineView(kind: 'added', text: _stripTrailingEol(raw.substring(1)));
      if (raw.startsWith('-')) return DiffLineView(kind: 'removed', text: _stripTrailingEol(raw.substring(1)));
      if (raw.startsWith(' ')) return DiffLineView(kind: 'same', text: _stripTrailingEol(raw.substring(1)));
      return DiffLineView(kind: 'same', text: _stripTrailingEol(raw));
    }
    if (raw is Map) {
      if (raw.containsKey('Added')) return DiffLineView(kind: 'added', text: _stripTrailingEol(_str(raw['Added'])));
      if (raw.containsKey('Removed')) return DiffLineView(kind: 'removed', text: _stripTrailingEol(_str(raw['Removed'])));
      if (raw.containsKey('Same')) return DiffLineView(kind: 'same', text: _stripTrailingEol(_str(raw['Same'])));
      final k = _str(raw['kind']).toLowerCase();
      if (k == 'added' || k == 'removed' || k == 'same') {
        return DiffLineView(kind: k, text: _stripTrailingEol(_str(raw['text'])));
      }
    }
    return null;
  }

  static String _stripTrailingEol(String s) {
    if (s.endsWith('\r\n')) return s.substring(0, s.length - 2);
    if (s.endsWith('\n') || s.endsWith('\r')) return s.substring(0, s.length - 1);
    return s;
  }

  String toWireString() {
    final sign = switch (kind) { 'added' => '+', 'removed' => '-', _ => ' ' };
    return '$sign$text';
  }
}

class DiffHunkView {
  const DiffHunkView({
    required this.oldStart,
    required this.oldCount,
    required this.newStart,
    required this.newCount,
    required this.lines,
  });

  final int oldStart, oldCount, newStart, newCount;
  final List<DiffLineView> lines;

  factory DiffHunkView.fromMap(Map<Object?, Object?> m) {
    final oldMap = m['old'] is Map ? (m['old'] as Map) : null;
    final newMap = m['new'] is Map ? (m['new'] as Map) : null;
    final oldStart = _asInt(oldMap?['start'] ?? m['old_start'] ?? 1);
    final oldCount = _asInt(oldMap?['count'] ?? m['old_count']);
    final newStart = _asInt(newMap?['start'] ?? m['new_start'] ?? 1);
    final newCount = _asInt(newMap?['count'] ?? m['new_count']);
    final lines = <DiffLineView>[];
    for (final raw in ((m['lines'] as List?) ?? const [])) {
      final parsed = DiffLineView.tryFromDynamic(raw);
      if (parsed != null) lines.add(parsed);
    }
    return DiffHunkView(
      oldStart: oldStart > 0 ? oldStart : 1,
      oldCount: oldCount,
      newStart: newStart > 0 ? newStart : 1,
      newCount: newCount,
      lines: lines,
    );
  }

  Map<String, Object?> toJson() => {
    'old': {'start': oldStart, 'count': oldCount},
    'new': {'start': newStart, 'count': newCount},
    'lines': [for (final l in lines) l.toWireString()],
  };
}

class FileDiffView {
  const FileDiffView({
    required this.path,
    required this.kind,
    required this.added,
    required this.removed,
    this.hunks = const [],
  });
  final String path, kind; // created | modified | deleted
  final int added, removed;
  final List<DiffHunkView> hunks;

  factory FileDiffView.fromChangeMap(Map<Object?, Object?> m) {
    final add = _asInt(m['added']), del = _asInt(m['removed']);
    final hunks = <DiffHunkView>[];
    var parsedAdd = 0, parsedDel = 0;
    for (final rawH in ((m['hunks'] as List?) ?? const []).whereType<Map>()) {
      final hunk = DiffHunkView.fromMap(rawH);
      hunks.add(hunk);
      for (final line in hunk.lines) {
        if (line.kind == 'added') {
          parsedAdd++;
        } else if (line.kind == 'removed') {
          parsedDel++;
        }
      }
    }
    return FileDiffView(
      path: cleanDisplayPath(_str(m['path'])),
      kind: _nonEmpty(m['kind'], 'modified').toLowerCase(),
      added: add > 0 ? add : parsedAdd,
      removed: del > 0 ? del : parsedDel,
      hunks: hunks,
    );
  }

  FileDiffView mergeWith(FileDiffView next) => FileDiffView(
        path: path.isNotEmpty ? path : next.path,
        kind: next.kind == 'deleted' ? 'deleted' : (kind == 'created' ? 'created' : next.kind),
        added: added + next.added,
        removed: removed + next.removed,
        hunks: [...hunks, ...next.hunks],
      );

  Map<String, Object?> toJson() => {
    'path': path,
    'kind': kind,
    'added': added,
    'removed': removed,
    if (hunks.isNotEmpty) 'hunks': [for (final h in hunks) h.toJson()],
  };
}
