import 'dart:async';
import 'dart:collection';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:pro_mpack/pro_mpack.dart' as mp;
import 'package:ziagent_desktop/protocol/ipc_client.dart';

class _Socket extends Stream<RawSocketEvent> implements RawSocket {
  final events = StreamController<RawSocketEvent>();
  final incoming = Queue<Uint8List>();
  final sent = <Map>[];
  bool blocked = false;
  int firstWriteBytes = 0;
  final prefix = <int>[];
  bool writeError = false;
  @override
  bool writeEventsEnabled = false;

  @override
  StreamSubscription<RawSocketEvent> listen(
    void Function(RawSocketEvent)? onData, {
    Function? onError,
    void Function()? onDone,
    bool? cancelOnError,
  }) => events.stream.listen(onData, onError: onError, onDone: onDone, cancelOnError: cancelOnError);

  @override
  int write(List<int> buffer, [int offset = 0, int? count]) {
    if (writeError) throw const SocketException('write failed');
    if (firstWriteBytes > 0) {
      prefix.addAll(buffer.take(firstWriteBytes));
      firstWriteBytes = 0;
      blocked = true;
      return prefix.length;
    }
    if (blocked) return 0;
    final bytes = Uint8List.fromList([...prefix, ...buffer.skip(offset)]);
    prefix.clear();
    expect(bytes.take(4), 'ZIMP'.codeUnits);
    expect(ByteData.sublistView(bytes).getUint32(4, Endian.little), bytes.length - 8);
    sent.add(mp.deserialize(Uint8List.sublistView(bytes, 8)) as Map);
    return buffer.length - offset;
  }

  Future<void> resumeWrites() async {
    blocked = false;
    events.add(RawSocketEvent.write);
    await Future<void>.delayed(Duration.zero);
  }

  void ack(Map request) {
    final body = mp.serialize({'type': 'response', 'id': request['id'], 'ok': true});
    final frame = Uint8List(8 + body.length)..setRange(0, 4, 'ZIMP'.codeUnits);
    ByteData.sublistView(frame).setUint32(4, body.length, Endian.little);
    frame.setRange(8, frame.length, body);
    incoming.add(frame);
    events.add(RawSocketEvent.read);
  }

  @override
  Uint8List? read([int? len]) => incoming.removeFirst();

  @override
  Future<RawSocket> close() async {
    await events.close();
    return this;
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

void main() {
  late _Socket sock;
  late ZiIpcClient client;
  setUp(() {
    sock = _Socket();
    client = ZiIpcClient.attachSocketForTest(sock);
  });
  tearDown(() => client.close());

  test('blocked requests that time out before any write cannot start a late subscription', () async {
    sock.blocked = true;
    final first = client.subscribe('first');
    final expired = client.subscribe('expired', timeout: Duration.zero);
    final last = client.subscribe('last');
    await expectLater(expired, throwsA(isA<TimeoutException>()));
    await sock.resumeWrites();
    sock.sent.forEach(sock.ack);
    await Future.wait([first, last]);
    expect(sock.sent.map((r) => r['session_id']), ['first', 'last']);
    expect(sock.writeEventsEnabled, isFalse);
  });

  test('expiry keeps a started frame but removes an untouched frame behind it', () async {
    sock.firstWriteBytes = 3;
    final started = client.subscribe('started', timeout: Duration.zero);
    final expired = client.subscribe('expired', timeout: Duration.zero);
    final last = client.subscribe('last');
    await Future.wait([
      expectLater(started, throwsA(isA<TimeoutException>())),
      expectLater(expired, throwsA(isA<TimeoutException>())),
    ]);
    await sock.resumeWrites();
    sock.sent.forEach(sock.ack);
    await last;
    expect(sock.sent.map((r) => r['session_id']), ['started', 'last']);
  });

  test('full tx queue rejects one request, then drains and accepts a retry', () async {
    sock.blocked = true;
    final pending = [for (var i = 0; i < 256; i++) client.subscribe('s$i')];
    await expectLater(client.subscribe('overflow'), throwsA(isA<ZiIpcException>()));
    expect(client.isClosed, isFalse);
    await sock.resumeWrites();
    expect(sock.sent.length, 256);
    sock.sent.forEach(sock.ack);
    await Future.wait(pending);
    final retry = client.subscribe('overflow');
    sock.ack(sock.sent.last);
    await retry;
    expect(sock.sent.last['session_id'], 'overflow');
  });

  test('duplicate subscribe coalesces only until detach or a different window request', () async {
    final calls = [
      client.subscribe('s'),
      client.subscribe('s'),
      client.unsubscribe('s'),
      client.subscribe('s'),
      client.subscribe('s', tailLimit: 5),
      client.subscribe('s'),
      client.closeSession('s'),
      client.subscribe('s'),
      client.deleteSession('s'),
      client.subscribe('s'),
    ];
    sock.sent.reversed.forEach(sock.ack);
    await Future.wait(calls);
    expect(sock.sent.map((r) => r['tail_limit'] ?? r['type']), [
      60,
      'unsubscribe',
      60,
      5,
      60,
      'close_session',
      60,
      'delete_session',
      60,
    ]);
  });

  test('socket write failure is delivered once through the waiting RPC', () async {
    sock.writeError = true;
    await expectLater(client.subscribe('s'), throwsA(isA<ZiIpcException>()));
    expect(client.isClosed, isTrue);
  });
}
