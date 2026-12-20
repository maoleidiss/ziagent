import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:crypto/crypto.dart' as crypto;
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:ziagent_mobile/net/iroh_transport_client.dart';
import 'package:ziagent_mobile/net/zi_net_ffi.dart';
import 'package:ziagent_mobile/state/host_cache_store.dart';
import 'package:ziagent_mobile/state/mobile_state.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';

class _FakeNetDriver implements ZiNetDriver {
  final _events = StreamController<Map<String, Object?>>.broadcast();
  final calls = <({String method, String path, Uint8List? body})>[];
  final serverBlobs = <String, Uint8List>{};
  ZiRpcResult Function(Uri)? onRequest;
  Completer<void>? blocked;
  int changed = 0, configured = 0;
  final subscriptions = <(String?, int?)>[];
  LinkTelemetryView live = const LinkTelemetryView(state: 'connected', pathType: 'lan', rttMs: 12);

  @override
  Stream<Map<String, Object?>> get events => _events.stream;
  @override
  Future<ZiLinkCredentials> pairWithQr(String qrJson, String deviceName) async =>
      const ZiLinkCredentials(peerEndpointId: 'peer_1', deviceToken: 'tok', deviceId: 'dev_1', hostName: 'PC');
  @override
  Future<void> configure(ZiLinkCredentials creds, {String? sessionId}) async {}
  @override
  Future<void> configureMulti(ZiHostVault vault, {String? sessionId}) async { configured++; }
  @override
  Future<void> switchHost(String hostId, {String? sessionId}) async {}
  @override
  Future<void> disconnect() async {}
  @override
  Future<void> networkChanged() async { changed++; }
  @override
  Future<void> subscribeSession(String? sessionId, {int? knownRev}) async {
    subscriptions.add((sessionId, knownRev));
    await blocked?.future;
  }
  @override
  Future<void> unsubscribeSession(String sessionId) async {}
  @override
  Future<void> subscribeGroup(String groupId) async {}
  @override
  Future<void> unsubscribeGroup(String groupId) async {}
  @override
  Future<void> setUiActive(bool active) async {}
  @override
  Future<LinkTelemetryView> telemetry() async => live;
  @override
  Future<ZiRpcResult> rpc(String method, String path, {Map<String, String> headers = const {}, Uint8List? body}) =>
      rpcToHost(null, method, path, headers: headers, body: body);

  @override
  Future<ZiRpcResult> rpcToHost(String? hostId, String method, String path, {Map<String, String> headers = const {}, Uint8List? body}) async {
    calls.add((method: method, path: path, body: body));
    final uri = Uri.parse('http://local$path');
    if (onRequest != null) return onRequest!(uri);
    if (uri.path.startsWith('/v1/personal/blobs/')) {
      final sha = uri.pathSegments.last;
      if (method == 'PUT') {
        final off = int.parse(uri.queryParameters['offset'] ?? '0');
        final total = int.parse(uri.queryParameters['total_bytes'] ?? '0');
        serverBlobs.putIfAbsent(sha, () => Uint8List(total)).setRange(off, off + body!.length, body);
        return ZiRpcResult(status: 200, contentType: 'application/json', body: Uint8List.fromList(utf8.encode('{"ok":true}')));
      }
      if (method == 'GET') {
        final full = serverBlobs[sha]!;
        final off = int.parse(uri.queryParameters['offset'] ?? '0');
        final len = int.parse(uri.queryParameters['len'] ?? '262144');
        return ZiRpcResult(status: 200, contentType: 'application/octet-stream', body: full.sublist(off, (off + len).clamp(0, full.length)));
      }
    }
    return ZiRpcResult(status: 200, contentType: 'application/json', body: Uint8List.fromList(utf8.encode('{"ok":true}')));
  }

  @override
  Future<void> close() => _events.close();
}

class _PairedNotifier extends MobileNotifier {
  @override
  bool get skipAutoBootstrap => true;

  @override
  MobileAppState build() => super.build().copyWith(
    credentials: const ZiLinkCredentials(peerEndpointId:'peer_1', deviceToken:'token', deviceId:'device', hostName:'PC'),
    activeSessionId: 's',
    sessions: {'s':SessionStateView.fromFullView({'session':{'session_id':'s'}, 'event_revision':3})},
  );
}

