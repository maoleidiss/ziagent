import 'dart:async';
import 'dart:collection';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter/widgets.dart';
import 'package:flutter/gestures.dart';
import 'package:ziagent_desktop/widgets/sidebar.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:pro_mpack/pro_mpack.dart' as mp;
import 'package:ziagent_ui_core/ziagent_ui_core.dart' show ZiSteppedAnimation, ZiSteppedClock, ziTodoStatusSpec;
import 'package:ziagent_desktop/l10n/strings.g.dart';
import 'package:ziagent_desktop/main.dart';
import 'package:ziagent_desktop/platform/window_bridge.dart';
import 'package:ziagent_desktop/protocol/ipc_client.dart';
import 'package:ziagent_desktop/protocol/wsl_backend_installer.dart';
import 'package:ziagent_desktop/protocol/models.dart';
import 'package:ziagent_desktop/services/desktop_logger.dart';
import 'package:ziagent_desktop/state/workbench_state.dart';
import 'package:ziagent_desktop/theme/design_tokens.g.dart';
import 'package:ziagent_desktop/theme/zi_theme.dart';
import 'package:ziagent_desktop/widgets/composer_bar.dart';
import 'package:ziagent_desktop/widgets/conversation_pane.dart';
import 'package:ziagent_desktop/widgets/episode_projection.dart';
import 'package:ziagent_desktop/widgets/preview_diff_view.dart';
import 'package:ziagent_desktop/widgets/preview_docx_write.dart';
import 'package:ziagent_desktop/state/preview_terminal_model.dart';
import 'package:ziagent_desktop/widgets/split_workspace.dart';
import 'package:ziagent_desktop/widgets/zi_controls.dart';
import 'package:ziagent_desktop/widgets/workbench_shell.dart';

Uint8List _zimpFrame(Map<String, Object?> msg) {
  final body = mp.serialize(msg);
  final out = Uint8List(8 + body.length)..setRange(0, 4, const [0x5A, 0x49, 0x4D, 0x50]);
  ByteData.sublistView(out, 4, 8).setUint32(0, body.length, Endian.little);
  out.setRange(8, out.length, body);
  return out;
}

class _MemRawSocket extends Stream<RawSocketEvent> implements RawSocket {
  final _ctrl = StreamController<RawSocketEvent>();
  final _rx = Queue<Uint8List>();
  final List<Uint8List> writes = [];
  @override
  bool writeEventsEnabled = false;
  @override
  bool readEventsEnabled = true;

  void feed(Uint8List chunk) {
    _rx.addLast(chunk);
    if (!_ctrl.isClosed) _ctrl.add(RawSocketEvent.read);
  }

  @override
  StreamSubscription<RawSocketEvent> listen(void Function(RawSocketEvent)? onData, {Function? onError, void Function()? onDone, bool? cancelOnError}) =>
      _ctrl.stream.listen(onData, onError: onError, onDone: onDone, cancelOnError: cancelOnError);
  @override
  Uint8List? read([int? len]) => _rx.isEmpty ? null : _rx.removeFirst();
  @override
  int write(List<int> buffer, [int offset = 0, int? count]) {
    final end = count == null ? buffer.length : offset + count;
    writes.add(Uint8List.fromList(buffer.sublist(offset, end)));
    return end - offset;
  }
  @override
  Future<RawSocket> close() async {
    await _ctrl.close();
    return this;
  }
  @override
  void shutdown(SocketDirection direction) {}
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

class _PureStateNotifier extends WorkbenchNotifier {
  _PureStateNotifier(this._initial, {this.draftsDir});
  final WorkbenchState _initial;
  final Directory? draftsDir;
  @override
  WorkbenchState build() => _initial;
  @override
  Directory? resolveDraftsDir() => draftsDir;
  void bumpRevisionForTest(String sid) {
    final cur = state.sessions[sid]!;
    state = state.copyWith(sessions: Map.of(state.sessions)
      ..[sid] = SessionStateView(
        sessionId: sid, items: cur.items, itemsOffset: cur.itemsOffset,
        totalItems: cur.totalItems, busy: true, eventRevision: cur.eventRevision + 7));
  }
}

class _PureThemeNotifier extends ThemePrefsNotifier {
  @override
  ZiThemePrefs build() => const ZiThemePrefs();
}

// 预览窗格灰雾回归用：与用户实机一致的冰蓝主题 + 玻璃参数。
class _IceThemeNotifier extends ThemePrefsNotifier {
  @override
  ZiThemePrefs build() => const ZiThemePrefs(
        preset: ZiThemePreset.ice,
        frostOpacity: 0.58,
        frostBlur: 16,
        frostSaturation: 1.55,
        frostHighlight: 0.55,
      );
}

class _PureFakeIpc implements ZiIpcClient {
  final List<Map<String, Object?>> commands = [];
  String? failNextCommandWith;
  final _patchesCtrl = StreamController<ZiIpcPatchEvent>.broadcast();
  final _catalogCtrl = StreamController<SessionCatalog>.broadcast();
  final _ptyCtrl = StreamController<ZiIpcPtyEvent>.broadcast();
  final _botCtrl = StreamController<Map<Object?, Object?>>.broadcast();
  final _gwCtrl = StreamController<Map<Object?, Object?>>.broadcast();
  final _discCtrl = StreamController<String>.broadcast();
  final Map<String, SessionSummary> resumeSummaries = {};
  int _seq = 0;
  final Set<String> unsubscribedSids = {};
  final Set<String> closedSids = {};

  @override
  Stream<ZiIpcPatchEvent> get patches => _patchesCtrl.stream;
  @override
  Stream<SessionCatalog> get catalogUpdates => _catalogCtrl.stream;
  @override
  Stream<ZiIpcPtyEvent> get ptyEvents => _ptyCtrl.stream;
  @override
  Stream<Map<Object?, Object?>> get botEvents => _botCtrl.stream;
  @override
  Stream<Map<Object?, Object?>> get gatewayEvents => _gwCtrl.stream;
  @override
  Stream<String> get unexpectedDisconnects => _discCtrl.stream;
  @override
  bool get isClosed => false;
  @override
  String get backendId => 'local';
  @override
  String? get wslDistro => null;
  @override
  bool get isWslBackend => false;
  @override
  Future<List<BotSummaryView>> listBots({String? scope}) async => const [];
  @override
  Future<SessionSummary> openSession({String? workspace, String? name, String? resume, String? sessionDir, bool visualComponents = false}) async {
    if (resume != null && resumeSummaries.containsKey(resume)) {
      return resumeSummaries[resume]!;
    }
    final id = 'ses_new_${++_seq}';
    return SessionSummary(sessionId: id, name: resume ?? name ?? id, title: '', workspace: workspace ?? '', model: 'm');
  }
  ({int itemsOffset, int totalItems, List<DisplayItem> items})? historyPage;
  void Function()? historyPageHook;
  final List<int?> subscribedTailLimits = [];
  final List<String> subscribedIds = [];
  Completer<void>? subscriptionGate;

  @override
  Future<void> subscribe(String sessionId, {int? tailLimit, Duration timeout = const Duration(seconds: 12)}) async {
    subscribedIds.add(sessionId);
    subscribedTailLimits.add(tailLimit);
    await subscriptionGate?.future;
  }
  @override
  Future<void> unsubscribe(String sessionId) async {
    unsubscribedSids.add(sessionId);
  }
  @override
  Future<({int itemsOffset, int totalItems, List<DisplayItem> items})> loadHistoryBefore(
    String sessionId, {required int beforeIndex, int limit = 60}) async {
    historyPageHook?.call();
    final page = historyPage;
    if (page == null) throw ZiIpcException('no history page');
    return page;
  }
  @override
  Future<void> closeSession(String sessionId) async {
    closedSids.add(sessionId);
  }
  @override
  Future<SessionCatalog> listSessions({String? workspace, String? after, int? limit}) async =>
      SessionCatalog(workspace: workspace ?? '', open: const [], saved: const []);
  @override
  Future<List<GroupSummaryView>> listGroups() async => const [];
  final List<String?> defaultWorkspaceCalls = [];
  @override
  Future<({String workspace, bool custom})> setDefaultWorkspace(String? workspace) async {
    defaultWorkspaceCalls.add(workspace);
    return (workspace: workspace ?? '', custom: (workspace ?? '').isNotEmpty);
  }
  @override
  Future<void> preconnect({String? sessionId, String? modelReference}) async {}
  @override
  Future<Map<Object?, Object?>> sendCommand(String sessionId, Map<String, Object?> command, {String? requestId}) async {
    commands.add(command);
    if (failNextCommandWith != null) {
      final msg = failNextCommandWith!;
      failNextCommandWith = null;
      throw ZiIpcException(msg);
    }
    return {'reply': {'type': 'ok'}};
  }
  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void main() {
  test('ZiIpcClient ZIMP 8B framing handles split/coalesced frames and rejects corrupt magic/oversize length', () async {
    final sock = _MemRawSocket();
    final client = ZiIpcClient.attachSocketForTest(sock);
    final patches = <ZiIpcPatchEvent>[];
    final sub = client.patches.listen(patches.add);

    final f1 = _zimpFrame({'type': 'patch', 'session_id': 's1', 'patch': {'event_revision': 1}});
    final f2 = _zimpFrame({'type': 'patch', 'session_id': 's2', 'patch': {'event_revision': 2}});
    final f3 = _zimpFrame({'type': 'pong', 'ts_ms': 77});
    for (var i = 0; i < f1.length; i += 3) {
      sock.feed(f1.sublist(i, (i + 3).clamp(0, f1.length)));
    }
    final pingFuture = client.ping(77);
    sock.feed(Uint8List.fromList([...f2, ...f3]));
    await pingFuture;
    await Future<void>.delayed(Duration.zero);
    expect(patches.map((p) => p.sessionId).toList(), ['s1', 's2']);
    await sub.cancel();
    await client.close();

    final badSock = _MemRawSocket();
    final badClient = ZiIpcClient.attachSocketForTest(badSock);
    final pendingBad = badClient.ping(1);
    badSock.feed(Uint8List.fromList([0x42, 0x41, 0x44, 0x21, 0x04, 0x00, 0x00, 0x00, 1, 2, 3, 4]));
    await expectLater(pendingBad, throwsA(isA<ZiIpcException>()));
    expect(badClient.isClosed, isTrue);
  });

  test('loadMoreHistory merges earlier page when revision advances mid-flight', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    final ipc = _PureFakeIpc();
    final tail = SessionStateView(
      sessionId: 's1',
      items: const [DisplayItem(kind: 'user', text: 'after-compact')],
      itemsOffset: 2, totalItems: 4, busy: true, eventRevision: 10);
    final wb = _PureStateNotifier(WorkbenchState(
      connected: true, workspace: '', openTabs: const ['s1'], activeSessionId: 's1', sessions: {'s1': tail}));
    final c = ProviderContainer(overrides: [workbenchProvider.overrideWith(() => wb)]);
    addTearDown(c.dispose);
    c.read(workbenchProvider);
    wb.attachTestClient(ipc);
    ipc.historyPageHook = () => wb.bumpRevisionForTest('s1');
    ipc.historyPage = (itemsOffset: 0, totalItems: 4, items: const [
      DisplayItem(kind: 'user', text: 'original-before-compact'),
      DisplayItem(kind: 'assistant', text: 'original-reply'),
    ]);
    expect(await wb.loadMoreHistory('s1'), isTrue);
    final merged = c.read(workbenchProvider).sessions['s1']!;
    expect(merged.itemsOffset, 0);
    expect(merged.items.map((it) => it.text), containsAll(['original-before-compact', 'original-reply', 'after-compact']));
  });

  test('paged history survives streaming and a verified window slide, never a rewind', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    final ipc = _PureFakeIpc();
    final wb = _PureStateNotifier(WorkbenchState(connected: true, workspace: '', openTabs: const ['s'], activeSessionId: 's'));
    final c = ProviderContainer(overrides: [workbenchProvider.overrideWith(() => wb)]);
    addTearDown(c.dispose);
    SessionStateView view() => c.read(workbenchProvider).sessions['s']!;
    c.read(workbenchProvider);
    wb.attachTestClient(ipc);
    Map<String, Object> item(int i) => {'kind': i.isEven ? 'user' : 'assistant',
      'text': i == 200 || i == 600 ? '__ZIAGENT_COMPACTED__' : 'original-$i'};
    Future<void> send(Map<String, Object> patch) async {
      ipc._patchesCtrl.add(ZiIpcPatchEvent(sessionId: 's', patch: patch));
      await Future<void>.delayed(Duration.zero);
    }
    Future<void> snapshot(int offset, int seq, {bool stable = false}) => send({
      'kind': 'snapshot', 'seq': seq, 'subscription_epoch': 5, 'stable_history': stable,
      'view': {'session': {'session_id': 's', 'items_offset': offset, 'total_items': offset + 60,
        'items': [for (var i = offset; i < offset + 60; i++) item(i)]}},
    });
    Future<void> scrollToStart() async {
      while (view().itemsOffset > 0) {
        final end = view().itemsOffset, start = (end - 60).clamp(0, end);
        ipc.historyPage = (itemsOffset: start, totalItems: view().totalItems,
          items: [for (var i = start; i < end; i++) DisplayItem.fromMap(item(i))]);
        expect(await wb.loadMoreHistory('s'), isTrue);
        expect(view().itemsOffset, start);
      }
    }
    await snapshot(720, 1);
    await scrollToStart();
    await send({'kind': 'delta', 'delta': {'seq': 2, 'subscription_epoch': 5, 'event_revision': 12, 'partial_text': 'live'}});
    expect(view().itemsOffset, 0);
    await snapshot(721, 3, stable: true);
    expect(view().serverItemsOffset, 721);
    expect(view().items.map((it) => it.text), [for (var i = 0; i < 781; i++) item(i)['text']]);
    await snapshot(100, 4);
    expect(view().itemsOffset, 100);
    await snapshot(721, 5);
    await scrollToStart();
    expect(view().items.first.text, 'original-0');
    expect(view().items[1].text, 'original-1');
    expect(view().items.last.text, 'original-780');
  });

