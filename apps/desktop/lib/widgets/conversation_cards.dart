part of 'conversation_pane.dart';

class _UserPromptBubble extends ConsumerStatefulWidget {
  const _UserPromptBubble({
    required this.item,
    this.sessionId,
    required this.prevWasAgent,
    required this.threadWidth,
    required this.palette,
    required this.prefs,
  });

  final DisplayItem item;
  final String? sessionId;
  final bool prevWasAgent;
  final double threadWidth;
  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;

  @override
  ConsumerState<_UserPromptBubble> createState() => _UserPromptBubbleState();
}

class _UserPromptBubbleState extends ConsumerState<_UserPromptBubble> {
  static final RegExp _leadingRe = RegExp(
    r'^\/(goal|plan|swarm|normal|todo|effort|model|compact|uncompact|context|agents|bots|evolve|memory|review|research)(?:\s+([\s\S]*))?$',
    caseSensitive: false,
  );

  bool _hovered = false;
  bool _copied = false;
  bool _editing = false;
  bool _submitting = false;
  bool _restoreFiles = false;
  Timer? _copyTimer;
  late final TextEditingController _editCtrl = TextEditingController();
  final FocusNode _editFocus = FocusNode();

  @override
  void dispose() {
    _copyTimer?.cancel();
    _editCtrl.dispose();
    _editFocus.dispose();
    super.dispose();
  }

  Future<String?> _originalText() async {
    final item = widget.item;
    final art = item.textArtifact;
    if (art == null) return item.text;
    final sid = widget.sessionId;
    final notifier = ref.read(workbenchProvider.notifier);
    final text = sid == null ? null : await notifier.readTimelineText(sid, art).catchError((Object _) => null);
    if (!mounted || widget.item != item || widget.sessionId != sid) return null;
    if (text == null) notifier.showToast(widget.prefs.language == 'en' ? 'Cannot load full message' : '暂时无法读取消息全文');
    return text;
  }

  Future<void> _copyPrompt() async {
    final text = await _originalText();
    if (!mounted || text == null) return;
    Clipboard.setData(ClipboardData(text: text));
    ref.read(workbenchProvider.notifier).showToast('已复制提示词');
    _copyTimer?.cancel();
    setState(() => _copied = true);
    _copyTimer = Timer(const Duration(milliseconds: 1200), () {
      if (mounted) setState(() => _copied = false);
    });
  }

