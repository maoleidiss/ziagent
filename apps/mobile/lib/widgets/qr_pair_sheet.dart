import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../net/android_shell_channel.dart';
import '../state/mobile_state.dart';
import '../theme/mobile_theme.dart';
import 'mobile_composer.dart';
import 'mobile_glass_motion.dart';

Future<void> runMobileQrScan({
  required bool Function() isMounted,
  required MobileNotifier notifier,
  required ValueChanged<bool> onPermissionBlocked,
  required VoidCallback onPasteFallback,
}) async {
  final res = await AndroidShellChannel.openQrScanner();
  if (!isMounted()) return;
  switch (res.status) {
    case QrScanStatus.scanned:
      final payload = res.payload?.trim() ?? '';
      if (payload.isNotEmpty) {
        onPermissionBlocked(false);
        await notifier.pairWithQrJson(payload);
      }
    case QrScanStatus.pasteFallback:
      onPermissionBlocked(false);
      onPasteFallback();
    case QrScanStatus.permissionDenied:
      notifier.showToast('需要相机权限才可扫码，也可直接粘贴载荷配对');
    case QrScanStatus.permissionPermanentlyDenied:
      onPermissionBlocked(true);
      notifier.showToast('相机权限已被关闭，请在系统设置中开启或粘贴载荷');
    case QrScanStatus.cancelled:
      break;
    case QrScanStatus.error:
      notifier.showToast(
        res.message?.isNotEmpty == true
            ? '扫码启动失败：${res.message}'
            : '扫码启动失败，请重试或粘贴载荷',
      );
  }
}

class ZiCameraPermissionBanner extends StatelessWidget {
  const ZiCameraPermissionBanner({
    super.key,
    required this.palette,
    required this.onDismiss,
  });

  final ZiMobilePalette palette;
  final VoidCallback onDismiss;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return Container(
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: const Color(0x14EF4444),
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: const Color(0x33EF4444)),
      ),
      child: Row(
        children: [
          Expanded(
            child: Text(
              '相机权限已被系统禁止，前往系统设置开启即可直接扫码。',
              style: TextStyle(fontSize: 12.2, color: p.fgSecondary),
            ),
          ),
          const SizedBox(width: 8),
          ZiSpringTap(
            onTap: () {
              onDismiss();
              unawaited(AndroidShellChannel.openAppSettings());
            },
            child: Container(
              padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 7),
              decoration: BoxDecoration(
                color: p.fg,
                borderRadius: BorderRadius.circular(999),
              ),
              child: Text(
                '去开启',
                style: TextStyle(
                  fontSize: 12,
                  fontWeight: FontWeight.w700,
                  color: p.bg,
                ),
              ),
            ),
          ),
        ],
      ),
    );
  }
}

class ZiQrPasteCard extends StatelessWidget {
  const ZiQrPasteCard({
    super.key,
    required this.palette,
    required this.controller,
    required this.focusNode,
    required this.onToast,
    required this.onConfirm,
  });

  final ZiMobilePalette palette;
  final TextEditingController controller;
  final FocusNode focusNode;
  final ValueChanged<String> onToast;
  final ValueChanged<String> onConfirm;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return Container(
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: p.surfaceElevated,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: p.borderSoft),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Container(
            constraints: const BoxConstraints(minHeight: 58),
            decoration: BoxDecoration(
              color: p.surface,
              borderRadius: BorderRadius.circular(10),
              border: Border.all(color: p.borderSubtle),
            ),
            child: ZiMobileEditableField(
              palette: p,
              controller: controller,
              focusNode: focusNode,
              maxLines: 3,
              alignment: Alignment.topLeft,
              placeholder: '粘贴桌面端配对二维码 JSON 载荷…',
              placeholderStyle: TextStyle(fontSize: 12, color: p.fgMuted),
              style: TextStyle(
                fontFamily: 'monospace',
                fontSize: 12,
                color: p.fg,
              ),
              padding: const EdgeInsets.all(10),
            ),
          ),
          const SizedBox(height: 10),
          Row(
            children: [
              ZiSpringTap(
                onTap: () {
                  unawaited(
                    Clipboard.getData(Clipboard.kTextPlain).then((clip) {
                      final txt = clip?.text?.trim() ?? '';
                      if (txt.isEmpty) {
                        onToast('剪贴板暂无文本内容');
                        return;
                      }
                      controller.text = txt;
                      controller.selection =
                          TextSelection.collapsed(offset: txt.length);
                    }),
                  );
                },
                child: Container(
                  padding:
                      const EdgeInsets.symmetric(horizontal: 12, vertical: 9),
                  decoration: BoxDecoration(
                    color: p.surface,
                    borderRadius: BorderRadius.circular(10),
                    border: Border.all(color: p.borderSoft),
                  ),
                  child: Text(
                    '从剪贴板粘贴',
                    style: TextStyle(
                      fontSize: 13,
                      fontWeight: FontWeight.w600,
                      color: p.fg,
                    ),
                  ),
                ),
              ),
              const SizedBox(width: 8),
              Expanded(
                child: ZiSpringTap(
                  onTap: () {
                    final raw = controller.text.trim();
                    if (raw.isEmpty) return;
                    FocusManager.instance.primaryFocus?.unfocus();
                    onConfirm(raw);
                  },
                  child: Container(
                    padding: const EdgeInsets.symmetric(vertical: 9),
                    decoration: BoxDecoration(
                      color: p.brand,
                      borderRadius: BorderRadius.circular(10),
                    ),
                    child: const Center(
                      child: Text(
                        '确认配对',
                        style: TextStyle(
                          fontSize: 13,
                          fontWeight: FontWeight.w700,
                          color: Color(0xFFFFFFFF),
                        ),
                      ),
                    ),
                  ),
                ),
              ),
            ],
          ),
        ],
      ),
    );
  }
}
