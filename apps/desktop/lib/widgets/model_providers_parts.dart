import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart';

import '../l10n/strings.g.dart';
import '../protocol/models.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'zi_controls.dart';

class ZiProviderRailItem extends StatelessWidget {
  const ZiProviderRailItem({
    super.key,
    required this.provider,
    required this.selected,
    required this.palette,
    required this.onTap,
    this.compact = false,
    this.lang = 'zh',
  });

  final ModelProviderAdminView provider;
  final bool selected;
  final ZiDesignPalette palette;
  final VoidCallback onTap;
  final bool compact;
  final String lang;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return ZiHoverTap(
      pressScale: 0.98,
      onTap: onTap,
      builder: (_, hovered, _) => AnimatedContainer(
        duration: const Duration(milliseconds: 55),
        curve: ZiMotion.out,
        padding: EdgeInsets.symmetric(horizontal: 9.5, vertical: compact ? 7 : 8.5),
        decoration: BoxDecoration(
          color: selected ? p.selected : (hovered ? p.hover : p.hover.withValues(alpha: 0.0)),
          borderRadius: BorderRadius.circular(8),
          border: Border.all(
            color: selected ? p.glassBorder : (hovered ? p.line : p.line.withValues(alpha: 0.0)),
          ),
          boxShadow: selected
              ? [BoxShadow(color: p.isDark ? const Color(0x2E000000) : const Color(0x0C30160A), blurRadius: 8, offset: const Offset(0, 2))]
              : null,
        ),
        child: Row(
          mainAxisSize: compact ? MainAxisSize.min : MainAxisSize.max,
          children: [
            ZiProviderBadge(size: compact ? 19 : 21, dimmed: !provider.enabled, spec: ziProviderBadgeSpec(providerId: provider.id, name: provider.name, baseUrl: provider.baseUrl)),
            const SizedBox(width: 8),
            if (compact)
              Flexible(
                child: Text(
                  provider.name,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(fontSize: 12.2, fontWeight: selected ? FontWeight.w600 : FontWeight.w500, color: selected ? p.ink : p.muted),
                ),
              )
            else
              Expanded(
                child: Text(
                  provider.name,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(fontSize: 12.4, fontWeight: selected ? FontWeight.w600 : FontWeight.w500, color: selected ? p.ink : p.muted),
                ),
              ),
            if (!provider.enabled) ...[
              const SizedBox(width: 6),
              Text(ZiStrings.tr(lang, 'models.provider.disabledTag'), style: TextStyle(fontSize: 9.5, fontWeight: FontWeight.w600, color: p.muted)),
            ],
            const SizedBox(width: 6),
            Container(
              constraints: const BoxConstraints(minWidth: 20),
              padding: const EdgeInsets.symmetric(horizontal: 5.5, vertical: 2),
              decoration: BoxDecoration(
                color: selected ? p.brandSoft : p.ink.withValues(alpha: p.isDark ? 0.10 : 0.07),
                borderRadius: BorderRadius.circular(999),
              ),
              child: Center(
                child: ZiHopNumber(
                  text: '${provider.models.length}',
                  style: ZiTypography.mono(fontSize: 10.5, fontWeight: FontWeight.w600, color: selected ? p.brand : p.muted),
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
}

class ZiFetchedModelChip extends StatelessWidget {
  const ZiFetchedModelChip({
    super.key,
    required this.requestId,
    required this.added,
    required this.enabled,
    required this.palette,
    required this.lang,
    required this.onTap,
  });

  final String requestId;
  final bool added;
  final bool enabled;
  final ZiDesignPalette palette;
  final String lang;
  final VoidCallback onTap;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return ZiHoverTap(
      enabled: enabled,
      pressScale: 0.96,
      onTap: enabled ? onTap : null,
      builder: (_, hovered, _) => AnimatedContainer(
        duration: const Duration(milliseconds: 55),
        curve: ZiMotion.out,
        padding: const EdgeInsets.symmetric(horizontal: 8.5, vertical: 4.5),
        decoration: BoxDecoration(
          color: added ? p.brandSoft : (hovered ? p.hover : p.surface),
          borderRadius: BorderRadius.circular(8),
          border: Border.all(color: added ? p.brandRing : (hovered ? p.brandRing.withValues(alpha: 0.5) : p.line)),
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: [
            Container(
              width: 15,
              height: 15,
              decoration: BoxDecoration(
                color: added ? p.brand : const Color(0x00000000),
                borderRadius: BorderRadius.circular(4),
                border: Border.all(color: added ? p.brand : p.line),
              ),
              child: Center(
                child: ZiIcon(added ? 'check' : 'plus', size: 10, color: added ? p.brandOn : p.muted),
              ),
            ),
            const SizedBox(width: 6),
            Flexible(
              child: Text(
                requestId,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: ZiTypography.mono(fontSize: 11.2, color: added ? p.brand : p.ink, lang: lang),
              ),
            ),
            const SizedBox(width: 6),
            Text(
              ZiStrings.tr(lang, added ? 'models.provider.fetchedAdded' : 'models.provider.fetchedAdd'),
              style: TextStyle(fontSize: 10.5, fontWeight: FontWeight.w600, color: (added ? p.brand : p.ink).withValues(alpha: 0.85)),
            ),
          ],
        ),
      ),
    );
  }
}

class ZiProviderConnCard extends StatelessWidget {
  const ZiProviderConnCard({
    super.key,
    required this.palette,
    required this.lang,
    required this.compactFields,
    required this.nameCtrl,
    required this.nameFocus,
    required this.urlCtrl,
    required this.urlFocus,
    required this.keyCtrl,
    required this.keyFocus,
    required this.protocol,
    required this.protocolManual,
    this.autoProtocol = false,
    this.detectingProtocol = false,
    this.protocolHintText = '',
    required this.revealKey,
    required this.keyPlaceholder,
    required this.actions,
    this.requiredStar = false,
    this.invalidName = false,
    this.invalidUrl = false,
    this.errorText = '',
    this.onNameChanged,
    this.onUrlChanged,
    this.onAutoMatchProtocol,
    required this.onPickProtocol,
    required this.onToggleReveal,
    required this.onSubmitted,
  });

  final ZiDesignPalette palette;
  final String lang, keyPlaceholder, errorText, protocolHintText;
  final bool compactFields, protocolManual, autoProtocol, detectingProtocol, revealKey, requiredStar, invalidName, invalidUrl;
  final TextEditingController nameCtrl, urlCtrl, keyCtrl;
  final FocusNode nameFocus, urlFocus, keyFocus;
  final ZiModelProtocol protocol;
  final List<Widget> actions;
  final ValueChanged<String>? onNameChanged, onUrlChanged;
  final VoidCallback? onAutoMatchProtocol;
  final ValueChanged<ZiModelProtocol> onPickProtocol;
  final VoidCallback onToggleReveal, onSubmitted;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final endpoint = ziNormalizeModelsEndpoint(urlCtrl.text, protocol);
    final endpointHint = endpoint.isEmpty ? '' : ZiStrings.tr(lang, 'models.provider.endpointPreview', {'url': endpoint});
    return Container(
      padding: const EdgeInsets.all(13),
      decoration: BoxDecoration(
        color: p.surface.withValues(alpha: p.isDark ? 0.34 : 0.64),
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: p.line),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          ziTwoFieldRow(
            compactFields,
            ziLabeledField(
              p,
              label: ZiStrings.tr(lang, 'models.provider.nameLabel'),
              requiredField: requiredStar,
              child: ZiTextFieldBox(
                controller: nameCtrl,
                focusNode: nameFocus,
                palette: p,
                placeholder: ZiStrings.tr(lang, 'models.provider.namePlaceholder'),
                radius: 8,
                borderColor: invalidName ? p.danger : p.line,
                focusedBorderColor: invalidName ? p.danger : p.brandRing,
                onChanged: onNameChanged,
                onSubmitted: (_) => onSubmitted(),
              ),
            ),
            ziLabeledField(
              p,
              label: ZiStrings.tr(lang, 'models.provider.baseUrl'),
              requiredField: requiredStar,
              child: ZiTextFieldBox(
                controller: urlCtrl,
                focusNode: urlFocus,
                palette: p,
                placeholder: ZiStrings.tr(lang, 'models.provider.baseUrlPlaceholder'),
                radius: 8,
                style: ZiTypography.mono(fontSize: 12, color: p.ink, lang: lang),
                borderColor: invalidUrl ? p.danger : p.line,
                focusedBorderColor: invalidUrl ? p.danger : p.brandRing,
                onChanged: onUrlChanged,
                onSubmitted: (_) => onSubmitted(),
              ),
            ),
          ),
          const SizedBox(height: 10),
          Wrap(
            spacing: 8,
            runSpacing: 2,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              Text(ZiStrings.tr(lang, 'models.provider.protocolLabel'), style: TextStyle(fontSize: 11.5, fontWeight: FontWeight.w500, color: p.muted)),
              if (protocolHintText.isNotEmpty)
                Text(
                  protocolHintText,
                  style: TextStyle(fontSize: 10.6, color: p.brand),
                )
              else if (autoProtocol)
                Text(
                  ZiStrings.tr(lang, 'models.provider.protocolAutoHint'),
                  style: TextStyle(fontSize: 10.6, color: p.muted.withValues(alpha: 0.85)),
                )
              else if (!protocolManual)
                Text(
                  ZiStrings.tr(lang, 'models.provider.protocolSuggested'),
                  style: TextStyle(fontSize: 10.6, color: p.muted.withValues(alpha: 0.78)),
                ),
            ],
          ),
          const SizedBox(height: 5),
          Wrap(
            spacing: 6,
            runSpacing: 6,
            children: [
              if (onAutoMatchProtocol != null)
                ZiButton(
                  label: ZiStrings.tr(lang, detectingProtocol ? 'models.provider.protocolAutoMatching' : 'models.provider.protocolAuto'),
                  icon: detectingProtocol ? 'loader' : 'refresh',
                  variant: ZiButtonVariant.chip,
                  selected: autoProtocol || detectingProtocol,
                  enabled: !detectingProtocol,
                  fontSize: 11.2,
                  padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4.5),
                  palette: p,
                  onTap: detectingProtocol ? null : onAutoMatchProtocol,
                ),
              for (final proto in ZiModelProtocol.values)
                ZiButton(
                  label: proto.label,
                  variant: ZiButtonVariant.chip,
                  selected: !autoProtocol && !detectingProtocol && protocol == proto,
                  enabled: !detectingProtocol,
                  fontSize: 11.2,
                  padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4.5),
                  palette: p,
                  onTap: detectingProtocol ? null : () => onPickProtocol(proto),
                ),
            ],
          ),
          const SizedBox(height: 10),
          ziLabeledField(
            p,
            label: ZiStrings.tr(lang, 'models.provider.apiKey'),
            child: Row(
              children: [
                Expanded(
                  child: ZiTextFieldBox(
                    controller: keyCtrl,
                    focusNode: keyFocus,
                    palette: p,
                    obscureText: !revealKey,
                    placeholder: keyPlaceholder,
                    radius: 8,
                    style: ZiTypography.mono(fontSize: 12, color: p.ink, lang: lang),
                    focusedBorderColor: p.brandRing,
                    onSubmitted: (_) => onSubmitted(),
                  ),
                ),
                const SizedBox(width: 6),
                ZiButton(
                  label: ZiStrings.tr(lang, revealKey ? 'models.provider.hideKey' : 'models.provider.showKey'),
                  palette: p,
                  padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6.5),
                  onTap: onToggleReveal,
                ),
              ],
            ),
          ),
          if (errorText.isNotEmpty) ...[const SizedBox(height: 10), ziInlineErrorBox(p, errorText)],
          const SizedBox(height: 11),
          ziSplitActionsFooter(p, compact: compactFields, endpointHint: endpointHint, actions: actions),
        ],
      ),
    );
  }
}

