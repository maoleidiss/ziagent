import 'dart:async';
import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:ziagent_protocol/ziagent_protocol.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart';

import '../theme/mobile_theme.dart';
import 'mobile_glass_motion.dart';
import 'mobile_icon.dart';

typedef ZiMobileInspectImage = ({String title, ArtifactRef? ref, Uint8List? bytes, String? src});

Widget ziMobileTraceIcon(String name, double size, Color color) {
  final mapped = switch (name) {
    'image' => 'photo',
    'doc' || 'file-text' => 'file-text',
    'terminal' => 'terminal',
    'code' || 'wrench' => 'wrench',
    'web' || 'globe' || 'link' || 'up-right' => 'up-right',
    'agent' || 'bot' || 'users' => 'bot',
    'todo' || 'list' => 'list',
    'alert' || 'warn' => 'alert',
    'skill' => 'skill',
    'folder' => 'folder',
    'search' => 'search',
    'edit' => 'edit',
    'check' => 'check',
    'clock' => 'clock',
    _ => 'file',
  };
  return ZiMobileIcon(mapped, size: size, color: color);
}

Widget ziMobileChevron(bool open, double size, Color color) => AnimatedRotation(
      turns: open ? 0.25 : 0.0,
      duration: const Duration(milliseconds: 140),
      child: ZiMobileIcon('chev-r', size: size, color: color),
    );

void ziHandleMobileOpenUrl(String url, ValueChanged<String>? onToast) {
  final clean = url.trim();
  if (clean.isEmpty) return;
  unawaited(Clipboard.setData(ClipboardData(text: clean)));
  onToast?.call('已复制链接：$clean');
}

void Function(String agentId, String? label)? _resolveAgentTap(
  List<SubagentView> list,
  ValueChanged<SubagentView>? onOpenAgent,
) =>
    onOpenAgent == null
        ? null
        : (agentId, label) {
            final target = list.cast<SubagentView?>().firstWhere(
                  (a) => a!.agentId == agentId || (label != null && a.name == label),
                  orElse: () => null,
                );
            if (target != null) onOpenAgent(target);
          };

void Function(String src, String alt, Uint8List? bytes)? _mdTapHandler(void Function(ZiMobileInspectImage image)? onOpenImage) =>
    onOpenImage == null
        ? null
        : (src, alt, bytes) => onOpenImage((title: alt.trim().isNotEmpty ? alt.trim() : '图片预览', ref: null, bytes: bytes, src: src));

Widget _buildMobileImageGallery({
  required List<DisplayAttachment> attachments,
  required ZiUiPalette uiPalette,
  Uint8List? Function(DisplayAttachment att)? resolveBytesSync,
  Future<Uint8List?> Function(DisplayAttachment att)? loadBytes,
  void Function(ZiMobileInspectImage image)? onOpenImage,
}) =>
    ZiChatImageGallery(
      attachments: attachments,
      palette: uiPalette,
      maxSingleWidth: 320,
      maxSingleHeight: 280,
      multiTileSize: 136,
      resolveBytesSync: resolveBytesSync,
      loadBytes: loadBytes,
      iconBuilder: (icon, size, color) => ZiMobileIcon(icon == 'image' ? 'photo' : icon, size: size, color: color),
      onTapImage: onOpenImage == null
          ? null
          : (att, bytes) => onOpenImage((title: att.title ?? '图片预览', ref: att.artifact, bytes: bytes, src: att.uri)),
    );

/// 轨迹行复制动作（与桌面 onCopyText 对齐）：复制命令/文本并轻提示。
ValueChanged<String>? _mobileTraceCopyHandler(ValueChanged<String>? onCopyToast) =>
    onCopyToast == null
        ? null
        : (t) {
            Clipboard.setData(ClipboardData(text: t));
            onCopyToast('已复制');
          };

Widget _buildMobileRichMd(
  String data,
  ZiUiPalette uiPalette,
  double fontScale, {
  bool streaming = false,
  ValueChanged<String>? onCopyToast,
  void Function(ZiMobileInspectImage image)? onOpenImage,
}) =>
    ZiRichMarkdown(
      data: data,
      palette: uiPalette,
      fontScale: fontScale,
      streaming: streaming,
      onCopyToast: onCopyToast,
      onOpenUrl: (u) => ziHandleMobileOpenUrl(u, onCopyToast),
      onOpenLocalPath: onCopyToast == null
          ? null
          : (p) {
              Clipboard.setData(ClipboardData(text: p));
              onCopyToast('已复制路径');
            },
      onTapImage: _mdTapHandler(onOpenImage),
      horizontalScrollWrapper: ziMobileHorizontalScrollIsolator,
    );