  Future<void> _startEdit() async {
    final text = await _originalText();
    if (!mounted || text == null) return;
    _editCtrl.value = TextEditingValue(
      text: text,
      selection: TextSelection.collapsed(offset: text.length),
    );
    setState(() {
      _editing = true;
      _restoreFiles = false;
    });
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _editFocus.requestFocus();
    });
  }

  Future<void> _submitEdit() async {
    if (_submitting) return;
    final clean = _editCtrl.text.trim();
    if (clean.isEmpty) return;
    setState(() => _submitting = true);
    final ok = await ref.read(workbenchProvider.notifier).editAndResubmitPrompt(
          messageId: widget.item.messageId,
          newText: clean,
          restoreFiles: _restoreFiles,
          sessionId: widget.sessionId,
        );
    if (mounted) {
      setState(() {
        _submitting = false;
        if (ok) _editing = false;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final item = widget.item;
    final p = widget.palette;
    final notifier = ref.read(workbenchProvider.notifier);
    if (item.attachments.any((a) => a.kind == 'image')) {
      ref.watch(workbenchProvider.select((s) => (s.connected, s.transportName)));
    }
    final canCopy = item.text.trim().isNotEmpty;
    final canEdit = item.messageId != null && item.messageId!.isNotEmpty && canCopy && !_isStoppedMarkerText(item.text);

    if (_editing) {
      return Padding(
        padding: EdgeInsets.only(top: widget.prevWasAgent ? 8 : 0, bottom: 18),
        child: Align(
          alignment: Alignment.centerRight,
          child: ConstrainedBox(
            constraints: BoxConstraints(
              minWidth: math.min(360.0, widget.threadWidth * 0.88),
              maxWidth: (widget.threadWidth * 0.88).clamp(240.0, 1056.0),
            ),
            child: Focus(
              onKeyEvent: (_, event) {
                if (event is! KeyDownEvent) return KeyEventResult.ignored;
                if (event.logicalKey == LogicalKeyboardKey.escape) {
                  setState(() => _editing = false);
                  return KeyEventResult.handled;
                }
                switch (ziClassifyEnterKeyEvent(event, _editCtrl.value, widget.prefs)) {
                  case ZiEnterKeyAction.submit:
                    unawaited(_submitEdit());
                    return KeyEventResult.handled;
                  case ZiEnterKeyAction.insertNewline:
                    ziInsertNewlineInController(_editCtrl);
                    return KeyEventResult.handled;
                  case ZiEnterKeyAction.ignore:
                    return KeyEventResult.ignored;
                }
              },
              child: Container(
                padding: const EdgeInsets.fromLTRB(13, 10, 13, 10),
                decoration: BoxDecoration(
                  color: p.bubble,
                  borderRadius: BorderRadius.circular(16),
                  border: Border.all(color: p.brandRing, width: 1.3),
                  boxShadow: [BoxShadow(color: p.brand.withValues(alpha: 0.10), blurRadius: 4, offset: const Offset(0, 1))],
                ),
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  mainAxisSize: MainAxisSize.min,
                  children: [
                    ConstrainedBox(
                      constraints: const BoxConstraints(minHeight: 36, maxHeight: 220),
                      child: ZiInteractiveEditableText(
                        controller: _editCtrl,
                        focusNode: _editFocus,
                        maxLines: null,
                        keyboardType: TextInputType.multiline,
                        style: ZiTypography.ui(fontSize: 13.8, height: 1.54, color: p.ink, lang: widget.prefs.language),
                        cursorColor: p.brand,
                        backgroundCursorColor: p.brandSoft,
                        containerBuilder: (_, editable) => SingleChildScrollView(child: editable),
                      ),
                    ),
                    const SizedBox(height: 8),
                    Row(
                      children: [
                        GestureDetector(
                          onTap: _submitting ? null : () => setState(() => _restoreFiles = !_restoreFiles),
                          child: MouseRegion(
                            cursor: SystemMouseCursors.click,
                            child: Padding(
                              padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 4),
                              child: Row(
                                mainAxisSize: MainAxisSize.min,
                                children: [
                                  Container(
                                    width: 14,
                                    height: 14,
                                    decoration: BoxDecoration(
                                      color: _restoreFiles ? p.brand : const Color(0x00000000),
                                      borderRadius: BorderRadius.circular(4),
                                      border: Border.all(
                                        color: _restoreFiles ? p.brand : p.muted.withValues(alpha: 0.65),
                                        width: 1.4,
                                      ),
                                    ),
                                    alignment: Alignment.center,
                                    child: _restoreFiles
                                        ? ZiIcon('check', size: 9.5, color: p.brandOn, strokeWidth: 2.3)
                                        : null,
                                  ),
                                  const SizedBox(width: 5),
                                  Text(
                                    '同步回滚文件改动',
                                    style: ZiTypography.ui(
                                      fontSize: 11.4,
                                      color: _restoreFiles ? p.ink : p.muted,
                                      lang: widget.prefs.language,
                                    ),
                                  ),
                                ],
                              ),
                            ),
                          ),
                        ),
                        const Spacer(),
                        ZiButton(
                          label: '取消',
                          variant: ZiButtonVariant.soft,
                          radius: 8,
                          fontSize: 11.8,
                          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
                          palette: p,
                          onTap: _submitting ? () {} : () => setState(() => _editing = false),
                        ),
                        const SizedBox(width: 7),
                        ZiButton(
                          label: _submitting ? '重发中…' : '保存并发送',
                          variant: ZiButtonVariant.primary,
                          radius: 8,
                          fontSize: 11.8,
                          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 5),
                          palette: p,
                          onTap: _submitting ? () {} : _submitEdit,
                        ),
                      ],
                    ),
                  ],
                ),
              ),
            ),
          ),
        ),
      );
    }

    final leadingCmds = <String>[];
    final displayModes = <String>[
      for (final m in item.modes)
        // steer 是中途插入的投递方式而非内容标签：界面不呈现，后台默认处理即可。
        if (m.trim().isNotEmpty && m.trim().toLowerCase() != 'steer') m.trim().toLowerCase(),
    ];
    var bodyText = item.text.trim();
    while (true) {
      final m = _leadingRe.firstMatch(bodyText);
      if (m == null) break;
      final cmd = m.group(1)!.toLowerCase();
      leadingCmds.add(cmd);
      if (!displayModes.contains(cmd)) displayModes.add(cmd);
      bodyText = (m.group(2) ?? '').trim();
    }

    final lang = widget.prefs.language;
    final hasTextOrCmds = bodyText.isNotEmpty || displayModes.isNotEmpty;
    final attachmentStrip = item.attachments.isNotEmpty
        ? _buildUserAttachmentStrip(
            attachments: item.attachments,
            clientId: item.clientId,
            sessionId: widget.sessionId,
            palette: p,
            lang: widget.prefs.language,
            notifier: notifier,
          )
        : null;

    return Padding(
      padding: EdgeInsets.only(top: widget.prevWasAgent ? 8 : 0, bottom: 6),
      child: Align(
        alignment: Alignment.centerRight,
        child: ConstrainedBox(
          constraints: BoxConstraints(maxWidth: (widget.threadWidth * 0.88).clamp(240.0, 1056.0)),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.end,
            children: [
              if (attachmentStrip != null)
                Padding(
                  padding: EdgeInsets.only(bottom: hasTextOrCmds ? 7 : 12),
                  child: attachmentStrip,
                ),
              if (hasTextOrCmds)
                MouseRegion(
                  onEnter: (_) => setState(() => _hovered = true),
                  onExit: (_) => setState(() => _hovered = false),
                  child: Padding(
                    padding: const EdgeInsets.only(bottom: 12),
                    child: Stack(
                      clipBehavior: Clip.none,
                      children: [
                        Container(
                          padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 11),
                          decoration: ziUserBubbleDecoration(p),
                          child: ZiSelectableArea(
                            child: _CollapsibleUserBodyText(
                              text: bodyText,
                              style: TextStyle(fontSize: 14, height: 1.56, color: p.ink),
                              palette: p,
                              lang: lang,
                              prefix: displayModes.isEmpty
                                  ? null
                                  : Wrap(
                                    spacing: 6,
                                    runSpacing: 4,
                                    children: [
                                        for (final cmdName in displayModes)
                                          Container(
                                            padding: const EdgeInsets.symmetric(horizontal: 7.5, vertical: 2.5),
                                            decoration: BoxDecoration(
                                              color: p.brandSoft.withValues(alpha: 0.72),
                                              borderRadius: BorderRadius.circular(8),
                                              border: Border.all(color: p.brandRing),
                                            ),
                                            child: Row(
                                              mainAxisSize: MainAxisSize.min,
                                              children: [
                                                ZiIcon(ziSlashCommandIcon(cmdName), size: 12.0, color: p.brand),
                                                const SizedBox(width: 4),
                                                Text(
                                                  ziSlashTagLabel(cmdName, lang),
                                                  style: ZiTypography.ui(
                                                    fontSize: 11.8,
                                                    height: 1.2,
                                                    fontWeight: FontWeight.w600,
                                                    color: p.brand,
                                                    lang: lang,
                                                  ),
                                                ),
                                              ],
                                            ),
                                          ),
                                      ],
                                    ),
                            ),
                          ),
                        ),
                        if (canCopy || canEdit)
                          Positioned(
                            right: 6,
                            bottom: -17,
                            child: IgnorePointer(
                              ignoring: !_hovered,
                              child: AnimatedOpacity(
                                duration: const Duration(milliseconds: 140),
                                curve: ZiMotion.out,
                                opacity: _hovered ? 1.0 : 0.0,
                                child: AnimatedScale(
                                  duration: const Duration(milliseconds: 150),
                                  curve: ZiMotion.springUi,
                                  scale: _hovered ? 1.0 : 0.88,
                                  child: ZiGlassPanel.fromPrefs(
                                    palette: p,
                                    prefs: widget.prefs,
                                    layer: ZiGlassLayer.popover,
                                    radius: 999,
                                    elevated: true,
                                    padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 2),
                                    child: Row(
                                      mainAxisSize: MainAxisSize.min,
                                      children: [
                                        if (canCopy)
                                          ZiIconButton(
                                            icon: _copied ? 'check' : 'copy',
                                            size: 22,
                                            iconSize: 12,
                                            circle: true,
                                            palette: p,
                                            idleIconColor: _copied ? p.success : p.muted,
                                            onTap: _copyPrompt,
                                          ),
                                        if (canEdit)
                                          ZiIconButton(
                                            icon: 'edit',
                                            size: 22,
                                            iconSize: 12,
                                            circle: true,
                                            palette: p,
                                            onTap: _startEdit,
                                          ),
                                      ],
                                    ),
                                  ),
                                ),
                              ),
                            ),
                          ),
                      ],
                    ),
                  ),
                ),
            ],
          ),
        ),
      ),
    );
  }
}