  test('Drafts persist across restart and submit failure rolls back losslessly', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    final draftsTmp = Directory.systemTemp.createTempSync('ziagent_drafts_core_');
    addTearDown(() => draftsTmp.existsSync() ? draftsTmp.deleteSync(recursive: true) : null);

    const uuidName = '11111111-2222-3333-4444-555555555555';
    final ipc1 = _PureFakeIpc()
      ..resumeSummaries[uuidName] = const SessionSummary(sessionId: 'ses_1', name: uuidName, title: '', workspace: r'X:\fixture', model: 'm');
    final wb1 = _PureStateNotifier(
      const WorkbenchState(connected: true, workspace: r'X:\fixture', openTabs: ['ses_1'], activeSessionId: 'ses_1', sessionNames: {'ses_1': uuidName}, sessionWorkspaces: {'ses_1': r'X:\fixture'}),
      draftsDir: draftsTmp,
    );
    final c1 = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb1)]);
    addTearDown(c1.dispose);
    c1.read(workbenchProvider);
    wb1.attachTestClient(ipc1);

    wb1.setDraft('ses_1', '未发送草稿');
    wb1.setActiveCommands('ses_1', const ['plan']);
    wb1.flushPersistenceForTest();

    final ipc2 = _PureFakeIpc()
      ..resumeSummaries[uuidName] = const SessionSummary(sessionId: 'ses_2', name: uuidName, title: '', workspace: r'X:\fixture', model: 'm');
    final wb2 = _PureStateNotifier(const WorkbenchState(connected: true, workspace: r'X:\fixture'), draftsDir: draftsTmp);
    final c2 = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb2)]);
    addTearDown(c2.dispose);
    c2.read(workbenchProvider);
    wb2.attachTestClient(ipc2);

    await wb2.restoreTabsForTest(ipc2, const SessionCatalog(workspace: r'X:\fixture', open: [], saved: []));
    expect(wb2.state.drafts['ses_2'], '未发送草稿');
    expect(wb2.state.activeCommands['ses_2'], ['plan']);

    ipc2.failNextCommandWith = 'rpc error';
    expect(await wb2.submitMessage('重要输入', cmds: const ['plan']), isFalse);
    expect(wb2.state.drafts['ses_2'], '重要输入');
    expect(wb2.state.activeCommands['ses_2'], ['plan']);
  });

  test('ZiBackendPath maps Windows, UNC, and WSL POSIX paths bidirectionally and DesktopLogger isolates backend local dirs', () {
    expect(ZiBackendPath.isPosixAbs('/home/devuser/proj'), isTrue);
    expect(ZiBackendPath.isPosixAbs(r'\\wsl.localhost\Ubuntu\home\devuser'), isFalse);
    expect(ZiBackendPath.isWindowsAbs(r'X:\fixture'), isTrue);

    expect(
      ZiBackendPath.toWindowsUnc('/home/devuser/app/main.rs', wslDistro: 'Ubuntu'),
      r'\\wsl.localhost\Ubuntu\home\devuser\app\main.rs',
    );
    expect(ZiBackendPath.toWindowsUnc('/mnt/x/fixture/Cargo.toml', wslDistro: 'Ubuntu'), r'X:\fixture\Cargo.toml');
    expect(
      ZiBackendPath.toBackendPath(r'\\wsl.localhost\Ubuntu\home\devuser\code', targetIsWsl: true, wslDistro: 'Ubuntu'),
      '/home/devuser/code',
    );
    expect(
      ZiBackendPath.toBackendPath(r'\\wsl$\Ubuntu\etc\hosts', targetIsWsl: true, wslDistro: 'Ubuntu'),
      '/etc/hosts',
    );
    expect(
      ZiBackendPath.toBackendPath(r'X:\fixture\README.md', targetIsWsl: true, wslDistro: 'Ubuntu'),
      '/mnt/x/fixture/README.md',
    );

    final prevBackend = DesktopLogger.activeBackendId;
    addTearDown(() => DesktopLogger.setActiveBackendId(prevBackend));
    DesktopLogger.setActiveBackendId('local');
    final localDir = DesktopLogger.resolveBackendLocalDir()!;
    DesktopLogger.setActiveBackendId('wsl:Ubuntu');
    final wslDir = DesktopLogger.resolveBackendLocalDir()!;
    expect(wslDir.path, isNot(localDir.path));
    expect(wslDir.path.contains('backends'), isTrue);
    expect(wslDir.path.contains('wsl_Ubuntu'), isTrue);
  });

  test('Session catalog history is isolated per backend (WSL excludes /mnt Windows sessions)', () {
    const cat = SessionCatalog(
      workspace: '/home/devuser/ziagent/2026-12-11',
      open: [],
      saved: [
        SavedSessionEntry(name: 'win-repo', workspace: '/mnt/x/fixture'),
        SavedSessionEntry(name: 'linux-test', workspace: '/home/devuser/ziagent-linux-test/workspace'),
        SavedSessionEntry(name: 'linux-default', workspace: '/home/devuser/ziagent/2026-12-11'),
        SavedSessionEntry(name: 'win-native', workspace: r'X:\fixture'),
      ],
    );
    final wsl = ZiIpcClient.scopedCatalogForBackend(cat, 'wsl:Ubuntu');
    expect(wsl.saved.map((e) => e.name), ['linux-test', 'linux-default']);
    final local = ZiIpcClient.scopedCatalogForBackend(cat, 'local');
    expect(local.saved.map((e) => e.name), ['win-native']);
  });

  test('WSL probe output parses arch/glibc/systemd and binary paths', () {
    final p = DaemonDiscovery.parseWslProbeOutput([
      'HOME_DIR=/home/devuser',
      'ARCH=x86_64',
      'OS_ID=ubuntu',
      'OS_VERSION=24.04',
      'PRETTY_NAME="Ubuntu 24.04 LTS"',
      'ldd (Ubuntu GLIBC 2.39-0ubuntu8.13) 2.39',
      'PID1=systemd',
      'SVC=disabled',
      'BIN=/home/devuser/.ziagent/bin/ziagent-daemon',
    ].join('\n'));
    expect(p.home, '/home/devuser');
    expect(p.arch, 'x86_64');
    expect(p.bin, contains('ziagent-daemon'));
    expect(p.glibcVersion, '2.39');
    expect(p.pid1, 'systemd');
    expect(p.svc, 'disabled');
    expect(DaemonDiscovery.wslUnsupportedReason(arch: p.arch, osId: p.osId, glibcRaw: p.glibcRaw, glibcVersion: p.glibcVersion), '');
    expect(DaemonDiscovery.normalizeWslArch('ARM64'), 'aarch64');
    expect(DaemonDiscovery.normalizeWslArch('amd64'), 'x86_64');
  });

  test('WSL probe flags Alpine/musl and old glibc as unsupported', () {
    final musl = DaemonDiscovery.parseWslProbeOutput('ARCH=x86_64\nOS_ID=alpine\nmusl libc (x86_64)\nBIN=\n');
    expect(musl.glibcVersion, '');
    expect(DaemonDiscovery.wslUnsupportedReason(arch: musl.arch, osId: musl.osId, glibcRaw: musl.glibcRaw, glibcVersion: musl.glibcVersion), contains('Alpine'));
    final old = DaemonDiscovery.wslUnsupportedReason(arch: 'x86_64', osId: 'ubuntu', glibcRaw: 'ldd (Ubuntu GLIBC 2.31) 2.31', glibcVersion: '2.31');
    expect(old, contains('2.31'));
    expect(old, contains('2.35'));
  });

  test('WSL backend index manifest parses and names packages', () {
    final idx = WslBackendIndex.tryParse(
        '{"version":"0.42.141+247","baseline":"2.35","packages":{"x86_64":{"file":"ziagent-wsl-backend-0.42.141+247-x86_64.zip","sha256":"ABCDEF","size":123},"aarch64":{"file":"f.zip","sha256":"","size":0}}}');
    expect(idx, isNotNull);
    expect(idx!.packages['x86_64']!.sha256, 'abcdef');
    expect(idx.packages['x86_64']!.size, 123);
    expect(idx.packages.containsKey('aarch64'), isTrue);
    expect(wslBackendZipFileName('0.42.141+247', 'aarch64'), 'ziagent-wsl-backend-0.42.141+247-aarch64.zip');
    expect(WslBackendIndex.tryParse('not json'), isNull);
    expect(
      parseCertutilSha256('SHA256 的哈希:\r\nABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789\r\nCertUtil: -hashfile 命令成功完成。'),
      'abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789',
    );
  });

  test('Full history restore subscribes without tailLimit truncation and ZiThemePrefs includes platform quick item', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    const uuidName = 'aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee';
    final ipc = _PureFakeIpc()
      ..resumeSummaries[uuidName] = const SessionSummary(sessionId: 'ses_hist', name: uuidName, title: 'Hist', workspace: r'X:\fixture', model: 'm');
    final wb = _PureStateNotifier(const WorkbenchState(connected: true, workspace: r'X:\fixture'));
    final c = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb)]);
    addTearDown(c.dispose);
    c.read(workbenchProvider);
    wb.attachTestClient(ipc);

    await wb.openExistingSession(resumeName: uuidName, workspace: r'X:\fixture');
    expect(ipc.subscribedIds, ['ses_hist']);
    expect(ipc.subscribedTailLimits.every((l) => l == null), isTrue);

    expect(ZiThemePrefs.defaultSidebarBottomOrder, contains('platform'));
    const prefs = ZiThemePrefs();
    expect(prefs.isSidebarQuickItemVisible('platform'), isTrue);
    expect(prefs.setSidebarQuickItemVisible('platform', false).isSidebarQuickItemVisible('platform'), isFalse);
  });

  test('Bottom telemetry prefs normalize, move across zones and round-trip', () {
    const prefs = ZiThemePrefs();
    expect(prefs.showBottomBar, isTrue);
    expect(prefs.bottomElapsedAlways, isTrue);
    expect(ZiThemePrefs.defaultBottomLeftItems, ['workdir', 'compactions']);
    expect(ZiThemePrefs.defaultBottomRightItems, ['tokens', 'cost', 'cache', 'speed', 'elapsed']);

    final norm = ZiThemePrefs.normalizeBottomTelemetryLayout(['bogus', 'cache'], ['cache', 'speed']);
    expect(norm.left, ['cache', 'workdir', 'compactions']);
    expect(norm.right, ['speed', 'tokens', 'cost', 'elapsed']);

    final moved = prefs.moveBottomTelemetryItem(itemId: 'workdir', toRight: true, beforeId: 'cache');
    expect(moved.bottomLeftItems, ['compactions']);
    expect(moved.bottomRightItems, ['tokens', 'cost', 'workdir', 'cache', 'speed', 'elapsed']);

    expect(prefs.setBottomTelemetryItemVisible('cost', false).isBottomTelemetryItemVisible('cost'), isFalse);
    final round = ZiThemePrefs.fromJsonMap(prefs.copyWith(showBottomCost: false, bottomElapsedAlways: false).toJsonMap());
    expect(round.showBottomCost, isFalse);
    expect(round.bottomElapsedAlways, isFalse);
    expect(round.bottomLeftItems, ['workdir', 'compactions']);
    expect(round.isBottomTelemetryItemVisible('cache'), isTrue);
  });

  test('Indexed history selects before subscribe ACK and a late ACK cannot steal focus', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    const entry = SavedSessionEntry(name: 'disk', title: 'History', sessionId: 'cold', workspace: '/ws');
    final wb = _PureStateNotifier(const WorkbenchState(
      connected: true, openTabs: ['current'], activeSessionId: 'current', savedSessions: [entry],
      sessions: {'current': SessionStateView(sessionId: 'current', sessionTitle: 'Existing')},
    ));
    final c = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb)]);
    addTearDown(c.dispose);
    c.read(workbenchProvider);
    final ipc = _PureFakeIpc()..subscriptionGate = Completer<void>();
    wb.attachTestClient(ipc);
    final opening = wb.openExistingSession(sessionId: entry.sessionId, resumeName: entry.name, workspace: entry.workspace);
    expect(wb.state.activeSessionId, 'cold');
    expect(wb.state.displayTitleFor('cold', 'en'), 'History');
    expect(wb.state.sessions['cold'], isNull);
    expect(wb.state.isFreshNewSession('cold'), isFalse);
    wb.selectSession('current');
    ipc.subscriptionGate!.complete();
    await opening;
    expect(wb.state.activeSessionId, 'current');
    expect(ipc.subscribedIds, ['cold']);
  });

  test('Opening an already-open session in split mode duplicates it into the focused pane', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    final wb = _PureStateNotifier(
      WorkbenchState(
        connected: true,
        workspace: r'X:\fixture',
        openTabs: ['ses_a', 'ses_b'],
        activeSessionId: 'ses_b',
        split: SplitGridState(
          tlTabs: SplitPaneTabs.single(SplitPaneContent.session('ses_a')),
          trTabs: SplitPaneTabs.single(SplitPaneContent.session('ses_b')),
          focused: SplitSlot.tr,
        ),
      ),
    );
    final c = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb)]);
    addTearDown(c.dispose);
    c.read(workbenchProvider);
    wb.attachTestClient(_PureFakeIpc());

    // ses_a 已在左窗格打开；在右窗格焦点下再次「打开」同一会话应落入右窗格，而不是被拒绝或仅跳转。
    await wb.openExistingSession(sessionId: 'ses_a');
    bool paneHas(SplitSlot s, String sid) => wb.state.split.tabsFor(s).tabs.any((t) => t.kind == SplitPaneKind.session && t.sessionId == sid);
    expect(paneHas(SplitSlot.tl, 'ses_a'), isTrue);
    expect(paneHas(SplitSlot.tr, 'ses_a'), isTrue);
    expect(wb.state.openTabs, ['ses_a', 'ses_b']);
    expect(wb.state.activeSessionId, 'ses_a');

    // 关掉右窗格里这份副本不应影响左窗格继续显示同一会话。
    final trIdx = wb.state.split.tabsFor(SplitSlot.tr).tabs.indexWhere((t) => t.sessionId == 'ses_a');
    await wb.closeTabInSlot(SplitSlot.tr, trIdx);
    expect(paneHas(SplitSlot.tl, 'ses_a'), isTrue);
    expect(wb.state.openTabs, contains('ses_a'));
  });

  test('Preview tabs split into isolated panes, convert subagent tabs, and round-trip launch specs', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    const tabPdf = PreviewTabState(id: 'ptab_1', tab: PreviewTabKind.office, title: 'spec.pdf', filePath: r'X:\fixture\spec.pdf', officeFormat: 'pdf', officePage: 4);
    const tabSub = PreviewTabState(id: 'ptab_2', tab: PreviewTabKind.agent, title: 'Explore', focusedAgentId: 'agent_9');
    final wb = _PureStateNotifier(
      const WorkbenchState(
        connected: true,
        openTabs: ['ses_1'],
        activeSessionId: 'ses_1',
        previews: {
          'ses_1': PreviewState(visible: true, tabs: [tabPdf, tabSub], activeTabId: 'ptab_1'),
        },
      ),
    );
    final c = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb)]);
    addTearDown(c.dispose);
    c.read(workbenchProvider);

    await wb.splitPreviewTab(tabPdf, right: false, sessionId: 'ses_1', previewStoreKey: 'ses_1');
    expect(wb.state.split.hasAnyExtra, isTrue);
    expect(wb.state.paneContentFor(SplitSlot.ml)?.kind, SplitPaneKind.preview);
    expect(wb.state.paneContentFor(SplitSlot.ml)?.previewKey, 'pane:ptab_1');
    expect(wb.state.previews['pane:ptab_1']?.activeTab.filePath, r'X:\fixture\spec.pdf');
    expect(wb.state.previews['ses_1']?.tabs.map((t) => t.id).toList(), ['ptab_2']);

    await wb.splitPreviewTab(tabSub, right: true, sessionId: 'ses_1', previewStoreKey: 'ses_1', sourceSlot: SplitSlot.tr);
    final agentSlot = SplitSlot.values.firstWhere((s) => wb.state.paneContentFor(s)?.kind == SplitPaneKind.agent);
    expect(wb.state.paneContentFor(agentSlot)?.agentId, 'agent_9');

    final jsonMap = tabPdf.toLaunchJson();
    final roundTrip = PreviewTabState.fromLaunchJson(json.decode(json.encode(jsonMap)) as Map<String, dynamic>);
    expect(roundTrip?.filePath, r'X:\fixture\spec.pdf');
    expect(roundTrip?.officeFormat, 'pdf');
    expect(roundTrip?.officePage, 4);

    final launch = ZiLaunchConfig.parse(['--new-window', '--open-preview=office', '--session=ses_1', r'--preview-spec=Z:\tmp\spec.json']);
    expect(launch.isNewWindow, isTrue);
    expect(launch.openPreviewKind, 'office');
    expect(launch.previewSessionId, 'ses_1');
    expect(launch.previewSpecPath, r'Z:\tmp\spec.json');
  });

  test('ZiSteppedClock drives ZiSteppedAnimation while visible and pauses when hidden', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    ZiSteppedClock.setActive(false);
    ZiWindowBridge.markFocused();
    expect(ZiSteppedClock.isActive, isTrue);

    final spin = ZiSteppedAnimation(periodMs: 800);
    var ticks = 0;
    spin.addListener(() => ticks++);
    spin.start();

    await Future<void>.delayed(const Duration(milliseconds: 220));
    expect(ticks, greaterThanOrEqualTo(2));
    expect(spin.value, greaterThan(0.0));

    ZiSteppedClock.setActive(false);
    final pausedTicks = ticks;
    await Future<void>.delayed(const Duration(milliseconds: 180));
    expect(ticks, equals(pausedTicks));

    ZiSteppedClock.setActive(true);
    await Future<void>.delayed(const Duration(milliseconds: 180));
    expect(ticks, greaterThan(pausedTicks));

    spin.stop(reset: true);
    expect(spin.value, equals(0.0));
    spin.dispose();
  });

  testWidgets('A one-pixel wheel or keyboard scroll pauses following until the actual bottom', (tester) async {
    final ctrl = ScrollController();
    addTearDown(ctrl.dispose);
    final changes = <bool?>[];
    var automatic = false;
    await tester.pumpWidget(Directionality(textDirection: TextDirection.ltr, child: ZiScrollFollowGuard(
      isProgrammatic: () => automatic, onState: (follow, d) => changes.add(follow),
      child: ListView(controller: ctrl, children: const [SizedBox(height: 2000)]),
    )));
    ziJumpScrollToBottom(ctrl, (v) => automatic = v);
    expect(changes,isEmpty);
    await tester.sendEventToBinding(const PointerScrollEvent(position: Offset(200,200),scrollDelta: Offset(0,-1)));
    await tester.pump();
    expect(ctrl.position.extentAfter, 1);
    expect(changes.last, isFalse);
    ctrl.jumpTo(ctrl.position.maxScrollExtent);
    expect(changes.last, isTrue);
    ctrl.jumpTo(ctrl.position.maxScrollExtent - 0.5);
    expect(changes.last, isFalse);
    ziJumpScrollToBottom(ctrl, (v) => automatic = v);
    expect(ctrl.position.extentAfter, 0);
  });

  testWidgets('508 saved rows: lazy sidebar editing, single Enter and rollback without open-close', (tester) async {
    final entries = [for (var i=0;i<508;i++) SavedSessionEntry(name:'s$i',sessionId:'s$i',title:'历史 $i',updatedMs:5000-i,summary:'摘要')];
    final wb = _PureStateNotifier(WorkbenchState(connected:true,sidebarGroupMode:'time',savedSessions:entries));
    final c = ProviderContainer(overrides:[themePrefsProvider.overrideWith(_PureThemeNotifier.new),workbenchProvider.overrideWith(()=>wb)]);
    addTearDown(c.dispose);
    final ipc = _PureFakeIpc();
    c.read(workbenchProvider); wb.attachTestClient(ipc);
    const prefs = ZiThemePrefs();
    await tester.pumpWidget(UncontrolledProviderScope(container:c, child: WidgetsApp(color:const Color(0xff000000),
      builder:(_,_) => Overlay(initialEntries:[OverlayEntry(builder:(_) => Align(alignment:Alignment.centerLeft, child:ZiSidebar(prefs:prefs,palette:prefs.resolvePalette())))]))));
    await tester.pumpAndSettle();
    expect(find.text('历史 0'),findsOneWidget);
    expect(find.textContaining('历史 ').evaluate().length,lessThan(50));
    await tester.tap(find.text('历史 0'),buttons:kSecondaryMouseButton);
    await tester.pumpAndSettle();
    await tester.tap(find.text('重命名'));
    await tester.pumpAndSettle();
    final field = find.byWidgetPredicate((w)=>w is EditableText && w.focusNode.hasFocus);
    expect(field,findsOneWidget);
    await tester.enterText(field,'新标题');
    await tester.pump();
    expect(ipc.commands,isEmpty);
    await tester.testTextInput.receiveAction(TextInputAction.done);
    await tester.pump();
    expect(wb.state.savedSessions.first.title,'新标题');
    expect(ipc.commands.single,{'type':'rename_session','title':'新标题'});
    expect(ipc.closedSids,isEmpty);
    ipc.failNextCommandWith='offline';
    final retry = wb.renameSavedSession(wb.state.savedSessions.first,'失败测试');
    expect(wb.state.savedSessions.first.title,'失败测试');
    await retry;
    expect(wb.state.savedSessions.first.title,'新标题');
    expect(wb.state.savedSessions.first.summary,'摘要');
    await tester.pump(const Duration(seconds:6));
    await tester.pumpWidget(const SizedBox());
  });

  test('Sidebar group collapse/mode state persists across restart and opening another project preserves collapsed peers', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    final draftsTmp = Directory.systemTemp.createTempSync('ziagent_ui_state_');
    final projA = Directory.systemTemp.createTempSync('ziagent_proj_a_');
    final projB = Directory.systemTemp.createTempSync('ziagent_proj_b_');
    addTearDown(() {
      if (draftsTmp.existsSync()) draftsTmp.deleteSync(recursive: true);
      if (projA.existsSync()) projA.deleteSync(recursive: true);
      if (projB.existsSync()) projB.deleteSync(recursive: true);
    });

    final ipc = _PureFakeIpc();
    final wb1 = _PureStateNotifier(const WorkbenchState(connected: true, workspace: r'X:\fixture'), draftsDir: draftsTmp);
    final c1 = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb1)]);
    addTearDown(c1.dispose);
    c1.read(workbenchProvider);
    wb1.attachTestClient(ipc);

    wb1.setSidebarGroupMode('project');
    final keyA = 'proj:${ziNormalizeWorkspace(projA.path)}';
    final keyB = 'proj:${ziNormalizeWorkspace(projB.path)}';
    wb1.setSidebarGroupExpanded(keyA, false);
    wb1.setSidebarGroupExpanded('time:week', false);

    expect(await wb1.createOrOpenProject(path: projB.path, createNew: false), isTrue);
    expect(wb1.state.sidebarGroupExpanded[keyA], isFalse);
    expect(wb1.state.sidebarGroupExpanded[keyB], isTrue);
    // 按时间/组合视图来回切换不得重置已收纳的分组（全局统一展开态）。
    for (final mode in ['time', 'project_time', 'time_project', 'project']) {
      wb1.setSidebarGroupMode(mode);
      expect(wb1.state.sidebarGroupMode, mode);
      expect(wb1.state.sidebarGroupExpanded[keyA], isFalse, reason: mode);
      expect(wb1.state.sidebarGroupExpanded[keyB], isTrue, reason: mode);
      expect(wb1.state.sidebarGroupExpanded['time:week'], isFalse, reason: mode);
    }
    wb1.setSidebarNavMode('preview');
    expect(wb1.state.sidebarNavMode, 'sessions');
    wb1.setSidebarNavMode('bogus');
    expect(wb1.state.sidebarNavMode, 'sessions');
    wb1.setSidebarNavMode('bots');
    wb1.flushPersistenceForTest();
    await wb1.flushUiForTest();

    final wb2 = _PureStateNotifier(const WorkbenchState(connected: true, workspace: r'X:\fixture'), draftsDir: draftsTmp);
    final c2 = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb2)]);
    addTearDown(c2.dispose);
    c2.read(workbenchProvider);

    final loaded = wb2.loadUiStateForTest();
    expect(loaded.sidebarGroupMode, 'project');
    expect(loaded.sidebarGroupExpanded[keyA], isFalse);
    expect(loaded.sidebarGroupExpanded[keyB], isTrue);
    expect(loaded.sidebarGroupExpanded['time:week'], isFalse);
    expect(loaded.sidebarNavMode, 'bots');
  });

  test('Six-pane split layout and previews persist and recover across full daemon death, live daemon reconnect, and .bak fallback', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    final draftsTmp = Directory.systemTemp.createTempSync('ziagent_six_pane_');
    addTearDown(() => draftsTmp.existsSync() ? draftsTmp.deleteSync(recursive: true) : null);

    const name1 = '11111111-1111-1111-1111-111111111111';
    const name2 = '22222222-2222-2222-2222-222222222222';
    final split6 = SplitGridState(
      tlTabs: SplitPaneTabs.single(const SplitPaneContent.session('old_1')),
      blTabs: SplitPaneTabs.single(const SplitPaneContent.session('old_2')),
      tcTabs: SplitPaneTabs.single(const SplitPaneContent.session('old_3')),
      bcTabs: SplitPaneTabs.single(const SplitPaneContent.session('old_4')),
      trTabs: SplitPaneTabs.single(const SplitPaneContent.session('old_5')),
      brTabs: SplitPaneTabs.single(const SplitPaneContent.preview('old_1', tab: PreviewTabKind.terminal, previewKey: 'pane:ptab_9', title: '终端')),
      focused: SplitSlot.tc,
      colWeights: const [0.3, 0.4, 0.3, 0.25],
      rowWeights: const [[0.6, 0.2, 0.2], [0.5, 0.25, 0.25], [0.4, 0.3, 0.3], [0.34, 0.33, 0.33]],
    );
    final wb1 = _PureStateNotifier(
      WorkbenchState(
        connected: true,
        workspace: r'X:\fixture',
        openTabs: const ['old_1', 'old_2', 'old_3', 'old_4', 'old_5'],
        activeSessionId: 'old_3',
        freshNewSessionIds: const {'old_3', 'old_4', 'old_5'},
        sessionNames: const {'old_1': name1, 'old_2': name2},
        previews: const {
          'pane:ptab_9': PreviewState(
            visible: true,
            tabs: [PreviewTabState(id: 'ptab_9', tab: PreviewTabKind.terminal, title: '终端')],
            activeTabId: 'ptab_9',
          ),
        },
        split: split6,
      ),
      draftsDir: draftsTmp,
    );
    final c1 = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb1)]);
    addTearDown(c1.dispose);
    c1.read(workbenchProvider);
    wb1.flushPersistenceForTest();

    // Case A: daemon died (activeCat.open is empty), only 2 saved sessions exist on disk and 3 were fresh blank splits.
    final ipcDead = _PureFakeIpc()
      ..resumeSummaries[name1] = const SessionSummary(sessionId: 'new_1', name: name1, title: 'S1', workspace: r'X:\fixture', model: 'm')
      ..resumeSummaries[name2] = const SessionSummary(sessionId: 'new_2', name: name2, title: 'S2', workspace: r'X:\fixture', model: 'm');
    final wbDead = _PureStateNotifier(const WorkbenchState(connected: true, workspace: r'X:\fixture'), draftsDir: draftsTmp);
    final cDead = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wbDead)]);
    addTearDown(cDead.dispose);
    cDead.read(workbenchProvider);
    wbDead.attachTestClient(ipcDead);

    await wbDead.restoreTabsForTest(ipcDead, const SessionCatalog(workspace: r'X:\fixture', open: [], saved: []));
    expect(wbDead.state.split.paneCount, 6);
    expect(wbDead.state.paneContentFor(SplitSlot.tl)?.sessionId, 'new_1');
    expect(wbDead.state.paneContentFor(SplitSlot.ml)?.sessionId, 'new_2');
    expect(wbDead.state.paneContentFor(SplitSlot.mr)?.kind, SplitPaneKind.preview);
    expect(wbDead.state.paneContentFor(SplitSlot.mr)?.previewKey, 'pane:ptab_9');
    expect(wbDead.state.previews['pane:ptab_9']?.activeTab.tab, PreviewTabKind.terminal);
    expect(wbDead.state.split.focused, SplitSlot.tc);
    expect(wbDead.state.split.colWeights, [0.3, 0.4, 0.3, 0.25]);

    // Case B: corrupt primary tabs.json should transparently fall back to tabs.json.bak when daemon stays alive.
    wbDead.flushPersistenceForTest();
    final tabsFile = File('${draftsTmp.path}${Platform.pathSeparator}tabs.json');
    final bakFile = File('${tabsFile.path}.bak');
    bakFile.writeAsStringSync(tabsFile.readAsStringSync());
    tabsFile.writeAsStringSync('{corrupted_json');

    final ipcLive = _PureFakeIpc();
    final wbLive = _PureStateNotifier(const WorkbenchState(connected: true, workspace: r'X:\fixture'), draftsDir: draftsTmp);
    final cLive = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wbLive)]);
    addTearDown(cLive.dispose);
    cLive.read(workbenchProvider);
    wbLive.attachTestClient(ipcLive);

    await wbLive.restoreTabsForTest(
      ipcLive,
      const SessionCatalog(
        workspace: r'X:\fixture',
        open: [
          SessionSummary(sessionId: 'new_1', name: name1, title: 'S1', workspace: r'X:\fixture', model: 'm'),
          SessionSummary(sessionId: 'new_2', name: name2, title: 'S2', workspace: r'X:\fixture', model: 'm'),
        ],
        saved: [],
      ),
    );
    expect(wbLive.state.split.paneCount, 6);
    expect(wbLive.state.paneContentFor(SplitSlot.tl)?.sessionId, 'new_1');
    expect(wbLive.state.paneContentFor(SplitSlot.mr)?.previewKey, 'pane:ptab_9');
  });

  test('Boot-pending flush and empty-state flush never overwrite persisted layout; legacy 3x2 split files remap by old geometry; split-only sessions restore via saved catalog', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    final draftsTmp = Directory.systemTemp.createTempSync('ziagent_boot_restore_');
    addTearDown(() => draftsTmp.existsSync() ? draftsTmp.deleteSync(recursive: true) : null);
    const name1 = '11111111-1111-1111-1111-111111111111';
    const name2 = '22222222-2222-2222-2222-222222222222';
    final split2 = SplitGridState(
      tlTabs: SplitPaneTabs.single(const SplitPaneContent.session('old_1')),
      trTabs: SplitPaneTabs.single(const SplitPaneContent.session('old_2')),
      focused: SplitSlot.tr,
    );
    final wb1 = _PureStateNotifier(
      WorkbenchState(
        connected: true,
        workspace: r'X:\fixture',
        openTabs: const ['old_1'],
        activeSessionId: 'old_1',
        sessionNames: const {'old_1': name1, 'old_2': name2},
        split: split2,
      ),
      draftsDir: draftsTmp,
    );
    final c1 = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb1)]);
    addTearDown(c1.dispose);
    c1.read(workbenchProvider);
    wb1.attachTestClient(_PureFakeIpc());
    wb1.flushPersistenceForTest();
    final tabsFile = File('${draftsTmp.path}${Platform.pathSeparator}tabs.json');
    final savedLayout = tabsFile.readAsStringSync();
    expect(savedLayout, contains('"split"'));
    // old_2 只存在于分屏、不在顶部标签：落盘 tabs 里不应有它，split 引用必须保留。
    expect(savedLayout, contains('old_2'));

    // 1) 启动恢复未完成时的落盘（模拟开机首帧失焦 flush 空初始态）必须被封锁。
    final ipc2 = _PureFakeIpc()
      ..resumeSummaries[name1] = const SessionSummary(sessionId: 'new_1', name: name1, title: 'S1', workspace: r'X:\fixture', model: 'm')
      ..resumeSummaries[name2] = const SessionSummary(sessionId: 'new_2', name: name2, title: 'S2', workspace: r'X:\fixture', model: 'm');
    final wb2 = _PureStateNotifier(const WorkbenchState(connected: true, workspace: r'X:\fixture'), draftsDir: draftsTmp);
    final c2 = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb2)]);
    addTearDown(c2.dispose);
    c2.read(workbenchProvider);
    wb2.attachTestClient(ipc2);
    wb2.beginBootRestoreForTest();
    wb2.flushPersistenceForTest();
    expect(tabsFile.readAsStringSync(), savedLayout, reason: 'boot-pending flush must not overwrite persisted layout');
    // 恢复完成后布局（含分屏独有会话 old_2 经 saved 目录按 sid 补恢复）应完整还原。
    await wb2.restoreTabsForTest(
      ipc2,
      const SessionCatalog(
        workspace: r'X:\fixture',
        open: [],
        saved: [SavedSessionEntry(name: name2, sessionId: 'old_2', workspace: r'X:\fixture')],
      ),
    );
    expect(wb2.state.split.paneCount, 2);
    expect(wb2.state.paneContentFor(SplitSlot.tl)?.sessionId, 'new_1');
    expect(wb2.state.paneContentFor(SplitSlot.tr)?.sessionId, 'new_2');

    // 2) 无封锁标记时，空白状态落盘也不得覆盖已有布局（防御纵深）。
    final wb3 = _PureStateNotifier(const WorkbenchState(connected: true, workspace: r'X:\fixture'), draftsDir: draftsTmp);
    final c3 = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb3)]);
    addTearDown(c3.dispose);
    c3.read(workbenchProvider);
    wb3.attachTestClient(_PureFakeIpc());
    final beforeEmptyFlush = tabsFile.readAsStringSync();
    wb3.flushPersistenceForTest();
    expect(tabsFile.readAsStringSync(), beforeEmptyFlush, reason: 'empty-state flush must not overwrite persisted layout');

    // 3) 旧版 3x2 存档（槽位按旧名书写、权重表 3 项/每行 2 项）必须按旧几何映射到新网格。
    final legacy = {
      'version': 2,
      'active_index': 0,
      'tabs': [
        for (var i = 1; i <= 6; i++)
          {'session_id': 'leg_$i', 'name': 'legname$i', 'workspace': r'X:\fixture', 'is_fresh': false, 'was_busy': false},
      ],
      'split': {
        'focused': 'bc',
        'col_weights': [0.3, 0.4, 0.3],
        'row_weights': [[0.6, 0.4], [0.5, 0.5], [0.4, 0.6]],
        'slots': {
          'tl': {'active_index': 0, 'tabs': [{'kind': 'session', 'session_id': 'leg_1'}]},
          'bl': {'active_index': 0, 'tabs': [{'kind': 'session', 'session_id': 'leg_2'}]},
          'tc': {'active_index': 0, 'tabs': [{'kind': 'session', 'session_id': 'leg_3'}]},
          'bc': {'active_index': 0, 'tabs': [{'kind': 'session', 'session_id': 'leg_4'}]},
          'tr': {'active_index': 0, 'tabs': [{'kind': 'session', 'session_id': 'leg_5'}]},
          'br': {'active_index': 0, 'tabs': [{'kind': 'session', 'session_id': 'leg_6'}]},
        },
      },
    };
    tabsFile.writeAsStringSync(jsonEncode(legacy));
    final ipc4 = _PureFakeIpc()
      ..resumeSummaries['legname1'] = const SessionSummary(sessionId: 'ses1', name: 'legname1', title: '', workspace: r'X:\fixture', model: 'm')
      ..resumeSummaries['legname2'] = const SessionSummary(sessionId: 'ses2', name: 'legname2', title: '', workspace: r'X:\fixture', model: 'm')
      ..resumeSummaries['legname3'] = const SessionSummary(sessionId: 'ses3', name: 'legname3', title: '', workspace: r'X:\fixture', model: 'm')
      ..resumeSummaries['legname4'] = const SessionSummary(sessionId: 'ses4', name: 'legname4', title: '', workspace: r'X:\fixture', model: 'm')
      ..resumeSummaries['legname5'] = const SessionSummary(sessionId: 'ses5', name: 'legname5', title: '', workspace: r'X:\fixture', model: 'm')
      ..resumeSummaries['legname6'] = const SessionSummary(sessionId: 'ses6', name: 'legname6', title: '', workspace: r'X:\fixture', model: 'm');
    final wb4 = _PureStateNotifier(const WorkbenchState(connected: true, workspace: r'X:\fixture'), draftsDir: draftsTmp);
    final c4 = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb4)]);
    addTearDown(c4.dispose);
    c4.read(workbenchProvider);
    wb4.attachTestClient(ipc4);
    await wb4.restoreTabsForTest(ipc4, const SessionCatalog(workspace: r'X:\fixture', open: [], saved: []));
    expect(wb4.state.split.paneCount, 6);
    expect(wb4.state.paneContentFor(SplitSlot.tl)?.sessionId, 'ses1');
    expect(wb4.state.paneContentFor(SplitSlot.ml)?.sessionId, 'ses2', reason: 'legacy bl(0,1) must land on ml(0,1)');
    expect(wb4.state.paneContentFor(SplitSlot.tc)?.sessionId, 'ses3');
    expect(wb4.state.paneContentFor(SplitSlot.mc)?.sessionId, 'ses4', reason: 'legacy bc(1,1) must land on mc(1,1)');
    expect(wb4.state.paneContentFor(SplitSlot.t2)?.sessionId, 'ses5', reason: 'legacy tr(2,0) must land on t2(2,0)');
    expect(wb4.state.paneContentFor(SplitSlot.m2)?.sessionId, 'ses6', reason: 'legacy br(2,1) must land on m2(2,1)');
    expect(wb4.state.split.focused, SplitSlot.mc);

    // 4) 守护进程仍在（分支1）：某标签会话不在其瞬时 open 快照里、但在 saved 目录中，
    // 重启仍应按名恢复该标签，而不是当作已关闭丢弃。
    tabsFile.writeAsStringSync(jsonEncode({
      'version': 2,
      'active_index': 0,
      'tabs': [
        {'session_id': 'old_1', 'name': name1, 'workspace': r'X:\fixture', 'is_fresh': false, 'was_busy': true},
        {'session_id': 'old_2', 'name': name2, 'workspace': r'X:\fixture', 'is_fresh': false, 'was_busy': true},
      ],
    }));
    final ipc5 = _PureFakeIpc()
      ..resumeSummaries[name2] = const SessionSummary(sessionId: 'new_2', name: name2, title: 'S2', workspace: r'X:\fixture', model: 'm');
    final wb5 = _PureStateNotifier(const WorkbenchState(connected: true, workspace: r'X:\fixture'), draftsDir: draftsTmp);
    final c5 = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb5)]);
    addTearDown(c5.dispose);
    c5.read(workbenchProvider);
    wb5.attachTestClient(ipc5);
    await wb5.restoreTabsForTest(
      ipc5,
      const SessionCatalog(
        workspace: r'X:\fixture',
        open: [SessionSummary(sessionId: 'new_1', name: name1, title: 'S1', workspace: r'X:\fixture', model: 'm')],
        saved: [SavedSessionEntry(name: name2, sessionId: 'old_2', workspace: r'X:\fixture')],
      ),
    );
    expect(wb5.state.openTabs, containsAll(<String>['new_1', 'new_2']), reason: 'saved-catalog tabs must restore even when absent from the daemon open snapshot');
  });

  test('Catalog sync never prunes split-referenced tabs even when daemon catalog lags', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    final draftsTmp = Directory.systemTemp.createTempSync('ziagent_catalog_split_');
    addTearDown(() => draftsTmp.existsSync() ? draftsTmp.deleteSync(recursive: true) : null);
    final split2 = SplitGridState(
      tlTabs: const SplitPaneTabs(tabs: [SplitPaneContent.session('s1')]),
      trTabs: const SplitPaneTabs(tabs: [SplitPaneContent.session('s2')]),
      focused: SplitSlot.tr,
    );
    final wb = _PureStateNotifier(
      WorkbenchState(
        connected: true,
        workspace: r'X:\fixture',
        openTabs: const ['s1', 's2', 's3'],
        activeSessionId: 's1',
        sessionNames: {'s1': 'n1', 's2': 'n2', 's3': 'n3'},
        split: split2,
      ),
      draftsDir: draftsTmp,
    );
    final c = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb)]);
    addTearDown(c.dispose);
    c.read(workbenchProvider);
    wb.attachTestClient(_PureFakeIpc());

    // 守护进程目录暂时只剩 s1（迟到/落后快照）：s2 被分屏引用必须保留，s3 无引用应被对账摘除。
    wb.syncCatalogForTest(const SessionCatalog(workspace: r'X:\fixture', open: [SessionSummary(sessionId: 's1', name: 'n1', title: 'S1', workspace: r'X:\fixture', model: 'm')], saved: []));
    expect(wb.state.openTabs, containsAll(['s1', 's2']));
    expect(wb.state.openTabs, isNot(contains('s3')));
    expect(wb.state.split.paneCount, 2);
    expect(wb.state.paneContentFor(SplitSlot.tr)?.sessionId, 's2');
  });

  test('New chat with project workspace override adopts project as current workspace', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    final wb = _PureStateNotifier(const WorkbenchState(connected: true, workspace: r'X:\fixture'));
    final c = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb)]);
    addTearDown(c.dispose);
    c.read(workbenchProvider);
    final fake = _PureFakeIpc();
    wb.attachTestClient(fake);

    await wb.newSession(workspaceOverride: r'Z:\MyProject');

    final sid = wb.state.activeSessionId;
    expect(sid, isNotNull);
    expect(wb.state.sessionWorkspaces[sid], r'Z:\MyProject');
    expect(wb.state.workspace, r'Z:\MyProject', reason: 'project new chat must become the current workspace, not stay on the default');
    expect(wb.state.hasCustomWorkspace, isFalse, reason: 'adopting a project session must not mark the default workspace custom');
    expect(fake.defaultWorkspaceCalls, isEmpty, reason: 'opening a project session must never rewrite the default workspace');
  });

  test('New chat from sidebar lands in the split pane selected at click time, even if focus moves while creating', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    final draftsTmp = Directory.systemTemp.createTempSync('ziagent_newchat_split_');
    addTearDown(() => draftsTmp.existsSync() ? draftsTmp.deleteSync(recursive: true) : null);
    final split2 = SplitGridState(
      tlTabs: const SplitPaneTabs(tabs: [SplitPaneContent.session('s1')]),
      trTabs: const SplitPaneTabs(tabs: [SplitPaneContent.session('s2')]),
      focused: SplitSlot.tr,
    );
    final wb = _PureStateNotifier(
      WorkbenchState(
        connected: true,
        workspace: r'X:\fixture',
        openTabs: const ['s1', 's2'],
        activeSessionId: 's2',
        sessionNames: const {'s1': 'n1', 's2': 'n2'},
        split: split2,
      ),
      draftsDir: draftsTmp,
    );
    final c = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb)]);
    addTearDown(c.dispose);
    c.read(workbenchProvider);
    wb.attachTestClient(_PureFakeIpc());

    // 点击「新建对话」的瞬间选中第二分屏；创建会话的等待期间焦点被重置到首窗，
    // 新对话仍必须落在点击时选中的第二分屏，而不是默认掉进第一个分屏。
    final pending = wb.newSession();
    wb.focusSplitSlot(SplitSlot.tl);
    await pending;
    final created = wb.state.activeSessionId;
    expect(created, isNotNull);
    expect(wb.state.paneContentFor(SplitSlot.tr)?.sessionId, created);
    expect(wb.state.paneContentFor(SplitSlot.tl)?.sessionId, 's1');
    expect(wb.state.split.focused, SplitSlot.tr);
  });

  test('Opening a preview in dual-pane layout expands the right column instead of bottom-right', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    WorkbenchState dualSplit(SplitGridState split) => WorkbenchState(
          connected: true,
          workspace: r'X:\fixture',
          openTabs: const ['s1', 's2'],
          activeSessionId: 's1',
          sessionNames: const {'s1': 'n1', 's2': 'n2'},
          split: split,
        );

    Future<WorkbenchState> openPreviewIn(SplitGridState split) async {
      final wb = _PureStateNotifier(dualSplit(split));
      final c = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb)]);
      addTearDown(c.dispose);
      c.read(workbenchProvider);
      wb.attachTestClient(_PureFakeIpc());
      wb.openNewPreviewTab(PreviewTabKind.text, sessionId: 's1');
      return wb.state;
    }

    // 左列上下双分屏（TL+BL）：预览应在右列顶部展开为第三栏，而不是右下角（BR）加行。
    final stacked = await openPreviewIn(SplitGridState(
      tlTabs: const SplitPaneTabs(tabs: [SplitPaneContent.session('s1')]),
      blTabs: const SplitPaneTabs(tabs: [SplitPaneContent.session('s2')]),
      focused: SplitSlot.tl,
    ));
    expect(stacked.split.paneCount, 3);
    expect(stacked.paneContentFor(SplitSlot.tr)?.kind, SplitPaneKind.preview);
    expect(stacked.paneContentFor(SplitSlot.br)?.kind, isNot(SplitPaneKind.preview));

    // 左右双分屏（TL+TR）：已有会话整体左移，预览始终在最右。
    final sideBySide = await openPreviewIn(SplitGridState(
      tlTabs: const SplitPaneTabs(tabs: [SplitPaneContent.session('s1')]),
      trTabs: const SplitPaneTabs(tabs: [SplitPaneContent.session('s2')]),
      focused: SplitSlot.tl,
    ));
    expect(sideBySide.split.paneCount, 3);
    expect(sideBySide.paneContentFor(SplitSlot.tr)?.kind, SplitPaneKind.preview);
    expect(sideBySide.split.activeColumns.map((i) => sideBySide.paneContentFor(SplitSlot.grid[i].first)?.sessionId), ['s1','s2','s1']);
    expect(sideBySide.paneContentFor(SplitSlot.br)?.kind, isNot(SplitPaneKind.preview));
  });

  test('Two windows claim one directive; browser, HTML and txt use the right dock', () async {
    final tmp = await Directory.systemTemp.createTemp('zi-claim');
    addTearDown(()=>tmp.delete(recursive:true));
    _PureStateNotifier window() {
      final wb = _PureStateNotifier(WorkbenchState(connected:true,activeSessionId:'s1',openTabs:const ['s1','s2'],
        split:SplitGridState(tlTabs:const SplitPaneTabs(tabs:[SplitPaneContent.session('s1')]),
          trTabs:const SplitPaneTabs(tabs:[SplitPaneContent.session('s2')]))),draftsDir:Directory('${tmp.path}/drafts'));
      final c=ProviderContainer(overrides:[themePrefsProvider.overrideWith(_PureThemeNotifier.new),workbenchProvider.overrideWith(()=>wb)]);
      addTearDown(c.dispose); c.read(workbenchProvider); wb.attachTestClient(_PureFakeIpc()); return wb;
    }
    final a=window(), b=window();
    final claims=await Future.wait([a.claimPreview('s1',100,1),b.claimPreview('s1',100,1)]);
    expect(claims.where((v)=>v),hasLength(1));
    for (final d in const [PreviewDirectiveView(seq:1,kind:'browser',title:'Web',url:'https://example.org'),
      PreviewDirectiveView(seq:2,kind:'html',title:'HTML',content:'<p>sample</p>'),
      PreviewDirectiveView(seq:3,kind:'document',title:'TXT',path:'readme.txt',content:'hello')]) {
      await a.openPreviewDirective(d,sessionId:'s1');
      expect(a.state.previews['s1']!.activeTab.title,d.title);
      expect(a.state.paneContentFor(SplitSlot.tr)?.kind,SplitPaneKind.preview);
      expect(a.state.split.paneCount,3);
    }
  });

  test('Three-column top-bar drag reorders Left->Right without collapsing columns and multi-tab pane drag splits cleanly', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    final split3 = SplitGridState(
      tlTabs: const SplitPaneTabs(tabs: [SplitPaneContent.session('s_left'), SplitPaneContent.session('s_left_2')], activeIndex: 0),
      tcTabs: SplitPaneTabs.single(const SplitPaneContent.session('s_mid')),
      t2Tabs: SplitPaneTabs.single(const SplitPaneContent.session('s_right')),
      focused: SplitSlot.tl,
      colWeights: const [1 / 3, 1 / 3, 1 / 3],
    );
    final dropTarget = ZiSplitWorkspace.resolveDropTargetForGrid(
      split3,
      const Offset(0.88, 0.03),
      en: false,
      payload: const ZiPaneDragPayload.slot(SplitSlot.tl, title: 'Left'),
    );
    expect(dropTarget.moveColumn, isTrue);
    expect(dropTarget.slot, SplitSlot.t2);

    final wb = _PureStateNotifier(
      WorkbenchState(
        connected: true,
        openTabs: const ['s_left', 's_left_2', 's_mid', 's_right'],
        activeSessionId: 's_left',
        split: split3,
      ),
    );
    final c = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb)]);
    addTearDown(c.dispose);
    c.read(workbenchProvider);

    await wb.dropToSplitSlot(
      dropTarget.slot,
      const ZiPaneDragPayload.slot(SplitSlot.tl, title: 'Left'),
      moveColumn: dropTarget.moveColumn,
    );
    expect(wb.state.split.activeColumns, [0, 1, 2]);
    expect(wb.state.paneContentFor(SplitSlot.tl)?.sessionId, 's_mid');
    expect(wb.state.paneContentFor(SplitSlot.tc)?.sessionId, 's_right');
    expect(wb.state.paneContentFor(SplitSlot.t2)?.sessionId, 's_left');

    // Drag second tab from tr (which holds [s_left, s_left_2]) down to br.
    final tabDrag = ZiSplitWorkspace.resolveDropTargetForGrid(
      wb.state.split,
      const Offset(0.88, 0.78),
      en: false,
      payload: ZiPaneDragPayload.tab(SplitSlot.t2, 1, const SplitPaneContent.session('s_left_2')),
    );
    expect(tabDrag.slot, SplitSlot.m2);
    await wb.dropToSplitSlot(
      tabDrag.slot,
      ZiPaneDragPayload.tab(SplitSlot.t2, 1, const SplitPaneContent.session('s_left_2')),
      insertTopRow: tabDrag.insertTopRow,
      insertRightCol: tabDrag.insertRightCol,
    );
    expect(wb.state.paneContentFor(SplitSlot.m2)?.sessionId, 's_left_2');
    expect(wb.state.split.tabsFor(SplitSlot.t2).tabs.length, 1);
  });

  test('Insert center column in [0,1] dual layout shifts the right pane instead of upserting into it', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    final dual01 = SplitGridState(
      tlTabs: const SplitPaneTabs(tabs: [SplitPaneContent.session('s_left'), SplitPaneContent.session('s_left_2')], activeIndex: 0),
      tcTabs: SplitPaneTabs.single(const SplitPaneContent.session('s_right')),
      focused: SplitSlot.tl,
    );
    final seam = ZiSplitWorkspace.resolveDropTargetForGrid(
      dual01,
      const Offset(0.61, 0.2),
      en: false,
      payload: ZiPaneDragPayload.tab(SplitSlot.tl, 1, const SplitPaneContent.session('s_left_2')),
    );
    expect(seam.insertColumnIndex, 1);
    final wb = _PureStateNotifier(
      WorkbenchState(
        connected: true,
        openTabs: const ['s_left', 's_left_2', 's_right'],
        activeSessionId: 's_left',
        split: dual01,
      ),
    );
    final c = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb)]);
    addTearDown(c.dispose);
    c.read(workbenchProvider);
    await wb.dropToSplitSlot(
      seam.slot,
      ZiPaneDragPayload.tab(SplitSlot.tl, 1, const SplitPaneContent.session('s_left_2')),
      insertColumnIndex: seam.insertColumnIndex,
    );
    expect(wb.state.split.activeColumns, [0, 1, 2]);
    expect(wb.state.paneContentFor(SplitSlot.tl)?.sessionId, 's_left');
    expect(wb.state.paneContentFor(SplitSlot.tc)?.sessionId, 's_left_2');
    expect(wb.state.paneContentFor(SplitSlot.t2)?.sessionId, 's_right');
  });

  test('splitRightFrom in [0,1] dual inserts right of source pane and [0,2] seam insert still fills tc', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    // [0,1]：从左列标签向右分屏应插在左列正右侧（tc），原中列右移至 tr。
    final wb2 = _PureStateNotifier(
      WorkbenchState(
        connected: true,
        openTabs: const ['s_left', 's_left_2', 's_right'],
        activeSessionId: 's_left',
        split: SplitGridState(
          tlTabs: const SplitPaneTabs(tabs: [SplitPaneContent.session('s_left'), SplitPaneContent.session('s_left_2')], activeIndex: 0),
          tcTabs: SplitPaneTabs.single(const SplitPaneContent.session('s_right')),
          focused: SplitSlot.tl,
        ),
      ),
    );
    final c2 = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb2)]);
    addTearDown(c2.dispose);
    c2.read(workbenchProvider);
    wb2.splitRightFrom(SplitSlot.tl, const SplitPaneContent.session('s_left_2'), removeFromSlot: SplitSlot.tl, removeFromIndex: 1);
    expect(wb2.state.split.activeColumns, [0, 1, 2]);
    expect(wb2.state.paneContentFor(SplitSlot.tc)?.sessionId, 's_left_2');
    expect(wb2.state.paneContentFor(SplitSlot.t2)?.sessionId, 's_right');

    // [0,2] 回归：中列为空时缝隙插入直接落 tc，右列不变。
    final dual02 = SplitGridState(
      tlTabs: const SplitPaneTabs(tabs: [SplitPaneContent.session('s_left'), SplitPaneContent.session('s_left_2')], activeIndex: 0),
      trTabs: SplitPaneTabs.single(const SplitPaneContent.session('s_right')),
      focused: SplitSlot.tl,
    );
    final seam = ZiSplitWorkspace.resolveDropTargetForGrid(
      dual02,
      const Offset(0.54, 0.2),
      en: false,
      payload: ZiPaneDragPayload.tab(SplitSlot.tl, 1, const SplitPaneContent.session('s_left_2')),
    );
    expect(seam.insertColumnIndex, 1);
    final wb3 = _PureStateNotifier(
      WorkbenchState(connected: true, openTabs: const ['s_left', 's_left_2', 's_right'], activeSessionId: 's_left', split: dual02),
    );
    final c3 = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb3)]);
    addTearDown(c3.dispose);
    c3.read(workbenchProvider);
    await wb3.dropToSplitSlot(
      seam.slot,
      ZiPaneDragPayload.tab(SplitSlot.tl, 1, const SplitPaneContent.session('s_left_2')),
      insertColumnIndex: seam.insertColumnIndex,
    );
    expect(wb3.state.split.activeColumns, [0, 1, 2]);
    expect(wb3.state.paneContentFor(SplitSlot.tc)?.sessionId, 's_left_2');
    expect(wb3.state.paneContentFor(SplitSlot.t2)?.sessionId, 's_right');
  });

  test('split column weights stay length-4 up to four columns without RangeError (gray-screen regression 2026-12-12)', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    // 历史缺陷：列数1->2/2->3 时 _rebalanceNewSplitWeights 写入3项 colWeights，
    // 再分到第4列时 normalizedColWeights 索引3越界，在 LayoutBuilder 内抛错被
    // release ErrorWidget 替换，整个内容区灰屏（日志 20:27:57 RangeError 0..2:3）。
    final wb = _PureStateNotifier(
      WorkbenchState(
        connected: true,
        openTabs: const ['s1', 's2', 's3', 's4'],
        activeSessionId: 's1',
        split: const SplitGridState(
          tlTabs: SplitPaneTabs(
            tabs: [
              SplitPaneContent.session('s1'),
              SplitPaneContent.session('s2'),
              SplitPaneContent.session('s3'),
              SplitPaneContent.session('s4'),
            ],
            activeIndex: 0,
          ),
        ),
      ),
    );
    final c = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb)]);
    addTearDown(c.dispose);
    c.read(workbenchProvider);
    void expectWeightsSane(int cols) {
      expect(wb.state.split.colWeights.length, 4);
      expect(wb.state.split.rowWeights.length, 4);
      expect(wb.state.split.rowWeights.every((r) => r.length == 3), isTrue);
      final norms = wb.state.split.normalizedColWeights();
      expect(norms.length, cols);
      expect(norms.fold<double>(0, (a, b) => a + b), closeTo(1.0, 1e-9));
    }

    wb.splitRightFrom(SplitSlot.tl, const SplitPaneContent.session('s2'), removeFromSlot: SplitSlot.tl, removeFromIndex: 1);
    expect(wb.state.split.activeColumns.length, 2);
    expectWeightsSane(2);
    wb.splitRightFrom(SplitSlot.tc, const SplitPaneContent.session('s3'), removeFromSlot: SplitSlot.tl, removeFromIndex: 1);
    expect(wb.state.split.activeColumns.length, 3);
    expectWeightsSane(3);
    wb.splitRightFrom(SplitSlot.t2, const SplitPaneContent.session('s4'), removeFromSlot: SplitSlot.tl, removeFromIndex: 1);
    expect(wb.state.split.activeColumns, [0, 1, 2, 3]);
    expectWeightsSane(4);

    // 直构截断表（旧档残留）也不得在归一化/复制时越界。
    final trunc = SplitGridState(
      tlTabs: SplitPaneTabs.single(const SplitPaneContent.session('s1')),
      trTabs: SplitPaneTabs.single(const SplitPaneContent.session('s2')),
      colWeights: const [1 / 3, 1 / 3, 1 / 3],
      rowWeights: const [
        [0.5, 0.5],
      ],
    );
    expect(trunc.normalizedColWeights().length, 2);
    expect(trunc.normalizedRowWeights(3).length, 1);
    final repaired = trunc.copyWith();
    expect(repaired.colWeights.length, 4);
    expect(repaired.rowWeights.length, 4);
    expect(repaired.rowWeights.every((r) => r.length == 3), isTrue);
  });

  test('split drop zones: dual-pane seam/left/right insert and generic session drop honors insertColumnIndex', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    // 两竖列 [0,1]：默认列宽归一化后分界约 0.571。
    final dual01 = SplitGridState(
      tlTabs: SplitPaneTabs.single(const SplitPaneContent.session('s_left')),
      tcTabs: SplitPaneTabs.single(const SplitPaneContent.session('s_right')),
      focused: SplitSlot.tl,
    );
    ZiPaneDragPayload sess(String sid) => ZiPaneDragPayload.session(sid, title: sid);
    final seam = ZiSplitWorkspace.resolveDropTargetForGrid(dual01, const Offset(0.57, 0.2), en: false, payload: sess('s3'));
    expect(seam.insertColumnIndex, 1, reason: 'middle seam must insert a new center column');
    final left = ZiSplitWorkspace.resolveDropTargetForGrid(dual01, const Offset(0.05, 0.2), en: false, payload: sess('s3'));
    expect(left.insertColumnIndex, 0, reason: 'far-left edge must offer a new leftmost column');
    final right = ZiSplitWorkspace.resolveDropTargetForGrid(dual01, const Offset(0.95, 0.2), en: false, payload: sess('s3'));
    expect(right.insertRightCol, isTrue);
    expect(right.insertColumnIndex, 2);
    final body = ZiSplitWorkspace.resolveDropTargetForGrid(dual01, const Offset(0.3, 0.2), en: false, payload: sess('s3'));
    expect(body.insertColumnIndex, isNull, reason: 'pane body keeps drop-into-pane semantics');

    Future<_PureStateNotifier> buildDual() async {
      final wb = _PureStateNotifier(
        WorkbenchState(
          connected: true,
          openTabs: const ['s_left', 's_right', 's3'],
          activeSessionId: 's_left',
          split: dual01,
        ),
      );
      final c = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb)]);
      addTearDown(c.dispose);
      c.read(workbenchProvider);
      return wb;
    }

    // 回归：通用 session 拖拽此前忽略 insertColumnIndex，放中缝只变成右窗格的新标签。
    final wbMid = await buildDual();
    await wbMid.dropToSplitSlot(SplitSlot.tc, sess('s3'), insertColumnIndex: 1);
    expect(wbMid.state.split.activeColumns, [0, 1, 2]);
    expect(wbMid.state.paneContentFor(SplitSlot.tl)?.sessionId, 's_left');
    expect(wbMid.state.paneContentFor(SplitSlot.tc)?.sessionId, 's3');
    expect(wbMid.state.paneContentFor(SplitSlot.t2)?.sessionId, 's_right');

    final wbLeft = await buildDual();
    await wbLeft.dropToSplitSlot(SplitSlot.tl, sess('s3'), insertColumnIndex: 0);
    expect(wbLeft.state.split.activeColumns, [0, 1, 2]);
    expect(wbLeft.state.paneContentFor(SplitSlot.tl)?.sessionId, 's3');
    expect(wbLeft.state.paneContentFor(SplitSlot.tc)?.sessionId, 's_left');
    expect(wbLeft.state.paneContentFor(SplitSlot.t2)?.sessionId, 's_right');
  });

  test('middle-seam insert from the right-hand pane itself inserts a center column (video regression)', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    // 视频场景：右窗格有两张标签，把非活动标签拖向两列之间的中缝插成新列。
    // 中缝落点 slot 恰等于源窗格（缝隙右邻），此前 tab/slot 分支的“原地放下”
    // 早返回未豁免 insertColumnIndex，直接吞掉拖放（只重排标签），而左缘/右缘
    // 因落点不同或 insertRightCol=true 却正常——即“插入中间不行、其他位置可以”。
    final dualFromRight = SplitGridState(
      tlTabs: SplitPaneTabs.single(const SplitPaneContent.session('s_left')),
      tcTabs: const SplitPaneTabs(tabs: [SplitPaneContent.session('s_drag'), SplitPaneContent.session('s_right')], activeIndex: 1),
      focused: SplitSlot.tl,
    );
    final seamTab = ZiSplitWorkspace.resolveDropTargetForGrid(
      dualFromRight,
      const Offset(0.57, 0.2),
      en: false,
      payload: ZiPaneDragPayload.tab(SplitSlot.tc, 0, const SplitPaneContent.session('s_drag')),
    );
    expect(seamTab.insertColumnIndex, 1);
    expect(seamTab.slot, SplitSlot.tc, reason: 'seam slot is the source pane itself when dragging the right pane leftwards to the middle');
    final wbTab = _PureStateNotifier(
      WorkbenchState(
        connected: true,
        openTabs: const ['s_left', 's_drag', 's_right'],
        activeSessionId: 's_left',
        split: dualFromRight,
      ),
    );
    final cTab = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wbTab)]);
    addTearDown(cTab.dispose);
    cTab.read(workbenchProvider);
    await wbTab.dropToSplitSlot(
      seamTab.slot,
      ZiPaneDragPayload.tab(SplitSlot.tc, 0, const SplitPaneContent.session('s_drag')),
      insertColumnIndex: seamTab.insertColumnIndex,
    );
    expect(wbTab.state.split.activeColumns, [0, 1, 2]);
    expect(wbTab.state.paneContentFor(SplitSlot.tl)?.sessionId, 's_left');
    expect(wbTab.state.paneContentFor(SplitSlot.tc)?.sessionId, 's_drag', reason: 'dragged tab must land in a new center column');
    expect(wbTab.state.paneContentFor(SplitSlot.t2)?.sessionId, 's_right');
    expect(wbTab.state.split.tabsFor(SplitSlot.t2).tabs.length, 1);

    // 整窗格拖拽同理：源列有多行才允许新增列，右列顶窗格拖向中缝应插入新中列。
    final wbSlot = _PureStateNotifier(
      WorkbenchState(
        connected: true,
        openTabs: const ['s_left', 's_top', 's_bottom'],
        activeSessionId: 's_left',
        split: SplitGridState(
          tlTabs: SplitPaneTabs.single(const SplitPaneContent.session('s_left')),
          tcTabs: SplitPaneTabs.single(const SplitPaneContent.session('s_top')),
          mcTabs: SplitPaneTabs.single(const SplitPaneContent.session('s_bottom')),
          focused: SplitSlot.tl,
        ),
      ),
    );
    final cSlot = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wbSlot)]);
    addTearDown(cSlot.dispose);
    cSlot.read(workbenchProvider);
    final seamSlot = ZiSplitWorkspace.resolveDropTargetForGrid(
      wbSlot.state.split,
      const Offset(0.57, 0.2),
      en: false,
      payload: const ZiPaneDragPayload.slot(SplitSlot.tc, title: 'Top'),
    );
    expect(seamSlot.insertColumnIndex, 1);
    expect(seamSlot.slot, SplitSlot.tc);
    await wbSlot.dropToSplitSlot(
      seamSlot.slot,
      const ZiPaneDragPayload.slot(SplitSlot.tc, title: 'Top'),
      insertColumnIndex: seamSlot.insertColumnIndex,
    );
    expect(wbSlot.state.split.activeColumns, [0, 1, 2]);
    expect(wbSlot.state.paneContentFor(SplitSlot.tl)?.sessionId, 's_left');
    expect(wbSlot.state.paneContentFor(SplitSlot.tc)?.sessionId, 's_top');
    expect(wbSlot.state.paneContentFor(SplitSlot.t2)?.sessionId, 's_bottom');
  });

  test('Cross-window tab wire payload transfers session with draft and detaches source cleanly', () async {
    TestWidgetsFlutterBinding.ensureInitialized();
    final draftsTmp = Directory.systemTemp.createTempSync('ziagent_xwin_');
    addTearDown(() => draftsTmp.existsSync() ? draftsTmp.deleteSync(recursive: true) : null);

    final ipcSrc = _PureFakeIpc();
    final wbSrc = _PureStateNotifier(
      const WorkbenchState(
        connected: true,
        workspace: r'X:\fixture',
        openTabs: ['ses_a', 'ses_b'],
        activeSessionId: 'ses_b',
        sessionNames: {'ses_b': 'name_b'},
        sessionWorkspaces: {'ses_b': r'X:\fixture'},
      ),
      draftsDir: draftsTmp,
    );
    final cSrc = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wbSrc)]);
    addTearDown(cSrc.dispose);
    cSrc.read(workbenchProvider);
    wbSrc.attachTestClient(ipcSrc);
    wbSrc.setDraft('ses_b', '跨窗口草稿内容');

    const dragPayload = ZiPaneDragPayload.session('ses_b', title: 'Tab B', fromTabBar: true);
    final wire = jsonDecode(wbSrc.buildCrossDragWireJson(dragPayload)) as Map<String, dynamic>;
    final parsed = ZiPaneDragPayload.fromWireMap(wire);
    expect(parsed?.kind, 'session');
    expect(parsed?.sessionId, 'ses_b');
    expect(parsed?.isCrossWindowTabEligible, isTrue);

    final ipcDst = _PureFakeIpc();
    final wbDst = _PureStateNotifier(
      const WorkbenchState(
        connected: true,
        workspace: r'X:\fixture',
        openTabs: ['ses_x', 'ses_y'],
        activeSessionId: 'ses_x',
      ),
      draftsDir: draftsTmp,
    );
    final cDst = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wbDst)]);
    addTearDown(cDst.dispose);
    cDst.read(workbenchProvider);
    wbDst.attachTestClient(ipcDst);

    final accepted = await wbDst.acceptCrossWindowTabDrop(wire, captionInsertIndex: 1);
    expect(accepted, isTrue);
    expect(wbDst.state.openTabs, ['ses_x', 'ses_b', 'ses_y']);
    expect(wbDst.state.activeSessionId, 'ses_b');
    expect(wbDst.state.drafts['ses_b'], '跨窗口草稿内容');

    await wbSrc.detachTransferredTab(dragPayload, closeWindowIfEmpty: false);
    expect(wbSrc.state.openTabs, ['ses_a']);
    expect(ipcSrc.unsubscribedSids, contains('ses_b'));
    expect(ipcSrc.closedSids, isEmpty);
  });

  testWidgets('Composer Stop and Send buttons remain strictly mutually exclusive while busy', (tester) async {
    const busySession = SessionStateView(
      sessionId: 'ses_busy',
      sessionTitle: 'Busy',
      model: 'm',
      effort: 'medium',
      busy: true,
    );
    const prefs = ZiThemePrefs();
    final palette = prefs.resolvePalette();
    final wb = _PureStateNotifier(
      const WorkbenchState(
        connected: true,
        openTabs: ['ses_busy'],
        activeSessionId: 'ses_busy',
        sessions: {'ses_busy': busySession},
      ),
    );

    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          themePrefsProvider.overrideWith(_PureThemeNotifier.new),
          workbenchProvider.overrideWith(() => wb),
        ],
        child: Directionality(
          textDirection: TextDirection.ltr,
          child: Overlay(
            initialEntries: [
              OverlayEntry(
                builder: (_) => Align(
                  alignment: Alignment.bottomCenter,
                  child: SizedBox(
                    width: 680,
                    height: 220,
                    child: ZiComposerBar(
                      session: busySession,
                      sessionId: 'ses_busy',
                      palette: palette,
                      prefs: prefs,
                    ),
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
    await tester.pump();

    expect(find.byKey(const ValueKey('stop-sphere')), findsOneWidget);
    expect(find.byKey(const ValueKey('send-arrow')), findsNothing);

    wb.setDraft('ses_busy', 'queue message');
    await tester.pumpAndSettle();

    expect(find.byKey(const ValueKey('send-arrow')), findsOneWidget);
    expect(find.byKey(const ValueKey('stop-sphere')), findsNothing);
  });

  // 回归：恢复流程分屏逐步物化 + 预览标签栏 DragTarget 自捕获曾无限套娃
  // （preview_tab_bar.dart builder 返回变量本身被重赋值为 DragTarget），整片
  // 预览窗格在发布版变纯灰、调试版整窗红屏。逐步状态切换必须全程无异常。
  test('caption split tab segments align with pane geometry (top-row tabs)', () {
    TestWidgetsFlutterBinding.ensureInitialized();
    final dual = SplitGridState(
      tlTabs: SplitPaneTabs.single(const SplitPaneContent.session('s1')),
      tcTabs: SplitPaneTabs.single(const SplitPaneContent.session('s2')),
    );
    // sidebar shown: padL=0, avail=1000-4-4=992, norms [0.4,0.3]/0.7
    final segs = ZiCaptionSplitTabBars.segmentsFor(dual, totalWidth: 1000, leadingWidth: 0, sidebarShown: true);
    expect(segs.length, 2);
    expect(segs[0].slot, SplitSlot.tl);
    expect(segs[0].left, 0);
    expect(segs[0].width, closeTo(566.857, 0.01));
    expect(segs[1].slot, SplitSlot.tc);
    expect(segs[1].left, closeTo(570.857, 0.01));
    expect(segs[1].width, closeTo(425.143, 0.01));
    // sidebar hidden: padL=4, leading 74 -> first segment clamped to 0, second shifted by leading
    final segsH = ZiCaptionSplitTabBars.segmentsFor(dual, totalWidth: 1000, leadingWidth: 74, sidebarShown: false);
    expect(segsH[0].left, 0);
    expect(segsH[1].left, closeTo(498.571, 0.01));
    // lower-row-only column gets no caption segment (its bar stays in-pane)
    final lowerOnly = SplitGridState(
      tlTabs: SplitPaneTabs.single(const SplitPaneContent.session('s1')),
      brTabs: SplitPaneTabs.single(const SplitPaneContent.session('s2')),
    );
    final segsL = ZiCaptionSplitTabBars.segmentsFor(lowerOnly, totalWidth: 1000, leadingWidth: 0, sidebarShown: true);
    expect(segsL.map((s) => s.slot), [SplitSlot.tl]);
  });

  testWidgets('throwing subtree renders ZiErrorPlaceholder instead of gray box', (tester) async {
    final prevBuilder = ErrorWidget.builder;
    addTearDown(() => ErrorWidget.builder = prevBuilder);
    ErrorWidget.builder = (details) => const ZiErrorPlaceholder();
    await tester.pumpWidget(
      Directionality(
        textDirection: TextDirection.ltr,
        child: Builder(builder: (_) => throw StateError('boom')),
      ),
    );
    await tester.pump();
    expect(find.byType(ZiErrorPlaceholder), findsOneWidget);
    tester.takeException();
  });

  testWidgets('shell builds split with truncated weight tables and preview pane without graying', (tester) async {
    tester.view.physicalSize = const Size(2400, 1300);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);
    const hostSid = 'ses_host';
    const sessions = {
      'ses_tl': SessionStateView(sessionId: 'ses_tl', sessionTitle: 'TL', model: 'm'),
      'ses_tc': SessionStateView(sessionId: 'ses_tc', sessionTitle: 'TC', model: 'm'),
      hostSid: SessionStateView(sessionId: hostSid, sessionTitle: 'Host', model: 'm', busy: true),
    };
    const previews = {
      hostSid: PreviewState(
        visible: true,
        activeTabId: 'tab_0',
        tabs: [PreviewTabState(id: 'tab_0', tab: PreviewTabKind.image, title: 'preview-now.png')],
      ),
    };
    // 直构截断表（旧存档/6-pane 历史数据形态）：第4列存在但 colWeights 仅3项、行表残缺。
    // 修复前 buildGrid 在此抛 RangeError -> 整区灰屏；修复后须正常构建且顶部标签齐全。
    const truncated = SplitGridState(
      focused: SplitSlot.tc,
      tlTabs: SplitPaneTabs(tabs: [SplitPaneContent.session('ses_tl')]),
      tcTabs: SplitPaneTabs(tabs: [SplitPaneContent.session('ses_tc')]),
      trTabs: SplitPaneTabs(tabs: [SplitPaneContent.preview(hostSid)]),
      colWeights: [0.3, 0.4, 0.3],
      rowWeights: [
        [0.6, 0.4],
        [0.5, 0.5],
      ],
    );
    final wb = _PureStateNotifier(
      WorkbenchState(
        connected: true,
        openTabs: const ['ses_tl', 'ses_tc', hostSid],
        activeSessionId: hostSid,
        sessions: sessions,
        previews: previews,
        split: truncated,
      ),
    );
    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          themePrefsProvider.overrideWith(_IceThemeNotifier.new),
          workbenchProvider.overrideWith(() => wb),
        ],
        child: Directionality(
          textDirection: TextDirection.ltr,
          child: Overlay(
            initialEntries: [
              OverlayEntry(builder: (_) => const ZiWorkbenchShell()),
            ],
          ),
        ),
      ),
    );
    await tester.pump();
    expect(tester.takeException(), isNull, reason: 'truncated split frame1');
    await tester.pump(const Duration(milliseconds: 300));
    expect(tester.takeException(), isNull, reason: 'truncated split frame2');
    expect(find.byType(ZiErrorPlaceholder), findsNothing);
    // 首行三列标签栏都在顶部标题行（tl/tc/tr 各一），窗格内不再重复渲染首行标签栏
    expect(find.byType(ZiSlotTabBar), findsNWidgets(3));
    // 顶部标签段空白区拖窗口，不再是整窗格拖拽起点
    final bars = tester.widgetList<ZiSlotTabBar>(find.byType(ZiSlotTabBar)).toList();
    expect(bars.every((b) => b.windowDragOnBlank), isTrue);
    // 单标签窗格：拖标签即整窗格拖拽（slot 载荷），多标签时仍为普通标签拖拽。
    final chipDraggables = tester
        .widgetList<ZiDraggable<ZiPaneDragPayload>>(
          find.descendant(
            of: find.byType(ZiSlotTabBar),
            matching: find.byType(ZiDraggable<ZiPaneDragPayload>),
          ),
        )
        .toList();
    expect(chipDraggables, isNotEmpty);
    expect(chipDraggables.every((d) => d.data?.kind == 'slot'), isTrue);
  });

  testWidgets('shell recovery transitions (split materialize + preview tabs) build without error', (tester) async {
    tester.view.physicalSize = const Size(2400, 1300);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.reset);

    const hostSid = 'ses_host';
    const sessions = {
      'ses_tl': SessionStateView(sessionId: 'ses_tl', sessionTitle: 'TL', model: 'm'),
      'ses_tc': SessionStateView(sessionId: 'ses_tc', sessionTitle: 'TC', model: 'm'),
      hostSid: SessionStateView(sessionId: hostSid, sessionTitle: 'Host', model: 'm', busy: true),
    };
    const previews = {
      hostSid: PreviewState(
        visible: true,
        activeTabId: 'tab_0',
        tabs: [PreviewTabState(id: 'tab_0', tab: PreviewTabKind.image, title: 'preview-now.png')],
      ),
    };
    const splitTlOnly = SplitGridState(
      tlTabs: SplitPaneTabs(tabs: [SplitPaneContent.session('ses_tl')]),
    );
    const splitTwo = SplitGridState(
      focused: SplitSlot.tc,
      tlTabs: SplitPaneTabs(tabs: [SplitPaneContent.session('ses_tl')]),
      tcTabs: SplitPaneTabs(tabs: [SplitPaneContent.session('ses_tc'), SplitPaneContent.session(hostSid)], activeIndex: 1),
    );
    const splitThree = SplitGridState(
      focused: SplitSlot.tc,
      tlTabs: SplitPaneTabs(tabs: [SplitPaneContent.session('ses_tl')]),
      tcTabs: SplitPaneTabs(tabs: [SplitPaneContent.session('ses_tc'), SplitPaneContent.session(hostSid)], activeIndex: 1),
      trTabs: SplitPaneTabs(tabs: [SplitPaneContent.preview(hostSid)]),
    );

    final wb = _PureStateNotifier(const WorkbenchState(connected: true));
    await tester.pumpWidget(
      ProviderScope(
        overrides: [
          themePrefsProvider.overrideWith(_IceThemeNotifier.new),
          workbenchProvider.overrideWith(() => wb),
        ],
        child: Directionality(
          textDirection: TextDirection.ltr,
          child: Overlay(
            initialEntries: [
              OverlayEntry(builder: (_) => const ZiWorkbenchShell()),
            ],
          ),
        ),
      ),
    );

    Future<void> step(String name, WorkbenchState next) async {
      wb.state = next;
      await tester.pump();
      expect(tester.takeException(), isNull, reason: '$name frame1');
      await tester.pump(const Duration(milliseconds: 300));
      expect(tester.takeException(), isNull, reason: '$name frame2');
    }

    await tester.pump();
    expect(tester.takeException(), isNull, reason: 'initial');
    await step(
      'tabs-open-docked',
      wb.state.copyWith(openTabs: const ['ses_tl', 'ses_tc', hostSid], activeSessionId: hostSid, sessions: sessions),
    );
    await step('split-tl', wb.state.copyWith(split: splitTlOnly));
    await step('split-two', wb.state.copyWith(split: splitTwo));
    await step('split-three+previews', wb.state.copyWith(split: splitThree, previews: previews));
    for (var i = 0; i < 3; i++) {
      await step(
        'stream-$i',
        wb.state.copyWith(sessions: {
          ...sessions,
          hostSid: SessionStateView(
            sessionId: hostSid,
            sessionTitle: 'Host',
            model: 'm',
            busy: true,
            jobs: [JobView(jobId: 'j$i', command: 'bash', cwd: '.', status: 'running', elapsedSecs: i, tail: 'x' * (i + 1))],
          ),
        }),
      );
    }
    await step('settings-open', wb.state.copyWith(settingsOpen: true));
    await step('settings-close', wb.state.copyWith(settingsOpen: false));
  });

  group('Glass frost settings (blur / opacity / saturation wiring)', () {
    test('ZiThemePrefs clamps frost fields and round-trips them losslessly', () {
      final clamped = ZiThemePrefs.fromJsonMap(const {
        'frost_opacity': 0.05,
        'frost_blur': 99,
        'frost_saturation': 3.0,
        'desktop_backdrop_opacity': -0.5,
      });
      expect(clamped.frostOpacity, 0.20);
      expect(clamped.frostBlur, 40.0);
      expect(clamped.frostSaturation, 2.0);
      expect(clamped.desktopBackdropOpacity, 0.0);

      const src = ZiThemePrefs(frostOpacity: 0.42, frostBlur: 17, frostSaturation: 1.3, desktopBackdropOpacity: 0.6);
      final restored = ZiThemePrefs.fromJsonMap(src.toJsonMap());
      expect(restored.frostOpacity, 0.42);
      expect(restored.frostBlur, 17.0);
      expect(restored.frostSaturation, 1.3);
      expect(restored.desktopBackdropOpacity, 0.6);

      final defaults = ZiThemePrefs.fromJsonMap(const {});
      expect(defaults.frostOpacity, ZiDesignMetrics.defaultFrostOpacity);
      expect(defaults.frostBlur, ZiDesignMetrics.defaultFrostBlur);
      expect(defaults.frostSaturation, ZiDesignMetrics.defaultFrostSaturation);
      expect(defaults.desktopBackdropOpacity, 0.0);
    });

    testWidgets('ZiGlassPanel pane alpha widens monotonically with frostOpacity', (tester) async {
      Future<double> paneAlpha(ZiThemePreset preset, double op) async {
        final prefs = ZiThemePrefs(preset: preset, frostOpacity: op);
        await tester.pumpWidget(
          Directionality(
            textDirection: TextDirection.ltr,
            child: ZiGlassPanel.fromPrefs(
              palette: prefs.resolvePalette(),
              prefs: prefs,
              layer: ZiGlassLayer.pane,
              child: const SizedBox(width: 200, height: 120),
            ),
          ),
        );
        final container = tester.widgetList<Container>(find.byType(Container)).firstWhere(
              (w) => w.decoration is BoxDecoration && (w.decoration as BoxDecoration).gradient != null,
            );
        return (((container.decoration as BoxDecoration).gradient) as LinearGradient).colors.first.a;
      }

      // 深色（纯黑）：旧曲线全程仅动约 0.16，新曲线必须单调拉宽且跨度 ≥0.25。
      final darkLo = await paneAlpha(ZiThemePreset.pureBlack, 0.2);
      final darkMid = await paneAlpha(ZiThemePreset.pureBlack, 0.58);
      final darkHi = await paneAlpha(ZiThemePreset.pureBlack, 1.0);
      expect(darkLo, lessThan(darkMid));
      expect(darkMid, lessThan(darkHi));
      expect(darkHi - darkLo, greaterThan(0.25));

      // 浅色（晨曦橙）：旧曲线几乎不动（约 0.04），新曲线跨度须 ≥0.12。
      final lightLo = await paneAlpha(ZiThemePreset.orange, 0.2);
      final lightHi = await paneAlpha(ZiThemePreset.orange, 1.0);
      expect(lightHi - lightLo, greaterThan(0.12));
    });
  });

  group('Slash command strings resolve (no raw i18n keys)', () {
    test('every builtin slash command label/desc/hint resolves in zh and en', () {
      expect(ziBuiltinSlashCommands.length, greaterThanOrEqualTo(14));
      for (final c in ziBuiltinSlashCommands) {
        for (final lang in ['zh-CN', 'en']) {
          expect(ZiStrings.tr(lang, c.labelKey), isNot(c.labelKey), reason: '${c.id} labelKey $lang');
          expect(ZiStrings.tr(lang, c.descKey), isNot(c.descKey), reason: '${c.id} descKey $lang');
          expect(ZiStrings.tr(lang, c.hintKey), isNot(c.hintKey), reason: '${c.id} hintKey $lang');
        }
      }
      // 「代理」为隐形触发：功能只随计划、ultra 与模型意图生效，不再出现在斜杠注册表
      // （联想菜单与发送区不呈现代理开关），后端模式列表亦不含 Swarm。
      expect(ziBuiltinSlashCommands.any((c) => c.id == 'swarm'), isFalse);
    });
  });

  group('Todo status colors are semantic, not grayscale', () {
    test('ziTodoStatusSpec maps statuses to accent/brand/danger hues', () {
      final ui = const ZiThemePrefs(preset: ZiThemePreset.orange).resolvePalette().toUiPalette();
      expect(ziTodoStatusSpec(TodoStatus.completed, ui).color, ui.accentGreen);
      expect(ziTodoStatusSpec(TodoStatus.inProgress, ui).color, ui.brand);
      expect(ziTodoStatusSpec(TodoStatus.blocked, ui).color, ui.dangerRed);
      expect(ziTodoStatusSpec(TodoStatus.pending, ui).color, ui.fgMuted);
    });
  });

  group('Pasted long text attachment (one-shot paste snapshot)', () {
    test('threshold is 10000 runes; title is first non-empty line', () {
      expect(ziIsLongPastedText('字' * 9999), isFalse);
      expect(ziIsLongPastedText('字' * 10000), isTrue);
      final body = 'x' * 12000;
      final att = PendingLocalAttachment.pastedText('\n\n  2026下半年计划   后续章节\n$body', id: 'paste-test');
      expect(att.title, '2026下半年计划 后续章节');
      expect(att.wireKind, 'text');
      expect(att.textContent, contains(body));
      expect(att.sizeBytes, greaterThan(10000));
    });

    test('title falls back to 粘贴的文本 and truncates an overlong first line', () {
      expect(ziPastedTextAttachmentTitle('   \n\t\n'), '粘贴的文本');
      expect(ziPastedTextAttachmentTitle('标' * 200).runes.length, 64);
    });
  });

  group('Sent user bubble collapses beyond 6 lines', () {
    test('line count follows hard newlines and wrapping at bubble width', () {
      const style = TextStyle(fontSize: 14, height: 1.56);
      expect(ziSentUserCollapsedMaxLines, 6);
      expect(ziSentUserTextLineCount(List<String>.filled(6, '一行').join('\n'), style, 400), 6);
      expect(ziSentUserTextLineCount(List<String>.filled(7, '一行').join('\n'), style, 400), 7);
      expect(ziSentUserTextLineCount('字' * 200, style, 100), greaterThan(6));
      expect(ziSentUserTextLineCount('短', style, 400), 1);
    });
  });

  group('Writing preview helpers (word count, cursor, docx write-back)', () {    test('ziPreviewWordCount counts CJK chars and latin words', () {
      expect(ziPreviewWordCount('你好 world 测试123'), 6);
      expect(ziPreviewWordCount(''), 0);
      expect(ziPreviewWordCount('hello, world!'), 2);
    });

    test('ziCursorLineCol reports 1-based line and column', () {
      expect(ziCursorLineCol('ab\ncd\nef', 0), (1, 1));
      expect(ziCursorLineCol('ab\ncd\nef', 4), (2, 2));
      expect(ziCursorLineCol('ab\ncd\nef', 99), (3, 3));
    });

    test('ziCrc32 matches the standard check value', () {
      expect(ziCrc32(utf8.encode('123456789')), 0xCBF43926);
    });

    test('ziBuildDocxBytes emits a valid zip package with converted body', () {      final bytes = ziBuildDocxBytes('# 标题\n\n正文 **粗体**。\n\n- 列表项\n\n| A | B |\n| --- | --- |\n| 1 | 2 |\n');
      expect(bytes.sublist(0, 4), [0x50, 0x4B, 0x03, 0x04]);
      final xml = utf8.decode(bytes, allowMalformed: true);
      expect(xml, contains('word/document.xml'));
      expect(xml, contains('标题'));
      expect(xml, contains('粗体'));
      expect(xml, contains('列表项'));
      expect(xml, contains('<w:tbl>'));
      expect(xml, contains('Heading1'));
    });
  });

  group('Terminal IME forwarding (composing chars must reach the PTY)', () {
    test('ziImeForwardDelta appends, replaces via backspaces, and shrinks', () {
      expect(ziImeForwardDelta('', 'a'), (0, 'a'));
      expect(ziImeForwardDelta('a', 'ab'), (0, 'b'));
      expect(ziImeForwardDelta('ab', 'abc'), (0, 'c'));
      // 预编辑替换（拼音选字）：先退格再补新字。
      expect(ziImeForwardDelta('ni', '你'), (2, '你'));
      // 用户在预编辑中删字：只补退格。
      expect(ziImeForwardDelta('abc', 'a'), (2, ''));
      expect(ziImeForwardDelta('abc', 'abc'), (0, ''));
      expect(ziImeForwardDelta('', ''), (0, ''));
    });

    test('ziBlobUriSha256 parses blob refs and rejects junk', () {
      final sha = 'a' * 64;
      expect(ziBlobUriSha256('blob:$sha.png'), sha);
      expect(ziBlobUriSha256('blob:$sha.artifact'), sha);
      expect(ziBlobUriSha256('blob:$sha'), sha);
      expect(ziBlobUriSha256('blob:${'A' * 64}.png'), sha);
      expect(ziBlobUriSha256('blob:not-a-sha.png'), isNull);
      expect(ziBlobUriSha256('https://example.com/a.png'), isNull);
      expect(ziBlobUriSha256(''), isNull);
    });

    test('toggleSessionPin pins to front, unpin settles after pinned block, and persists', () async {
      TestWidgetsFlutterBinding.ensureInitialized();
      final draftsTmp = Directory.systemTemp.createTempSync('ziagent_pin_');
      addTearDown(() => draftsTmp.existsSync() ? draftsTmp.deleteSync(recursive: true) : null);
      final wb = _PureStateNotifier(
        const WorkbenchState(connected: true, workspace: r'X:\fixture', openTabs: ['s1', 's2', 's3'], activeSessionId: 's1'),
        draftsDir: draftsTmp,
      );
      final c = ProviderContainer(overrides: [themePrefsProvider.overrideWith(_PureThemeNotifier.new), workbenchProvider.overrideWith(() => wb)]);
      addTearDown(c.dispose);
      c.read(workbenchProvider);

      wb.toggleSessionPin('s2');
      expect(wb.state.pinnedSessionKeys, {'s2'});
      expect(wb.state.openTabs, ['s2', 's1', 's3']);
      wb.toggleSessionPin('s3');
      expect(wb.state.openTabs, ['s3', 's2', 's1']);
      wb.toggleSessionPin('s3');
      expect(wb.state.pinnedSessionKeys, {'s2'});
      expect(wb.state.openTabs, ['s2', 's3', 's1']);
      wb.toggleSessionPin(r'saved:Z:\proj::old');
      expect(wb.state.pinnedSessionKeys, contains(r'saved:Z:\proj::old'));
      await wb.flushUiForTest();
      final loaded = wb.loadUiStateForTest();
      expect(loaded.pinnedSessionKeys, containsAll(<String>{'s2', r'saved:Z:\proj::old'}));
    });
  });

  group('Episode projection (timeline mode)', () {
    ZiGroupedTurn userTurn(String text, {String? mid, List<String> modes = const []}) => ZiGroupedTurn(
          isUser: true,
          userItem: DisplayItem(kind: 'user', text: text, messageId: mid, modes: modes),
        );

    test('groups turns, merges files, counts touches, steer supersedes previous', () {
      final eps = buildZiEpisodes([
        userTurn('第一行标题\n正文内容', mid: 'm1'),
        ZiGroupedTurn(
          elapsedMs: 1200,
          tools: [
            DisplayItem(kind: 'tool', name: 'edit', callId: 'c1', changes: [FileDiffView(path: 'a.dart', kind: 'modified', added: 3, removed: 1)]),
            DisplayItem(kind: 'tool', name: 'edit', callId: 'c2', changes: [
              FileDiffView(path: 'a.dart', kind: 'modified', added: 2, removed: 0),
              FileDiffView(path: 'b.dart', kind: 'created', added: 5, removed: 0),
            ]),
          ],
        ),
        userTurn('改方向', mid: 'm2', modes: ['steer']),
        ZiGroupedTurn(tools: [DisplayItem(kind: 'tool', name: 'read', callId: 'c3', result: 'ok')]),
      ]);
      expect(eps.length, 2);
      expect(eps[0].title, '第一行标题');
      expect(eps[0].elapsedMs, 1200);
      expect(eps[0].files.length, 2);
      final a = eps[0].files.firstWhere((f) => f.file.path == 'a.dart');
      expect(a.file.added, 5);
      expect(a.file.removed, 1);
      expect(a.touches, 2);
      expect(eps[0].status, 'superseded');
      expect(eps[1].trigger, 'steer');
      final card = eps[0].quoteCard();
      expect(card, contains('a.dart +5 -1'));
      expect(card, contains('edit×2'));
    });

    test('live tail marks running and divider stays independent', () {
      final eps = buildZiEpisodes([
        userTurn('q', mid: 'm1'),
        ZiGroupedTurn(isDivider: true, dividerLabel: '已压缩'),
        userTurn('q2', mid: 'm2'),
      ], liveTail: true);
      expect(eps.map((e) => e.kind), ['episode', 'divider', 'episode']);
      expect(eps[1].dividerLabel, '已压缩');
      expect(eps.last.status, 'running');
    });

    test('turnLimit projects only the requested prefix without copying turns', () {
      final turns = [
        userTurn('first', mid: 'm1'),
        ZiGroupedTurn(tools: [DisplayItem(kind: 'tool', name: 'read', callId: 'c1')]),
        userTurn('second', mid: 'm2'),
      ];
      final eps = buildZiEpisodes(turns, turnLimit: 2);
      expect(eps.length, 1);
      expect(eps.single.title, 'first');
    });

    test('frozen prefix is reused and only the live tail is rebuilt', () {
      final turns = [
        userTurn('first', mid: 'm1'),
        ZiGroupedTurn(tools: [DisplayItem(kind: 'tool', name: 'read', callId: 'c1')]),
        userTurn('second', mid: 'm2'),
      ];
      final first = buildZiEpisodes(turns);
      final grown = [
        ...turns,
        ZiGroupedTurn(tools: [DisplayItem(kind: 'tool', name: 'read', callId: 'c2')]),
      ];
      final second = buildZiEpisodes(grown, previous: first);
      expect(second.length, 2);
      expect(identical(second.first, first.first), isTrue);
      expect(second.last.id, first.last.id);
    });
  });
}
