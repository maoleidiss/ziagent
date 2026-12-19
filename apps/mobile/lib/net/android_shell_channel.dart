import 'dart:convert';
import 'dart:io';

import 'package:flutter/services.dart';

import 'zi_net_ffi.dart';

class AndroidLaunchAction {
  const AndroidLaunchAction({
    this.tab,
    this.composeMoment = false,
    this.momentId,
    this.sessionId,
    this.sharedText,
    this.sharedFilePaths = const [],
  });

  final String? tab; // sessions | bot | home | moments | settings
  final bool composeMoment;
  final String? momentId;
  final String? sessionId;
  final String? sharedText;
  final List<String> sharedFilePaths;

  factory AndroidLaunchAction.fromMap(Map<Object?, Object?> m) =>
      AndroidLaunchAction(
        tab: m['tab']?.toString(),
        composeMoment: m['compose_moment'] == true,
        momentId: m['moment_id']?.toString(),
        sessionId: m['session_id']?.toString(),
        sharedText: m['shared_text']?.toString(),
        sharedFilePaths: [
          if (m['shared_files'] is List)
            for (final f in m['shared_files'] as List)
              if (f != null && f.toString().isNotEmpty) f.toString(),
        ],
      );
}

enum QrScanStatus {
  scanned,
  pasteFallback,
  permissionDenied,
  permissionPermanentlyDenied,
  cancelled,
  error,
}

class QrScanResult {
  const QrScanResult(this.status, {this.payload, this.message});
  final QrScanStatus status;
  final String? payload;
  final String? message;
}

class AndroidPickedFile {
  const AndroidPickedFile({
    required this.path,
    required this.name,
    this.mime,
    this.size = 0,
  });
  final String path;
  final String name;
  final String? mime;
  final int size;
}

enum MediaPickStatus {
  ok,
  cancelled,
  permissionDenied,
  permissionPermanentlyDenied,
  unsupported,
  error,
}

class AndroidMediaPickResult {
  const AndroidMediaPickResult(this.status, {this.files = const [], this.message});
  final MediaPickStatus status;
  final List<AndroidPickedFile> files;
  final String? message;
}

/// Android 17 / API 37 Kotlin 原生宿主通信桥（零第三方 SDK）。
/// 负责硬件加密凭据保管、前台保活服务、OEM 自启动/电池优化跳转、系统 Share Target 与原生扫码。
class AndroidShellChannel {
  static const MethodChannel _ch = MethodChannel('com.ziagent.mobile/shell');

  static bool get isAndroid => Platform.isAndroid;

  static Future<ZiHostVault> loadHostVault() async {
    if (!isAndroid) return const ZiHostVault();
    try {
      final raw = await _ch.invokeMethod<String>('loadCredentials');
      if (raw == null || raw.trim().isEmpty) return const ZiHostVault();
      final decoded = jsonDecode(raw);
      if (decoded is Map) return ZiHostVault.fromJson(decoded);
    } catch (_) {}
    return const ZiHostVault();
  }

  static Future<void> saveHostVault(ZiHostVault vault) async {
    if (!isAndroid) return;
    if (vault.isEmpty) {
      await clearCredentials();
      return;
    }
    try {
      await _ch.invokeMethod<void>(
        'saveCredentials',
        {'json': jsonEncode(vault.toJson())},
      );
    } catch (_) {}
  }

  static Future<void> clearCredentials() async {
    if (!isAndroid) return;
    try {
      await _ch.invokeMethod<void>('clearCredentials');
    } catch (_) {}
  }

  static Future<void> startLinkServiceVault(ZiHostVault vault) async {
    if (!isAndroid || vault.isEmpty) return;
    try {
      await _ch.invokeMethod<void>(
        'startLinkService',
        {'config': jsonEncode(vault.toJson())},
      );
    } catch (_) {}
  }

  static Future<void> stopLinkService() async {
    if (!isAndroid) return;
    try {
      await _ch.invokeMethod<void>('stopLinkService');
    } catch (_) {}
  }

  static Future<void> setUiForeground(bool foreground) async {
    if (!isAndroid) return;
    try {
      await _ch.invokeMethod<void>(
        'setUiForeground',
        {'foreground': foreground},
      );
    } catch (_) {}
  }

  static Future<QrScanResult> openQrScanner() async {
    if (!isAndroid) {
      return const QrScanResult(QrScanStatus.pasteFallback);
    }
    try {
      final res = await _ch.invokeMethod<Object?>('scanQr');
      if (res is String) {
        final t = res.trim();
        return t.isNotEmpty
            ? QrScanResult(QrScanStatus.scanned, payload: t)
            : const QrScanResult(QrScanStatus.cancelled);
      }
      if (res is Map) {
        final status = res['status']?.toString() ?? 'cancelled';
        final data = res['data']?.toString().trim();
        final message = res['message']?.toString();
        return switch (status) {
          'scanned' when data != null && data.isNotEmpty =>
            QrScanResult(QrScanStatus.scanned, payload: data),
          'paste' => const QrScanResult(QrScanStatus.pasteFallback),
          'denied' => const QrScanResult(QrScanStatus.permissionDenied),
          'permanently_denied' =>
            const QrScanResult(QrScanStatus.permissionPermanentlyDenied),
          'error' => QrScanResult(QrScanStatus.error, message: message),
          _ => const QrScanResult(QrScanStatus.cancelled),
        };
      }
      return const QrScanResult(QrScanStatus.cancelled);
    } catch (e) {
      return QrScanResult(QrScanStatus.error, message: e.toString());
    }
  }