class ZiModelModalityBar extends StatelessWidget {
  const ZiModelModalityBar({
    super.key,
    required this.palette,
    required this.lang,
    required this.imageVal,
    required this.audioVal,
    required this.videoVal,
    required this.pdfVal,
    this.builtinImage = true,
    this.builtinAudio = false,
    this.builtinVideo = false,
    this.builtinPdf = true,
    required this.onCycleImage,
    required this.onCycleAudio,
    required this.onCycleVideo,
    required this.onCyclePdf,
  });

  final ZiDesignPalette palette;
  final String lang;
  final bool? imageVal, audioVal, videoVal, pdfVal;
  final bool builtinImage, builtinAudio, builtinVideo, builtinPdf;
  final VoidCallback onCycleImage, onCycleAudio, onCycleVideo, onCyclePdf;

  static bool? cycleTriState(bool? cur) => switch (cur) {
        null => true,
        true => false,
        false => null,
      };

  @override
  Widget build(BuildContext context) {
    final p = palette, en = lang == 'en';
    Widget chip(String title, bool? custom, bool defVal, VoidCallback onTap) {
      final effective = custom ?? defVal;
      final stateTag = custom == null
          ? (en ? (effective ? 'Auto:On' : 'Auto:Off') : (effective ? '自动:支持' : '自动:无'))
          : (custom ? (en ? 'Force On' : '手动开启') : (en ? 'Force Off' : '手动禁用'));
      return ZiButton(
        label: '$title · $stateTag',
        variant: ZiButtonVariant.chip,
        selected: custom ?? effective,
        fontSize: 10.8,
        padding: const EdgeInsets.symmetric(horizontal: 8.5, vertical: 4),
        palette: p,
        onTap: onTap,
      );
    }

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(
          en ? 'Native Multimodal Input (tap to cycle: Auto / On / Off)' : '原生多模态输入能力（点击切换：自动匹配 / 手动开启 / 手动禁用）',
          style: TextStyle(fontSize: 11.2, fontWeight: FontWeight.w500, color: p.muted),
        ),
        const SizedBox(height: 5),
        Wrap(
          spacing: 6,
          runSpacing: 6,
          children: [
            chip(en ? 'Image' : '图片', imageVal, builtinImage, onCycleImage),
            chip(en ? 'Audio' : '音频', audioVal, builtinAudio, onCycleAudio),
            chip(en ? 'Video' : '视频', videoVal, builtinVideo, onCycleVideo),
            chip('PDF', pdfVal, builtinPdf, onCyclePdf),
          ],
        ),
      ],
    );
  }
}

