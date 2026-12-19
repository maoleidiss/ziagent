part of 'view_bot.dart';

extension _BotEditorSheetsExt on _ZiViewBotState {
  Widget _buildBotWelcomeBox(BotSummaryView bot, ZiMobilePalette p, MobileAppState st) {
    final starters = bot.starterPrompts.isNotEmpty
        ? bot.starterPrompts
        : const ['帮我检查当前代码仓库最值得优先重构的模块', '总结今天的主要改动并给出测试验证建议', '帮我排查一个棘手的异步生命周期问题'];
    return Padding(
      padding: const EdgeInsets.only(top: 28),
      child: Column(
        children: [
          ZiBotAvatar(spec: bot.resolvedAvatar, size: 62),
          const SizedBox(height: 12),
          Text(bot.label, style: TextStyle(fontSize: 18, fontWeight: FontWeight.w700, color: p.fg)),
          if (bot.tagline != null && bot.tagline!.isNotEmpty) ...[
            const SizedBox(height: 4),
            Text(bot.tagline!, textAlign: TextAlign.center, style: TextStyle(fontSize: 13, color: p.fgMuted)),
          ],
          const SizedBox(height: 20),
          for (final s in starters)
            Padding(
              padding: const EdgeInsets.only(bottom: 8),
              child: ZiSpringTap(
                onTap: () { chatInputCtrl.text = s; _sendDetailMessage(st); },
                pressDelta: 0.02,
                child: Container(
                  width: double.infinity,
                  padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 11),
                  decoration: BoxDecoration(color: p.surfaceElevated, borderRadius: BorderRadius.circular(14), border: Border.all(color: p.borderSubtle)),
                  child: Row(
                    children: [
                      Expanded(child: Text(s, style: TextStyle(fontSize: 13, color: p.fgSecondary))),
                      const SizedBox(width: 8),
                      ZiMobileIcon('arrow-ur', size: 13, color: p.brand),
                    ],
                  ),
                ),
              ),
            ),
        ],
      ),
    );
  }

  // ── Bot 头像工坊 & 创建编辑Sheet ────────────────────────────────────────────

  Widget _buildEditorHeader({
    required double padTop,
    required String title,
    required String submitLabel,
    required VoidCallback onCancel,
    required VoidCallback onSubmit,
    required ZiMobilePalette p,
  }) =>
      Padding(
        padding: EdgeInsets.fromLTRB(16, padTop + 10, 16, 10),
        child: Row(
          children: [
            ZiSpringTap(onTap: onCancel, child: Text('取消', style: TextStyle(fontSize: 15, color: p.fgMuted))),
            const Spacer(),
            Text(title, style: TextStyle(fontSize: 16, fontWeight: FontWeight.w700, color: p.fg)),
            const Spacer(),
            ZiSpringTap(
              onTap: onSubmit,
              child: Container(
                padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 6),
                decoration: BoxDecoration(color: p.fg, borderRadius: BorderRadius.circular(999)),
                child: Text(submitLabel, style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w700, color: p.bg)),
              ),
            ),
          ],
        ),
      );

  List<Widget> _buildAvatarChipSection({
    required String label,
    required Iterable<String> options,
    required String selected,
    required ValueChanged<String> onSelect,
    required ZiMobilePalette p,
    String Function(String)? labelBuilder,
  }) =>
      [
        Text(label, style: TextStyle(fontSize: 11.5, color: p.fgMuted)),
        const SizedBox(height: 6),
        Wrap(
          spacing: 6,
          runSpacing: 6,
          children: [for (final opt in options) _chip(labelBuilder != null ? labelBuilder(opt) : opt, selected: selected == opt, p: p, onTap: () => onSelect(opt))],
        ),
      ];

  Widget _secLabel(String text, ZiMobilePalette p) =>
      Text(text, style: TextStyle(fontSize: 12.2, fontWeight: FontWeight.w600, color: p.fgMuted));

  Widget _buildBotEditorSheet(MobileAppState st, ZiMobilePalette p) {
    final padTop = MediaQuery.paddingOf(context).top;
    final padBot = MediaQuery.paddingOf(context).bottom;
    final kb = MediaQuery.viewInsetsOf(context).bottom;
    const profiles = ['general', 'explore', 'researcher', 'implementer', 'reviewer', 'tester'];
    const styles = <(String?, String)>[(null, '风格：跟随全局'), ('explanatory', '分步说明'), ('milestone', '默认模式'), ('silent', '全程静默')];
    const gates = <(bool?, String)>[(null, '核验：自动'), (true, '强制核验'), (false, '关闭核验')];

    return Positioned.fill(
      child: Container(
        color: p.bg,
        child: Stack(
          children: [
            Column(
              children: [
                _buildEditorHeader(
                  padTop: padTop,
                  title: _editingBotName != null ? '编辑 Bot 形象与设定' : '注册新 Bot',
                  submitLabel: '保存',
                  onCancel: () => _mutate(() => _botSheetOpen = false),
                  onSubmit: () => unawaited(_submitBotSheet()),
                  p: p,
                ),
                Expanded(
                  child: ListView(
                    padding: EdgeInsets.fromLTRB(16, 8, 16, padBot + kb + 24),
                    children: [
                      Container(
                        padding: const EdgeInsets.all(14),
                        decoration: BoxDecoration(color: p.surfaceElevated, borderRadius: BorderRadius.circular(18), border: Border.all(color: p.borderSubtle)),
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Center(child: ZiBotAvatar(spec: _draftAvatar, size: 58)),
                            const SizedBox(height: 12),
                            ..._buildAvatarChipSection(
                              label: '外形轮廓',
                              options: BotAvatarSpec.shapes,
                              selected: _draftAvatar.shape,
                              labelBuilder: ZiBotAvatar.shapeLabel,
                              onSelect: (shape) => _mutate(() => _draftAvatar = BotAvatarSpec(shape: shape, color: _draftAvatar.color, eyes: _draftAvatar.eyes)),
                              p: p,
                            ),
                            const SizedBox(height: 10),
                            Text('配色主题', style: TextStyle(fontSize: 11.5, color: p.fgMuted)),
                            const SizedBox(height: 6),
                            Wrap(
                              spacing: 8,
                              runSpacing: 8,
                              children: [
                                for (final col in BotAvatarSpec.colors)
                                  GestureDetector(
                                    onTap: () => _mutate(() => _draftAvatar = BotAvatarSpec(shape: _draftAvatar.shape, color: col, eyes: _draftAvatar.eyes)),
                                    child: AnimatedContainer(
                                      duration: const Duration(milliseconds: 120),
                                      width: 24,
                                      height: 24,
                                      decoration: BoxDecoration(
                                        shape: BoxShape.circle,
                                        gradient: LinearGradient(
                                          begin: Alignment.topLeft,
                                          end: Alignment.bottomRight,
                                          colors: [ZiBotAvatar.gradientFor(col).$1, ZiBotAvatar.gradientFor(col).$2],
                                        ),
                                        border: Border.all(color: _draftAvatar.color == col ? p.fg : p.borderSubtle, width: _draftAvatar.color == col ? 2.2 : 1.0),
                                      ),
                                    ),
                                  ),
                              ],
                            ),
                            const SizedBox(height: 10),
                            ..._buildAvatarChipSection(
                              label: '眼神表情',
                              options: BotAvatarSpec.eyeStyles,
                              selected: _draftAvatar.eyes,
                              labelBuilder: ZiBotAvatar.eyesLabel,
                              onSelect: (eye) => _mutate(() => _draftAvatar = BotAvatarSpec(shape: _draftAvatar.shape, color: _draftAvatar.color, eyes: eye)),
                              p: p,
                            ),
                          ],
                        ),
                      ),
                      const SizedBox(height: 14),
                      _field('显示名称（支持中文昵称）', _botNameCtrl, _botNameFocus, p),
                      const SizedBox(height: 12),
                      _field('唯一标识 ID（字母 / 数字 / - / _）', _botSlugCtrl, _botSlugFocus, p, placeholder: 'researcher'),
                      const SizedBox(height: 12),
                      _field('一句话简介', _botTaglineCtrl, _botTaglineFocus, p, placeholder: '把好奇变成有据可查的答案'),
                      const SizedBox(height: 12),
                      _field('工作角色设定与规范 Prompt', _botPromptCtrl, _botPromptFocus, p, maxLines: 5, placeholder: '描述该 Bot 的角色定位、专长领域与输出风格…'),
                      const SizedBox(height: 12),
                      _field('开场白（每行一条）', _botStartersCtrl, _botStartersFocus, p, maxLines: 3, placeholder: '帮我规划今天的工作\n梳理近期改动隐患'),
                      const SizedBox(height: 12),
                      _field('专属默认工作文件夹（留空跟随全局 Bot 默认目录）', _botWsCtrl, _botWsFocus, p, placeholder: '留空则跟随全局 Bot 默认文件夹'),
                      if (_botWsCtrl.text.trim().isNotEmpty) ...[
                        const SizedBox(height: 6),
                        Align(
                          alignment: Alignment.centerRight,
                          child: _chip('恢复默认目录', selected: false, p: p, onTap: () => _mutate(() => _botWsCtrl.clear())),
                        ),
                      ],
                      const SizedBox(height: 12),
                      ZiSpringTap(
                        onTap: () => _mutate(() => _draftEffortSheetOpen = true),
                        child: Container(
                          padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 12),
                          decoration: BoxDecoration(color: p.surfaceElevated, borderRadius: BorderRadius.circular(14), border: Border.all(color: p.borderSubtle)),
                          child: Row(
                            children: [
                              ZiMobileIcon('sparkle', size: 16, color: p.brand),
                              const SizedBox(width: 8),
                              Text('专属模型偏好', style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w600, color: p.fg)),
                              const Spacer(),
                              Text(
                                _draftModelOverride == null || _draftModelOverride!.isEmpty ? '跟随全局' : ziShortModelId(_draftModelOverride!),
                                style: TextStyle(fontSize: 12, color: p.fgMuted),
                              ),
                              const SizedBox(width: 4),
                              ZiMobileIcon('chev-r', size: 14, color: p.fgMuted),
                            ],
                          ),
                        ),
                      ),
                      const SizedBox(height: 12),
                      Container(
                        padding: const EdgeInsets.fromLTRB(14, 12, 14, 12),
                        decoration: BoxDecoration(color: p.surfaceElevated, borderRadius: BorderRadius.circular(14), border: Border.all(color: p.borderSubtle)),
                        child: ZiBlockShellSwipe(child: ZiEffortSparkleSlider(
                          palette: p.toUiPalette(),
                          value: _draftEffort,
                          compact: true,
                          iceTheme: false,
                          tier4GradColors: p.tier4GradColors,
                          tier5GradColors: p.tier5GradColors,
                          defaultLabel: '跟随默认',
                          headerTrailing: _chip(
                            (_draftEffort == null || _draftEffort!.isEmpty) ? '已跟随默认' : '恢复默认',
                            selected: _draftEffort == null || _draftEffort!.isEmpty,
                            p: p,
                            onTap: () => _mutate(() => _draftEffort = null),
                          ),
                          onStepHaptic: (_) => ZiHaptics.tick(),
                          onChanged: (e) => _mutate(() => _draftEffort = e),
                        )),
                      ),
                      const SizedBox(height: 12),
                      ZiSpringTap(
                        onTap: () => _mutate(() => _botAdvancedOpen = !_botAdvancedOpen),
                        child: Container(
                          padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 11),
                          decoration: BoxDecoration(color: p.surface, borderRadius: BorderRadius.circular(14), border: Border.all(color: p.borderSubtle)),
                          child: Row(
                            children: [
                              ZiMobileIcon('sliders', size: 15, color: p.fgSecondary),
                              const SizedBox(width: 8),
                              Text('高级设置（作用域 / 角色 / 阈值 / 规则）', style: TextStyle(fontSize: 13.0, fontWeight: FontWeight.w600, color: p.fgSecondary)),
                              const Spacer(),
                              AnimatedRotation(turns: _botAdvancedOpen ? 0.5 : 0.0, duration: const Duration(milliseconds: 180), child: ZiMobileIcon('chev-d', size: 14, color: p.fgMuted)),
                            ],
                          ),
                        ),
                      ),
                      AnimatedSize(
                        duration: const Duration(milliseconds: 220),
                        curve: ZiMobileMotion.out,
                        alignment: Alignment.topCenter,
                        child: !_botAdvancedOpen
                            ? const SizedBox.shrink()
                            : Padding(
                                padding: const EdgeInsets.only(top: 12),
                                child: Column(
                                  crossAxisAlignment: CrossAxisAlignment.stretch,
                                  children: [
                                    _secLabel('作用域与内置执行角色 Profile（默认全局通用）', p),
                                    const SizedBox(height: 6),
                                    Wrap(
                                      spacing: 6,
                                      runSpacing: 6,
                                      children: [
                                        _chip('全局共享', selected: _draftScope == 'global', p: p, onTap: () => _mutate(() => _draftScope = 'global')),
                                        _chip('当前项目', selected: _draftScope == 'project', p: p, onTap: () => _mutate(() => _draftScope = 'project')),
                                        for (final prof in profiles) _chip(prof, selected: _draftProfile == prof, p: p, onTap: () => _mutate(() => _draftProfile = prof)),
                                      ],
                                    ),
                                    const SizedBox(height: 12),
                                    _field('关联技能（逗号分隔，可选）', _botSkillsCtrl, _botSkillsFocus, p, placeholder: 'skill:web, skill:arxiv'),
                                    const SizedBox(height: 12),
                                    Row(children: [
                                      Expanded(child: _field('上下文窗口覆写（如 500K）', _botCtxCtrl, _botCtxFocus, p)),
                                      const SizedBox(width: 10),
                                      Expanded(child: _field('最大输出上限（如 32K）', _botMaxOutCtrl, _botMaxOutFocus, p)),
                                    ]),
                                    const SizedBox(height: 12),
                                    Row(children: [
                                      Expanded(child: _field('压缩触发 % (60–120)', _botCompactSummaryCtrl, _botCompactSummaryFocus, p, placeholder: '90')),
                                      const SizedBox(width: 10),
                                      Expanded(child: _field('保留尾比 % (1–40)', _botCompactKeepCtrl, _botCompactKeepFocus, p, placeholder: '5')),
                                    ]),
                                    const SizedBox(height: 12),
                                    _secLabel('输出风格与停机前验证门控', p),
                                    const SizedBox(height: 6),
                                    Wrap(
                                      spacing: 6,
                                      runSpacing: 6,
                                      children: [
                                        for (final s in styles) _chip(s.$2, selected: _draftOutputStyle == s.$1, p: p, onTap: () => _mutate(() => _draftOutputStyle = s.$1)),
                                        for (final g in gates) _chip(g.$2, selected: _draftVerifyGate == g.$1, p: p, onTap: () => _mutate(() => _draftVerifyGate = g.$1)),
                                      ],
                                    ),
                                    const SizedBox(height: 12),
                                    _field('专属红线约束（每行一条，跨压缩保留）', _botConstraintsCtrl, _botConstraintsFocus, p, maxLines: 3),
                                    const SizedBox(height: 10),
                                    ZiSpringTap(
                                      onTap: () => _mutate(() => _draftCanDelegate = !_draftCanDelegate),
                                      child: Container(
                                        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
                                        decoration: BoxDecoration(
                                          color: _draftCanDelegate ? p.brandSoft : p.surfaceElevated,
                                          borderRadius: BorderRadius.circular(12),
                                          border: Border.all(color: _draftCanDelegate ? p.brandRing : p.borderSubtle),
                                        ),
                                        child: Row(
                                          children: [
                                            ZiMobileIcon(_draftCanDelegate ? 'circle-check' : 'circle', size: 16, color: _draftCanDelegate ? p.brand : p.fgMuted),
                                            const SizedBox(width: 8),
                                            Text('允许在任务内继续委派子代理', style: TextStyle(fontSize: 13.0, fontWeight: FontWeight.w600, color: _draftCanDelegate ? p.brand : p.fg)),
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
                ),
              ],
            ),
            if (_draftEffortSheetOpen)
              Positioned.fill(
                child: GestureDetector(behavior: HitTestBehavior.opaque, onTap: () => _mutate(() => _draftEffortSheetOpen = false)),
              ),
            Positioned(
              left: 0,
              right: 0,
              bottom: padBot + 8,
              child: ZiMobileModelEffortSheet(
                open: _draftEffortSheetOpen,
                palette: p,
                selectedEffort: (_draftEffort == null || _draftEffort!.isEmpty) ? st.selectedEffort : _draftEffort,
                modelAdmin: st.modelAdmin,
                allowFollowDefault: true,
                selectedModelOverride: _draftModelOverride,
                onFollowDefault: () => _mutate(() { _draftModelOverride = null; _draftEffort = null; _draftEffortSheetOpen = false; }),
                onEffortChanged: (e) => _mutate(() => _draftEffort = e),
                onModelChanged: (id) => _mutate(() { _draftModelOverride = id; _draftEffortSheetOpen = false; }),
                onClose: () => _mutate(() => _draftEffortSheetOpen = false),
              ),
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildGroupEditorSheet(MobileAppState st, ZiMobilePalette p) {
    final padTop = MediaQuery.paddingOf(context).top;
    final padBot = MediaQuery.paddingOf(context).bottom;
    final kb = MediaQuery.viewInsetsOf(context).bottom;
    final selectedAvatars = [for (final b in st.bots) if (_selectedBotKeys.contains(b.key)) b.resolvedAvatar];
    return Positioned.fill(
      child: Container(
        color: p.bg,
        child: Column(
          children: [
            _buildEditorHeader(
              padTop: padTop,
              title: _editingGroupId != null ? '编辑多 Bot 群聊' : '组建多 Bot 群聊',
              submitLabel: _editingGroupId != null ? '保存' : '创建',
              onCancel: () => _mutate(() => _groupSheetOpen = false),
              onSubmit: () => unawaited(_submitGroupSheet(st.bots)),
              p: p,
            ),
            Expanded(
              child: ListView(
                padding: EdgeInsets.fromLTRB(16, 8, 16, padBot + kb + 24),
                children: [
                  if (selectedAvatars.isNotEmpty) ...[
                    Center(child: ZiGroupAvatarBase(avatars: selectedAvatars, haloColor: p.bg, size: 54)),
                    const SizedBox(height: 12),
                  ],
                  _field('群聊名称', _grpNameCtrl, _grpNameFocus, p),
                  const SizedBox(height: 14),
                  Row(
                    children: [
                      _secLabel('自动协同上限轮次', p),
                      const Spacer(),
                      for (final rLimit in const [8, 16, 32, 64, 999])
                        Padding(
                          padding: const EdgeInsets.only(left: 5),
                          child: _chip('$rLimit 轮', selected: _groupAutoRounds == rLimit, p: p, onTap: () => _mutate(() => _groupAutoRounds = rLimit)),
                        ),
                    ],
                  ),
                  const SizedBox(height: 14),
                  _secLabel('选择成员 Bot（至少 2 个）', p),
                  const SizedBox(height: 8),
                  for (final b in st.bots)
                    ZiSpringTap(
                      onTap: () => _mutate(() {
                        if (_selectedBotKeys.remove(b.key)) {
                          if (_coordinatorKey == b.key) _coordinatorKey = _selectedBotKeys.firstOrNull;
                        } else {
                          _selectedBotKeys.add(b.key);
                          _coordinatorKey ??= b.key;
                        }
                      }),
                      pressDelta: 0.015,
                      child: Container(
                        margin: const EdgeInsets.only(bottom: 8),
                        padding: const EdgeInsets.all(11),
                        decoration: BoxDecoration(
                          color: _selectedBotKeys.contains(b.key) ? p.brandSoft : p.surfaceElevated,
                          borderRadius: BorderRadius.circular(14),
                          border: Border.all(color: _selectedBotKeys.contains(b.key) ? p.brandRing : p.borderSubtle),
                        ),
                        child: Row(
                          children: [
                            ZiBotAvatar(spec: b.resolvedAvatar, size: 30, isCoordinator: _selectedBotKeys.contains(b.key) && _coordinatorKey == b.key),
                            const SizedBox(width: 10),
                            Expanded(
                              child: Column(
                                crossAxisAlignment: CrossAxisAlignment.start,
                                children: [
                                  Text(b.label, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 13.8, fontWeight: FontWeight.w600, color: p.fg)),
                                  if ((b.tagline ?? b.rolePrompt ?? '').trim().isNotEmpty)
                                    Text((b.tagline ?? b.rolePrompt ?? '').trim(), maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.2, color: p.fgMuted)),
                                ],
                              ),
                            ),
                            if (_selectedBotKeys.contains(b.key))
                              ZiSpringTap(
                                onTap: () => _mutate(() => _coordinatorKey = b.key),
                                child: Container(
                                  padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
                                  decoration: BoxDecoration(
                                    color: _coordinatorKey == b.key ? p.brand : p.surface,
                                    borderRadius: BorderRadius.circular(999),
                                    border: Border.all(color: _coordinatorKey == b.key ? p.brand : p.borderSubtle),
                                  ),
                                  child: Text(
                                    _coordinatorKey == b.key ? '★ 统筹' : '设为统筹',
                                    style: TextStyle(fontSize: 11.2, fontWeight: FontWeight.w700, color: _coordinatorKey == b.key ? p.onBrand : p.brand),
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
          ],
        ),
      ),
    );
  }

  Widget _chip(String label, {required bool selected, required ZiMobilePalette p, required VoidCallback onTap}) => ZiSpringTap(
        onTap: onTap,
        child: Container(
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
          decoration: BoxDecoration(color: selected ? p.brandSoft : p.surface, borderRadius: BorderRadius.circular(999), border: Border.all(color: selected ? p.brandRing : p.borderSubtle)),
          child: Text(label, style: TextStyle(fontSize: 11.5, fontWeight: selected ? FontWeight.w700 : FontWeight.w500, color: selected ? p.brand : p.fgSecondary)),
        ),
      );

  Widget _field(String label, TextEditingController ctrl, FocusNode focus, ZiMobilePalette p, {int maxLines = 1, String? placeholder}) => Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          _secLabel(label, p),
          const SizedBox(height: 6),
          Container(
            decoration: BoxDecoration(color: p.surfaceElevated, borderRadius: BorderRadius.circular(12), border: Border.all(color: p.borderSubtle)),
            child: ZiMobileEditableField(
              palette: p,
              controller: ctrl,
              focusNode: focus,
              maxLines: maxLines,
              placeholder: placeholder,
              style: TextStyle(fontSize: 14, color: p.fg),
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
              alignment: maxLines > 1 ? Alignment.topLeft : Alignment.centerLeft,
            ),
          ),
        ],
      );
}
