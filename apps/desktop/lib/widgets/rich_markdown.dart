import 'dart:io';
import 'dart:typed_data';

import 'package:flutter/widgets.dart';
import 'package:url_launcher/url_launcher.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart' as ui;

import '../protocol/ipc_client.dart';
import '../services/desktop_logger.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'zi_controls.dart';

export 'package:ziagent_ui_core/ziagent_ui_core.dart'
    show ZiLatexView, ZiMermaidView, ziToggleMarkdownTaskAt, ziTrimMarkdownCache;

Future<Uint8List?> _loadLocalDesktopMarkdownImage(String src, String? workspace) async {
  var path = src.trim();
  if (path.isEmpty) return null;
  if (path.startsWith('file://')) {
    final uri = Uri.tryParse(path);
    if (uri != null) path = uri.toFilePath(windows: Platform.isWindows);
  }
  final backendId = DesktopLogger.activeBackendId;
  final wslDistro = backendId.startsWith('wsl:') ? backendId.substring(4) : null;
  final ws = (workspace ?? '').trim();
  if (!ZiBackendPath.isPosixAbs(path) && !ZiBackendPath.isWindowsAbs(path) && ws.isNotEmpty) {
    if (ws.startsWith('/')) {
      path = '${ws.replaceAll(RegExp(r'/+$'), '')}/${path.replaceAll(r'\', '/')}';
    } else {
      path = '$ws${Platform.pathSeparator}$path';
    }
  }
  final localOrUnc = ZiBackendPath.toWindowsUnc(path, wslDistro: wslDistro) ?? path;
  final f = File(localOrUnc);
  if (!await f.exists()) return null;
  final len = await f.length();
  if (len <= 0 || len > ui.ZiImageMediaCodec.maxFallbackBytes) return null;
  final raw = await f.readAsBytes();
  return (await ui.ZiImageMediaCodec.normalize(raw, fileName: f.uri.pathSegments.lastOrNull ?? 'image.png'))?.bytes ?? raw;
}

/// 桌面端 GFM Markdown + 代码高亮 + 递归 LaTeX 数学公式渲染器（薄桥接至 `ziagent_ui_core.ZiRichMarkdown`）。
class ZiRichMarkdown extends StatelessWidget {
  const ZiRichMarkdown({
    super.key,
    required this.data,
    required this.palette,
    this.fontScale = 1.0,
    this.streaming = false,
    this.workspace,
    this.onTapImage,
    this.onOpenAnchor,
    this.onOpenLocalPath,
    this.localPathExists,
    this.onOpenPathWithDefaultApp,
    this.onRevealLocalPath,
    this.onToggleTask,
    this.onCopyToast,
  });

  final String data;
  final ZiDesignPalette palette;
  final double fontScale;
  final bool streaming;
  final String? workspace;
  final void Function(String src, String alt, Uint8List? bytes)? onTapImage;
  final ValueChanged<String>? onOpenAnchor;
  final ValueChanged<String>? onOpenLocalPath;
  final bool Function(String)? localPathExists;
  final ValueChanged<String>? onOpenPathWithDefaultApp;
  final ValueChanged<String>? onRevealLocalPath;
  final void Function(int taskIndex, bool nextChecked)? onToggleTask;
  final ValueChanged<String>? onCopyToast;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return ui.ZiRichMarkdown(
      data: data,
      palette: p.toUiPalette(),
      fontScale: fontScale,
      streaming: streaming,
      showHorizontalScrollbars: true,
      onCopyToast: onCopyToast,
      onOpenAnchor: onOpenAnchor,
      onOpenLocalPath: onOpenLocalPath,
      localPathExists: localPathExists,
      onOpenPathWithDefaultApp: onOpenPathWithDefaultApp,
      onRevealLocalPath: onRevealLocalPath,
      onToggleTask: onToggleTask,
      loadImageBytes: (src) => _loadLocalDesktopMarkdownImage(src, workspace),
      onTapImage: onTapImage,
      onOpenUrl: (url) {
        final uri = Uri.tryParse(url);
        if (uri != null) launchUrl(uri);
      },
      monoStyleBuilder: ({
        required double fontSize,
        double? height,
        FontWeight? fontWeight,
        Color? color,
      }) =>
          ZiTypography.mono(
            fontSize: fontSize,
            height: height,
            fontWeight: fontWeight ?? FontWeight.w400,
            color: color,
          ),
      copyBadgeBuilder: ({
        required String text,
        required String toast,
        required String idleLabel,
        required double fontSize,
        required bool darkSlate,
        required bool showIcon,
      }) =>
          ZiCopyBadge(
            text: text,
            toast: toast,
            idleLabel: idleLabel,
            fontSize: fontSize,
            darkSlate: darkSlate,
            palette: p,
            showIcon: showIcon,
            onCopyToast: onCopyToast,
          ),
      checkIconBuilder: (color) => ZiIcon('check', size: 10.5, color: color, strokeWidth: 2.3),
    );
  }
}
