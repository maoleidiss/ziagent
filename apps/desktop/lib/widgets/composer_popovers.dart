part of 'composer_bar.dart';

extension _ComposerBarPopovers on _ZiComposerBarState {
  Widget _buildAddFlyout(SessionStateView? s, String? sid, ZiDesignPalette p) {
    final lang = widget.prefs.language;
    final en = lang == 'en';
    final notifier = ref.read(workbenchProvider.notifier);
    final activeCmds = sid != null ? (ref.read(workbenchProvider).activeCommands[sid] ?? const <String>[]) : const <String>[];
    final modes = s?.modes ?? const <String>[];

    void toggleStrategy(String modeId, String capName) {
      _closeAllPopovers();
      if (sid != null) {
        if (activeCmds.contains(modeId)) {
          notifier.removeActiveCommand(sid, modeId);
        } else if (modes.contains(capName)) {
          notifier.setStrategyMode(modeId, false, sessionId: sid);
        } else {
          notifier.addActiveCommand(sid, modeId);
        }
      }
      _focus.requestFocus();
    }

    void toggleGoal(bool cmdOn, bool runningOn) {
      _closeAllPopovers();
      if (sid != null) {
        if (cmdOn) {
          notifier.removeActiveCommand(sid, 'goal');
        } else if (runningOn) {
          notifier.clearGoal(sessionId: sid);
        } else {
          notifier.addActiveCommand(sid, 'goal');
        }
      }
      _focus.requestFocus();
    }

    final planActive = modes.contains('Plan') || activeCmds.contains('plan');
    final goalCmdActive = activeCmds.contains('goal');
    final goalRunningActive = s?.goal?.isActive ?? false;

    Widget modeRow(String icon, String labelKey, bool active, VoidCallback onTap) => ZiMenuRow(
      icon: icon, label: ZiStrings.tr(lang, labelKey), selected: active, showCheck: true, palette: p, onTap: onTap,
    );

    return _popoverBox(
      p,
      width: 152,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          ZiMenuRow(icon: 'clip', label: en ? 'Add attachments' : '添加附件', palette: p, onTap: _pickAttachments),
          ziDivider(p, margin: const EdgeInsets.symmetric(vertical: 4)),
          modeRow('mode-plan', 'composer.addMode.plan', planActive, () => toggleStrategy('plan', 'Plan')),
          modeRow('mode-goal', 'composer.addMode.goal', goalCmdActive || goalRunningActive, () => toggleGoal(goalCmdActive, goalRunningActive)),
        ],
      ),
    );
  }

  Widget _buildSlashPopover(List<_SlashCmdSpec> matches, String? sid, ZiDesignPalette p, WorkbenchNotifier notifier) {
    final lang = widget.prefs.language;
    return _popoverBox(
      p,
      width: 372,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Padding(
            padding: const EdgeInsets.fromLTRB(8, 3, 8, 5),
            child: Text(ZiStrings.tr(lang, 'composer.slashCombineHint'), style: TextStyle(fontSize: 10.8, fontWeight: FontWeight.w500, color: p.muted)),
          ),
          ConstrainedBox(
            constraints: const BoxConstraints(maxHeight: 286),
            child: SingleChildScrollView(
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: [
                  for (var i = 0; i < matches.length; i++)
                    ZiHoverTap(
                      onTap: () => _applySlashPick(sid, matches[i], notifier),
                      builder: (_, hovered, _) => AnimatedContainer(
                        duration: const Duration(milliseconds: 55),
                        curve: ZiMotion.out,
                        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 6),
                        decoration: BoxDecoration(
                          color: i == (_slashIndex % matches.length)
                              ? p.selected
                              : (hovered ? p.hover : p.hover.withValues(alpha: 0.0)),
                          borderRadius: BorderRadius.circular(8),
                        ),
                        child: Row(
                          children: [
                            ZiIcon(matches[i].icon, size: 14, color: p.brand),
                            const SizedBox(width: 8),
                            Expanded(
                              child: Column(
                                crossAxisAlignment: CrossAxisAlignment.start,
                                children: [
                                  Row(
                                    children: [
                                      Text(ZiStrings.tr(lang, matches[i].labelKey), style: TextStyle(fontSize: 12.5, fontWeight: FontWeight.w600, color: p.ink)),
                                      const SizedBox(width: 6),
                                      Text(ZiStrings.tr(lang, matches[i].descKey), style: ZiTypography.mono(fontSize: 11, color: p.muted, lang: lang)),
                                      if (matches[i].combinable) ...[
                                        const Spacer(),
                                        ZiBadge(label: lang == 'en' ? '+stack' : '+可叠加', color: p.brand, backgroundColor: p.brandSoft, fontSize: 9.5, padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 1), mono: true, lang: lang),
                                      ],
                                    ],
                                  ),
                                  const SizedBox(height: 1),
                                  Text(ZiStrings.tr(lang, matches[i].hintKey), maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11, color: p.muted.withValues(alpha: 0.88))),
                                ],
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
        ],
      ),
    );
  }

  Widget _buildContextPopover(
    SessionStateView? s,
    String effectiveModel,
    List<ModelCatalogEntry> effectiveCatalog,
    ZiDesignPalette p,
  ) {
    final lang = widget.prefs.language;
    return MouseRegion(
      child: _popoverBox(
        p,
        width: 304,
        radius: 18,
        padding: const EdgeInsets.fromLTRB(14, 13, 14, 12),
        child: ZiContextBreakdownPanel(
          session: s,
          effectiveModel: effectiveModel,
          catalog: effectiveCatalog,
          palette: p.toUiPalette(),
          lang: lang,
          showTelemetry: false,
          compactLeadingIcon: ZiIcon('compact', size: 14, color: p.muted),
          monoStyleBuilder: ({required double fontSize, FontWeight? fontWeight, Color? color}) =>
              ZiTypography.mono(fontSize: fontSize, fontWeight: fontWeight ?? FontWeight.w500, color: color, lang: lang),
          onCompact: () {
            _closeAllPopovers();
            ref.read(workbenchProvider.notifier).compactContext(sessionId: s?.sessionId ?? _effectiveSessionId());
          },
        ),
      ),
    );
  }

  Widget _buildModelPopover(SessionStateView? s, String effectiveModel, List<ModelCatalogEntry> catalog, ZiDesignPalette p) {
    final notifier = ref.read(workbenchProvider.notifier);
    final wb = ref.read(workbenchProvider);
    final lang = widget.prefs.language;
    final targetSid = s?.sessionId ?? _effectiveSessionId();
    final groups = ziGroupModelsByProvider(wb.effectiveProvidersFor(s), catalog);
    final activeEntry = ziResolveCatalogEntry(catalog, s?.modelReference ?? effectiveModel);

    return _popoverBox(
      p,
      width: 268,
      radius: 22,
      padding: EdgeInsets.zero,
      child: ZiStageSlideSwitcher(
        viewKey: ValueKey(_modelCatalogView),
        direction: _modelCatalogView ? 1 : -1,
        child: _modelCatalogView
            ? Padding(
                key: const ValueKey('model-catalog-view'),
                padding: const EdgeInsets.fromLTRB(7, 8, 7, 9),
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [
                    ZiPopoverBackHeader(
                      title: ZiStrings.tr(lang, 'composer.selectModelTitle'),
                      palette: p,
                      onBack: () => _updateState(() => _modelCatalogView = false),
                      trailing: ZiHoverTap(
                        onTap: () { _closeAllPopovers(); notifier.setSettingsSection('models'); },
                        builder: (_, _, _) => Text(ZiStrings.tr(lang, 'models.provider.manage'), style: TextStyle(fontSize: 11.4, color: p.brand, fontWeight: FontWeight.w600)),
                      ),
                    ),
                    ConstrainedBox(
                      constraints: const BoxConstraints(maxHeight: 244),
                      child: SingleChildScrollView(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.stretch,
                          children: [
                            if (groups.isEmpty)
                              Padding(
                                padding: const EdgeInsets.symmetric(vertical: 14),
                                child: Text(ZiStrings.tr(lang, 'models.provider.unconfiguredNotice'), textAlign: TextAlign.center, style: TextStyle(fontSize: 12, color: p.muted)),
                              ),
                            for (var gi = 0; gi < groups.length; gi++) ...[
                              _buildProviderGroupHeader(groups[gi], activeEntry, p, topGap: gi > 0),
                              if (!_collapsedProviders.contains(groups[gi].provider.id))
                                for (final m in groups[gi].models)
                                  Padding(
                                    padding: const EdgeInsets.only(left: 10),
                                    child: ZiMenuRow(
                                      label: m.preferredLabel,
                                      selected: activeEntry != null ? m.id == activeEntry.id : m.matchesModel(effectiveModel),
                                      selectedBg: p.isDark ? p.selected : p.brandSoft,
                                      showCheck: true,
                                      radius: 9,
                                      palette: p,
                                      onTap: () {
                                        if (targetSid != null) { notifier.setModel(m.id, sessionId: targetSid); } else { notifier.setDefaultModel(m.id); }
                                        _updateState(() => _modelCatalogView = false);
                                      },
                                    ),
                                  ),
                            ],
                          ],
                        ),
                      ),
                    ),
                  ],
                ),
              )
            : Padding(
                key: const ValueKey('model-effort-view'),
                padding: const EdgeInsets.fromLTRB(14, 13, 14, 14),
                child: ZiEffortSparkleSlider(
                  palette: p,
                  value: s?.effort ?? wb.adminGlobalEffort,
                  language: lang,
                  modelSwitchLabel: effectiveModel.trim().isNotEmpty
                      ? _shortModelName(effectiveModel, catalog: catalog, modelReference: s?.modelReference)
                      : ZiStrings.tr(lang, 'composer.selectModelTitle'),
                  onSwitchModel: () => _updateState(() => _modelCatalogView = true),
                  onChanged: (val) => notifier.setEffort(val, sessionId: targetSid),
                ),
              ),
      ),
    );
  }

  Widget _buildProviderGroupHeader(ZiProviderModelGroup g, ModelCatalogEntry? activeEntry, ZiDesignPalette p, {bool topGap = false}) {
    final pid = g.provider.id;
    final collapsed = _collapsedProviders.contains(pid);
    final hasActive = activeEntry != null && g.models.any((m) => m.id == activeEntry.id);
    return Padding(
      padding: EdgeInsets.fromLTRB(2, topGap ? 6 : 2, 2, 2),
      child: ZiHoverTap(
        onTap: () => _updateState(() => collapsed ? _collapsedProviders.remove(pid) : _collapsedProviders.add(pid)),
        builder: (_, hovered, _) => Container(
          padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 4),
          decoration: BoxDecoration(color: hovered ? p.hover : p.shell.withValues(alpha: 0.72), borderRadius: BorderRadius.circular(7)),
          child: Row(children: [
            ZiIcon(collapsed ? 'right' : 'down', size: 11, color: hasActive ? p.brand : p.muted),
            const SizedBox(width: 5),
            ZiProviderBadge(size: 17, spec: ziProviderBadgeSpec(providerId: g.provider.id, name: g.provider.displayName, baseUrl: g.provider.baseUrl)),
            const SizedBox(width: 6),
            Expanded(child: Text(g.provider.displayName, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.4, fontWeight: FontWeight.w700, color: hasActive ? p.brand : p.ink))),
            Text('${g.models.length}', style: ZiTypography.mono(fontSize: 10.4, color: p.muted)),
          ]),
        ),
      ),
    );
  }

  Widget _buildGoalPopover(GoalView goal, String sid, ZiDesignPalette p) {
    final lang = widget.prefs.language;
    final en = lang == 'en';
    return _popoverBox(
      p,
      width: 344,
      radius: 16,
      padding: const EdgeInsets.all(13),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              ZiIcon('mode-goal', size: 14, color: goal.isAchieved ? p.success : p.brand),
              const SizedBox(width: 6),
              Expanded(
                child: ZiHopNumber(
                  prefix: en ? 'Goal · ' : '目标核验 · ',
                  text: '${goal.continuations}/${goal.maxContinuations}',
                  style: TextStyle(fontSize: 12.6, fontWeight: FontWeight.w700, color: p.ink),
                ),
              ),
              ZiIconButton(icon: 'close', size: 22, iconSize: 12, palette: p, onTap: _closeAllPopovers),
            ],
          ),
          const SizedBox(height: 8),
          Text(goal.condition, style: TextStyle(fontSize: 12.4, color: p.ink, height: 1.45)),
          if (goal.criteria.isNotEmpty) ...[
            const SizedBox(height: 8),
            for (final c in goal.criteria)
              Padding(
                padding: const EdgeInsets.symmetric(vertical: 2),
                child: Row(
                  children: [
                    ZiIcon('check', size: 12, color: goal.isAchieved ? p.success : p.muted),
                    const SizedBox(width: 6),
                    Expanded(child: Text(c.label, style: TextStyle(fontSize: 11.6, color: p.muted))),
                  ],
                ),
              ),
          ],
          if (goal.reason != null && goal.reason!.isNotEmpty) ...[
            const SizedBox(height: 6),
            Text(goal.reason!, style: TextStyle(fontSize: 11.4, color: p.muted)),
          ],
          const SizedBox(height: 10),
          Align(
            alignment: Alignment.centerRight,
            child: ZiButton(
              label: en ? 'Clear goal' : '关闭目标',
              palette: p,
              variant: ZiButtonVariant.soft,
              fontSize: 11.5,
              padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 4),
              onTap: () {
                _closeAllPopovers();
                ref.read(workbenchProvider.notifier).clearGoal(sessionId: sid);
              },
            ),
          ),
        ],
      ),
    );
  }
}