class ZiModelParamGrid extends StatelessWidget {
  const ZiModelParamGrid({
    super.key,
    required this.palette,
    required this.lang,
    required this.compactFields,
    required this.displayCtrl,
    required this.displayFocus,
    required this.reqCtrl,
    required this.reqFocus,
    required this.ctxCtrl,
    required this.ctxFocus,
    required this.outCtrl,
    required this.outFocus,
    this.ctxHint,
    this.outHint,
    required this.invalidReq,
    required this.onReqChanged,
    required this.onSubmit,
  });

  final ZiDesignPalette palette;
  final String lang;
  final bool compactFields, invalidReq;
  final TextEditingController displayCtrl, reqCtrl, ctxCtrl, outCtrl;
  final FocusNode displayFocus, reqFocus, ctxFocus, outFocus;
  final String? ctxHint, outHint;
  final ValueChanged<String> onReqChanged;
  final VoidCallback onSubmit;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        ziTwoFieldRow(
          compactFields,
          ziLabeledField(
            p,
            label: ZiStrings.tr(lang, 'models.item.displayName'),
            child: ZiTextFieldBox(
              controller: displayCtrl,
              focusNode: displayFocus,
              palette: p,
              placeholder: ZiStrings.tr(lang, 'models.item.displayNamePlaceholder'),
              radius: 7,
              focusedBorderColor: p.brandRing,
              onSubmitted: (_) => onSubmit(),
            ),
          ),
          ziLabeledField(
            p,
            label: ZiStrings.tr(lang, 'models.item.requestId'),
            requiredField: true,
            child: ZiTextFieldBox(
              controller: reqCtrl,
              focusNode: reqFocus,
              palette: p,
              placeholder: ZiStrings.tr(lang, 'models.item.requestIdPlaceholder'),
              radius: 7,
              style: ZiTypography.mono(fontSize: 12, color: p.ink, lang: lang),
              borderColor: invalidReq ? p.danger : p.line,
              focusedBorderColor: invalidReq ? p.danger : p.brandRing,
              onChanged: onReqChanged,
              onSubmitted: (_) => onSubmit(),
            ),
          ),
        ),
        const SizedBox(height: 9),
        ziTwoFieldRow(
          compactFields,
          ziLabeledField(
            p,
            label: ZiStrings.tr(lang, 'models.item.contextLen'),
            child: ZiTextFieldBox(
              controller: ctxCtrl,
              focusNode: ctxFocus,
              palette: p,
              placeholder: ctxHint ?? ZiStrings.tr(lang, 'models.item.contextPlaceholder'),
              radius: 7,
              inputFormatters: [FilteringTextInputFormatter.allow(RegExp(r'[0-9kKmM.,]'))],
              style: ZiTypography.mono(fontSize: 12, color: p.ink, lang: lang),
              focusedBorderColor: p.brandRing,
              onSubmitted: (_) => onSubmit(),
            ),
          ),
          ziLabeledField(
            p,
            label: ZiStrings.tr(lang, 'models.item.maxOutputLen'),
            child: ZiTextFieldBox(
              controller: outCtrl,
              focusNode: outFocus,
              palette: p,
              placeholder: outHint ?? ZiStrings.tr(lang, 'models.item.maxOutputPlaceholder'),
              radius: 7,
              inputFormatters: [FilteringTextInputFormatter.allow(RegExp(r'[0-9kKmM.,]'))],
              style: ZiTypography.mono(fontSize: 12, color: p.ink, lang: lang),
              focusedBorderColor: p.brandRing,
              onSubmitted: (_) => onSubmit(),
            ),
          ),
        ),
      ],
    );
  }
}

