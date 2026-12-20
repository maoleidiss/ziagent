import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'desktop_logger.dart';

typedef SettingsMap = Map<String, dynamic>;

/// One independent writer per window. Only changed fields cross the process boundary;
/// remote snapshots never schedule a write. The lock is on a stable sibling of the
/// atomically replaced file and is never waited on from the UI thread.
class WindowSettings {
  WindowSettings(this.file, this._apply);
  final File file;
  final void Function(SettingsMap) _apply;
  final SettingsMap _patch = {}, _before = {};
  StreamSubscription<FileSystemEvent>? _watch;
  Timer? _readTimer, _writeTimer;
  Future<void>? _running;
  bool _closed = false, _again = false;
  int _failures = 0;

  Future<void> start() async {
    try {
      await file.parent.create(recursive: true);
      if (_closed) return;
      _watch = file.parent.watch().listen((e) {
        if (e.path != file.path && !(e is FileSystemMoveEvent && e.destination == file.path)) return;
        _readTimer?.cancel();
        _readTimer = Timer(const Duration(milliseconds: 30), refresh);
      }, onError: (Object e) => DesktopLogger.warn('settings', 'Watch failed: $e'));
    } on FileSystemException catch (e) {
      DesktopLogger.warn('settings', 'Watch unavailable: $e');
    }
    if (!_closed) await refresh();
  }

  void change(SettingsMap before, SettingsMap after, {bool immediate = false}) {
    if (_closed) return;
    for (final entry in after.entries) {
      if (jsonEncode(entry.value) == jsonEncode(before[entry.key])) continue;
      _before.putIfAbsent(entry.key, () => before[entry.key]);
      _patch[entry.key] = entry.value;
    }
    if (_patch.isEmpty) return;
    _writeTimer?.cancel();
    if (immediate) {
      unawaited(flush());
    } else {
      _writeTimer = Timer(const Duration(milliseconds: 150), flush);
    }
  }

  Future<void> flush() {
    _writeTimer?.cancel();
    _writeTimer = null;
    return _patch.isEmpty ? (_running ?? Future.value()) : refresh();
  }

  Future<void> refresh() {
    _again = true;
    return _running ??= _drain();
  }

  Future<void> _drain() async {
    try {
      while (_again) {
        _again = false;
        final writing = _patch.isNotEmpty && _writeTimer == null;
        final patch = writing ? SettingsMap.of(_patch) : <String, dynamic>{};
        try {
          final disk = writing ? await _commit(patch) : await _read();
          _failures = 0;
          for (final key in patch.keys) {
            if (identical(_patch[key], patch[key])) {
              _patch.remove(key);
              _before.remove(key);
            } else {
              _before[key] = patch[key];
            }
          }
          if (!_closed) _apply({...disk, ..._patch});
        } catch (e) {
          // A transient sharing violation must never turn into a reset to defaults.
          if (++_failures < 5 && (!_closed || writing)) {
            await Future<void>.delayed(Duration(milliseconds: 40 * _failures));
            _again = true;
          } else {
            DesktopLogger.warn('settings', 'Could not sync ${file.uri.pathSegments.last}: $e');
          }
        }
      }
    } finally {
      _running = null;
    }
  }

  Future<SettingsMap> _read() async {
    if (!await file.exists()) return {};
    return jsonDecode(await file.readAsString()) as SettingsMap;
  }

  Future<SettingsMap> _commit(SettingsMap patch) async {
    await file.parent.create(recursive: true);
    final lock = await File('${file.path}.lock').open(mode: FileMode.append);
    final tmp = File('${file.path}.$pid.${identityHashCode(this)}.tmp');
    try {
      await lock.lock(FileLock.exclusive);
      final disk = await _read();
      for (final key in patch.keys) {
        final next = patch[key], prev = _before[key], current = disk[key];
        if (next is Map && prev is Map && current is Map) {
          disk[key] = {...current, for (final k in next.keys) if (next[k] != prev[k]) k: next[k]}
            ..removeWhere((k, _) => prev.containsKey(k) && !next.containsKey(k));
        } else if ((key == 'pinned_session_keys' || key == 'hidden_project_workspaces') && next is List && prev is List && current is List) {
          disk[key] = (current.toSet()..removeAll(prev.toSet().difference(next.toSet()))..addAll(next.toSet().difference(prev.toSet()))).toList();
        } else {
          disk[key] = next;
        }
      }
      await tmp.writeAsString(jsonEncode(disk), flush: true);
      await tmp.rename(file.path);
      return disk;
    } finally {
      await lock.close();
      try { if (await tmp.exists()) await tmp.delete(); } on FileSystemException { /* best effort */ }
    }
  }

  void dispose() {
    _closed = true;
    unawaited(_watch?.cancel());
    _readTimer?.cancel();
    unawaited(flush());
  }
}