/// 已发送用户消息正文收纳:超过 6 行默认只显示前 6 行(末行省略号),右下角开关展开/收起。
const int ziSentUserCollapsedMaxLines = 6;

int ziSentUserTextLineCount(String text, TextStyle style, double maxWidth, {TextScaler textScaler = TextScaler.noScaling}) {
  if (text.isEmpty) return 0;
  if (maxWidth <= 0) return text.split('\n').length;
  final tp = TextPainter(
    text: TextSpan(text: text, style: style),
    textDirection: TextDirection.ltr,
    textScaler: textScaler,
  )..layout(maxWidth: maxWidth);
  final lines = tp.computeLineMetrics().length;
  tp.dispose();
  return lines;
}

int _countRichLines(InlineSpan span, double maxWidth, TextScaler textScaler) {
  if (maxWidth <= 0) return 1;
  try {
    final tp = TextPainter(
      text: _stripWidgetSpans(span),
      textDirection: TextDirection.ltr,
      textScaler: textScaler,
    )..layout(maxWidth: maxWidth);
    final lines = tp.computeLineMetrics().length;
    tp.dispose();
    return lines;
  } catch (_) {
    // 测量失败时按单行处理（不收纳），保证正文始终可见，绝不整段吞掉。
    return 1;
  }
}