/// 移动端统一流式尾部活动视图（与桌面 `_StreamingTailCard` 1:1 语义对齐）：
/// 先渲染本轮已落地的前置 `settledPrefixBeats`，再呈现运行中 `ZiTraceTimeline`（含 1Hz 计时、Shimmmer 与展开思考）与流式文本。
class ZiMobileTurnLiveTail extends StatelessWidget {
  const ZiMobileTurnLiveTail({
    super.key,
    required this.palette,
    required this.uiPalette,
    required this.session,
    required this.liveMerge,
    required this.fontScale,
    required this.streaming,
    this.thoughtDefaultExpanded = false,
    this.showDiffAndArtifactLinks = true,
    this.onOpenDiff,
    this.onOpenArtifact,
    this.onOpenAgent,
    this.resolveAttachmentBytesSync,
    this.loadAttachmentBytes,
    this.onOpenImage,
    this.onYieldActiveTool,
    this.onCopyToast,
    this.customTextBuilder,
  });

  final ZiMobilePalette palette;
  final ZiUiPalette uiPalette;
  final SessionStateView session;
  final ({
    String reasoning,
    List<DisplayItem> tools,
    List<ZiTraceRound> rounds,
    List<DisplayItem> planningTools,
    bool running,
    int? elapsedMs,
    List<ZiTurnBeat> settledPrefixBeats,
  }) liveMerge;
  final double fontScale;
  final bool streaming;
  final bool thoughtDefaultExpanded;
  final bool showDiffAndArtifactLinks;
  final ValueChanged<FileDiffView>? onOpenDiff;
  final void Function(ArtifactRef ref, String label)? onOpenArtifact;
  final ValueChanged<SubagentView>? onOpenAgent;
  final Uint8List? Function(DisplayAttachment att)? resolveAttachmentBytesSync;
  final Future<Uint8List?> Function(DisplayAttachment att)? loadAttachmentBytes;
  final void Function(ZiMobileInspectImage image)? onOpenImage;
  final VoidCallback? onYieldActiveTool;
  final ValueChanged<String>? onCopyToast;
  final Widget Function(String text, {bool streaming})? customTextBuilder;

  Widget _buildText(String text, {bool isStreaming = false}) => customTextBuilder != null
      ? customTextBuilder!(text, streaming: isStreaming)
      : _buildMobileRichMd(isStreaming ? '$text ▍' : text, uiPalette, fontScale,
          streaming: isStreaming && streaming, onCopyToast: onCopyToast, onOpenImage: onOpenImage);

  Widget _gallery(List<DisplayAttachment> atts) => _buildMobileImageGallery(
        attachments: atts,
        uiPalette: uiPalette,
        resolveBytesSync: resolveAttachmentBytesSync,
        loadBytes: loadAttachmentBytes,
        onOpenImage: onOpenImage,
      );