Widget ziTwoFieldRow(bool compact, Widget first, Widget second) => compact
    ? Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [first, const SizedBox(height: 9), second])
    : Row(crossAxisAlignment: CrossAxisAlignment.start, children: [Expanded(child: first), const SizedBox(width: 10), Expanded(child: second)]);

Widget ziLabeledField(ZiDesignPalette p, {required String label, bool requiredField = false, required Widget child}) => Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Row(
          children: [
            Text(label, style: TextStyle(fontSize: 11.5, fontWeight: FontWeight.w500, color: p.muted)),
            if (requiredField) Text(' *', style: TextStyle(fontSize: 11.5, fontWeight: FontWeight.w700, color: p.brand)),
          ],
        ),
        const SizedBox(height: 4),
        child,
      ],
    );

Widget ziInlineErrorBox(ZiDesignPalette p, String text) => Container(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6.5),
      decoration: BoxDecoration(color: p.danger.withValues(alpha: 0.08), borderRadius: BorderRadius.circular(7), border: Border.all(color: p.danger.withValues(alpha: 0.24))),
      child: Text(text, style: TextStyle(fontSize: 11.5, color: p.danger)),
    );

Widget ziSplitActionsFooter(ZiDesignPalette p, {required bool compact, required String endpointHint, required List<Widget> actions}) {
  final hintWidget = endpointHint.isEmpty ? const SizedBox.shrink() : Text(endpointHint, maxLines: 1, overflow: TextOverflow.ellipsis, style: ZiTypography.mono(fontSize: 10.6, color: p.muted.withValues(alpha: 0.88)));
  final actionWrap = Wrap(spacing: 7, runSpacing: 6, alignment: WrapAlignment.end, children: actions);
  if (compact) return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [if (endpointHint.isNotEmpty) ...[hintWidget, const SizedBox(height: 8)], Align(alignment: Alignment.centerRight, child: actionWrap)]);
  return Row(children: [Expanded(child: hintWidget), const SizedBox(width: 10), actionWrap]);
}