/// 测量专用：把 WidgetSpan 换成等宽占位空格。WidgetSpan 在离屏 TextPainter 里没有构建上下文，
/// 直接 layout 会抛空检查异常，导致整条用户消息被错误占位替换（历史输入被吞）。
InlineSpan _stripWidgetSpans(InlineSpan span) {
  if (span is WidgetSpan) return const TextSpan(text: '        ');
  if (span is TextSpan && span.children != null) {
    return TextSpan(
      text: span.text,
      style: span.style,
      recognizer: span.recognizer,
      children: [for (final c in span.children!) _stripWidgetSpans(c)],
    );
  }
  return span;
}

class _CollapsibleUserBodyText extends StatefulWidget {
  const _CollapsibleUserBodyText({required this.text, required this.style, required this.palette, required this.lang, this.prefix});
  final String text;
  final TextStyle style;
  final ZiDesignPalette palette;
  final String lang;
  /// 行内前缀（计划/目标模式标签）：以 WidgetSpan 混排在正文起始处，
  /// 与输入栏标签一致随文本折行，续行回到左边缘，不单独占列。
  final Widget? prefix;
  @override
  State<_CollapsibleUserBodyText> createState() => _CollapsibleUserBodyTextState();
}

class _CollapsibleUserBodyTextState extends State<_CollapsibleUserBodyText> {
  bool _expanded = false;