  @override
  Widget build(BuildContext context) {
    final showTrace = liveMerge.reasoning.isNotEmpty || liveMerge.tools.isNotEmpty || liveMerge.rounds.isNotEmpty || liveMerge.planningTools.isNotEmpty || liveMerge.running;
    final liveToolImages = ziCollectImageAttachments(liveMerge.tools);
    return Padding(
      padding: const EdgeInsets.only(bottom: 14),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          for (final beat in liveMerge.settledPrefixBeats)
            if (beat.kind == 'trace') ...[
              ZiTraceTimeline(
                palette: uiPalette,
                reasoning: beat.reasoning,
                tools: beat.tools,
                rounds: beat.rounds,
                running: false,
                defaultExpanded: thoughtDefaultExpanded,
                thoughtDefaultExpanded: thoughtDefaultExpanded,
                elapsedMs: beat.elapsedMs,
                fontScale: fontScale,
                subagents: session.subagents,
                iconBuilder: ziMobileTraceIcon,
                chevronBuilder: ziMobileChevron,
                showThoughtScrollbar: true,
                showSubagentSummaryRows: false,
                diffOnlyForFileTools: true,
                includeBashBackgroundYield: false,
                onCopyText: _mobileTraceCopyHandler(onCopyToast),
                onOpenDiff: showDiffAndArtifactLinks ? onOpenDiff : null,
                onOpenArtifact: showDiffAndArtifactLinks ? onOpenArtifact : null,
                onOpenAgent: _resolveAgentTap(session.subagents, onOpenAgent),
              ),
              if (ziCollectImageAttachments(beat.tools).isNotEmpty) _gallery(ziCollectImageAttachments(beat.tools)),
            ] else if (beat.kind == 'milestone' && beat.item != null && beat.item!.text.trim().isNotEmpty)
              _MobileMilestoneBeat(text: beat.item!.text, palette: palette, uiPalette: uiPalette, fontScale: fontScale, onCopyToast: onCopyToast, onOpenImage: onOpenImage)
            else if (beat.item != null && (beat.item!.text.trim().isNotEmpty || beat.item!.attachments.any((a) => a.kind == 'image'))) ...[
              if (beat.item!.text.trim().isNotEmpty) Padding(padding: const EdgeInsets.only(bottom: 6), child: _buildText(beat.item!.text)),
              if (beat.item!.attachments.any((a) => a.kind == 'image')) _gallery(beat.item!.attachments),
            ],
          if (showTrace)
            ZiTraceTimeline(
              key: ValueKey('trace-live-${session.sessionId}'),
              palette: uiPalette,
              reasoning: liveMerge.reasoning,
              tools: liveMerge.tools,
              rounds: liveMerge.rounds,
              planningTools: liveMerge.planningTools,
              running: liveMerge.running,
              defaultExpanded: liveMerge.running && session.partialText.trim().isEmpty,
              thoughtDefaultExpanded: thoughtDefaultExpanded,
              elapsedMs: liveMerge.elapsedMs,
              runStartedMs: session.runStartedMs,
              fontScale: fontScale,
              activity: session.activity,
              subagents: session.subagents,
              iconBuilder: ziMobileTraceIcon,
              chevronBuilder: ziMobileChevron,
              onOpenDiff: showDiffAndArtifactLinks ? onOpenDiff : null,
              onOpenArtifact: showDiffAndArtifactLinks ? onOpenArtifact : null,
              onOpenAgent: _resolveAgentTap(session.subagents, onOpenAgent),
              onYieldActiveTool: liveMerge.running ? onYieldActiveTool : null,
              showThoughtScrollbar: true,
              showSubagentSummaryRows: false,
              diffOnlyForFileTools: true,
              includeBashBackgroundYield: false,
              onCopyText: _mobileTraceCopyHandler(onCopyToast),
            ),
          if (liveToolImages.isNotEmpty) _gallery(liveToolImages),
          if (session.partialText.isNotEmpty) _buildText(session.partialText, isStreaming: true),
        ],
      ),
    );
  }
}

/// 移动端统一已落定 Assistant 回合视图（支持 beats/里程碑、默认展开思维链、改动文件 Diff 汇总卡与交付产物卡）。
class ZiMobileSettledAssistantTurn extends StatelessWidget {
  const ZiMobileSettledAssistantTurn({
    super.key,
    required this.turn,
    required this.palette,
    required this.uiPalette,
    required this.fontScale,
    this.thoughtDefaultExpanded = false,
    this.verified = false,
    this.subagents = const [],
    this.showDeliverables = true,
    this.onOpenDiff,
    this.onOpenArtifact,
    this.onOpenAgent,
    this.resolveAttachmentBytesSync,
    this.loadAttachmentBytes,
    this.onOpenImage,
    this.onCopyToast,
    this.customTextBuilder,
    this.footer,
  });

  final ZiGroupedTurn turn;
  final ZiMobilePalette palette;
  final ZiUiPalette uiPalette;
  final double fontScale;
  final bool thoughtDefaultExpanded;
  final bool verified;
  final List<SubagentView> subagents;
  final bool showDeliverables;
  final ValueChanged<FileDiffView>? onOpenDiff;
  final void Function(ArtifactRef ref, String label)? onOpenArtifact;
  final ValueChanged<SubagentView>? onOpenAgent;
  final Uint8List? Function(DisplayAttachment att)? resolveAttachmentBytesSync;
  final Future<Uint8List?> Function(DisplayAttachment att)? loadAttachmentBytes;
  final void Function(ZiMobileInspectImage image)? onOpenImage;
  final ValueChanged<String>? onCopyToast;
  final Widget Function(String text)? customTextBuilder;
  final Widget? footer;

  Widget _buildResponse(String text) => customTextBuilder != null
      ? customTextBuilder!(text)
      : Padding(padding: const EdgeInsets.only(top: 4), child: _buildMobileRichMd(text, uiPalette, fontScale, onCopyToast: onCopyToast, onOpenImage: onOpenImage));

