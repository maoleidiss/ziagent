import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:ziagent_desktop/protocol/ipc_client.dart';
import 'package:ziagent_desktop/protocol/models.dart';
import 'package:ziagent_desktop/state/workbench_state.dart';

class _Window extends WorkbenchNotifier {
  _Window(this.dir, {this.named = true, this.sid = 's1'});
  final Directory dir;
  final bool named;
  final String sid;
  @override
  WorkbenchState build() => WorkbenchState(
    connected: true,
    workspace: dir.path,
    openTabs: [sid],
    activeSessionId: sid,
    sessionNames: {if (named) sid: 'saved-$sid'},
    sessionWorkspaces: {sid: dir.path},
  );
  @override
  Directory? resolveDraftsDir() => dir;
  List<PendingLocalAttachment> get attachments => state.attachments[sid] ?? const [];
  String get text => state.drafts[sid] ?? '';
}

class _Ipc implements ZiIpcClient {
  final reply = Completer<Map<Object?, Object?>>();
  @override
  Stream<ZiIpcPatchEvent> get patches => const Stream.empty();
  @override
  Stream<SessionCatalog> get catalogUpdates => const Stream.empty();
  @override
  Stream<ZiIpcPtyEvent> get ptyEvents => const Stream.empty();
  @override
  Stream<Map<Object?, Object?>> get botEvents => const Stream.empty();
  @override
  Stream<Map<Object?, Object?>> get gatewayEvents => const Stream.empty();
  @override
  Stream<String> get unexpectedDisconnects => const Stream.empty();
  @override
  Future<Map<Object?, Object?>> sendCommand(String sessionId, Map<String, Object?> command, {String? requestId}) =>
      reply.future;
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

Future<void> _until(bool Function() ready, String failure, {Duration timeout = const Duration(seconds: 4)}) async {
  final sw = Stopwatch()..start();
  while (!ready()) {
    if (sw.elapsed > timeout) fail(failure);
    await Future<void>.delayed(const Duration(milliseconds: 10));
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  late Directory dir;
  setUp(() async {
    final temp = dir = await Directory.systemTemp.createTemp('zi_draft_sync_');
    addTearDown(() async {
      await Future<void>.delayed(const Duration(milliseconds: 40));
      if (await temp.exists()) await temp.delete(recursive: true);
    });
  });

  Future<_Window> window({bool named = true, String sid = 's1'}) async {
    final w = _Window(dir, named: named, sid: sid);
    final c = ProviderContainer(overrides: [workbenchProvider.overrideWith(() => w)]);
    c.read(workbenchProvider);
    addTearDown(c.dispose);
    await w.restoreDraftForTest(sid);
    return w;
  }

  File manifest() => dir.listSync().whereType<File>().singleWhere(
    (f) => f.path.endsWith('.json') && f.uri.pathSegments.last.startsWith('s_'),
  );

  // Opt-in: run this test twice with the same ZI_DRAFT_PEER_DIR, one process per ZI_DRAFT_PEER (A/B).
  final role = Platform.environment['ZI_DRAFT_PEER'];
  final peerDir = Platform.environment['ZI_DRAFT_PEER_DIR'];
  test('independent processes exchange text and image without focus or manual restore', () async {
    dir = Directory(peerDir!);
    final w = await window(named: role == 'A');
    await File('${dir.path}/$role.pid').writeAsString('$pid');
    final peer = File('${dir.path}/${role == 'A' ? 'B' : 'A'}.pid');
    await _until(peer.existsSync, 'waiting for peer', timeout: const Duration(seconds: 35));
    expect(await peer.readAsString(), isNot('$pid'));
    if (role == 'A') {
      w.setDraft('s1', 'from A');
      w.addAttachments('s1', [PendingLocalAttachment(id: 'img', kind: 'image', title: 'image.png', imageBytes: Uint8List.fromList([1,2,3]))]);
      await _until(() => w.text == 'from B' && w.attachments.isEmpty, 'B → A');
      w.setDraft('s1', '');
      await _until(() => File('${dir.path}/ack').existsSync(), 'B received A clear');
    } else {
      await _until(() => w.text == 'from A' && w.attachments.length == 1, 'A → B');
      expect(w.attachments.single.imageBytes, [1,2,3]);
      w.removeAttachment('s1', 'img');
      w.setDraft('s1', 'from B');
      await _until(() => w.text == '', 'A cleared B');
      await File('${dir.path}/ack').writeAsString('ok');
    }
  }, skip: peerDir == null || !{'A','B'}.contains(role), timeout: const Timeout(Duration(seconds: 55)));

  test('nonblocking lock contention preserves a later text edit', () async {
    final a = await window(), b = await window();
    a.setDraft('s1', 'before lock');
    await _until(() => b.text == 'before lock', 'seed write');
    final lock = File(manifest().path.replaceFirst(RegExp(r'\.json$'), '.lock')).openSync(mode: FileMode.append);
    lock.lockSync();
    try {
      a.setDraft('s1', 'after lock');
      await Future<void>.delayed(const Duration(milliseconds: 680));
      expect(b.text, 'before lock');
      expect(a.text, 'after lock', reason: 'exhausting short retries must not roll input back');
      a.addAttachments('s1', [PendingLocalAttachment.pastedText('pending')]);
    } finally {
      lock.closeSync();
    }
    await _until(() => b.text == 'after lock' && b.attachments.length == 1, 'retry after lock');
  }, skip: !Platform.isWindows);

  test('live text, commands, image, path and inline text propagate both ways without echo', () async {
    final a = await window(), b = await window(), unrelated = await window(sid: 'other');
    final path = await File('${dir.path}/note.txt').writeAsString('local file');
    final image = PendingLocalAttachment(
      id: 'image',
      title: 'clip.png',
      kind: 'image',
      imageBytes: Uint8List.fromList([1, 2, 3]),
    );
    final file = PendingLocalAttachment(id: 'file', title: 'note.txt', kind: 'file', path: path.path);
    final pasted = PendingLocalAttachment.pastedText('long paste', id: 'paste');
    a.setDraft('s1', '你好');
    a.addActiveCommand('s1', 'plan');
    a.addAttachments('s1', [image, file, pasted, image]);
    await _until(() => b.text == '你好' && b.attachments.length == 3, 'remote insert');
    expect(b.state.activeCommands['s1'], ['plan']);
    expect(b.attachments.first.imageBytes, image.imageBytes);
    expect(b.attachments[1].path, path.path);
    expect(b.attachments.last.textContent, 'long paste');
    final previous = b.attachments;
    final blobDir = Directory('${dir.path}/blobs');
    final blobs = {for (final f in blobDir.listSync().whereType<File>()) f.path: f.lastModifiedSync()};
    for (var i = 0; i < 8; i++) {
      a.setDraft('s1', 'typed $i');
      await Future<void>.delayed(const Duration(milliseconds: 30));
    }
    expect(b.text, startsWith('typed '), reason: 'typing does not continually defer synchronization');
    await _until(() => b.text == 'typed 7', 'typing');
    expect(identical(previous, b.attachments), isTrue);
    expect({for (final f in blobDir.listSync().whereType<File>()) f.path: f.lastModifiedSync()}, blobs);
    b.removeAttachment('s1', 'image');
    b.removeAttachment('s1', 'file');
    b.clearActiveCommands('s1');
    b.setDraft('s1', '');
    await _until(() => a.text.isEmpty && a.attachments.length == 1, 'remote remove');
    expect(a.state.activeCommands['s1'], isEmpty);
    expect(a.attachments.single.textContent, 'long paste');
    b.removeAttachment('s1', 'paste');
    await _until(() => a.attachments.isEmpty, 'remote clear');
    final saved = manifest().readAsStringSync();
    a.flushPersistenceForTest();
    b.flushPersistenceForTest();
    await Future<void>.delayed(const Duration(milliseconds: 180));
    expect(manifest().readAsStringSync(), saved, reason: 'focus/exit do not echo stale state');
    expect(blobDir.listSync(), isEmpty);
    expect(unrelated.text, isEmpty);
    expect(unrelated.attachments, isEmpty);
  });

  test('simultaneous writers preserve edits to independent fields and converge on latest text', () async {
    final a = await window(), b = await window();
    a.setDraft('s1', 'pending');
    b.addAttachments('s1', [PendingLocalAttachment.pastedText('a', id: 'a')]);
    a.addAttachments('s1', [PendingLocalAttachment.pastedText('b', id: 'b')]);
    b.setDraft('s1', 'next');
    await _until(
      () => a.text == 'next' && b.text == 'next' && a.attachments.length == 2 && b.attachments.length == 2,
      'concurrent updates',
    );
    expect(a.attachments.map((e) => e.id), unorderedEquals(['a', 'b']));
    a.removeAttachment('s1', 'a');
    b.setDraft('s1', 'other text');
    await _until(() => b.attachments.length == 1 && a.text == 'other text', 'remove vs typing');
    expect((jsonDecode(manifest().readAsStringSync())['attachments'] as List).single['id'], 'b');
  });

  test('attach-session without a catalog name shares the first edit with the named window', () async {
    final a = await window(), b = await window(named: false);
    a.setDraft('s1', 'both');
    b.addAttachments('s1', [PendingLocalAttachment.pastedText('text')]);
    await _until(() => b.text == 'both' && a.attachments.isNotEmpty, 'different catalog readiness');
    expect(manifest().existsSync(), isTrue);
  });

  test(
    'send clears the peer, older throttled text cannot resurrect and late ACK does not clear another edit',
    () async {
      final a = await window(), b = await window();
      final ipc = _Ipc();
      a.attachTestClient(ipc);
      a.setDraft('s1', 'send me');
      a.addAttachments('s1', [PendingLocalAttachment.pastedText('body')]);
      await _until(() => b.attachments.isNotEmpty, 'send setup');
      b.setDraft('s1', 'old pending');
      final sent = a.submitMessage('send me', mode: 'steer');
      await _until(() => b.attachments.isEmpty && b.text.isEmpty, 'send clear');
      b.setDraft('s1', 'new draft');
      await _until(() => a.text == 'new draft', 'next edit');
      ipc.reply.complete({});
      expect(await sent, isTrue);
      await Future<void>.delayed(const Duration(milliseconds: 180));
      expect((await window()).text, 'new draft');
    },
  );
}
