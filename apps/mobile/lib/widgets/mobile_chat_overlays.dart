part of 'mobile_chat_shared.dart';

/// 移动端统一悬浮输入栏与弹层叠层（模型/思考/上下文面板 + 附件/斜杠菜单 + 星轨 Dock + 胶囊输入 + Diff/子代理弹窗）。
List<Widget> ziBuildMobileComposerOverlays({
  required MobileAppState st,
  required MobileNotifier notifier,
  required ZiMobilePalette palette,
  required ZiUiPalette uiPalette,
  required ZiMobileResponsive responsive,
  required double sheetBottomBase,
  required double bottomSafe,
  required SessionStateView? Function(MobileAppState s) sessionSelector,
  required bool showComposer,
  required bool showModelAndAttach,
  required bool showSlashCommands,
  required bool modelSheetOpen,
  required bool attachMenuOpen,
  required VoidCallback onCloseModelSheet,
  required VoidCallback onCloseAttachMenu,
  required VoidCallback onToggleModelSheet,
  required VoidCallback onToggleAttachMenu,
  required ValueChanged<String> onPickAttachmentSource,
  required TextEditingController inputController,
  required FocusNode inputFocusNode,
  required String placeholder,
  required List<ZiMobilePendingAttachment> pendingAttachments,
  required ValueChanged<int> onRemoveAttachmentAt,
  required VoidCallback onSend,
  VoidCallback? onStop,
  bool? busyOverride,
  bool showModelEffortButton = true,
  bool showAsyncToggle = true,
  bool enableAttachPicker = true,
  bool showMentionButton = false,
  bool mentionOpen = false,
  VoidCallback? onToggleMention,
  ValueChanged<String>? onTextChanged,
  Widget? aboveComposer,
  LayerLink? composerLayerLink,
  FileDiffView? inspectingDiff,
  ({ArtifactRef ref, String label})? inspectingArtifact,
  ZiMobileInspectImage? inspectingImage,
  SubagentView? inspectingSubagent,
  ({String title, Object? data})? inspectingData,
  ValueChanged<SubagentView>? onOpenAgent,
  ValueChanged<FileDiffView>? onOpenDiff,
  void Function(ArtifactRef ref, String label)? onOpenArtifact,
  required VoidCallback onCloseInspect,
}) {
  final session = sessionSelector(st);
  final effectiveBusy = busyOverride ?? (session?.busy ?? false);
  final effectivePlaceholder = (effectiveBusy && showAsyncToggle && session != null)
      ? (st.asyncMode == 'queue' ? '输入排队消息（本轮结束后发送）…' : '补充插队指令（立即插入当前任务）…')
      : placeholder;
  final currentModelRef = (session?.modelReference?.isNotEmpty == true ? session!.modelReference! : null) ??
      (session?.model.isNotEmpty == true ? session!.model : null) ??
      st.modelAdmin.defaultModel;
  final activeSpec = ziResolveCatalogEntry(st.modelAdmin.catalogEntries, currentModelRef);
  final ctxUsed = session?.contextTokens ?? 0;
  final ctxLimit = (session?.contextLimit ?? 0) > 0 ? session!.contextLimit! : (activeSpec?.contextWindow ?? 0);
  final ctxPct = ctxLimit > 0 ? ((ctxUsed / ctxLimit) * 100.0).clamp(0.0, 100.0) : null;
  final activeModelLabel = currentModelRef.isNotEmpty ? ziShortModelId(currentModelRef) : null;
  final hasDock = session != null &&
      (session.activeJobs.isNotEmpty ||
          session.dockSubagents().isNotEmpty ||
          (session.todo?.flatSteps.isNotEmpty ?? false) ||
          (session.goal?.isActive ?? false) ||
          session.pendingQuestion != null);
  final sessRef = session;
  final composerCore = Column(
    mainAxisSize: MainAxisSize.min,
    crossAxisAlignment: CrossAxisAlignment.stretch,
    children: [
      if (showSlashCommands)
        ZiMobileSlashSuggestions(
          palette: palette,
          controller: inputController,
          onSelect: (spec) {
            final next = '/${spec.id} ';
            inputController.value = TextEditingValue(text: next, selection: TextSelection.collapsed(offset: next.length));
            inputFocusNode.requestFocus();
          },
        ),
      if (showSlashCommands && session != null)
        ZiMobileActiveModesBar(
          palette: palette,
          modes: session.modes,
          uploadProgress: st.uploadProgress,
          onToggleMode: (m, en) => unawaited(notifier.setStrategyMode(m, en, sessionId: session.sessionId)),
          onResetNormal: () => unawaited(notifier.setStrategyMode('normal', true, sessionId: session.sessionId)),
        )
      else if (st.uploadProgress != null && st.uploadProgress!.isNotEmpty)
        ZiMobileActiveModesBar(palette: palette, modes: const [], uploadProgress: st.uploadProgress),
      if (enableAttachPicker)
        ZiMobilePendingStrip(
          items: pendingAttachments,
          palette: palette,
          onRemoveAt: onRemoveAttachmentAt,
        ),
      ZiMobilePillComposer(
        palette: palette,
        controller: inputController,
        focusNode: inputFocusNode,
        placeholder: effectivePlaceholder,
        busy: effectiveBusy,
        showModelEffort: showModelEffortButton,
        activeModelLabel: activeModelLabel,
        contextPct: ctxPct,
        inlineTags: [
          if (sessRef != null)
            for (final m in sessRef.modes)
              if (m != 'Normal')
                (id: m.toLowerCase(), label: m, onRemove: () => unawaited(notifier.setStrategyMode(m, false, sessionId: sessRef.sessionId))),
        ],
        asyncMode: showAsyncToggle ? st.asyncMode : 'steer',
        sendOnEnter: st.sendOnEnter,
        auraIntensity: st.auraIntensity,
        attachMenuOpen: attachMenuOpen,
        hasAttachments: enableAttachPicker && pendingAttachments.isNotEmpty,
        hasDock: hasDock,
        onPickAttachment: enableAttachPicker
            ? () {
                FocusManager.instance.primaryFocus?.unfocus();
                onToggleAttachMenu();
              }
            : null,
        showMentionButton: showMentionButton,
        mentionOpen: mentionOpen,
        onToggleMention: onToggleMention,
        onChanged: onTextChanged,
        modelSheetOpen: modelSheetOpen,
        onToggleModelSheet: () {
          FocusManager.instance.primaryFocus?.unfocus();
          onToggleModelSheet();
        },
        onSend: onSend,
        onStop: onStop ??
            (session == null
                ? null
                : () => unawaited(notifier.stopSessionRun(session.sessionId))),
      ),
    ],
  );
  final attachMenu = ZiMobileAttachMenu(
    open: attachMenuOpen,
    palette: palette,
    auraIntensity: st.auraIntensity,
    showSlashCommands: showSlashCommands,
    activeModes: session?.modes ?? const [],
    goalActive: session?.goal?.isActive ?? false,
    onPickSource: onPickAttachmentSource,
    onToggleMode: showSlashCommands
        ? (mode) {
            onCloseAttachMenu();
            final sid = session?.sessionId;
            if (sid == null) return;
            if (mode == 'goal') {
              if (session?.goal?.isActive ?? false) {
                unawaited(notifier.clearGoal(sid));
              } else {
                final curTxt = inputController.text;
                inputController.text = curTxt.startsWith('/goal ') ? curTxt.substring(6) : '/goal $curTxt';
                inputController.selection = TextSelection.collapsed(offset: inputController.text.length);
                inputFocusNode.requestFocus();
              }
              return;
            }
            final modes = session?.modes ?? const <String>[];
            final isOn = switch (mode) {
              'plan' => modes.contains('Plan'),
              _ => false,
            };
            unawaited(notifier.setStrategyMode(mode, !isOn, sessionId: sid));
            inputFocusNode.requestFocus();
          }
        : null,
    onInsertSlash: showSlashCommands
        ? (cmd) {
            onCloseAttachMenu();
            inputController.text = '$cmd${inputController.text}';
            inputController.selection = TextSelection.collapsed(offset: inputController.text.length);
            inputFocusNode.requestFocus();
          }
        : null,
  );
  final modelSheet = ZiMobileModelEffortSheet(
    open: modelSheetOpen,
    palette: palette,
    selectedEffort: session?.effort ?? st.selectedEffort,
    selectedModelOverride: currentModelRef.isNotEmpty ? currentModelRef : null,
    modelAdmin: st.modelAdmin,
    session: session,
    auraIntensity: st.auraIntensity,
    onEffortChanged: (e) {
      if (session != null) {
        unawaited(notifier.setSessionEffort(session.sessionId, e));
      } else {
        notifier.setEffort(e);
      }
    },
    onModelChanged: (id) {
      if (session != null) {
        unawaited(notifier.setSessionModel(session.sessionId, id));
      } else {
        unawaited(notifier.updateDefaultModel(id));
      }
      onCloseModelSheet();
    },
    onCompact: session == null ? null : () => unawaited(notifier.compactSessionContext(session.sessionId)),
    onClose: onCloseModelSheet,
  );
  return [
    if (showComposer)
      Positioned(
        left: 0,
        right: 0,
        bottom: 0,
        child: Padding(
          padding: EdgeInsets.fromLTRB(responsive.composerPaddingH, 4, responsive.composerPaddingH, bottomSafe),
          child: Center(
            child: ConstrainedBox(
              constraints: BoxConstraints(maxWidth: responsive.composerMaxWidth),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  Consumer(
                    builder: (_, ref, _) {
                      ref.watch(mobileProvider.select((s) {
                        final ss = sessionSelector(s);
                        return (
                          ss?.sessionId,
                          ss?.busy,
                          ss?.todo,
                          ss?.pendingQuestion,
                          ss?.activeJobs,
                          ss?.subagents,
                          ss?.goal,
                        );
                      }));
                      final ss = sessionSelector(ref.read(mobileProvider));
                      if (ss == null) return const SizedBox.shrink();
                      return ZiMobileComposerDock(
                        session: ss,
                        palette: palette,
                        uiPalette: uiPalette,
                        notifier: notifier,
                        onOpenAgent: onOpenAgent,
                      );
                    },
                  ),
                  ?aboveComposer,
                  if (composerLayerLink != null)
                    CompositedTransformTarget(link: composerLayerLink, child: composerCore)
                  else
                    composerCore,
                ],
              ),
            ),
          ),
        ),
      ),
    if (modelSheetOpen) Positioned.fill(child: GestureDetector(behavior: HitTestBehavior.opaque, onTap: onCloseModelSheet)),
    if (attachMenuOpen) Positioned.fill(child: GestureDetector(behavior: HitTestBehavior.translucent, onTap: onCloseAttachMenu)),
    if (showModelAndAttach)
      if (composerLayerLink != null)
        Positioned(
          left: 0,
          top: 0,
          child: CompositedTransformFollower(
            link: composerLayerLink,
            showWhenUnlinked: false,
            targetAnchor: Alignment.topCenter,
            followerAnchor: Alignment.bottomCenter,
            offset: const Offset(0, -6),
            child: SizedBox(width: math.min(responsive.width, responsive.composerMaxWidth + responsive.composerPaddingH * 2), child: modelSheet),
          ),
        )
      else
        Positioned(left: 0, right: 0, bottom: sheetBottomBase + 60, child: modelSheet),
    if (showModelAndAttach)
      if (composerLayerLink != null)
        Positioned(
          left: 0,
          top: 0,
          child: CompositedTransformFollower(
            link: composerLayerLink,
            showWhenUnlinked: false,
            targetAnchor: Alignment.topLeft,
            followerAnchor: Alignment.bottomLeft,
            offset: const Offset(2, -8),
            child: attachMenu,
          ),
        )
      else
        Positioned(left: responsive.composerPaddingH + 2, bottom: sheetBottomBase + 62, child: attachMenu),
    if (inspectingDiff != null || inspectingArtifact != null || inspectingImage != null || inspectingSubagent != null || inspectingData != null)
      ZiMobileDiffArtifactModal(
        palette: palette,
        bottomSafe: bottomSafe,
        diff: inspectingDiff,
        artifact: inspectingArtifact,
        image: inspectingImage,
        subagent: inspectingSubagent,
        dataPreview: inspectingData,
        fontScale: st.fontScale,
        thoughtDefaultExpanded: st.thoughtDefaultExpanded,
        loadArtifactBytes: session == null
            ? null
            : (art) => notifier.loadAttachmentBytes(session.sessionId, DisplayAttachment(kind: 'image', mediaType: art.mediaType, artifact: art)),
        onOpenDiff: onOpenDiff,
        onOpenArtifact: onOpenArtifact,
        onCopyToast: notifier.showToast,
        onClose: onCloseInspect,
      ),
  ];
}

