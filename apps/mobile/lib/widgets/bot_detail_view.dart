part of 'view_bot.dart';

extension _BotDetailViewExt on _ZiViewBotState {
  Widget _headerPill(ZiMobilePalette p, {required String label, String? icon, Color? bg, Color? border, Color? fg, VoidCallback? onTap}) => ZiSpringTap(
        onTap: onTap,
        child: Container(
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
          decoration: BoxDecoration(color: bg ?? p.surface, borderRadius: BorderRadius.circular(999), border: Border.all(color: border ?? p.borderSubtle)),
          child: Row(mainAxisSize: MainAxisSize.min, children: [
            if (icon != null) ...[ZiMobileIcon(icon, size: 11.5, color: fg ?? p.fgSecondary), const SizedBox(width: 4)],
            Text(label, style: TextStyle(fontSize: 11.5, fontWeight: FontWeight.w600, color: fg ?? p.fgSecondary)),
          ]),
        ),
      );

  Widget _buildDetail(MobileAppState st, MobileNotifier notifier, ZiMobilePalette p, ZiMobileResponsive r, {required bool showBack}) {
    final padTop = MediaQuery.paddingOf(context).top, padBot = MediaQuery.paddingOf(context).bottom, kb = MediaQuery.viewInsetsOf(context).bottom;
    final sheetBottomBase = padBot > 0 ? padBot + 6.0 : 12.0, bottomSafe = kb > 0 ? kb + 8.0 : sheetBottomBase;
    final uiPal = p.toUiPalette(), grp = st.activeGroup, sess = st.activeBotSession;
    final activeBot = st.activeBotName == null
        ? null
        : st.bots.cast<BotSummaryView?>().firstWhere((b) => b!.name == st.activeBotName && (st.activeBotScope == null || b.scope == st.activeBotScope), orElse: () => null);
    final isCoord = activeBot != null && st.groups.any((g) => g.group.coordinator.key == activeBot.key);
    final title = grp != null ? grp.group.name : (activeBot?.label ?? st.activeBotName ?? 'Bot 对话');
    final groupBusy = grp != null && grp.activeMembers.any((m) => m.running);
    final botBusy = (activeBot?.busy ?? false) || (sess?.busy ?? false);
    final botMap = {for (final b in st.bots) b.key: b.resolvedAvatar};

    final targetKey = grp != null ? 'grp:${grp.group.id}' : 'bot:${st.activeBotScope ?? ''}:${st.activeBotName ?? st.activeBotSessionId ?? ''}';
    syncDraftSessionKey(targetKey);
    final curCount = grp != null ? grp.messages.length : (sess?.items.length ?? 0);
    if (_lastDetailTargetKey != targetKey) {
      _lastDetailTargetKey = targetKey;
      _lastDetailCount = curCount;
      _groupFollowBottom = true;
      _groupScrolledAway = false;
      attachMenuOpen = false;
      modelSheetOpen = false;
      _mentionOpen = false;
      _mentionFilter = '';
      _replyTarget = null;
      _relayTargetMsg = null;
      _groupTasksOpen = false;
      _pickedMentions.clear();
    } else if (grp != null && st.autoScrollOnReply && curCount != _lastDetailCount) {
      _lastDetailCount = curCount;
      if (_groupFollowBottom) {
        ziScheduleJumpToBottom(isActive: () => mounted && _groupFollowBottom, ctrl: chatScrollCtrl, setProgrammatic: (v) => _groupProgrammaticScroll = v);
      }
    }

    final headerSub = grp != null
        ? (grp.cycle.limited
            ? '已达自动轮次上限 (${grp.cycle.autoRoundsUsed}/${grp.group.autoRoundLimit})'
            : '${grp.group.paused ? '已暂停' : (groupBusy ? '协作中' : '群聊')} · ${grp.group.members.length} 位成员')
        : (botBusy
            ? (sess?.activity?.label.isNotEmpty == true ? sess!.activity!.label : (activeBot?.activity?.isNotEmpty == true ? activeBot!.activity! : '正在思考与执行…'))
            : (activeBot?.tagline?.isNotEmpty == true ? activeBot!.tagline! : '专属 Bot 会话'));
    final highlightSub = (grp != null && grp.cycle.limited) || botBusy;

    return Stack(children: [
      Positioned.fill(
        child: ziWrapDismissKeyboardArea(
          kb,
          _buildDetailBody(
            st: st, notifier: notifier, p: p, uiPal: uiPal, r: r, grp: grp, sess: sess, activeBot: activeBot, botMap: botMap,
            pad: EdgeInsets.fromLTRB(r.pagePaddingH, padTop + 68, r.pagePaddingH, bottomSafe + 78),
          ),
        ),
      ),
      Positioned(
        top: 0, left: 0, right: 0,
        child: Container(
          padding: EdgeInsets.fromLTRB(14, padTop + 8, showBack ? 66 : 16, 12),
          decoration: BoxDecoration(
            gradient: LinearGradient(begin: Alignment.topCenter, end: Alignment.bottomCenter, stops: const [0.0, 0.65, 1.0], colors: [p.bg, p.bgFade92, p.bg.withValues(alpha: 0.0)]),
          ),
          child: Row(children: [
            if (showBack) ...[
              ZiSpringTap(
                onTap: () { FocusManager.instance.primaryFocus?.unfocus(); notifier.closeBotDetail(); },
                child: ZiLiquidGlass(palette: p, borderRadius: BorderRadius.circular(999), scope: GlassScope.chip, child: SizedBox(width: 36, height: 36, child: Center(child: ZiMobileIcon('chev-l', size: 17, color: p.fg)))),
              ),
              const SizedBox(width: 10),
            ],
            if (grp != null)
              ZiGroupAvatarBase(avatars: [for (final m in grp.group.members) botMap[m.key] ?? BotAvatarSpec.forName(m.name)], haloColor: p.bg, size: 32, busy: groupBusy)
            else if (activeBot != null)
              ZiBotAvatar(spec: activeBot.resolvedAvatar, size: 32, isCoordinator: isCoord, busy: botBusy, haloColor: p.bg),
            const SizedBox(width: 10),
            Expanded(
              child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 15.2, fontWeight: FontWeight.w700, color: p.fg)),
                Text(headerSub, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11, color: highlightSub ? p.brand : p.fgMuted, fontWeight: highlightSub ? FontWeight.w600 : FontWeight.w400)),
              ]),
            ),
            if (grp != null) ...[
              if (grp.cycle.limited && !grp.group.paused) ...[
                _headerPill(p, label: '继续自动', bg: p.brandSoft, border: p.brandRing, fg: p.brand, onTap: () => unawaited(notifier.continueGroupChat(grp.group.id))),
                const SizedBox(width: 6),
              ],
              _headerPill(p, label: grp.group.paused ? '继续' : '暂停', icon: grp.group.paused ? 'play' : 'pause', fg: p.brand, onTap: () => unawaited(notifier.togglePauseGroup(grp.group.id, !grp.group.paused))),
              const SizedBox(width: 6),
              if (grp.tasks.isNotEmpty) ...[
                _headerPill(p, label: '任务 ${grp.tasks.length}', icon: 'list', bg: _groupTasksOpen ? p.brandSoft : p.surface, border: _groupTasksOpen ? p.brandRing : p.borderSubtle, fg: _groupTasksOpen ? p.brand : p.fgSecondary, onTap: () => _mutate(() => _groupTasksOpen = !_groupTasksOpen)),
                const SizedBox(width: 6),
              ],
              ZiSpringTap(
                onTap: () => unawaited(notifier.clearGroupChat(grp.group.id)),
                child: Container(padding: const EdgeInsets.all(6), decoration: BoxDecoration(color: p.surface, shape: BoxShape.circle, border: Border.all(color: p.borderSubtle)), child: ZiMobileIcon('trash', size: 14, color: p.fgMuted)),
              ),
            ] else if (activeBot != null) ...[
              _headerPill(
                p,
                label: activeBot.sessionCount > 0 ? '历史 (${activeBot.sessionCount})' : '历史',
                icon: 'list',
                onTap: () => _openBotHistorySheet(activeBot),
              ),
              const SizedBox(width: 6),
              _headerPill(p, label: '新话题', icon: 'new-chat', onTap: () => unawaited(notifier.openBotChat(activeBot.scope, activeBot.name, newTopic: true))),
            ],
          ]),
        ),
      ),
      if (_groupTasksOpen && grp != null)
        Positioned(
          left: 14, right: 14, top: padTop + 62,
          child: ZiLiquidGlass(
            palette: p,
            isSheet: true,
            borderRadius: BorderRadius.circular(18),
            padding: const EdgeInsets.all(13),
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxHeight: 280),
              child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
                Row(children: [
                  ZiMobileIcon('list', size: 14, color: p.brand),
                  const SizedBox(width: 6),
                  Expanded(child: Text('群协作任务板 (${grp.tasks.length})', style: TextStyle(fontSize: 12.8, fontWeight: FontWeight.w700, color: p.fg))),
                  ZiSpringTap(onTap: () => _mutate(() => _groupTasksOpen = false), child: ZiMobileIcon('close', size: 15, color: p.fgMuted)),
                ]),
                const SizedBox(height: 8),
                Flexible(
                  child: SingleChildScrollView(
                    child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
                      for (final t in grp.tasks)
                        Builder(builder: (_) {
                          final statusCol = t.status == 'done' ? p.accentGreen : (t.status == 'failed' ? uiPal.dangerRed : p.brand);
                          return Container(
                            margin: const EdgeInsets.only(bottom: 6),
                            padding: const EdgeInsets.all(9),
                            decoration: BoxDecoration(color: p.surfaceSubtle, borderRadius: BorderRadius.circular(11), border: Border.all(color: p.borderSubtle)),
                            child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                              Row(children: [
                                Expanded(child: Text(t.title, style: TextStyle(fontSize: 12.2, fontWeight: FontWeight.w700, color: p.fg))),
                                const SizedBox(width: 6),
                                Container(
                                  padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1.5),
                                  decoration: BoxDecoration(color: statusCol.withValues(alpha: 0.14), borderRadius: BorderRadius.circular(999)),
                                  child: Text(switch (t.status) { 'done' => '已完成', 'failed' => '异常', 'running' => '进行中', _ => t.status }, style: TextStyle(fontSize: 10.0, fontWeight: FontWeight.w600, color: statusCol)),
                                ),
                              ]),
                              if (t.assignee.name.isNotEmpty) ...[const SizedBox(height: 3), Text('负责人：@${t.assignee.name}', style: TextStyle(fontSize: 10.8, color: p.fgMuted))],
                              if (t.resultSummary != null && t.resultSummary!.trim().isNotEmpty) ...[const SizedBox(height: 3), Text(t.resultSummary!.trim(), maxLines: 2, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.2, color: p.fgSecondary))],
                            ]),
                          );
                        }),
                    ]),
                  ),
                ),
              ]),
            ),
          ),
        ),
      if (_relayTargetMsg != null && grp != null)
        Positioned.fill(
          child: GestureDetector(
            onTap: () => _mutate(() => _relayTargetMsg = null),
            child: Container(
              color: const Color(0x55000000),
              alignment: Alignment.bottomCenter,
              padding: EdgeInsets.fromLTRB(14, 14, 14, bottomSafe + 6),
              child: GestureDetector(
                onTap: () {},
                child: ZiLiquidGlass(
                  palette: p,
                  isSheet: true,
                  borderRadius: BorderRadius.circular(20),
                  padding: const EdgeInsets.all(14),
                  child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
                    Row(children: [
                      ZiMobileIcon('arrow-ur', size: 14, color: p.brand),
                      const SizedBox(width: 6),
                      Expanded(child: Text('转发消息至其他群聊', style: TextStyle(fontSize: 13.0, fontWeight: FontWeight.w700, color: p.fg))),
                      ZiSpringTap(onTap: () => _mutate(() => _relayTargetMsg = null), child: ZiMobileIcon('close', size: 15, color: p.fgMuted)),
                    ]),
                    const SizedBox(height: 8),
                    for (final gItem in st.groups.where((it) => it.group.id != grp.group.id))
                      ZiSpringTap(
                        onTap: () {
                          final txt = _relayTargetMsg!.content;
                          _mutate(() => _relayTargetMsg = null);
                          unawaited(notifier.relayGroupMessage(grp.group.id, gItem.group.id, txt));
                        },
                        child: Container(
                          margin: const EdgeInsets.only(bottom: 6),
                          padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 9),
                          decoration: BoxDecoration(color: p.surfaceSubtle, borderRadius: BorderRadius.circular(11), border: Border.all(color: p.borderSubtle)),
                          child: Row(children: [
                            Expanded(child: Text(gItem.group.name, style: TextStyle(fontSize: 12.6, fontWeight: FontWeight.w600, color: p.fg))),
                            Text('${gItem.group.members.length} 位成员', style: TextStyle(fontSize: 11.0, color: p.fgMuted)),
                          ]),
                        ),
                      ),
                  ]),
                ),
              ),
            ),
          ),
        ),
      if (_mentionOpen) Positioned.fill(child: GestureDetector(behavior: HitTestBehavior.translucent, onTap: () => _mutate(() => _mentionOpen = false))),
      ...buildSharedChatOverlays(
        st: st,
        notifier: notifier,
        palette: p,
        uiPalette: uiPal,
        responsive: r,
        sheetBottomBase: sheetBottomBase,
        bottomSafe: bottomSafe,
        sessionSelector: (s) => grp == null ? s.activeBotSession : null,
        showComposer: true,
        showModelAndAttach: grp == null && sess != null,
        showModelEffortButton: grp == null,
        enableAttachPicker: grp == null,
        showMentionButton: grp != null,
        mentionOpen: _mentionOpen,
        onToggleMention: grp != null
            ? () { _mutate(() { _mentionOpen = !_mentionOpen; _mentionFilter = ''; }); chatInputFocus.requestFocus(); }
            : null,
        onTextChanged: grp != null ? _onGroupInputChanged : null,
        busyOverride: grp != null ? groupBusy : (sess?.busy ?? false),
        placeholder: grp != null ? '在群聊中发言…（输入 @ 提及成员）' : (botBusy ? '补充指令（插队 / 排队）…' : '给 Bot 发消息…'),
        onSend: () => unawaited(_sendDetailMessage(st)),
        onStop: (grp == null && sess != null) ? () => unawaited(notifier.stopSessionRun(sess.sessionId)) : null,
        aboveComposer: grp == null
            ? null
            : Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
                if (_mentionOpen)
                  Builder(builder: (_) {
                    final filtered = [
                      for (final m in grp.group.members)
                        st.bots.cast<BotSummaryView?>().firstWhere((b) => b!.key == m.key, orElse: () => null) ?? BotSummaryView(name: m.name, scope: m.scope),
                    ].where((b) => _mentionFilter.isEmpty || b.label.toLowerCase().contains(_mentionFilter) || b.name.toLowerCase().contains(_mentionFilter)).toList(growable: false);
                    if (filtered.isEmpty) return const SizedBox.shrink();
                    return Padding(
                      padding: const EdgeInsets.only(bottom: 8),
                      child: ZiLiquidGlass(
                        palette: p,
                        isSheet: true,
                        borderRadius: BorderRadius.circular(16),
                        padding: const EdgeInsets.all(8),
                        child: Wrap(spacing: 6, runSpacing: 6, children: [
                          for (final b in filtered)
                            ZiSpringTap(
                              onTap: () => _insertMention(b),
                              pressDelta: 0.05,
                              child: Container(
                                padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 6),
                                decoration: BoxDecoration(color: p.tileBg, borderRadius: BorderRadius.circular(11), border: Border.all(color: p.borderSubtle, width: 0.6)),
                                child: Row(mainAxisSize: MainAxisSize.min, children: [
                                  ZiBotAvatar(spec: b.resolvedAvatar, size: 18, isCoordinator: b.key == grp.group.coordinator.key),
                                  const SizedBox(width: 6),
                                  Text('@${b.label}', style: TextStyle(fontSize: 12.2, fontWeight: FontWeight.w600, color: p.fg)),
                                ]),
                              ),
                            ),
                        ]),
                      ),
                    );
                  }),
                if (_replyTarget != null)
                  Padding(
                    padding: const EdgeInsets.only(bottom: 7),
                    child: Container(
                      padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 6),
                      decoration: BoxDecoration(color: p.surfaceElevated, borderRadius: BorderRadius.circular(11), border: Border.all(color: p.brandRing, width: 0.8)),
                      child: Row(children: [
                        Expanded(child: Text('回复 @${_replyTarget!.senderLabel}：${_replyTarget!.content}', maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.8, color: p.fgSecondary))),
                        const SizedBox(width: 8),
                        ZiSpringTap(onTap: () => _mutate(() => _replyTarget = null), child: ZiMobileIcon('close', size: 13, color: p.fgMuted)),
                      ]),
                    ),
                  ),
              ]),
      ),
    ]);
  }

  Widget _buildDetailBody({
    required MobileAppState st,
    required MobileNotifier notifier,
    required ZiMobilePalette p,
    required ZiUiPalette uiPal,
    required ZiMobileResponsive r,
    required GroupViewState? grp,
    required SessionStateView? sess,
    required BotSummaryView? activeBot,
    required Map<String, BotAvatarSpec> botMap,
    required EdgeInsets pad,
  }) {
    if (grp != null) {
      final msgs = grp.messages;
      final showContinueCard = grp.cycle.limited && !grp.group.paused;
      if (msgs.isEmpty && !grp.activeMembers.any((m) => m.running || m.queued > 0) && !showContinueCard) {
        return ListView(padding: pad, children: [
          Center(
            child: ConstrainedBox(
              constraints: BoxConstraints(maxWidth: r.contentMaxWidth),
              child: Container(
                padding: const EdgeInsets.all(18),
                decoration: BoxDecoration(color: p.surfaceElevated, borderRadius: BorderRadius.circular(16), border: Border.all(color: p.borderSubtle)),
                child: Text('群聊已就绪，发送一条消息即可拉起 ${grp.group.members.length} 位 Bot 协同分工。', style: TextStyle(fontSize: 13.5, color: p.fgMuted)),
              ),
            ),
          ),
        ]);
      }
      return ZiMobileFollowScrollHost(
        palette: p,
        scrolledAway: _groupScrolledAway,
        rightPadding: pad.right + 4,
        bottomOffset: math.max(14.0, pad.bottom + 4.0),
        isProgrammatic: () => _groupProgrammaticScroll,
        onScrollState: (follow, dist) {
          if (follow != null) _groupFollowBottom = follow;
          ziUpdateFollowScrollState(dist: dist, followBottom: _groupFollowBottom, currentAway: _groupScrolledAway, isMounted: () => mounted, applyAway: (v) => _mutate(() => _groupScrolledAway = v));
        },
        onJumpToBottom: () {
          _mutate(() { _groupFollowBottom = true; _groupScrolledAway = false; });
          ziJumpScrollToBottom(chatScrollCtrl, (v) => _groupProgrammaticScroll = v, force: true);
        },
        child: CustomScrollView(
          controller: chatScrollCtrl,
          slivers: [
            SliverPadding(
              padding: EdgeInsets.fromLTRB(pad.left, pad.top, pad.right, 0),
              sliver: SliverList.builder(
                itemCount: msgs.length,
                itemBuilder: (_, idx) {
                  final msg = msgs[idx];
                  Widget child;
                  if (msg.kind == 'notice') {
                    child = Padding(
                      padding: const EdgeInsets.symmetric(vertical: 6),
                      child: Center(
                        child: Container(
                          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
                          decoration: BoxDecoration(color: p.surfaceElevated, borderRadius: BorderRadius.circular(999), border: Border.all(color: p.borderSubtle)),
                          child: Text(msg.content, style: TextStyle(fontSize: 11.0, color: p.fgMuted)),
                        ),
                      ),
                    );
                  } else {
                    final isUser = msg.senderKind == 'user';
                    final senderAvatar = msg.senderBot != null ? botMap[msg.senderBot!.key] : null;
                    final isEventCard = msg.kind == 'task_assigned' || msg.kind == 'question' || msg.kind == 'task_finished' || msg.kind == 'cross_group';
                    final cardTint = switch (msg.kind) { 'task_assigned' || 'cross_group' => p.brand, 'question' => p.warnAmber, 'task_finished' => p.accentGreen, _ => p.fgMuted };
                    final kindTitle = switch (msg.kind) {
                      'task_assigned' => '任务派发',
                      'question' => '成员提问',
                      'task_finished' => '任务结项',
                      'cross_group' => '跨群协同 · ${msg.sourceGroupName ?? ''}',
                      _ => null,
                    };
                    child = Padding(
                      padding: const EdgeInsets.only(bottom: 12),
                      child: GestureDetector(
                        onLongPress: () => _copyText('grp_m_${msg.id}', msg.content, st, notifier),
                        child: Column(crossAxisAlignment: isUser ? CrossAxisAlignment.end : CrossAxisAlignment.start, children: [
                          if (!isUser)
                            Padding(
                              padding: const EdgeInsets.only(bottom: 5),
                              child: Row(children: [
                                if (senderAvatar != null) ...[ZiBotAvatar(spec: senderAvatar, size: 18), const SizedBox(width: 6)],
                                Text(msg.senderLabel, style: TextStyle(fontSize: 11.6, fontWeight: FontWeight.w700, color: p.brand)),
                                if (msg.senderBot != null && msg.senderBot!.key == grp.group.coordinator.key) ...[
                                  const SizedBox(width: 5),
                                  Container(padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 1), decoration: BoxDecoration(color: p.brandSoft, borderRadius: BorderRadius.circular(999)), child: Text('统筹', style: TextStyle(fontSize: 9.6, fontWeight: FontWeight.w600, color: p.brand))),
                                ],
                                if (kindTitle != null) ...[
                                  const SizedBox(width: 5),
                                  Container(padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1), decoration: BoxDecoration(color: cardTint.withValues(alpha: 0.14), borderRadius: BorderRadius.circular(999)), child: Text(kindTitle, style: TextStyle(fontSize: 9.8, fontWeight: FontWeight.w600, color: cardTint))),
                                ],
                                if (msg.traceSummary != null && msg.traceSummary!.trim().isNotEmpty) ...[
                                  const SizedBox(width: 6),
                                  Flexible(child: Text(msg.traceSummary!.trim(), maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 10.6, color: p.fgMuted))),
                                ],
                                const Spacer(),
                                if (st.groups.length > 1)
                                  ZiSpringTap(
                                    onTap: () => _mutate(() => _relayTargetMsg = msg),
                                    child: Padding(padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2), child: Text('转发', style: TextStyle(fontSize: 10.8, fontWeight: FontWeight.w600, color: p.fgMuted))),
                                  ),
                                ZiSpringTap(
                                  onTap: () { _mutate(() => _replyTarget = msg); chatInputFocus.requestFocus(); },
                                  child: Padding(padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 2), child: Text('回复', style: TextStyle(fontSize: 10.8, fontWeight: FontWeight.w600, color: p.fgMuted))),
                                ),
                              ]),
                            ),
                          Container(
                            padding: const EdgeInsets.all(12),
                            decoration: BoxDecoration(
                              color: isUser ? p.surfaceElevated : p.surface,
                              borderRadius: BorderRadius.circular(14),
                              border: Border.all(color: isEventCard ? cardTint.withValues(alpha: 0.42) : p.borderSubtle),
                            ),
                            child: ZiRichMarkdown(
                              data: msg.content,
                              palette: uiPal,
                              fontScale: st.fontScale,
                              onCopyToast: notifier.showToast,
                              onOpenUrl: (u) => ziHandleMobileOpenUrl(u, notifier.showToast),
                              horizontalScrollWrapper: ziMobileHorizontalScrollIsolator,
                            ),
                          ),
                        ]),
                      ),
                    );
                  }
                  return Center(child: ConstrainedBox(constraints: BoxConstraints(maxWidth: r.contentMaxWidth), child: SizedBox(width: double.infinity, child: child)));
                },
              ),
            ),
            SliverPadding(
              padding: EdgeInsets.fromLTRB(pad.left, 0, pad.right, pad.bottom),
              sliver: SliverToBoxAdapter(
                child: Center(
                  child: ConstrainedBox(
                    constraints: BoxConstraints(maxWidth: r.contentMaxWidth),
                    child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
                      Consumer(builder: (_, ref, _) {
                        final liveMembers = ref.watch(mobileProvider.select((s) => s.activeGroup?.activeMembers ?? const <MemberLiveStateView>[]));
                        final visible = [for (final m in liveMembers) if (m.running || m.queued > 0) m];
                        if (visible.isEmpty) return const SizedBox.shrink();
                        if (st.autoScrollOnReply && _groupFollowBottom) {
                          ziScheduleJumpToBottom(isActive: () => mounted && _groupFollowBottom, ctrl: chatScrollCtrl, setProgrammatic: (v) => _groupProgrammaticScroll = v);
                        }
                        return RepaintBoundary(
                          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
                            for (final act in visible)
                              Builder(builder: (_) {
                                final memBot = st.bots.cast<BotSummaryView?>().firstWhere((b) => b!.key == act.botKey, orElse: () => null);
                                final memLabel = memBot?.label ?? act.botKey.split(':').last;
                                final memAvatar = memBot?.resolvedAvatar ?? botMap[act.botKey] ?? BotAvatarSpec.forName(memLabel);
                                return Container(
                                  margin: const EdgeInsets.only(bottom: 10),
                                  padding: const EdgeInsets.all(12),
                                  decoration: BoxDecoration(color: p.surfaceElevated, borderRadius: BorderRadius.circular(14), border: Border.all(color: act.running ? p.brandRing : p.borderSubtle)),
                                  child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                                    Row(children: [
                                      ZiBotAvatar(spec: memAvatar, size: 22, isCoordinator: act.botKey == grp.group.coordinator.key, busy: act.running, haloColor: p.surfaceElevated),
                                      const SizedBox(width: 7),
                                      Expanded(child: Text(memLabel, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 12, fontWeight: FontWeight.w700, color: p.fg))),
                                      if (act.queued > 0 && !act.running)
                                        Container(padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 2), decoration: BoxDecoration(color: p.surfaceSubtle, borderRadius: BorderRadius.circular(999)), child: Text('排队中 (${act.queued})', style: TextStyle(fontSize: 10.4, color: p.fgMuted))),
                                      if (act.running) ...[
                                        const SizedBox(width: 6),
                                        ZiSpringTap(
                                          onTap: () { ZiHaptics.medium(); unawaited(notifier.stopGroupMember(grp.group.id, act.botKey)); },
                                          child: Container(
                                            padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
                                            decoration: BoxDecoration(color: p.surfaceSubtle, borderRadius: BorderRadius.circular(999), border: Border.all(color: p.borderSoft)),
                                            child: Text('停止', style: TextStyle(fontSize: 10.8, fontWeight: FontWeight.w600, color: p.fgSecondary)),
                                          ),
                                        ),
                                      ],
                                    ]),
                                    if (act.running || act.partialReasoning.isNotEmpty || act.activeTools.isNotEmpty) ...[
                                      const SizedBox(height: 6),
                                      ZiTraceTimeline(
                                        key: ValueKey('grp-live-${grp.group.id}-${act.botKey}'),
                                        palette: uiPal,
                                        reasoning: act.partialReasoning,
                                        tools: [for (var ti = 0; ti < act.activeTools.length; ti++) DisplayItem(kind: 'tool', name: act.activeTools[ti], callId: 'grp_${act.botKey}_$ti')],
                                        running: act.running,
                                        defaultExpanded: true,
                                        thoughtDefaultExpanded: st.thoughtDefaultExpanded,
                                        fontScale: st.fontScale,
                                        iconBuilder: ziMobileTraceIcon,
                                        chevronBuilder: ziMobileChevron,
                                        activity: (act.currentTaskTitle != null && act.currentTaskTitle!.trim().isNotEmpty) ? RunActivityView(label: act.currentTaskTitle!.trim()) : null,
                                      ),
                                    ],
                                    if (act.partialText.isNotEmpty) ...[
                                      const SizedBox(height: 4),
                                      ZiRichMarkdown(
                                        data: '${act.partialText} ▍',
                                        palette: uiPal,
                                        fontScale: st.fontScale,
                                        streaming: st.streamRender,
                                        onCopyToast: notifier.showToast,
                                        onOpenUrl: (u) => ziHandleMobileOpenUrl(u, notifier.showToast),
                                        horizontalScrollWrapper: ziMobileHorizontalScrollIsolator,
                                      ),
                                    ],
                                  ]),
                                );
                              }),
                          ]),
                        );
                      }),
                      if (showContinueCard)
                        Container(
                          margin: const EdgeInsets.only(top: 4, bottom: 12),
                          padding: const EdgeInsets.all(12),
                          decoration: BoxDecoration(color: p.surfaceElevated, borderRadius: BorderRadius.circular(14), border: Border.all(color: p.brandRing)),
                          child: Row(children: [
                            Expanded(child: Text('已达自动对话轮次上限 (${grp.cycle.autoRoundsUsed}/${grp.group.autoRoundLimit})', style: TextStyle(fontSize: 12.5, fontWeight: FontWeight.w600, color: p.fgSecondary))),
                            const SizedBox(width: 10),
                            ZiSpringTap(
                              onTap: () => unawaited(notifier.continueGroupChat(grp.group.id)),
                              child: Container(
                                padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 7),
                                decoration: BoxDecoration(color: p.brand, borderRadius: BorderRadius.circular(999)),
                                child: Text('继续自动对话', style: TextStyle(fontSize: 12, fontWeight: FontWeight.w700, color: p.onBrand)),
                              ),
                            ),
                          ]),
                        ),
                    ]),
                  ),
                ),
              ),
            ),
          ],
        ),
      );
    }

    if (sess == null) {
      return ListView(padding: pad, children: [
        Center(
          child: ConstrainedBox(
            constraints: BoxConstraints(maxWidth: r.contentMaxWidth),
            child: Padding(
              padding: const EdgeInsets.only(top: 40),
              child: Column(mainAxisSize: MainAxisSize.min, children: [
                if (activeBot != null) ZiBotAvatar(spec: activeBot.resolvedAvatar, size: 54, busy: true, haloColor: p.bg),
                const SizedBox(height: 12),
                Text('正在载入 ${activeBot?.label ?? st.activeBotName ?? 'Bot'} 会话…', style: TextStyle(fontSize: 13.5, color: p.fgMuted)),
              ]),
            ),
          ),
        ),
      ]);
    }

    return ZiMobileSessionThread(
      sessionSelector: (s) => s.activeBotSession,
      scrollController: chatScrollCtrl,
      responsive: r,
      padding: pad,
      msgKeyPrefix: 'bot',
      emptyBuilder: (_) => ListView(padding: pad, children: [
        Center(child: ConstrainedBox(constraints: BoxConstraints(maxWidth: r.contentMaxWidth), child: activeBot != null ? _buildBotWelcomeBox(activeBot, p, st) : const SizedBox.shrink())),
      ]),
      onOpenDiff: (d) => _mutate(() => inspectingDiff = d),
      onOpenArtifact: (art, label) => _mutate(() => inspectingArtifact = (ref: art, label: label)),
      onOpenImage: (img) => _mutate(() => inspectingImage = img),
      onOpenAgent: (sub) => _mutate(() => inspectingSubagent = sub),
    );
  }
}