class _ZiModelPricingDialog extends StatefulWidget {
  const _ZiModelPricingDialog({required this.palette, required this.en, required this.knownModels, required this.initialPattern, this.initialProvider, this.existing, this.prefill, required this.onSave, this.onDelete});
  final ZiDesignPalette palette;
  final bool en;
  final List<String> knownModels;
  final String initialPattern;
  final String? initialProvider;
  final ModelPricingRuleView? existing;
  final ModelPricingRuleView? prefill;
  final Future<bool> Function(ModelPricingRuleView rule) onSave;
  final Future<bool> Function()? onDelete;
  @override
  State<_ZiModelPricingDialog> createState() => _ZiModelPricingDialogState();
}

class _ZiModelPricingDialogState extends State<_ZiModelPricingDialog> {
  late final _patternCtrl = TextEditingController(text: widget.initialPattern);
  late final _provCtrl = TextEditingController(text: widget.initialProvider ?? '');
  late final _inCtrl = TextEditingController(text: (widget.existing ?? widget.prefill)?.inputPerMillion.toString() ?? '');
  late final _outCtrl = TextEditingController(text: (widget.existing ?? widget.prefill)?.outputPerMillion.toString() ?? '');
  late final _crCtrl = TextEditingController(text: (widget.existing ?? widget.prefill)?.cacheReadPerMillion?.toString() ?? '');
  late final _cwCtrl = TextEditingController(text: (widget.existing ?? widget.prefill)?.cacheWritePerMillion?.toString() ?? '');
  final _patFocus = FocusNode(), _provFocus = FocusNode(), _inFocus = FocusNode(), _outFocus = FocusNode(), _crFocus = FocusNode(), _cwFocus = FocusNode();
  late String _currency = (widget.existing ?? widget.prefill)?.currency ?? 'USD';
  bool _saving = false;
  String? _err;