/// 点击空白或滑动对话区自动收起软键盘的共享包装。
Widget ziWrapDismissKeyboardArea(double keyboardInset, Widget child) =>
    GestureDetector(
      behavior: HitTestBehavior.translucent,
      onTap: () => FocusManager.instance.primaryFocus?.unfocus(),
      child: NotificationListener<ScrollStartNotification>(
        onNotification: (n) {
          if (n.dragDetails != null && keyboardInset > 0) {
            FocusManager.instance.primaryFocus?.unfocus();
          }
          return false;
        },
        child: child,
      ),
    );

/// 移动端 3 处对话页（第 1 页会话 / 第 2 页 Bot 单聊 / 第 3 页个人智能）共享的输入、附件、浮层、返回栈与无损发送回滚 Mixin。
mixin ZiMobileChatPageMixin<T extends ConsumerStatefulWidget> on ConsumerState<T> {
  final TextEditingController chatInputCtrl = TextEditingController();
  final FocusNode chatInputFocus = FocusNode();
  final ScrollController chatScrollCtrl = ScrollController();
  final LayerLink composerLayerLink = LayerLink();

  bool attachMenuOpen = false;
  bool modelSheetOpen = false;
  final List<ZiMobilePendingAttachment> pendingAttachments = [];
  FileDiffView? inspectingDiff;
  ({ArtifactRef ref, String label})? inspectingArtifact;
  ZiMobileInspectImage? inspectingImage;
  SubagentView? inspectingSubagent;
  ({String title, Object? data})? inspectingData;

  final Map<String, String> _draftTextByKey = {};
  final Map<String, List<ZiMobilePendingAttachment>> _draftAttsByKey = {};
  Timer? _draftPersistTimer;
  String? _activeDraftKey;
  int _lastRestoreSeq = 0;
  int _lastDataSeq = 0;
  int _lastMigrateSeq = 0;

  VoidCallback? _unregChatBack;
  ZiMobileBackRegistry? _boundChatBackRegistry;

  MobileTab get chatPageTab;

  /// 按当前会话/群 ID 隔离保存与恢复未发送草稿和待传附件，切会话零串台；支持本地草稿绑定后端时无缝迁移草稿。
  void syncDraftSessionKey(String? nextKey, {({int seq, String fromId, String toId})? migrated}) {
    if (migrated != null && migrated.seq != _lastMigrateSeq) {
      _lastMigrateSeq = migrated.seq;
      if (_activeDraftKey == migrated.fromId) {
        _activeDraftKey = migrated.toId;
      }
      final movedTxt = _draftTextByKey.remove(migrated.fromId);
      if (movedTxt != null) _draftTextByKey[migrated.toId] = movedTxt;
      final movedAtts = _draftAttsByKey.remove(migrated.fromId);
      if (movedAtts != null) _draftAttsByKey[migrated.toId] = movedAtts;
    }
    if (nextKey == _activeDraftKey) return;
    if (_activeDraftKey != null) {
      final curTxt = chatInputCtrl.text;
      if (curTxt.isEmpty) {
        _draftTextByKey.remove(_activeDraftKey);
      } else {
        _draftTextByKey[_activeDraftKey!] = curTxt;
      }
      if (pendingAttachments.isEmpty) {
        _draftAttsByKey.remove(_activeDraftKey);
      } else {
        _draftAttsByKey[_activeDraftKey!] = List<ZiMobilePendingAttachment>.of(pendingAttachments);
      }
    }
    _activeDraftKey = nextKey;
    final restoredTxt = nextKey == null ? '' : (_draftTextByKey[nextKey] ?? '');
    chatInputCtrl.value = TextEditingValue(text: restoredTxt, selection: TextSelection.collapsed(offset: restoredTxt.length));
    pendingAttachments
      ..clear()
      ..addAll(nextKey == null ? const [] : (_draftAttsByKey[nextKey] ?? const []));
    _persistDrafts();
  }

  /// 消费后端撤回/中断恢复的草稿与结构化命令输出弹窗事件。
  void syncChatSideEffects(MobileAppState st, String? currentSessionId) {
    final restore = st.draftRestoreEvent;
    if (restore != null && restore.seq != _lastRestoreSeq && currentSessionId != null && restore.sessionId == currentSessionId) {
      _lastRestoreSeq = restore.seq;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted) return;
        final atts = [for (final m in restore.attachments) ZiMobilePendingAttachment.fromDraftMap(m)];
        setState(() => ziRestoreComposerDraft(chatInputCtrl, restore.text, atts, pendingAttachments));
      });
    }
    final dataEv = st.commandDataEvent;
    if (dataEv != null && dataEv.seq != _lastDataSeq && st.tab == chatPageTab) {
      _lastDataSeq = dataEv.seq;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted) return;
        ref.read(mobileProvider.notifier).clearCommandDataEvent();
        setState(() => inspectingData = (title: dataEv.title, data: dataEv.data));
      });
    }
  }

  void onChatInputFocusChanged(bool hasFocus) {
    if (hasFocus && (attachMenuOpen || modelSheetOpen)) {
      setState(() {
        attachMenuOpen = false;
        modelSheetOpen = false;
      });
    }
  }

  void _dispatchChatFocusChanged() {
    if (!mounted) return;
    onChatInputFocusChanged(chatInputFocus.hasFocus);
  }

  @override
  void initState() {
    super.initState();
    // 本地优先：草稿（文本+附件引用）先从本地偏好恢复，开机未同步也能直接续写。
    final rawDrafts = ref.read(mobileStoreProvider).prefs['composer_drafts:${chatPageTab.name}'];
    if (rawDrafts is Map) {
      for (final e in rawDrafts.entries) {
        final v = e.value;
        if (v is! Map) continue;
        final key = e.key.toString();
        final txt = v['text']?.toString() ?? '';
        if (txt.isNotEmpty) _draftTextByKey[key] = txt;
        final atts = v['atts'];
        if (atts is List && atts.isNotEmpty) {
          _draftAttsByKey[key] = [for (final m in atts) if (m is Map) ZiMobilePendingAttachment.fromDraftMap(m)];
        }
      }
    }
    chatInputFocus.addListener(_dispatchChatFocusChanged);
    chatInputCtrl.addListener(_onDraftTextChanged);
  }

  void _onDraftTextChanged() {
    final key = _activeDraftKey;
    if (key == null) return;
    final txt = chatInputCtrl.text;
    if (txt.isEmpty) {
      _draftTextByKey.remove(key);
    } else {
      _draftTextByKey[key] = txt;
    }
    _persistDrafts();
  }

  /// 草稿防抖落盘到本地偏好（文本+附件引用）；进程重启后可直接恢复，不等同步。
  void _persistDrafts() {
    _draftPersistTimer?.cancel();
    _draftPersistTimer = Timer(const Duration(milliseconds: 350), () {
      if (!mounted) return;
      final store = ref.read(mobileStoreProvider);
      final serialized = <String, Object?>{};
      for (final e in _draftTextByKey.entries) {
        if (e.value.isEmpty) continue;
        serialized[e.key] = {
          'text': e.value,
          'atts': [for (final a in _draftAttsByKey[e.key] ?? const <ZiMobilePendingAttachment>[]) a.toDraftMap()],
        };
      }
      for (final e in _draftAttsByKey.entries) {
        if (serialized.containsKey(e.key)) continue;
        serialized[e.key] = {'text': '', 'atts': [for (final a in e.value) a.toDraftMap()]};
      }
      unawaited(store.savePrefs({...store.prefs, 'composer_drafts:${chatPageTab.name}': serialized}));
    });
  }

  bool handleBackBeforeChatMenus() => false;
  bool handleBackAfterChatMenus() => false;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final reg = ZiBackScope.maybeOf(context);
    if (!identical(reg, _boundChatBackRegistry)) {
      _unregChatBack?.call();
      _boundChatBackRegistry = reg;
      _unregChatBack = reg?.register(_handleChatBack, priority: 60);
    }
  }

  bool _handleChatBack() {
    if (!mounted || ref.read(mobileProvider).tab != chatPageTab) return false;
    if (inspectingDiff != null || inspectingArtifact != null || inspectingImage != null || inspectingSubagent != null || inspectingData != null) {
      setState(() {
        inspectingDiff = null;
        inspectingArtifact = null;
        inspectingImage = null;
        inspectingSubagent = null;
        inspectingData = null;
      });
      return true;
    }
    if (handleBackBeforeChatMenus()) return true;
    if (attachMenuOpen) {
      setState(() => attachMenuOpen = false);
      return true;
    }
    if (modelSheetOpen) {
      setState(() => modelSheetOpen = false);
      return true;
    }
    return handleBackAfterChatMenus();
  }

  @override
  void dispose() {
    _unregChatBack?.call();
    chatInputFocus.removeListener(_dispatchChatFocusChanged);
    if (_activeDraftKey != null) {
      final curTxt = chatInputCtrl.text;
      if (curTxt.isEmpty) {
        _draftTextByKey.remove(_activeDraftKey);
      } else {
        _draftTextByKey[_activeDraftKey!] = curTxt;
      }
    }
    chatInputCtrl.removeListener(_onDraftTextChanged);
    _draftPersistTimer?.cancel();
    _persistDrafts();
    chatInputCtrl.dispose();
    chatInputFocus.dispose();
    chatScrollCtrl.dispose();
    super.dispose();
  }

  Future<void> pickChatAttachments(String source) async {
    setState(() => attachMenuOpen = false);
    final items = await ziPickMobileAttachments(
      source,
      ref.read(mobileProvider.notifier).showToast,
    );
    if (items.isNotEmpty && mounted) {
      setState(() => pendingAttachments.addAll(items));
    }
  }

  /// 统一无损发送草稿与附件：清空输入前快照原文本与附件，发送失败自动恢复防吞稿，并强制跟底。
  Future<bool> sendChatPromptLossless({
    required Future<bool> Function(String text, List<Map<String, dynamic>> atts) send,
    bool Function()? stillValidOnFailure,
  }) async {
    final rawText = chatInputCtrl.text;
    final txt = rawText.trim();
    if (txt.isEmpty && pendingAttachments.isEmpty) return false;
    final draftAtts = List<ZiMobilePendingAttachment>.of(pendingAttachments);
    final atts = [for (final a in draftAtts) a.toDraftMap()];
    chatInputCtrl.clear();
    if (_activeDraftKey != null) {
      _draftTextByKey.remove(_activeDraftKey);
      _draftAttsByKey.remove(_activeDraftKey);
    }
    _persistDrafts();
    setState(() {
      pendingAttachments.clear();
      attachMenuOpen = false;
    });
    ziJumpScrollToBottom(chatScrollCtrl, (_) {}, force: true);
    final ok = await send(txt, atts);
    if (!ok && mounted && (stillValidOnFailure?.call() ?? true)) {
      setState(() => ziRestoreComposerDraft(chatInputCtrl, rawText, draftAtts, pendingAttachments));
    }
    return ok;
  }

  List<Widget> buildSharedChatOverlays({
    required MobileAppState st,
    required MobileNotifier notifier,
    required ZiMobilePalette palette,
    required ZiUiPalette uiPalette,
    required ZiMobileResponsive responsive,
    required double sheetBottomBase,
    required double bottomSafe,
    required SessionStateView? Function(MobileAppState s) sessionSelector,
    required bool showComposer,
    required bool showModelAndAttach,
    required String placeholder,
    required VoidCallback onSend,
    bool showSlashCommands = true,
    bool showModelEffortButton = true,
    bool showAsyncToggle = true,
    bool enableAttachPicker = true,
    bool showMentionButton = false,
    bool mentionOpen = false,
    VoidCallback? onToggleMention,
    ValueChanged<String>? onTextChanged,
    bool? busyOverride,
    VoidCallback? onStop,
    Widget? aboveComposer,
  }) {
    final sess = sessionSelector(st);
    syncChatSideEffects(st, sess?.sessionId);
    final liveSub = inspectingSubagent != null && sess != null
        ? sess.subagents.cast<SubagentView?>().firstWhere((a) => a!.agentId == inspectingSubagent!.agentId, orElse: () => inspectingSubagent)
        : inspectingSubagent;
    return ziBuildMobileComposerOverlays(
      st: st,
      notifier: notifier,
      palette: palette,
      uiPalette: uiPalette,
      responsive: responsive,
      sheetBottomBase: sheetBottomBase,
      bottomSafe: bottomSafe,
      sessionSelector: sessionSelector,
      showComposer: showComposer,
      showModelAndAttach: showModelAndAttach,
      showSlashCommands: showSlashCommands,
      showModelEffortButton: showModelEffortButton,
      showAsyncToggle: showAsyncToggle,
      enableAttachPicker: enableAttachPicker,
      showMentionButton: showMentionButton,
      mentionOpen: mentionOpen,
      onToggleMention: onToggleMention,
      onTextChanged: onTextChanged,
      busyOverride: busyOverride,
      modelSheetOpen: modelSheetOpen,
      attachMenuOpen: attachMenuOpen,
      onCloseModelSheet: () => setState(() => modelSheetOpen = false),
      onCloseAttachMenu: () => setState(() => attachMenuOpen = false),
      onToggleModelSheet: () => setState(() {
        attachMenuOpen = false;
        modelSheetOpen = !modelSheetOpen;
      }),
      onToggleAttachMenu: () => setState(() {
        modelSheetOpen = false;
        attachMenuOpen = !attachMenuOpen;
      }),
      onPickAttachmentSource: (src) => unawaited(pickChatAttachments(src)),
      inputController: chatInputCtrl,
      inputFocusNode: chatInputFocus,
      placeholder: placeholder,
      pendingAttachments: pendingAttachments,
      onRemoveAttachmentAt: (i) => setState(() => pendingAttachments.removeAt(i)),
      onSend: onSend,
      onStop: onStop,
      aboveComposer: aboveComposer,
      composerLayerLink: composerLayerLink,
      inspectingDiff: inspectingDiff,
      inspectingArtifact: inspectingArtifact,
      inspectingImage: inspectingImage,
      inspectingSubagent: liveSub,
      inspectingData: inspectingData,
      onOpenAgent: (sub) => setState(() {
        inspectingDiff = null;
        inspectingArtifact = null;
        inspectingImage = null;
        inspectingData = null;
        inspectingSubagent = sub;
      }),
      onOpenDiff: (d) => setState(() {
        inspectingSubagent = null;
        inspectingArtifact = null;
        inspectingImage = null;
        inspectingData = null;
        inspectingDiff = d;
      }),
      onOpenArtifact: (art, label) => setState(() {
        inspectingSubagent = null;
        inspectingDiff = null;
        inspectingImage = null;
        inspectingData = null;
        inspectingArtifact = (ref: art, label: label);
      }),
      onCloseInspect: () => setState(() {
        inspectingDiff = null;
        inspectingArtifact = null;
        inspectingImage = null;
        inspectingSubagent = null;
        inspectingData = null;
      }),
    );
  }
}