void main() {
  ZiRpcResult ok(Object body) => ZiRpcResult(status: 200, contentType: 'application/json',
      body: body is Uint8List ? body : utf8.encode(jsonEncode(body)));

  test('恢复复用现有拨号，连接确认后补足后台快照与订阅，短时再次恢复不漏同步', () async {
    final dir = await Directory.systemTemp.createTemp('za-resume');
    final cache = HostCacheStore(overrideDir:dir);
    addTearDown(() async {
      await cache.flush();
      await dir.delete(recursive:true);
    });
    final d = _FakeNetDriver();
    final transport = IrohTransportClient(driver:d);
    addTearDown(transport.close);
    final container = ProviderContainer(overrides:[
      mobileTransportProvider.overrideWithValue(transport),
      mobileHostCacheProvider.overrideWithValue(cache),
      mobileProvider.overrideWith(_PairedNotifier.new),
    ]);
    addTearDown(container.dispose);
    final notifier = container.read(mobileProvider.notifier)..wireClientStreamsForTest();
    for (final state in ['connecting', 'reconnecting']) {
      d.live = LinkTelemetryView(state:state);
      await notifier.onAppResumed();
      expect(container.read(mobileProvider).telemetry.state,state);
    }
    expect(d.calls,isEmpty);
    expect((d.changed,d.configured),(0,0));
    var rev = 7;
    d.onRequest = (uri) => uri.path == '/v1/sessions/s'
        ? ok({'session':{'session_id':'s'}, 'event_revision':rev})
        : ok({});
    d._events.add({'type':'telemetry','telemetry':{'state':'connected','peer_endpoint_id':'other'}});
    await Future<void>.delayed(Duration.zero);
    expect(d.calls,isEmpty);
    d._events.add({'type':'telemetry','telemetry':{'state':'connected','peer_endpoint_id':'peer_1'}});
    await Future<void>.delayed(Duration.zero);
    expect(container.read(mobileProvider).activeSession?.eventRevision,7);
    d.live = const LinkTelemetryView(state:'connected');
    rev = 8;
    await notifier.onAppResumed();
    expect(container.read(mobileProvider).activeSession?.eventRevision,8);
    expect(d.subscriptions,[('s',null),('s',null)]);
    expect(d.calls.where((c) => c.path == '/v1/sessions'),hasLength(2));
    expect((d.changed,d.configured),(0,0));
    d.live = const LinkTelemetryView();
    await notifier.onAppResumed();
    expect((d.changed,d.configured),(0,1));
  });

  test('控制流不返回也能取首屏；消息仅传当前输入与意图 ID', () async {
    final d = _FakeNetDriver()..blocked = Completer<void>();
    final client = IrohTransportClient(driver: d);
    addTearDown(client.close);
    d.onRequest = (uri) {
      expect(uri.queryParameters, {'window':'true','known_rev':'0'});
      return ok({'session':{'session_id':'s1','items':[{'kind':'user','text':'大历史'}]},'event_revision':34});
    };
    final view = await client.subscribeSession('s1').timeout(const Duration(seconds: 1));
    expect((view.eventRevision, view.items.single.text), (34, '大历史'));
    d.onRequest = (uri) => ok({'unchanged':true});
    expect(await client.subscribeSession('s1', cached:view, knownRev:34), same(view));
    await client.dispatchCommand('s1', {'type':'submit','text':'新消息'}, requestId:'one');
    expect(jsonDecode(utf8.decode(d.calls.last.body!)), {'request_id':'one','command':{'type':'submit','text':'新消息'}});
    d.blocked!.complete();
  });

  test('508 个已提交的历史：重连只发一批，增改各一条只取两条，失败重试与主机隔离', () async {
    final root = await Directory.systemTemp.createTemp('za-changes');
    addTearDown(() => root.delete(recursive:true));
    final driver = _FakeNetDriver();
    final client = IrohTransportClient(driver: driver);
    addTearDown(client.close);
    final remote = {for (var i = 0; i < 508; i++) 's$i':'v1'};
    final pulls = <String>[];
    String? fail;
    driver.onRequest = (uri) {
      if (uri.path == '/v1/history/changes') {
        final known = jsonDecode(utf8.decode(driver.calls.last.body!)) as Map;
        return ok({'changed':[for (final id in known.keys) if (known[id] != remote[id]) id]});
      }
      final sid = uri.pathSegments[2];
      pulls.add(sid);
      if (sid == fail) throw StateError('offline');
      return ok({'stamp':remote[sid], 'pages':[]});
    };
    var store = HostCacheStore(overrideDir:root);
    Future<void> sync() async {
      for (final id in await store.pendingHistory('pc', remote.keys, client)) {
        await store.syncHistory('pc',id,id,client,()=>true);
      }
    }
    await sync();
    expect(pulls.length,508);
    pulls.clear(); driver.calls.clear();
    store = HostCacheStore(overrideDir:root);
    expect(await store.pendingHistory('pc',['s0'],client),isEmpty);
    driver.calls.clear();
    await sync();
    expect(driver.calls.single.path,'/v1/history/changes');
    expect(pulls,isEmpty);
    remote['s6']='v2'; remote['s508']='v1';
    fail='s508';
    await expectLater(sync(), throwsStateError);
    expect(pulls,['s6','s508']);
    fail=null; pulls.clear();
    store = HostCacheStore(overrideDir:root);
    await sync(); await sync();
    expect(pulls,['s508']);
    expect(await store.pendingHistory('other',remote.keys,client),hasLength(509));
    await store.removeSession('pc','s10');
    expect(await store.pendingHistory('pc',remote.keys,client),['s10']);
    await store.saveHostMeta('pc',catalog:const SessionCatalog(workspace:'ws',open:[]));
    expect((await store.loadHost('pc'))?.catalog?.workspace,'ws');
  });

  test('历史分块续传、断电前版本保留、重启离线翻页、相同目录零正文传输', () async {
    final root = await Directory.systemTemp.createTemp('za-mirror');
    addTearDown(() => root.delete(recursive:true));
    final d = _FakeNetDriver();
    final client = IrohTransportClient(driver:d);
    addTearDown(client.close);
    final cache = HostCacheStore(overrideDir:root);
    final parts = <String,Uint8List>{};
    final pages = [];
    void addPage(int n) {
      final data = gzip.encode(utf8.encode(jsonEncode([{'kind':'user','text':'第$n条'}])));
      final key = crypto.sha256.convert(data).toString();
      parts[key] = Uint8List.fromList(data);
      pages.add([n,[key]]);
    }
    var received = 0;
    String? corrupt;
    d.onRequest = (uri) {
      expect(uri.path, '/v1/sessions/s1/mirror');
      final key = uri.queryParameters['part'];
      if (key == null) {
        final stamp = 'v${pages.length}';
        return ok(uri.queryParameters['known'] == stamp ? {'unchanged':true} : {'stamp':stamp,'pages':pages});
      }
      received++;
      return ok(key == corrupt ? Uint8List(1) : parts[key]!);
    };
    Future<void> sync() => cache.syncHistory('pc','s1','标题',client,()=>true);
    addPage(1); addPage(2);
    await sync(); await sync();
    expect(received,2);
    addPage(3); addPage(4);
    corrupt = pages[2][1][0];
    await expectLater(sync(),throwsFormatException);
    expect((await cache.loadSession('pc','s1'))!.items.single.text,'第2条');
    corrupt = null;
    await sync();
    expect(received,5,reason:'仅重取损坏的一块，不重传其他三块');
    final online = d.onRequest;
    d.onRequest = (_) => throw StateError('offline');
    final fresh = HostCacheStore(overrideDir:root);
    final timer = Stopwatch()..start();
    var view = (await fresh.loadSession('pc','s1'))!;
    expect(view.items.single.text,'第4条');
    expect(timer.elapsedMilliseconds,lessThan(1000));
    expect(await fresh.loadSession('other-pc','s1'),isNull);
    expect(view.prependHistoryPage(pageOffset:0,totalCount:4,pageItems:const []),same(view));
    while (view.hasEarlierHistory) {
      final page = (await fresh.earlier('pc',view))!;
      view = view.prependHistoryPage(pageOffset:page.itemsOffset,totalCount:page.totalItems,pageItems:page.items);
    }
    expect(view.items.map((i)=>i.text),['第1条','第2条','第3条','第4条']);
    await fresh.saveSession('pc',view);
    await Future<void>.delayed(const Duration(milliseconds: 20));
    pages.clear();
    d.onRequest = online;
    await sync();
    expect((await fresh.loadSession('pc','s1'))!.items, isEmpty, reason:'重置不能复活上一次本地快照');
    await fresh.removeSession('pc','s1');
    expect(await fresh.loadSession('pc','s1'),isNull);
  });
  test('IrohTransportClient 256 KiB chunked blob roundtrip & batch FFI delta coalescing', () async {
    final drv = _FakeNetDriver();
    final client = IrohTransportClient(driver: drv);
    addTearDown(client.close);

    final payload = Uint8List.fromList(List<int>.generate(640 * 1024, (i) => (i * 31 + 7) & 0xff));
    final sha = crypto.sha256.convert(payload).toString();
    await client.uploadBlobChunked(sha, payload);
    expect(drv.calls.where((c) => c.method == 'PUT').length, 3);
    expect(await client.downloadBlobChunked(sha), orderedEquals(payload));

    final b = BytesBuilder();
    for (final f in [
      {'type': 'delta', 'session_id': 's1', 'delta': {'seq': 1, 'partial_text_append': '你'}},
      {'type': 'delta', 'session_id': 's1', 'delta': {'seq': 2, 'partial_text_append': '好'}},
      {'type': 'delta', 'session_id': 's1', 'delta': {'seq': 4, 'partial_text_append': '!'}},
    ]) {
      final raw = utf8.encode(jsonEncode(f));
      b.add((ByteData(4)..setUint32(0, raw.length, Endian.big)).buffer.asUint8List());
      b.add(raw);
    }
    final coalesced = ziDecodeAndCoalesceBatchBytes(b.toBytes());
    expect(coalesced.length, 2);
    expect(((coalesced[0]['delta'] as Map)['seq_min'], (coalesced[0]['delta'] as Map)['partial_text_append']), (1, '你好'));
    expect((coalesced[1]['delta'] as Map)['seq'], 4);
  });
}