  @override
  void dispose() {
    for (final c in [_patternCtrl, _provCtrl, _inCtrl, _outCtrl, _crCtrl, _cwCtrl]) {
      c.dispose();
    }
    for (final f in [_patFocus, _provFocus, _inFocus, _outFocus, _crFocus, _cwFocus]) {
      f.dispose();
    }
    super.dispose();
  }

  Future<void> _submit() async {
    final pat = _patternCtrl.text.trim(), inp = double.tryParse(_inCtrl.text.trim()), out = double.tryParse(_outCtrl.text.trim());
    final cr = _crCtrl.text.trim().isEmpty ? null : double.tryParse(_crCtrl.text.trim()), cw = _cwCtrl.text.trim().isEmpty ? null : double.tryParse(_cwCtrl.text.trim());
    if (pat.isEmpty || inp == null || inp < 0 || out == null || out < 0) {
      setState(() => _err = widget.en ? 'Enter valid model pattern and non-negative input/output prices.' : '请填写有效的模型名称与非负输入/输出单价');
      return;
    }
    setState(() { _saving = true; _err = null; });
    final ok = await widget.onSave(ModelPricingRuleView(pattern: pat, provider: _provCtrl.text.trim().isEmpty ? null : _provCtrl.text.trim(), currency: _currency, inputPerMillion: inp, outputPerMillion: out, cacheReadPerMillion: cr, cacheWritePerMillion: cw));
    if (mounted) { setState(() => _saving = false); if (ok) Navigator.of(context).pop(); }
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette, en = widget.en, numFilter = [FilteringTextInputFormatter.allow(RegExp(r'[0-9.]'))];
    Widget fieldPair(TextEditingController c1, FocusNode f1, String p1, TextEditingController c2, FocusNode f2, String p2, {int flex1 = 1, bool numeric = false}) => Row(children: [
          Expanded(flex: flex1, child: ZiTextFieldBox(controller: c1, focusNode: f1, palette: p, inputFormatters: numeric ? numFilter : null, placeholder: p1)),
          const SizedBox(width: 8),
          Expanded(child: ZiTextFieldBox(controller: c2, focusNode: f2, palette: p, inputFormatters: numeric ? numFilter : null, placeholder: p2)),
        ]);
    return ZiGlassCard(
      palette: p, useGradient: true, padding: const EdgeInsets.all(18),
      child: SizedBox(
        width: 440,
        child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
          Row(children: [Expanded(child: Text(en ? 'Model Pricing (Per 1M Tokens)' : '配置模型单价（每百万 Token）', style: TextStyle(fontSize: 15, fontWeight: FontWeight.w700, color: p.ink))), ZiIconButton(icon: 'close', palette: p, onTap: () => Navigator.of(context).pop())]),
          const SizedBox(height: 6),
          Text(en ? 'Match configured model IDs or wildcards (e.g. claude-opus*). Saved locally in ~/.ziagent/local/model_pricing.json.' : '支持精确模型名或通配符（如 claude-opus*），仅影响本机估算统计，不改写 config.json。', style: TextStyle(fontSize: 11.4, color: p.muted, height: 1.4)),
          const SizedBox(height: 12),
          if (widget.knownModels.isNotEmpty) ...[
            Wrap(spacing: 6, runSpacing: 6, children: [for (final km in widget.knownModels.take(8)) ZiButton(label: km, variant: ZiButtonVariant.chip, selected: _patternCtrl.text.trim() == km, palette: p, onTap: () => setState(() => _patternCtrl.text = km))]),
            const SizedBox(height: 10),
          ],
          fieldPair(_patternCtrl, _patFocus, en ? 'Model name / pattern' : '模型名 / 通配符', _provCtrl, _provFocus, en ? 'Provider (opt)' : '供应商(可选)', flex1: 2),
          const SizedBox(height: 10),
          Row(children: [ZiSegmentControl<String>(value: _currency, palette: p, options: const [('USD', 'USD \$'), ('CNY', 'CNY ¥')], onChanged: (c) => setState(() => _currency = c)), const Spacer()]),
          const SizedBox(height: 10),
          fieldPair(_inCtrl, _inFocus, en ? 'Input / 1M' : '输入 / 1M', _outCtrl, _outFocus, en ? 'Output / 1M' : '输出 / 1M', numeric: true),
          const SizedBox(height: 8),
          fieldPair(_crCtrl, _crFocus, en ? 'Cache read (opt)' : '缓存读取(可选)', _cwCtrl, _cwFocus, en ? 'Cache write (opt)' : '缓存写入(可选)', numeric: true),
          if (_err != null) ...[const SizedBox(height: 8), Text(_err!, style: TextStyle(fontSize: 11.5, color: p.danger))],
          const SizedBox(height: 14),
          Row(children: [
            if (widget.onDelete != null) ZiButton(label: en ? 'Remove' : '移除规则', variant: ZiButtonVariant.danger, palette: p, onTap: () async { final ok = await widget.onDelete!(); if (ok && context.mounted) Navigator.of(context).pop(); }),
            const Spacer(),
            ZiButton(label: en ? 'Cancel' : '取消', palette: p, onTap: () => Navigator.of(context).pop()),
            const SizedBox(width: 8),
            ZiButton(label: _saving ? (en ? 'Saving...' : '保存中...') : (en ? 'Save' : '保存单价'), variant: ZiButtonVariant.primary, enabled: !_saving, palette: p, onTap: _submit),
          ]),
        ]),
      ),
    );
  }
}

void ziShowModelPricingDialog(
  BuildContext context, {
  required ZiDesignPalette palette, required bool en, required List<String> knownModels, required String initialPattern,
  String? initialProvider, ModelPricingRuleView? existing, ModelPricingRuleView? prefill,
  required Future<bool> Function(ModelPricingRuleView rule) onSave, Future<bool> Function()? onDelete,
}) => ziShowCenteredDialog<void>(
      context, barrierLabel: 'pricing',
      builder: (_) => _ZiModelPricingDialog(palette: palette, en: en, knownModels: knownModels, initialPattern: initialPattern, initialProvider: initialProvider, existing: existing, prefill: prefill, onSave: onSave, onDelete: onDelete),
    );