  Widget _gallery(List<DisplayAttachment> atts) => _buildMobileImageGallery(
        attachments: atts,
        uiPalette: uiPalette,
        resolveBytesSync: resolveAttachmentBytesSync,
        loadBytes: loadAttachmentBytes,
        onOpenImage: onOpenImage,
      );

  @override
  Widget build(BuildContext context) {
    final artifacts = ziCollectTurnArtifacts(turn, includeDeliverables: showDeliverables);
    final changedFiles = artifacts.changedFiles, deliverables = artifacts.deliverables;
    final useBeats = turn.milestones.isNotEmpty && turn.beats.isNotEmpty;
    final lastTraceIdx = useBeats ? turn.beats.lastIndexWhere((b) => b.kind == 'trace') : -1;
    final toolImages = ziCollectImageAttachments(turn.tools);

    return Padding(
      padding: const EdgeInsets.only(bottom: 18),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          if (useBeats) ...[
            for (var bi = 0; bi < turn.beats.length; bi++)
              if (turn.beats[bi].kind == 'trace') ...[
                ZiTraceTimeline(
                  palette: uiPalette,
                  reasoning: turn.beats[bi].reasoning,
                  tools: turn.beats[bi].tools,
                  rounds: turn.beats[bi].rounds,
                  running: false,
                  stopped: turn.stopped && bi == lastTraceIdx,
                  defaultExpanded: thoughtDefaultExpanded,
                  thoughtDefaultExpanded: thoughtDefaultExpanded,
                  elapsedMs: turn.beats[bi].elapsedMs,
                  fontScale: fontScale,
                  verified: verified && bi == lastTraceIdx,
                  subagents: subagents,
                  iconBuilder: ziMobileTraceIcon,
                  chevronBuilder: ziMobileChevron,
                  showThoughtScrollbar: true,
                  showSubagentSummaryRows: false,
                  diffOnlyForFileTools: true,
                  includeBashBackgroundYield: false,
                  onCopyText: _mobileTraceCopyHandler(onCopyToast),
                  onOpenDiff: onOpenDiff,
                  onOpenArtifact: onOpenArtifact,
                  onOpenAgent: _resolveAgentTap(subagents, onOpenAgent),
                ),
                if (ziCollectImageAttachments(turn.beats[bi].tools).isNotEmpty) _gallery(ziCollectImageAttachments(turn.beats[bi].tools)),
              ] else if (turn.beats[bi].kind == 'milestone' && turn.beats[bi].item != null && turn.beats[bi].item!.text.trim().isNotEmpty)
                _MobileMilestoneBeat(text: turn.beats[bi].item!.text, palette: palette, uiPalette: uiPalette, fontScale: fontScale, onCopyToast: onCopyToast, onOpenImage: onOpenImage)
              else if (turn.beats[bi].item != null && (turn.beats[bi].item!.text.trim().isNotEmpty || turn.beats[bi].item!.attachments.any((a) => a.kind == 'image'))) ...[
                if (turn.beats[bi].item!.text.trim().isNotEmpty) _buildResponse(turn.beats[bi].item!.text),
                if (turn.beats[bi].item!.attachments.any((a) => a.kind == 'image')) _gallery(turn.beats[bi].item!.attachments),
              ],
          ] else ...[
            if (turn.reasoning.trim().isNotEmpty || turn.tools.isNotEmpty || turn.rounds.isNotEmpty || turn.stopped)
              ZiTraceTimeline(
                palette: uiPalette,
                reasoning: turn.reasoning,
                tools: turn.tools,
                rounds: turn.rounds,
                running: false,
                stopped: turn.stopped,
                defaultExpanded: thoughtDefaultExpanded,
                thoughtDefaultExpanded: thoughtDefaultExpanded,
                elapsedMs: turn.elapsedMs,
                fontScale: fontScale,
                verified: verified,
                subagents: subagents,
                iconBuilder: ziMobileTraceIcon,
                chevronBuilder: ziMobileChevron,
                showThoughtScrollbar: true,
                showSubagentSummaryRows: false,
                diffOnlyForFileTools: true,
                includeBashBackgroundYield: false,
                onCopyText: _mobileTraceCopyHandler(onCopyToast),
                onOpenDiff: onOpenDiff,
                onOpenArtifact: onOpenArtifact,
                onOpenAgent: _resolveAgentTap(subagents, onOpenAgent),
              ),
            if (toolImages.isNotEmpty) _gallery(toolImages),
            for (final msg in turn.responses)
              if (msg.text.trim().isNotEmpty || msg.attachments.any((a) => a.kind == 'image')) ...[
                if (msg.text.trim().isNotEmpty) _buildResponse(msg.text),
                if (msg.attachments.any((a) => a.kind == 'image')) _gallery(msg.attachments),
              ],
          ],
          if (showDeliverables && changedFiles.isNotEmpty && onOpenDiff != null)
            ZiDiffSummaryCard(
              files: changedFiles,
              palette: uiPalette,
              onOpenDiff: onOpenDiff!,
              leadingIcon: ZiMobileIcon('file', size: 13.5, color: palette.brand),
              rowWrapper: (_, onTap, child) => ZiSpringTap(onTap: onTap, pressDelta: 0.02, child: child),
            ),
          if (showDeliverables && deliverables.isNotEmpty)
            ZiDeliverableListCard(
              entries: deliverables,
              palette: uiPalette,
              compact: true,
              showHeader: true,
              onTapEntry: onOpenArtifact,
              iconBuilder: ziMobileTraceIcon,
              rowWrapper: (onTap, builder) => ZiSpringTap(onTap: onTap, pressDelta: 0.02, child: builder(false)),
              trailingBuilder: (_) => ZiMobileIcon('arrow-ur', size: 12.5, color: palette.fgMuted),
            ),
          ?footer,
        ],
      ),
    );
  }
}