  @override
  void didUpdateWidget(_CollapsibleUserBodyText oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.text != widget.text) _expanded = false;
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    return LayoutBuilder(
      builder: (context, box) {
        final scaler = MediaQuery.textScalerOf(context);
        final span = TextSpan(
          children: [
            if (widget.prefix != null)
              WidgetSpan(
                alignment: PlaceholderAlignment.middle,
                child: Padding(padding: const EdgeInsets.only(right: 6), child: widget.prefix!),
              ),
            TextSpan(text: widget.text, style: widget.style),
          ],
        );
        final lines = widget.prefix == null
            ? ziSentUserTextLineCount(widget.text, widget.style, box.maxWidth, textScaler: scaler)
            : _countRichLines(span, box.maxWidth, scaler);
        if (lines <= ziSentUserCollapsedMaxLines) {
          return Text.rich(span, style: widget.style);
        }
        return Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text.rich(
              span,
              style: widget.style,
              maxLines: _expanded ? null : ziSentUserCollapsedMaxLines,
              overflow: _expanded ? TextOverflow.visible : TextOverflow.ellipsis,
            ),
            Align(
              alignment: Alignment.centerRight,
              child: Padding(
                padding: const EdgeInsets.only(top: 6),
                child: MouseRegion(
                  cursor: SystemMouseCursors.click,
                  child: GestureDetector(
                    behavior: HitTestBehavior.opaque,
                    onTap: () => setState(() => _expanded = !_expanded),
                    child: Container(
                      width: 30,
                      height: 30,
                      decoration: BoxDecoration(
                        shape: BoxShape.circle,
                        color: const Color(0xFFFFFFFF),
                        border: Border.all(color: p.brandRing.withValues(alpha: 0.55)),
                        boxShadow: [
                          BoxShadow(color: p.ink.withValues(alpha: 0.10), blurRadius: 6, offset: const Offset(0, 2)),
                        ],
                      ),
                      child: Transform.rotate(
                        angle: _expanded ? -math.pi / 2 : math.pi / 2,
                        child: ZiIcon('chevron', size: 13, color: p.ink, strokeWidth: 2.2),
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ],
        );
      },
    );
  }
}

class _QuestionCard extends ConsumerWidget {
  const _QuestionCard({required this.question, this.sessionId, required this.palette, required this.prefs});

  final QuestionView question;
  final String? sessionId;
  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;

  @override
  Widget build(BuildContext context, WidgetRef ref) {
    final notifier = ref.read(workbenchProvider.notifier);
    return ui.ZiQuestionCard(
      question: question,
      palette: palette.toUiPalette(),
      confirmSubmit: true,
      headerIcon: ZiIcon('alert', size: 14, color: palette.brand),
      customInputBuilder: (ctrl, focus, active, onChanged, onSubmitted) => ZiTextFieldBox(
        controller: ctrl,
        focusNode: focus,
        palette: palette,
        placeholder: '输入自定义回答…',
        radius: 8,
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
        backgroundColor: palette.paper.withValues(alpha: palette.isDark ? 0.55 : 0.90),
        borderColor: active ? palette.brandRing : palette.line,
        focusedBorderColor: palette.brand,
        style: TextStyle(fontSize: 12.4, color: palette.ink),
        onChanged: onChanged,
        onSubmitted: onSubmitted,
      ),
      cardWrapper: (child) => Padding(
        padding: const EdgeInsets.only(bottom: 16),
        child: ZiGlassPanel.fromPrefs(
          palette: palette,
          prefs: prefs,
          layer: ZiGlassLayer.card,
          radius: 15,
          padding: const EdgeInsets.all(14),
          child: child,
        ),
      ),
      onAnswer: (_) {},
      onAnswerDetailed: (ans, customOnly) => notifier.answerQuestion(
        question.batchId,
        question.questionId,
        ans,
        custom: customOnly,
        sessionId: sessionId,
      ),
      onSkip: () => notifier.skipQuestion(question.batchId, '用户跳过', sessionId: sessionId),
    );
  }
}

class _DiffSummaryCard extends StatelessWidget {
  const _DiffSummaryCard({required this.files, required this.palette, required this.onOpenDiff});
  final List<FileDiffView> files;
  final ZiDesignPalette palette;
  final ValueChanged<FileDiffView> onOpenDiff;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return ui.ZiDiffSummaryCard(
      files: files,
      palette: p.toUiPalette(),
      onOpenDiff: onOpenDiff,
      lang: ZiDesktopThemeScope.resolve(context).language,
      monoFontFamily: ZiTypography.monoFontFallback.first,
      leadingIcon: ZiIcon('code', size: 14, color: p.brand),
      cardWrapper: (child) => ZiGlassCard(
        palette: p,
        margin: const EdgeInsets.only(top: 4, bottom: 14),
        child: child,
      ),
      fileIconBuilder: (f, col) {
        final iconName = switch (f.kind) {
          'created' => 'plus',
          'deleted' => 'trash',
          _ => 'edit',
        };
        return SizedBox(
          width: 15,
          height: 15,
          child: Center(
            child: ZiIcon(iconName, size: 13, color: col, strokeWidth: iconName == 'plus' ? 1.9 : 1.65),
          ),
        );
      },
      rowWrapper: (_, onTap, child) => ZiHoverTap(
        onTap: onTap,
        builder: (_, hovered, _) => AnimatedContainer(
          duration: const Duration(milliseconds: 55),
          curve: ZiMotion.out,
          color: hovered ? p.hover : p.hover.withValues(alpha: 0.0),
          child: child,
        ),
      ),
    );
  }
}

class _BotWelcomeHero extends StatelessWidget {
  const _BotWelcomeHero({required this.bot, required this.palette, required this.lang, required this.onPromptTap});
  final BotSummaryView bot;
  final ZiDesignPalette palette;
  final String lang;
  final ValueChanged<String> onPromptTap;

  @override
  Widget build(BuildContext context) {
    final p = palette, en = lang == 'en', av = bot.resolvedAvatar;
    final (topC, _) = ZiBotAvatar.gradientFor(av.color);
    final subtitle = (bot.tagline ?? '').trim().isNotEmpty
        ? bot.tagline!.trim()
        : ((bot.rolePrompt ?? '').trim().isNotEmpty ? bot.rolePrompt!.trim() : (en ? 'Tell me your goal and let us get started.' : '告诉我你的想法，我们一起开始。'));
    final prompts = bot.starterPrompts.isNotEmpty
        ? bot.starterPrompts.take(4).toList()
        : (en
            ? const ['Help me plan today’s key work', 'Summarize current project structure', 'Explain a technical concept clearly', 'Brainstorm practical ideas with me']
            : const ['帮我规划今天的工作', '梳理当前工作区关键上下文', '用简洁的话解释一个复杂概念', '和我一起想几个落地方案']);
    const chipIcons = ['list-filter', 'edit', 'spark', 'chat'];

    return Column(mainAxisSize: MainAxisSize.min, children: [
      Container(
        width: 92, height: 92, alignment: Alignment.center,
        decoration: BoxDecoration(shape: BoxShape.circle, gradient: RadialGradient(colors: [topC.withValues(alpha: p.isDark ? 0.24 : 0.18), topC.withValues(alpha: 0.0)])),
        child: ZiBotAvatar(spec: av, size: 64, haloColor: p.paper),
      ),
      const SizedBox(height: 10),
      Text(en ? 'Hi, I am ${bot.label}' : '你好，我是 ${bot.label}', textAlign: TextAlign.center, style: TextStyle(fontSize: 22, fontWeight: FontWeight.w700, letterSpacing: -0.3, color: p.ink)),
      const SizedBox(height: 6),
      ConstrainedBox(constraints: const BoxConstraints(maxWidth: 460), child: Text(subtitle, maxLines: 2, overflow: TextOverflow.ellipsis, textAlign: TextAlign.center, style: TextStyle(fontSize: 13.0, height: 1.5, color: p.muted))),
      const SizedBox(height: 22),
      LayoutBuilder(builder: (context, box) {
        final cardW = box.maxWidth >= 460 ? (box.maxWidth - 12) * 0.5 : box.maxWidth;
        return Wrap(spacing: 12, runSpacing: 10, children: [
          for (var i = 0; i < prompts.length; i++)
            SizedBox(
              width: cardW,
              child: ZiHoverTap(
                pressScale: 0.975, hoverScale: 1.015, scaleDuration: const Duration(milliseconds: 150),
                onTap: () => onPromptTap(prompts[i]),
                builder: (_, hovered, _) => AnimatedContainer(
                  duration: const Duration(milliseconds: 140),
                  padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 12),
                  decoration: BoxDecoration(
                    color: p.surface.withValues(alpha: hovered ? (p.isDark ? 0.72 : 0.92) : (p.isDark ? 0.48 : 0.72)),
                    borderRadius: BorderRadius.circular(13),
                    border: Border.all(color: hovered ? p.brandRing : p.glassBorder),
                  ),
                  child: Row(children: [
                    Container(width: 28, height: 28, decoration: BoxDecoration(color: p.brandSoft, borderRadius: BorderRadius.circular(8)), alignment: Alignment.center, child: ZiIcon(chipIcons[i % chipIcons.length], size: 14, color: p.brand)),
                    const SizedBox(width: 10),
                    Expanded(child: Text(prompts[i], maxLines: 2, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 12.6, fontWeight: FontWeight.w500, color: p.ink))),
                  ]),
                ),
              ),
            ),
        ]);
      }),
    ]);
  }
}