  static Future<AndroidMediaPickResult> _parseMediaPick(Future<Object?> call) async {
    try {
      final res = await call;
      if (res is! Map) return const AndroidMediaPickResult(MediaPickStatus.cancelled);
      final status = res['status']?.toString() ?? 'cancelled';
      final rawFiles = res['files'] is List ? res['files'] as List : const [];
      final files = <AndroidPickedFile>[
        for (final f in rawFiles)
          if (f is Map && (f['path']?.toString().isNotEmpty ?? false))
            AndroidPickedFile(
              path: f['path'].toString(),
              name: f['name']?.toString().isNotEmpty == true ? f['name'].toString() : 'file',
              mime: f['mime']?.toString(),
              size: (f['size'] is num) ? (f['size'] as num).toInt() : 0,
            ),
      ];
      return switch (status) {
        'ok' when files.isNotEmpty => AndroidMediaPickResult(MediaPickStatus.ok, files: files),
        'denied' => const AndroidMediaPickResult(MediaPickStatus.permissionDenied),
        'permanently_denied' => const AndroidMediaPickResult(MediaPickStatus.permissionPermanentlyDenied),
        'error' => AndroidMediaPickResult(MediaPickStatus.error, message: res['message']?.toString()),
        _ => const AndroidMediaPickResult(MediaPickStatus.cancelled),
      };
    } catch (e) {
      return AndroidMediaPickResult(MediaPickStatus.error, message: e.toString());
    }
  }

  static Future<AndroidMediaPickResult> capturePhoto() async {
    if (!isAndroid) return const AndroidMediaPickResult(MediaPickStatus.unsupported);
    return _parseMediaPick(_ch.invokeMethod<Object?>('capturePhoto'));
  }

  static Future<AndroidMediaPickResult> pickMedia({String mode = 'file', bool multiple = false}) async {
    if (!isAndroid) return const AndroidMediaPickResult(MediaPickStatus.unsupported);
    return _parseMediaPick(_ch.invokeMethod<Object?>('pickMedia', {'mode': mode, 'multiple': multiple}));
  }

  static Future<AndroidPickedFile?> consumeRecoveredPhoto() async {
    if (!isAndroid) return null;
    try {
      final res = await _ch.invokeMapMethod<Object?, Object?>('consumeRecoveredPhoto');
      if (res == null || (res['path']?.toString().isEmpty ?? true)) return null;
      return AndroidPickedFile(
        path: res['path'].toString(),
        name: res['name']?.toString() ?? 'camera.jpg',
        mime: res['mime']?.toString(),
        size: (res['size'] is num) ? (res['size'] as num).toInt() : 0,
      );
    } catch (_) {
      return null;
    }
  }

  static Future<bool> openAppSettings() async {
    if (!isAndroid) return false;
    try {
      return (await _ch.invokeMethod<bool>('openAppSettings')) ?? false;
    } catch (_) {
      return false;
    }
  }

  static Future<Map<String, String>> getOemInfo() async {
    if (!isAndroid) return const {'brand': 'Desktop', 'model': 'Preview'};
    try {
      final m = await _ch.invokeMapMethod<String, String>('getOemInfo');
      return m ?? const {};
    } catch (_) {
      return const {};
    }
  }

  static Future<bool> openBatteryOptimizationSettings() async {
    if (!isAndroid) return false;
    try {
      return (await _ch.invokeMethod<bool>('openBatteryOptimization')) ?? false;
    } catch (_) {
      return false;
    }
  }

  static Future<bool> openOemAutoStartSettings() async {
    if (!isAndroid) return false;
    try {
      return (await _ch.invokeMethod<bool>('openAutoStartSettings')) ?? false;
    } catch (_) {
      return false;
    }
  }

  static void setLaunchActionListener(
    void Function(AndroidLaunchAction action)? onAction,
  ) {
    if (!isAndroid) return;
    if (onAction == null) {
      _ch.setMethodCallHandler(null);
      return;
    }
    _ch.setMethodCallHandler((call) async {
      if (call.method == 'onLaunchAction' && call.arguments is Map) {
        onAction(AndroidLaunchAction.fromMap(call.arguments as Map));
      }
    });
  }

  static Future<AndroidLaunchAction?> consumePendingLaunchAction() async {
    if (!isAndroid) return null;
    try {
      final m = await _ch.invokeMapMethod<Object?, Object?>(
          'consumeLaunchAction');
      return m == null ? null : AndroidLaunchAction.fromMap(m);
    } catch (_) {
      return null;
    }
  }
}