class _MobileMilestoneBeat extends StatelessWidget {
  const _MobileMilestoneBeat({required this.text, required this.palette, required this.uiPalette, required this.fontScale, this.onCopyToast, this.onOpenImage});

  final String text;
  final ZiMobilePalette palette;
  final ZiUiPalette uiPalette;
  final double fontScale;
  final ValueChanged<String>? onCopyToast;
  final void Function(ZiMobileInspectImage image)? onOpenImage;

  @override
  Widget build(BuildContext context) => Padding(
        padding: const EdgeInsets.only(bottom: 6),
        child: _buildMobileRichMd(text, uiPalette, fontScale, onCopyToast: onCopyToast, onOpenImage: onOpenImage),
      );
}

/// 移动端统一文件 Diff / 产物 / 图片 / 子代理 / 命令数据预览底栏弹窗。
class ZiMobileDiffArtifactModal extends StatelessWidget {
  const ZiMobileDiffArtifactModal({
    super.key,
    required this.palette,
    required this.bottomSafe,
    this.diff,
    this.artifact,
    this.image,
    this.subagent,
    this.dataPreview,
    this.fontScale = 1.0,
    this.thoughtDefaultExpanded = false,
    this.loadArtifactBytes,
    this.onOpenDiff,
    this.onOpenArtifact,
    this.onCopyToast,
    required this.onClose,
  });

  final ZiMobilePalette palette;
  final double bottomSafe;
  final FileDiffView? diff;
  final ({ArtifactRef ref, String label})? artifact;
  final ZiMobileInspectImage? image;
  final SubagentView? subagent;
  final ({String title, Object? data})? dataPreview;
  final double fontScale;
  final bool thoughtDefaultExpanded;
  final Future<Uint8List?> Function(ArtifactRef ref)? loadArtifactBytes;
  final ValueChanged<FileDiffView>? onOpenDiff;
  final void Function(ArtifactRef ref, String label)? onOpenArtifact;
  final ValueChanged<String>? onCopyToast;
  final VoidCallback onClose;