/// 本轮文件索引。选中后在同一节点查看差异，悬停仍可快速预览。
class _EpisodeFilesPanel extends StatelessWidget {
  const _EpisodeFilesPanel({
    required this.episode,
    required this.selectedPath,
    required this.palette,
    required this.onSelect,
  });

  final ZiEpisode episode;
  final String? selectedPath;
  final ZiDesignPalette palette;
  final ValueChanged<FileDiffView> onSelect;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    final en = ZiDesktopThemeScope.resolve(context).language == 'en';
    final ep = episode;
    final addSum = ep.files.fold(0, (n, f) => n + f.file.added);
    final delSum = ep.files.fold(0, (n, f) => n + f.file.removed);
    final mono = ZiTypography.mono(fontSize: 10.5, fontWeight: FontWeight.w600, color: p.muted, lang: en ? 'en' : 'zh-CN');
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Padding(
          padding: const EdgeInsets.fromLTRB(12, 11, 12, 9),
          child: Row(children: [
            ZiIcon('code', size: 14, color: p.brand),
            const SizedBox(width: 6),
            Expanded(
              child: Text(
                en ? 'Changed ${ep.files.length} files' : '本轮修改 ${ep.files.length} 个文件',
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(fontSize: 12.4, fontWeight: FontWeight.w700, color: p.ink),
              ),
            ),
            Text('+$addSum', style: mono.copyWith(color: p.success)),
            const SizedBox(width: 5),
            Text('-$delSum', style: mono.copyWith(color: p.danger)),
          ]),
        ),
        Container(height: 1, color: p.line),
        Expanded(
          child: ListView.builder(
            primary: false,
            padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 5),
            itemExtent: 35,
            itemCount: ep.files.length,
            itemBuilder: (_, i) {
              final f = ep.files[i];
              final file = f.file;
              final selected = file.path == selectedPath;
              final iconName = switch (file.kind) { 'created' => 'plus', 'deleted' => 'trash', _ => 'edit' };
              final leaf = file.path.split(RegExp(r'[/\\]')).last;
              final row = ZiHoverTap(
                onTap: () => onSelect(file),
                builder: (_, hovered, _) => AnimatedContainer(
                  duration: const Duration(milliseconds: 55),
                  margin: const EdgeInsets.only(bottom: 2),
                  padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 7),
                  decoration: BoxDecoration(
                    color: selected ? p.hover : (hovered ? p.hover.withValues(alpha: 0.55) : p.hover.withValues(alpha: 0.0)),
                    borderRadius: BorderRadius.circular(8),
                  ),
                  child: Row(children: [
                    ZiIcon(iconName, size: 13, color: p.muted),
                    const SizedBox(width: 7),
                    Expanded(child: Text(leaf, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 12.5, color: selected ? p.brand : p.ink))),
                    if (f.touches > 1) Text('×${f.touches}', style: mono),
                    if (f.touches > 1) const SizedBox(width: 6),
                    Text('+${file.added}', style: mono.copyWith(color: p.success)),
                    const SizedBox(width: 5),
                    Text('-${file.removed}', style: mono.copyWith(color: p.danger)),
                  ]),
                ),
              );
              return file.hunks.isNotEmpty ? ui.ZiHoverDiffPreview(file: file, palette: p.toUiPalette(), child: row) : row;
            },
          ),
        ),
      ],
    );
  }
}

