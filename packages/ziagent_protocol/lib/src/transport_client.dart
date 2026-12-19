import 'dart:async';

import 'models.dart';

/// 跨端统一实时会话变更事件（桌面端 ZIMP UDS 与手机端单栈 iroh 1.6 E2EE QUIC 共享同一协议契约）。
class ZiSessionPatchEvent {
  const ZiSessionPatchEvent({required this.sessionId, required this.patch});
  final String sessionId;
  final Map<Object?, Object?> patch;
}

/// 跨端统一协议客户端抽象：
/// - `apps/desktop` 使用本机 `AF_UNIX` + `8B ZIMP + MessagePack` 实现；
/// - `apps/mobile` 使用单栈 `iroh` QUIC E2EE + `Bearer zidev_*` 实现。
abstract class ZiTransportClient {
  String get transportName;

  Stream<ZiSessionPatchEvent> get patches;
  Stream<SessionCatalog> get catalogUpdates;
  Stream<Map<Object?, Object?>> get groupEvents;
  Stream<Map<Object?, Object?>> get scheduleEvents;
  Stream<Map<Object?, Object?>> get personalEvents => const Stream.empty();

  Future<SessionCatalog> fetchCatalog({String? workspace});
  Future<SessionStateView> subscribeSession(String sessionId, {int? afterSeq});
  Future<void> unsubscribeSession(String sessionId);
  Future<void> subscribeGroup(String groupId);
  Future<void> unsubscribeGroup(String groupId);
  Future<Map<Object?, Object?>> dispatchCommand(
    String sessionId,
    Map<String, Object?> command, {
    String? requestId,
  });
  Future<void> close();
}