  @override
  Widget build(BuildContext context) {
    final p = palette, uiPal = p.toUiPalette();
    final screenH = MediaQuery.sizeOf(context).height;
    final maxSheetH = (screenH * 0.80).clamp(260.0, 720.0), maxDiffH = (screenH * 0.56).clamp(180.0, 500.0);
    final isImageArtifact = artifact != null && artifact!.ref.mediaType.startsWith('image/');
    final activeImage = image ?? (isImageArtifact ? (title: artifact!.label, ref: artifact!.ref, bytes: null, src: null) : null);
    final title = diff?.path ?? activeImage?.title ?? artifact?.label ?? subagent?.name ?? dataPreview?.title ?? '';
    final kindLabel = switch (diff?.kind) { 'created' => '新建', 'deleted' => '删除', _ => '修改' };
    final kindColor = switch (diff?.kind) { 'created' => p.accentGreen, 'deleted' => uiPal.dangerRed, _ => p.brand };

    return Positioned.fill(
      child: GestureDetector(
        onTap: onClose,
        child: Container(
          color: const Color(0x33000000),
          alignment: Alignment.bottomCenter,
          child: GestureDetector(
            onTap: () {},
            child: Padding(
              padding: EdgeInsets.fromLTRB(14, 14, 14, bottomSafe + 4),
              child: ConstrainedBox(
                constraints: BoxConstraints(maxHeight: maxSheetH),
                child: ZiLiquidGlass(
                  palette: p,
                  isSheet: true,
                  borderRadius: BorderRadius.circular(20),
                  padding: const EdgeInsets.all(16),
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      Row(
                        children: [
                          if (diff != null) ...[
                            Container(
                              padding: const EdgeInsets.symmetric(horizontal: 6.5, vertical: 2),
                              decoration: BoxDecoration(color: kindColor.withValues(alpha: 0.14), borderRadius: BorderRadius.circular(6)),
                              child: Text(kindLabel, style: TextStyle(fontSize: 10.6, fontWeight: FontWeight.w700, color: kindColor)),
                            ),
                            const SizedBox(width: 7),
                          ] else if (subagent != null) ...[
                            ZiMobileIcon('bot', size: 15, color: p.brand),
                            const SizedBox(width: 7),
                          ],
                          Expanded(child: Text(title, maxLines: 2, overflow: TextOverflow.ellipsis, style: TextStyle(fontFamily: 'monospace', fontSize: 12.6, fontWeight: FontWeight.w700, color: p.fg))),
                          if (diff != null && (diff!.added > 0 || diff!.removed > 0)) ...[
                            const SizedBox(width: 8),
                            if (diff!.added > 0) Text('+${diff!.added}', style: TextStyle(fontFamily: 'monospace', fontSize: 11.4, fontWeight: FontWeight.w700, color: p.accentGreen)),
                            if (diff!.added > 0 && diff!.removed > 0) const SizedBox(width: 5),
                            if (diff!.removed > 0) Text('-${diff!.removed}', style: TextStyle(fontFamily: 'monospace', fontSize: 11.4, fontWeight: FontWeight.w700, color: uiPal.dangerRed)),
                          ],
                          const SizedBox(width: 8),
                          ZiSpringTap(onTap: onClose, child: ZiMobileIcon('close', size: 17, color: p.fgMuted)),
                        ],
                      ),
                      const SizedBox(height: 10),
                      if (activeImage != null)
                        Flexible(child: _MobileImageArtifactPreview(image: activeImage, palette: p, maxHeight: maxDiffH, loadArtifactBytes: loadArtifactBytes))
                      else if (diff != null && diff!.hunks.isNotEmpty)
                        Flexible(
                          child: ZiBlockShellSwipe(
                            child: ZiLineDiffView(
                              files: [diff!],
                              palette: uiPal,
                              compact: true,
                              maxHeight: maxDiffH,
                              chevronBuilder: ziMobileChevron,
                            ),
                          ),
                        )
                      else if (diff != null)
                        Text('本次变更统计为 +${diff!.added} / -${diff!.removed}（暂无逐行差异快照）', style: TextStyle(fontSize: 12.2, color: p.fgSecondary))
                      else if (artifact != null)
                        Flexible(
                          child: _MobileTextArtifactPreview(
                            artifact: artifact!,
                            palette: p,
                            uiPalette: uiPal,
                            fontScale: fontScale,
                            loadArtifactBytes: loadArtifactBytes,
                            onCopyToast: onCopyToast,
                          ),
                        )
                      else if (subagent != null)
                        Flexible(
                          child: SingleChildScrollView(
                            child: ZiSubagentDetailBody(
                              subagent: subagent!,
                              palette: uiPal,
                              fontScale: fontScale,
                              thoughtDefaultExpanded: thoughtDefaultExpanded,
                              iconBuilder: ziMobileTraceIcon,
                              chevronBuilder: ziMobileChevron,
                              onOpenDiff: onOpenDiff,
                              onOpenArtifact: onOpenArtifact,
                              onOpenUrl: (u) => ziHandleMobileOpenUrl(u, onCopyToast),
                              onCopyToast: onCopyToast,
                              horizontalScrollWrapper: ziMobileHorizontalScrollIsolator,
                            ),
                          ),
                        )
                      else if (dataPreview != null)
                        Flexible(
                          child: SingleChildScrollView(
                            child: _MobileDataPreviewBody(data: dataPreview!.data, palette: p, onCopyToast: onCopyToast),
                          ),
                        ),
                    ],
                  ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
}

class _MobileTextArtifactPreview extends StatefulWidget {
  const _MobileTextArtifactPreview({
    required this.artifact,
    required this.palette,
    required this.uiPalette,
    required this.fontScale,
    this.loadArtifactBytes,
    this.onCopyToast,
  });

  final ({ArtifactRef ref, String label}) artifact;
  final ZiMobilePalette palette;
  final ZiUiPalette uiPalette;
  final double fontScale;
  final Future<Uint8List?> Function(ArtifactRef ref)? loadArtifactBytes;
  final ValueChanged<String>? onCopyToast;

  @override
  State<_MobileTextArtifactPreview> createState() => _MobileTextArtifactPreviewState();
}

class _MobileTextArtifactPreviewState extends State<_MobileTextArtifactPreview> {
  String? _text;
  bool _loading = false;
  bool _failed = false;

  bool get _isTextLike {
    final mime = widget.artifact.ref.mediaType.toLowerCase();
    final name = widget.artifact.label.toLowerCase();
    return mime.startsWith('text/') ||
        mime.contains('json') ||
        mime.contains('xml') ||
        mime.contains('yaml') ||
        mime.contains('javascript') ||
        mime.contains('markdown') ||
        name.endsWith('.md') ||
        name.endsWith('.txt') ||
        name.endsWith('.json') ||
        name.endsWith('.dart') ||
        name.endsWith('.rs') ||
        name.endsWith('.py') ||
        name.endsWith('.ts') ||
        name.endsWith('.js') ||
        name.endsWith('.toml') ||
        name.endsWith('.yaml') ||
        name.endsWith('.yml');
  }

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(covariant _MobileTextArtifactPreview oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.artifact.ref.id != widget.artifact.ref.id) {
      _text = null;
      _loading = false;
      _failed = false;
      _load();
    }
  }

  void _load() {
    if (!_isTextLike || widget.loadArtifactBytes == null || widget.artifact.ref.bytes > 2 * 1024 * 1024) return;
    _loading = true;
    unawaited(widget.loadArtifactBytes!(widget.artifact.ref).then((bytes) {
      if (!mounted) return;
      if (bytes == null || bytes.isEmpty) {
        setState(() { _loading = false; _failed = true; });
        return;
      }
      final decoded = ziDecodeTextBytes(bytes);
      setState(() {
        _loading = false;
        _text = decoded ?? utf8.decode(bytes, allowMalformed: true);
      });
    }).catchError((_) {
      if (mounted) setState(() { _loading = false; _failed = true; });
    }));
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final art = widget.artifact.ref;
    final isMd = art.mediaType.contains('markdown') || widget.artifact.label.toLowerCase().endsWith('.md');
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Row(
          children: [
            Expanded(
              child: Text(
                '${art.mediaType} · ${(art.bytes / 1024).toStringAsFixed(1)} KB',
                style: TextStyle(fontFamily: 'monospace', fontSize: 11.0, color: p.fgMuted),
              ),
            ),
            if (_text != null && _text!.isNotEmpty)
              ZiSpringTap(
                onTap: () {
                  unawaited(Clipboard.setData(ClipboardData(text: _text!)));
                  widget.onCopyToast?.call('已复制产物内容');
                },
                child: Padding(
                  padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
                  child: Row(mainAxisSize: MainAxisSize.min, children: [
                    ZiMobileIcon('copy', size: 12, color: p.brand),
                    const SizedBox(width: 4),
                    Text('复制', style: TextStyle(fontSize: 11.2, fontWeight: FontWeight.w600, color: p.brand)),
                  ]),
                ),
              ),
          ],
        ),
        const SizedBox(height: 8),
        if (_loading)
          Padding(
            padding: const EdgeInsets.symmetric(vertical: 28),
            child: Center(child: Text('正在加载产物内容…', style: TextStyle(fontSize: 12.2, color: p.fgMuted))),
          )
        else if (_text != null)
          Flexible(
            child: Container(
              padding: const EdgeInsets.all(10),
              decoration: BoxDecoration(color: p.surfaceSubtle, borderRadius: BorderRadius.circular(12), border: Border.all(color: p.borderSubtle)),
              child: SingleChildScrollView(
                child: isMd
                    ? _buildMobileRichMd(_text!, widget.uiPalette, widget.fontScale, onCopyToast: widget.onCopyToast)
                    : Text(_text!, style: TextStyle(fontFamily: 'monospace', fontSize: 11.4, height: 1.48, color: p.fg)),
              ),
            ),
          )
        else
          Text(
            _failed ? '加载产物失败（ID：${art.id}）' : '二进制产物，暂不支持内联预览（ID：${art.id}）',
            style: TextStyle(fontSize: 12.0, color: p.fgMuted),
          ),
      ],
    );
  }
}

class _MobileDataPreviewBody extends StatelessWidget {
  const _MobileDataPreviewBody({required this.data, required this.palette, this.onCopyToast});
  final Object? data;
  final ZiMobilePalette palette;
  final ValueChanged<String>? onCopyToast;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final pretty = data is String
        ? data as String
        : const JsonEncoder.withIndent('  ').convert(data);
    return Column(
      mainAxisSize: MainAxisSize.min,
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Align(
          alignment: Alignment.centerRight,
          child: ZiSpringTap(
            onTap: () {
              unawaited(Clipboard.setData(ClipboardData(text: pretty)));
              onCopyToast?.call('已复制输出');
            },
            child: Row(mainAxisSize: MainAxisSize.min, children: [
              ZiMobileIcon('copy', size: 12, color: p.brand),
              const SizedBox(width: 4),
              Text('复制内容', style: TextStyle(fontSize: 11.2, fontWeight: FontWeight.w600, color: p.brand)),
            ]),
          ),
        ),
        const SizedBox(height: 6),
        Container(
          padding: const EdgeInsets.all(10),
          decoration: BoxDecoration(color: p.surfaceSubtle, borderRadius: BorderRadius.circular(12), border: Border.all(color: p.borderSubtle)),
          child: Text(pretty, style: TextStyle(fontFamily: 'monospace', fontSize: 11.4, height: 1.48, color: p.fg)),
        ),
      ],
    );
  }
}

class _MobileImageArtifactPreview extends StatefulWidget {
  const _MobileImageArtifactPreview({required this.image, required this.palette, required this.maxHeight, this.loadArtifactBytes});

  final ZiMobileInspectImage image;
  final ZiMobilePalette palette;
  final double maxHeight;
  final Future<Uint8List?> Function(ArtifactRef ref)? loadArtifactBytes;

  @override
  State<_MobileImageArtifactPreview> createState() => _MobileImageArtifactPreviewState();
}

class _MobileImageArtifactPreviewState extends State<_MobileImageArtifactPreview> {
  Uint8List? _bytes;
  bool _loading = false;

  @override
  void initState() {
    super.initState();
    _resolve();
  }

  @override
  void didUpdateWidget(covariant _MobileImageArtifactPreview oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.image != widget.image) {
      _bytes = null;
      _loading = false;
      _resolve();
    }
  }

  void _resolve() {
    final direct = widget.image.bytes ?? ziDecodeDataImageUri(widget.image.src);
    if (direct != null && direct.isNotEmpty) {
      _bytes = direct;
      return;
    }
    final art = widget.image.ref;
    if (art == null || widget.loadArtifactBytes == null || _loading) return;
    _loading = true;
    unawaited(
      widget.loadArtifactBytes!(art).then((loaded) {
        if (!mounted || widget.image.ref?.id != art.id) return;
        setState(() {
          _loading = false;
          if (loaded != null && loaded.isNotEmpty) _bytes = loaded;
        });
      }).catchError((_) {
        if (mounted) setState(() => _loading = false);
      }),
    );
  }

  @override
  Widget build(BuildContext context) {
    final src = widget.image.src?.trim() ?? '';
    final isHttp = src.startsWith('http://') || src.startsWith('https://');
    final Widget body;
    if (_bytes != null && _bytes!.isNotEmpty) {
      body = InteractiveViewer(minScale: 1.0, maxScale: 4.0, child: Image.memory(_bytes!, fit: BoxFit.contain, gaplessPlayback: true));
    } else if (isHttp) {
      body = InteractiveViewer(minScale: 1.0, maxScale: 4.0, child: Image.network(src, fit: BoxFit.contain));
    } else {
      body = Padding(
        padding: const EdgeInsets.symmetric(vertical: 36),
        child: Center(child: Text(_loading ? '正在加载图片…' : '暂无图片数据', style: TextStyle(fontSize: 12.6, color: widget.palette.fgMuted))),
      );
    }
    return ConstrainedBox(
      constraints: BoxConstraints(maxHeight: widget.maxHeight),
      child: ClipRRect(borderRadius: BorderRadius.circular(14), child: ColoredBox(color: widget.palette.surfaceSubtle, child: Center(child: body))),
    );
  }
}