/// 明细面板骨架（图五、图六的右侧卡片）：标题行加关闭钮，内容区自适应。
class _EpisodeSidePanel extends StatelessWidget {
  const _EpisodeSidePanel({
    required this.title,
    required this.palette,
    required this.prefs,
    required this.onClose,
    required this.child,
    this.onCopy,
    this.icon,
    this.footer,
    this.command,
  });

  final String? command;
  final Widget? footer;
  final VoidCallback? onCopy;
  final String? icon;
  final String title;
  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;
  final VoidCallback onClose;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final p = palette;
    return _TimelineSurface(palette: p, child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(
            padding: const EdgeInsets.fromLTRB(12, 8, 6, 8),
            child: Row(children: [
              if (icon != null) ...[ZiIcon(icon!, size: 15, color: p.muted), const SizedBox(width: 8)],
              Expanded(child: command == null ? Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 13, fontWeight: FontWeight.w600, color: p.ink))
                  : ZiHoverTooltip(tooltip: command!, palette: p, wrapChrome: false, child: ZiSelectableArea(child: Text(title,
                      maxLines: 2, overflow: TextOverflow.ellipsis, style: ZiTypography.mono(fontSize: 12.6, color: p.ink))))),
              if (onCopy != null) ZiIconButton(icon: 'copy', palette: p, size: 26, iconSize: 13, tooltip: prefs.language == 'en' ? 'Copy' : '复制', onTap: onCopy),
              ZiIconButton(icon: 'close', palette: p, size: 26, iconSize: 12.5, circle: true, pressScale: 0.92, onTap: onClose),
            ]),
          ),
          Container(height: 1, color: p.line),
          Flexible(child: ClipRect(child: child)),
          ?footer,
        ],
      ),
    );
  }
}

String _episodeFirstLine(String? text) {
  final t = text?.trimLeft() ?? '';
  final end = t.indexOf('\n');
  return (end < 0 ? t : t.substring(0, end)).trimRight();
}

/// 文件行级差异详情体（图三中列点文件呈现）。
Widget _episodeFileDetailWidget({
  required ZiEpisodeFile? sel,
  required String? sessionId,
  required ZiDesignPalette p,
  required bool en,
  required WorkbenchNotifier notifier,
}) {
  if (sel == null) return Center(child: Text(en ? 'No file selected' : '未选中文件'));
  final f = sel.file;
  if (f.hunks.isEmpty) {
    return ListView(shrinkWrap: true, primary: false, padding: const EdgeInsets.all(14), children: [
      Text(en ? 'No line-level diff stored for this file.' : '此文件没有存下行级差异记录。', style: TextStyle(fontSize: 12.4, color: p.muted)),
      const SizedBox(height: 12),
      ZiButton(label: en ? 'Open in preview' : '在预览中打开', palette: p, onTap: () => notifier.openChangedFilePreview(f, sessionId: sessionId)),
    ]);
  }
  return SingleChildScrollView(
    padding: const EdgeInsets.all(10),
    child: ui.ZiLineDiffView(
      files: [f],
      palette: p.toUiPalette(),
      showFileHeaders: false,
      monoStyleBuilder: ({required double fontSize, FontWeight? fontWeight, required Color color, double? height}) =>
          ZiTypography.mono(fontSize: fontSize, fontWeight: fontWeight, color: color, height: height),
      chevronBuilder: (open, size, color) => AnimatedRotation(turns: open ? 0.25 : 0.0, duration: const Duration(milliseconds: 140), child: ZiIcon('chevron', size: size, color: color)),
      textSelectionWrapper: (child) => ZiSelectableArea(child: child),
    ),
  );
}

/// 人像迷你图标（头行头像）。
class _PersonGlyphPainter extends CustomPainter {
  const _PersonGlyphPainter(this.color);
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final s = size.width / 24;
    final stroke = Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.9 * s
      ..strokeCap = StrokeCap.round;
    Offset o(double x, double y) => Offset(x * s, y * s);
    canvas.drawCircle(o(12, 8), 3.4 * s, stroke);
    final path = Path()
      ..moveTo(o(5, 20).dx, o(5, 20).dy)
      ..quadraticBezierTo(o(12, 14.5).dx, o(12, 14.5).dy, o(19, 20).dx, o(19, 20).dy);
    canvas.drawPath(path, stroke);
  }

  @override
  bool shouldRepaint(_PersonGlyphPainter old) => old.color != color;
}

/// 机器人头迷你图标（子会话头）。
class _BotGlyphPainter extends CustomPainter {
  const _BotGlyphPainter(this.color);
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    final s = size.width / 24;
    final stroke = Paint()
      ..color = color
      ..style = PaintingStyle.stroke
      ..strokeWidth = 1.7 * s
      ..strokeCap = StrokeCap.round;
    final fill = Paint()..color = color;
    Rect r(double x, double y, double w, double h) => Rect.fromLTWH(x * s, y * s, w * s, h * s);
    Offset o(double x, double y) => Offset(x * s, y * s);
    canvas.drawLine(o(12, 7), o(12, 4.2), stroke);
    canvas.drawCircle(o(12, 3.2), 1.1 * s, fill);
    canvas.drawRRect(RRect.fromRectAndRadius(r(4.5, 7, 15, 11.5), Radius.circular(3 * s)), stroke);
    canvas.drawCircle(o(9.5, 12.2), 1.25 * s, fill);
    canvas.drawCircle(o(14.5, 12.2), 1.25 * s, fill);
    canvas.drawLine(o(9.8, 15.8), o(14.2, 15.8), stroke);
  }

  @override
  bool shouldRepaint(_BotGlyphPainter old) => old.color != color;
}
