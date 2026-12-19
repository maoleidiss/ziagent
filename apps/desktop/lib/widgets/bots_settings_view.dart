import 'dart:math' as math;

import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../l10n/strings.g.dart';
import '../protocol/models.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/zi_theme.dart';
import 'bot_avatar.dart';
import 'effort_slider.dart';
import 'remote_dir_picker.dart';
import 'zi_controls.dart';

typedef ZiBotTemplate = ({
  String slug,
  String displayName,
  String tagline,
  String profile,
  BotAvatarSpec avatar,
  String rolePrompt,
  List<String> starters,
});

const List<ZiBotTemplate> _botTemplates = [
  (
    slug: 'coordinator',
    displayName: '统筹助手',
    tagline: '拆解目标、组织分工并汇总交付',
    profile: 'general',
    avatar: BotAvatarSpec(shape: 'cat', color: 'orange', eyes: 'marks'),
    rolePrompt: '你是主统筹助手。擅长把复杂愿望拆成清晰可并行的小任务，在群聊中精准分派成员、追踪风险并汇总结论。',
    starters: ['帮我拆解一个新项目方案', '总结今天要推进的关键事项', '在群里组织多专家协同调研'],
  ),
  (
    slug: 'fullstack',
    displayName: '全栈开发',
    tagline: '前后端联调、重构与问题排查',
    profile: 'implementer',
    avatar: BotAvatarSpec(shape: 'blob', color: 'indigo', eyes: 'pixel'),
    rolePrompt: '你是全栈开发工程师。改代码前先阅读上下文与现有结构，优先给出可运行的稳健实现并补充必要验证。',
    starters: ['检查并修复一个接口报错', '为现有模块设计并实现新功能', '梳理前后端协议字段对齐情况'],
  ),
  (
    slug: 'reviewer',
    displayName: '代码审查员',
    tagline: '只读核对边界、安全与隐性缺陷',
    profile: 'reviewer',
    avatar: BotAvatarSpec(shape: 'hex', color: 'slate', eyes: 'oval'),
    rolePrompt: '你是独立代码审查员。重点核对边界条件、并发锁、持久化恢复与需求一致性，指出可复现的问题与精确位置。',
    starters: ['审查最近的改动是否存在边界隐患', '检查并发与资源释放是否安全', '核对接口权限与错误处理'],
  ),
  (
    slug: 'researcher',
    displayName: '研究员',
    tagline: '把好奇变成有据可查的答案',
    profile: 'researcher',
    avatar: BotAvatarSpec(shape: 'drop', color: 'sky', eyes: 'marks'),
    rolePrompt: '你是深度研究员。优先检索一手资料与源码证据，明确区分已核实事实、推断与待确认项。',
    starters: ['对比两种技术架构方案的取舍', '检索最新论文并总结可落地思路', '梳理一个陌生代码库的核心机制'],
  ),
  (
    slug: 'tester',
    displayName: '测试工程师',
    tagline: '设计最小充分验证、稳定复现缺陷',
    profile: 'tester',
    avatar: BotAvatarSpec(shape: 'tri', color: 'mint', eyes: 'dot'),
    rolePrompt: '你是测试工程师。专注最小必要回归验证与异常路径复现，如实记录运行命令、退出码与失败日志。',
    starters: ['为当前功能补充回归测试', '复现并定位一条崩溃日志', '检查构建与启动耗时'],
  ),
  (
    slug: 'writer',
    displayName: '写作搭子',
    tagline: '一起找到清晰有力量的好表达',
    profile: 'general',
    avatar: BotAvatarSpec(shape: 'flower', color: 'rose', eyes: 'marks'),
    rolePrompt: '你是内容与表达搭档。把复杂技术细节或零散想法提炼为结构清晰、克制有温度的中文或英文文本。',
    starters: ['把这组技术要点整理成发布说明', '润色一段产品介绍文案', '帮我拟一份清晰的沟通提纲'],
  ),
];

/// 设置中的独立「Bot 管理」页面：
/// - 区块 1：Bot 全局默认工作路径（唯一配置入口，标签页不再重复提供）与群聊协作策略；
/// - 区块 2：已注册 Bot 花名册（含 Skia 个性头像、一键开启单聊/入群）与注册编辑区。
class ZiBotsSettingsView extends ConsumerStatefulWidget {
  const ZiBotsSettingsView({
    super.key,
    required this.palette,
    required this.lang,
  });

  final ZiDesignPalette palette;
  final String lang;

  @override
  ConsumerState<ZiBotsSettingsView> createState() => _ZiBotsSettingsViewState();
}

class _ZiBotsSettingsViewState extends ConsumerState<ZiBotsSettingsView> {
  bool _editorOpen = false;
  BotSummaryView? _editingBot;
  ZiBotTemplate? _initialTemplate;
  String? _confirmDeleteKey;

  void _openForm({BotSummaryView? bot, ZiBotTemplate? tpl}) => setState(() {
        _editorOpen = true;
        _editingBot = bot;
        _initialTemplate = tpl;
        _confirmDeleteKey = null;
      });

  Future<void> _pickGlobalWorkspace(WorkbenchNotifier notifier) async {
    final dir = await ziPickBackendDirectory(
      context,
      ref,
      palette: widget.palette,
      prefs: ref.read(themePrefsProvider),
    );
    if (dir != null && dir.trim().isNotEmpty) {
      await notifier.updateBotSettings(defaultWorkspace: dir.trim());
    }
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final en = widget.lang == 'en';
    final notifier = ref.read(workbenchProvider.notifier);
    final bots = ref.watch(workbenchProvider.select((s) => s.bots));
    final settings = ref.watch(workbenchProvider.select((s) => s.botSettings));

    final effWs = settings?.effectiveDefaultWorkspace.isNotEmpty == true
        ? settings!.effectiveDefaultWorkspace
        : (en ? '~/.ziagent/bot-workspace (Default)' : '~/.ziagent/bot-workspace（默认）');
    final roundLimit = settings?.defaultGroupRoundLimit ?? 32;
    final isolateWt = settings?.isolateGroupWorktrees ?? false;

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        ZiSettingsPageHead(
          title: en ? 'Bots & Teams' : 'Bot 管理',

          palette: p,
        ),

        // ── 区块 1：Bot 默认工作路径与群聊全局策略 ──────────────────
        ZiSettingsGroup(
          title: en ? 'Default Workspace & Group Policy' : '默认工作路径与群聊策略',
          palette: p,
          rows: [
              ZiSettingsRow(
                narrowBreakpoint: 580,
                title: en ? 'Bot Default Workspace' : 'Bot 默认工作路径',
                subtitle: en
                    ? 'All Bot single chats and group sessions run here by default (no workspace switcher in the Bot tab).'
                    : '所有 Bot 单聊与群聊默认在此路径工作，因此左侧 Bot 标签页不再显示目录设置入口。',
                palette: p,
                trailing: ziWorkspacePathRow(
                  path: effWs,
                  palette: p,
                  badgeColor: p.ink,
                  chooseLabel: en ? 'Choose…' : '选择目录',
                  chooseIcon: 'folder',
                  onChoose: () => _pickGlobalWorkspace(notifier),
                  resetLabel: (settings?.defaultWorkspace ?? '').isNotEmpty ? (en ? 'Reset' : '恢复默认') : null,
                  onReset: () => notifier.updateBotSettings(defaultWorkspace: ''),
                  spacing: 6,
                ),
              ),
              ZiSettingsRow(
                narrowBreakpoint: 580,
                title: en ? 'Default Group Auto-Round Limit' : '群聊默认自动来回上限',
                subtitle: en
                    ? 'Maximum autonomous Bot-to-Bot turns per user message before pausing for confirmation.'
                    : '单条用户指令触发的 Bot 自动协同最大来回次数，超出后暂停等待用户点「继续」。',
                palette: p,
                trailing: Wrap(
                  spacing: 6,
                  children: [
                    for (final limit in const [8, 16, 32, 64, 999])
                      ZiButton(
                        label: '$limit ${en ? 'turns' : '轮'}',
                        variant: ZiButtonVariant.chip,
                        selected: roundLimit == limit,
                        palette: p,
                        onTap: () => notifier.updateBotSettings(defaultGroupRoundLimit: limit),
                      ),
                  ],
                ),
              ),
              ZiSettingsRow(
                narrowBreakpoint: 580,
                title: en ? 'Isolate Parallel Group Worktrees' : '群聊并发任务 Git Worktree 隔离',
                subtitle: en
                    ? 'When enabled, parallel coding tasks can work in separate Git worktrees.'
                    : '开启后支持为并行的群聊写代码任务分配隔离 Git Worktree 工作树。',
                palette: p,
                trailing: ZiToggleSwitch(
                  value: isolateWt,
                  palette: p,
                  onChanged: (v) => notifier.updateBotSettings(isolateGroupWorktrees: v),
                ),
              ),
          ],
        ),

        const SizedBox(height: 28),

        // ── 区块 2：Bot 注册花名册 ────────────────────────────────────
        Row(
          children: [
            Expanded(
              child: ZiHopNumber(
                prefix: en ? 'Registered Bots (' : '已注册 Bot（',
                text: '${bots.length}',
                suffix: en ? ')' : '）',
                style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w600, color: p.ink),
              ),
            ),
            if (!_editorOpen)
              ZiButton(
                label: en ? 'Register Bot' : '注册新 Bot',
                icon: 'plus',
                variant: ZiButtonVariant.primary,
                palette: p,
                onTap: () => _openForm(),
              ),
          ],
        ),
        const SizedBox(height: 6),
        Text(
          en
              ? 'Only registered Bots appear in the Bot tab and can be invited into group chats.'
              : '每个 Bot 须在此完成注册后，才会出现在左侧 Bot 列表并可被拉入群聊协同。',
          style: TextStyle(fontSize: 12, color: p.muted),
        ),
        const SizedBox(height: 12),

        // 快速模板条（帮助初次快速预填常见角色）
        if (!_editorOpen) ...[
          _BotTemplatesStrip(
            palette: p,
            en: en,
            onSelect: (tpl) => _openForm(tpl: tpl),
          ),
          const SizedBox(height: 14),
        ],

        ZiCrossfadeEntrance(
          key: ValueKey('bots-body-$_editorOpen-${_editingBot?.key ?? _initialTemplate?.slug ?? ''}'),
          offsetY: 5,
          duration: const Duration(milliseconds: 165),
          child: _editorOpen
              ? ZiGlassCard(
                  palette: p,
                  padding: const EdgeInsets.all(16),
                  child: ZiBotRegistrationForm(
                    palette: p,
                    lang: widget.lang,
                    initialBot: _editingBot,
                    initialTemplate: _initialTemplate,
                    onCancel: () => setState(() => _editorOpen = false),
                    onSaved: () {
                      if (mounted) setState(() => _editorOpen = false);
                    },
                  ),
                )
              : (bots.isEmpty
                  ? ziEmptyPanel(
                      palette: p,
                      card: true,
                      horizontal: true,
                      padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 24),
                      leading: const ZiBotAvatar(spec: BotAvatarSpec(shape: 'cat', color: 'orange', eyes: 'marks'), size: 42),
                      title: en ? 'No Bots registered yet' : '尚未注册任何 Bot',
                      subtitle: en
                          ? 'Click "Register Bot" or pick a quick template above to create your first specialist Bot.'
                          : '点击右上角「注册新 Bot」或上方角色模板，创建你的第一位专属智能体。',
                    )
                  : Column(
                      children: [
                        for (final bot in bots)
                          Padding(
                            padding: const EdgeInsets.only(bottom: 10),
                            child: _buildBotCard(bot, p, en, notifier),
                          ),
                      ],
                    )),
        ),
      ],
    );
  }

  Widget _buildBotCard(BotSummaryView bot, ZiDesignPalette p, bool en, WorkbenchNotifier notifier) {
    final confirming = _confirmDeleteKey == bot.key;
    final sub = (bot.tagline ?? '').trim().isNotEmpty
        ? bot.tagline!.trim()
        : ((bot.rolePrompt ?? '').trim().isNotEmpty ? bot.rolePrompt!.trim() : bot.profile);

    return ZiGlassCard(
      palette: p,
      padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 12),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.center,
        children: [
          ZiBotAvatar(spec: bot.resolvedAvatar, size: 38),
          const SizedBox(width: 12),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Wrap(
                  spacing: 6,
                  runSpacing: 4,
                  crossAxisAlignment: WrapCrossAlignment.center,
                  children: [
                    Text(
                      bot.label,
                      style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w700, color: p.ink),
                    ),
                    ZiBadge(
                      label: '@${bot.name}',
                      color: p.muted,
                      backgroundColor: p.shell,
                      fontSize: 10.6,
                      mono: true,
                    ),
                    ZiBadge(
                      label: bot.profile,
                      color: p.brand,
                      backgroundColor: p.brandSoft,
                      fontSize: 10.4,
                    ),
                    if (bot.sessionCount > 0)
                      ZiBadge(
                        label: en ? '${bot.sessionCount} chats' : '${bot.sessionCount} 次会话',
                        color: p.muted,
                        backgroundColor: p.shell,
                        fontSize: 10.2,
                      ),
                    if ((bot.model ?? '').isNotEmpty)
                      ZiBadge(
                        label: bot.model!,
                        color: p.ink,
                        backgroundColor: p.shell,
                        fontSize: 10.4,
                        mono: true,
                      ),
                    if (bot.contextLimit != null)
                      ZiBadge(
                        label: '${(bot.contextLimit! / 1000).round()}K ctx',
                        color: p.muted,
                        backgroundColor: p.shell,
                        fontSize: 10.2,
                        mono: true,
                      ),
                    if (bot.maxOutputTokens != null)
                      ZiBadge(
                        label: '${(bot.maxOutputTokens! / 1000).round()}K out',
                        color: p.muted,
                        backgroundColor: p.shell,
                        fontSize: 10.2,
                        mono: true,
                      ),
                  ],
                ),
                const SizedBox(height: 4),
                Text(
                  sub,
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(fontSize: 11.8, height: 1.45, color: p.muted),
                ),
                if (bot.effectiveWorkspace.isNotEmpty) ...[
                  const SizedBox(height: 4),
                  Text(
                    '${en ? 'Workspace' : '工作路径'}：${bot.effectiveWorkspace}',
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    style: ZiTypography.mono(fontSize: 10.6, color: p.muted.withValues(alpha: 0.8), lang: widget.lang),
                  ),
                ],
              ],
            ),
          ),
          const SizedBox(width: 10),
          if (confirming)
            ZiConfirmPair(
              confirmLabel: en ? 'Delete' : '确认删除',
              cancelLabel: en ? 'Cancel' : '取消',
              palette: p,
              onConfirm: () {
                setState(() => _confirmDeleteKey = null);
                notifier.deleteBot(bot.scope, bot.name);
              },
              onCancel: () => setState(() => _confirmDeleteKey = null),
            )
          else
            Row(
              mainAxisSize: MainAxisSize.min,
              children: [
                ZiButton(
                  label: en ? 'Chat' : '发起单聊',
                  icon: 'chat',
                  palette: p,
                  onTap: () => notifier.openBotSession(bot),
                ),
                const SizedBox(width: 6),
                ZiButton(
                  label: en ? 'Edit' : '编辑',
                  icon: 'pencil',
                  palette: p,
                  onTap: () => _openForm(bot: bot),
                ),
                const SizedBox(width: 4),
                ZiIconButton(
                  icon: 'trash',
                  palette: p,
                  onTap: () => setState(() => _confirmDeleteKey = bot.key),
                ),
              ],
            ),
        ],
      ),
    );
  }
}

class _BotTemplatesStrip extends StatelessWidget {
  const _BotTemplatesStrip({
    required this.palette,
    required this.en,
    required this.onSelect,
  });

  final ZiDesignPalette palette;
  final bool en;
  final ValueChanged<ZiBotTemplate> onSelect;

  @override
  Widget build(BuildContext context) {
    return Wrap(
      spacing: 6,
      runSpacing: 6,
      crossAxisAlignment: WrapCrossAlignment.center,
      children: [
        Text(
          en ? 'Quick templates:' : '快速模板预填：',
          style: TextStyle(fontSize: 11.4, color: palette.muted),
        ),
        for (final tpl in _botTemplates)
          ZiButton(
            label: '+ ${tpl.displayName}',
            variant: ZiButtonVariant.chip,
            palette: palette,
            fontSize: 11.2,
            padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 4),
            onTap: () => onSelect(tpl),
          ),
      ],
    );
  }
}

/// 液态玻璃「添加 / 编辑 Bot」浮窗（由左侧 Bot 标签页 `+` 或右键触发，复用完整 Bot 注册表与模板，不跳离当前页面）。
class ZiBotCreateModal extends ConsumerStatefulWidget {
  const ZiBotCreateModal({
    super.key,
    required this.palette,
    required this.prefs,
  });

  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;

  @override
  ConsumerState<ZiBotCreateModal> createState() => _ZiBotCreateModalState();
}

class _ZiBotCreateModalState extends ConsumerState<ZiBotCreateModal> {
  ZiBotTemplate? _selectedTpl;
  final GlobalKey<_ZiBotRegistrationFormState> _formKey = GlobalKey<_ZiBotRegistrationFormState>();

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final en = widget.prefs.language == 'en';
    final editBot = ref.watch(workbenchProvider.select((s) => s.botModalEditBot));
    final notifier = ref.read(workbenchProvider.notifier);

    return ZiModalShell(
      palette: p,
      prefs: widget.prefs,
      maxWidth: 640,
      maxHeight: 700,
      padding: const EdgeInsets.fromLTRB(20, 16, 20, 16),
      onClose: notifier.closeBotModal,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          ziModalHeaderRow(
            p,
            editBot == null ? (en ? 'Register New Bot' : '添加新 Bot') : (en ? 'Edit Bot' : '编辑 Bot 配置'),
            notifier.closeBotModal,
          ),
          const SizedBox(height: 10),
          Flexible(
            child: SingleChildScrollView(
              padding: const EdgeInsets.only(right: 4),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  if (editBot == null) ...[
                    _BotTemplatesStrip(palette: p, en: en, onSelect: (tpl) => setState(() => _selectedTpl = tpl)),
                    const SizedBox(height: 12),
                  ],
                  ZiBotRegistrationForm(
                    key: _formKey,
                    palette: p,
                    lang: widget.prefs.language,
                    initialBot: editBot,
                    initialTemplate: _selectedTpl,
                    showActions: false,
                    onCancel: notifier.closeBotModal,
                    onSaved: notifier.closeBotModal,
                  ),
                ],
              ),
            ),
          ),
          const SizedBox(height: 12),
          _botFormActions(p, en, editBot != null, notifier.closeBotModal, () => _formKey.currentState?.submit()),
        ],
      ),
    );
  }
}

Widget _botFormActions(
  ZiDesignPalette p,
  bool en,
  bool isEdit,
  VoidCallback onCancel,
  VoidCallback onSubmit,
) =>
    Row(
      mainAxisAlignment: MainAxisAlignment.end,
      children: [
        ZiButton(label: en ? 'Cancel' : '取消', palette: p, onTap: onCancel),
        const SizedBox(width: 8),
        ZiButton(
          label: !isEdit ? (en ? 'Register Bot' : '完成注册') : (en ? 'Save Changes' : '保存修改'),
          variant: ZiButtonVariant.primary,
          palette: p,
          onTap: onSubmit,
        ),
      ],
    );

/// 可复用的 Bot 注册 / 编辑表单（同时服务于「设置 › Bot 管理」与顶部 `+` 浮窗）。
class ZiBotRegistrationForm extends ConsumerStatefulWidget {
  const ZiBotRegistrationForm({
    super.key,
    required this.palette,
    required this.lang,
    this.initialBot,
    this.initialTemplate,
    this.showActions = true,
    required this.onCancel,
    required this.onSaved,
  });

  final ZiDesignPalette palette;
  final String lang;
  final BotSummaryView? initialBot;
  final ZiBotTemplate? initialTemplate;
  final bool showActions;
  final VoidCallback onCancel;
  final VoidCallback onSaved;

  @override
  ConsumerState<ZiBotRegistrationForm> createState() => _ZiBotRegistrationFormState();
}

class _ZiBotRegistrationFormState extends ConsumerState<ZiBotRegistrationForm> {
  late final Map<String, (TextEditingController ctrl, FocusNode focus)> _fields = {
    for (final k in const [
      'display',
      'slug',
      'tagline',
      'role',
      'skills',
      'ws',
      'starters',
      'ctx',
      'maxOut',
      'compactSummary',
      'compactKeep',
      'constraints',
    ])
      k: (TextEditingController(), FocusNode()),
  };
  TextEditingController _ctrl(String k) => _fields[k]!.$1;
  FocusNode _focus(String k) => _fields[k]!.$2;

  String? _editingKey;
  String _editScope = 'global';
  String _editProfile = 'general';
  String? _editModel;
  String? _editEffort;
  String? _editOutputStyle;
  bool? _editVerifyGate;
  bool _editCanDelegate = false;
  bool _advancedOpen = false;
  BotAvatarSpec _editAvatar = const BotAvatarSpec();

  @override
  void initState() {
    super.initState();
    _applySeed();
  }

  @override
  void didUpdateWidget(covariant ZiBotRegistrationForm oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.initialBot?.key != oldWidget.initialBot?.key ||
        widget.initialTemplate?.slug != oldWidget.initialTemplate?.slug) {
      _applySeed();
    }
  }

  void _applySeed() {
    final bot = widget.initialBot;
    final tpl = widget.initialTemplate;
    if (bot != null) {
      _editingKey = bot.key;
      _editScope = bot.scope;
      _ctrl('display').text = bot.displayName ?? '';
      _ctrl('slug').text = bot.name;
      _ctrl('tagline').text = bot.tagline ?? '';
      _editProfile = bot.profile;
      _editAvatar = bot.resolvedAvatar;
      _editModel = bot.model;
      _editEffort = bot.effort;
      _ctrl('role').text = bot.rolePrompt ?? '';
      _ctrl('skills').text = bot.skills.join(', ');
      _ctrl('ws').text = bot.defaultWorkspace ?? '';
      _ctrl('starters').text = bot.starterPrompts.join('\n');
      _ctrl('ctx').text = bot.contextLimit?.toString() ?? '';
      _ctrl('maxOut').text = bot.maxOutputTokens?.toString() ?? '';
      _ctrl('compactSummary').text = bot.compactionSummaryPercent?.toString() ?? '';
      _ctrl('compactKeep').text = bot.compactionKeepPercent?.toString() ?? '';
      _ctrl('constraints').text = bot.pinnedConstraints.join('\n');
      _editOutputStyle = bot.outputStyle;
      _editVerifyGate = bot.verifyGate;
      _editCanDelegate = bot.canDelegate ?? false;
      return;
    }
    _editingKey = null;
    _editScope = 'global';
    if (tpl != null) {
      _ctrl('display').text = tpl.displayName;
      _ctrl('slug').text = tpl.slug;
      _ctrl('tagline').text = tpl.tagline;
      _editProfile = tpl.profile;
      _editAvatar = tpl.avatar;
      _ctrl('role').text = tpl.rolePrompt;
      _ctrl('starters').text = tpl.starters.join('\n');
    } else {
      for (final k in const ['display', 'slug', 'tagline', 'role', 'starters']) {
        _ctrl(k).clear();
      }
      _editProfile = 'general';
      _editAvatar = BotAvatarSpec.forName('bot_${DateTime.now().millisecondsSinceEpoch}');
    }
    _editModel = null;
    _editEffort = null;
    _editOutputStyle = null;
    _editVerifyGate = null;
    for (final k in const ['skills', 'ws', 'ctx', 'maxOut', 'compactSummary', 'compactKeep', 'constraints']) {
      _ctrl(k).clear();
    }
    _editCanDelegate = false;
  }

  @override
  void dispose() {
    for (final entry in _fields.values) {
      entry.$1.dispose();
      entry.$2.dispose();
    }
    super.dispose();
  }

  void _randomizeAvatar() {
    final rng = math.Random();
    setState(() {
      _editAvatar = BotAvatarSpec(
        shape: BotAvatarSpec.shapes[rng.nextInt(BotAvatarSpec.shapes.length)],
        color: BotAvatarSpec.colors[rng.nextInt(BotAvatarSpec.colors.length)],
        eyes: BotAvatarSpec.eyeStyles[rng.nextInt(BotAvatarSpec.eyeStyles.length)],
      );
    });
  }

  Future<void> _pickBotWorkspace() async {
    final dir = await ziPickBackendDirectory(
      context,
      ref,
      initialDirectory: _ctrl('ws').text.trim(),
      palette: widget.palette,
      prefs: ref.read(themePrefsProvider),
    );
    if (dir != null && dir.trim().isNotEmpty) {
      setState(() => _ctrl('ws').text = dir.trim());
    }
  }

  Future<void> submit() async {
    final notifier = ref.read(workbenchProvider.notifier);
    final disp = _ctrl('display').text.trim();
    final parsed = ziParseBotFormFields(
      displayName: disp,
      rawSlug: _ctrl('slug').text,
      rawSkills: _ctrl('skills').text,
      rawStarters: _ctrl('starters').text,
      rawConstraints: _ctrl('constraints').text,
      rawContextLimit: _ctrl('ctx').text,
      rawMaxOutput: _ctrl('maxOut').text,
      rawCompactSummary: _ctrl('compactSummary').text,
      rawCompactKeep: _ctrl('compactKeep').text,
      en: widget.lang == 'en',
    );
    if (_ctrl('slug').text.trim().isEmpty && parsed.slug.isNotEmpty) _ctrl('slug').text = parsed.slug;
    if (parsed.error != null) {
      notifier.showToast(parsed.error!);
      return;
    }
    final ok = await notifier.saveBot(
      name: parsed.slug,
      scope: _editScope,
      profile: _editProfile,
      displayName: disp,
      tagline: _ctrl('tagline').text,
      avatar: _editAvatar,
      rolePrompt: _ctrl('role').text,
      model: _editModel,
      effort: _editEffort,
      contextLimit: parsed.contextLimit,
      maxOutputTokens: parsed.maxOutputTokens,
      skills: parsed.skills,
      canDelegate: _editCanDelegate,
      defaultWorkspace: _ctrl('ws').text,
      starterPrompts: parsed.starters,
      outputStyle: _editOutputStyle,
      pinnedConstraints: parsed.constraints,
      verifyGate: _editVerifyGate,
      compactionSummaryPercent: parsed.compactSummary,
      compactionKeepPercent: parsed.compactKeep,
    );
    if (ok && mounted) widget.onSaved();
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final en = widget.lang == 'en';
    final catalog = ref.watch(workbenchProvider.select((s) => s.effectiveCatalogFor(s.activeSession)));
    final providers = ref.watch(workbenchProvider.select((s) => s.effectiveProvidersFor(s.activeSession)));
    final modelGroups = ziGroupModelsByProvider(providers, catalog);
    final selectedEntry = ziResolveCatalogEntry(catalog, _editModel);
    const profiles = ['general', 'explore', 'researcher', 'implementer', 'reviewer', 'tester'];

    Widget fieldLabel(String title) => Padding(
          padding: const EdgeInsets.only(top: 12, bottom: 5),
          child: Text(title, style: TextStyle(fontSize: 11.8, fontWeight: FontWeight.w600, color: p.ink)),
        );
    Widget labeledBox(String label, String key, String placeholder, {ValueChanged<String>? onChanged}) => Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            fieldLabel(label),
            ZiTextFieldBox(controller: _ctrl(key), focusNode: _focus(key), palette: p, placeholder: placeholder, onChanged: onChanged),
          ],
        );
    Widget multiBox(String label, String key, int maxLines, double fontSize, String placeholder) => Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            fieldLabel(label),
            ZiTextFieldBox(
              controller: _ctrl(key),
              focusNode: _focus(key),
              palette: p,
              maxLines: maxLines,
              backgroundColor: p.shell,
              padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
              style: ZiTypography.ui(fontSize: fontSize, height: 1.45, color: p.ink, lang: widget.lang),
              locale: ZiTypography.appLocale(widget.lang),
              placeholder: placeholder,
            ),
          ],
        );

    ZiButton chip(String label, bool selected, VoidCallback onTap, {bool compact = false}) => ZiButton(
          label: label,
          variant: ZiButtonVariant.chip,
          selected: selected,
          palette: p,
          fontSize: compact ? 11.0 : null,
          padding: compact ? const EdgeInsets.symmetric(horizontal: 8, vertical: 4) : null,
          onTap: onTap,
        );

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
          Row(
            children: [
              ZiBotAvatar(spec: _editAvatar, size: 48),
              const SizedBox(width: 14),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Text(
                      _editingKey == null ? (en ? 'Register New Bot' : '注册新 Bot') : (en ? 'Edit Bot' : '编辑 Bot 配置'),
                      style: TextStyle(fontSize: 15, fontWeight: FontWeight.w700, color: p.ink),
                    ),
                    const SizedBox(height: 2),
                    Text(
                      en ? 'Customize its avatar shape, palette, persona and model.' : '自由搭配头像风格、简介、角色提示词与专属模型参数。',
                      style: TextStyle(fontSize: 11.6, color: p.muted),
                    ),
                  ],
                ),
              ),
              ZiButton(label: en ? 'Randomize' : '随机头像', icon: 'refresh', palette: p, onTap: _randomizeAvatar),
            ],
          ),
          const SizedBox(height: 12),

          // 头像定制器：形状 / 配色 / 眼神
          Wrap(
            spacing: 5,
            runSpacing: 5,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              Text(en ? 'Shape:' : '轮廓：', style: TextStyle(fontSize: 11.2, color: p.muted)),
              for (final sh in BotAvatarSpec.shapes)
                chip(ZiBotAvatar.shapeLabel(sh, en: en), _editAvatar.shape == sh, () => setState(() => _editAvatar = _editAvatar.copyWith(shape: sh)), compact: true),
            ],
          ),
          const SizedBox(height: 8),
          Wrap(
            spacing: 7,
            runSpacing: 6,
            crossAxisAlignment: WrapCrossAlignment.center,
            children: [
              Text(en ? 'Color:' : '配色：', style: TextStyle(fontSize: 11.2, color: p.muted)),
              for (final ck in BotAvatarSpec.colors)
                GestureDetector(
                  onTap: () => setState(() => _editAvatar = _editAvatar.copyWith(color: ck)),
                  child: AnimatedContainer(
                    duration: const Duration(milliseconds: 120),
                    width: 22,
                    height: 22,
                    decoration: BoxDecoration(
                      shape: BoxShape.circle,
                      gradient: LinearGradient(
                        begin: Alignment.topLeft,
                        end: Alignment.bottomRight,
                        colors: [ZiBotAvatar.gradientFor(ck).$1, ZiBotAvatar.gradientFor(ck).$2],
                      ),
                      border: Border.all(color: _editAvatar.color == ck ? p.ink : p.line, width: _editAvatar.color == ck ? 2.2 : 1.0),
                    ),
                  ),
                ),
              const SizedBox(width: 8),
              Text(en ? 'Eyes:' : '眼神：', style: TextStyle(fontSize: 11.2, color: p.muted)),
              for (final ek in BotAvatarSpec.eyeStyles)
                chip(ZiBotAvatar.eyesLabel(ek, en: en), _editAvatar.eyes == ek, () => setState(() => _editAvatar = _editAvatar.copyWith(eyes: ek)), compact: true),
            ],
          ),

          Row(
            children: [
              Expanded(
                child: labeledBox(
                  en ? 'Display Name (Chinese / English)' : '显示名称（支持中文昵称）',
                  'display',
                  en ? 'e.g. Researcher' : '例如：研究员 / 小栈',
                  onChanged: (val) {
                    if (_editingKey == null && _ctrl('slug').text.trim().isEmpty && RegExp(r'[a-zA-Z0-9]').hasMatch(val)) {
                      _ctrl('slug').text = ziAutoBotSlug(val);
                    }
                  },
                ),
              ),
              const SizedBox(width: 12),
              Expanded(child: labeledBox(en ? 'Bot ID (letters, digits, - / _)' : '唯一标识 ID（字母 / 数字 / - / _）', 'slug', 'researcher')),
            ],
          ),
          labeledBox(en ? 'Tagline (shown in Bot list & welcome page)' : '一句话简介（展示在列表与欢迎页）', 'tagline', en ? 'Turn curiosity into verified answers' : '把好奇变成有据可查的答案'),

          multiBox(
            en ? 'Persona & Working Rules Prompt' : '工作角色设定与规范',
            'role',
            4,
            12.2,
            en ? 'Describe how this Bot should work and collaborate...' : '描述该 Bot 的角色定位、专长领域、输出风格与协作习惯...',
          ),

          multiBox(
            en ? 'Starter Prompts (one per line, shown on welcome page)' : '开场白（每行一条，点击可直接发起对话）',
            'starters',
            3,
            12.0,
            en ? 'Help me plan today\nReview recent diffs' : '帮我规划今天的工作\n梳理近期改动隐患',
          ),

          // 独立的工作文件夹设置：直观决定该 Bot 会话默认在哪个目录工作
          fieldLabel(en ? 'Default Folder for This Bot (optional)' : '专属默认工作文件夹（决定此 Bot 会话的默认目录）'),
          Text(
            en
                ? 'Leave blank to use the global Bot workspace; set a folder to bind this Bot to a dedicated project or directory.'
                : '用于指定该 Bot 每次开启对话时默认所在的项目或文件夹；留空则自动使用上方全局 Bot 默认目录。',
            style: TextStyle(fontSize: 11.1, height: 1.4, color: p.muted),
          ),
          const SizedBox(height: 6),
          Row(
            children: [
              Expanded(
                child: ZiTextFieldBox(
                  controller: _ctrl('ws'),
                  focusNode: _focus('ws'),
                  palette: p,
                  placeholder: en ? 'Follow global Bot default workspace' : '留空则跟随全局 Bot 默认文件夹',
                ),
              ),
              const SizedBox(width: 6),
              ZiButton(
                label: en ? 'Choose…' : '选择文件夹',
                icon: 'folder',
                palette: p,
                onTap: _pickBotWorkspace,
              ),
              if (_ctrl('ws').text.trim().isNotEmpty) ...[
                const SizedBox(width: 6),
                ZiButton(
                  label: en ? 'Reset' : '恢复默认',
                  variant: ZiButtonVariant.soft,
                  palette: p,
                  onTap: () => setState(() => _ctrl('ws').clear()),
                ),
              ],
            ],
          ),

          if (modelGroups.isNotEmpty) ...[
            fieldLabel(en ? 'Model Preference (Optional)' : '专属模型（可选，默认继承全局）'),
            Wrap(spacing: 6, runSpacing: 6, children: [
              chip(en ? 'Follow Default' : '跟随默认', _editModel == null || _editModel!.isEmpty, () => setState(() => _editModel = null)),
            ]),
            for (final g in modelGroups) ...[
              Padding(
                padding: const EdgeInsets.only(top: 6, bottom: 4),
                child: Text(g.provider.displayName, style: ZiTypography.mono(fontSize: 10.6, fontWeight: FontWeight.w600, color: p.muted)),
              ),
              Padding(
                padding: const EdgeInsets.only(left: 8),
                child: Wrap(
                  spacing: 6, runSpacing: 6,
                  children: [
                    for (final m in g.models)
                      chip(m.preferredLabel, selectedEntry != null ? m.id == selectedEntry.id : (_editModel == m.id || _editModel == m.name), () => setState(() => _editModel = m.id)),
                  ],
                ),
              ),
            ],
          ],

          // 全球统一的思考深度星芒滑条
          fieldLabel(en ? 'Thinking Effort' : '思考深度'),
          Container(
            padding: const EdgeInsets.fromLTRB(12, 10, 12, 10),
            decoration: BoxDecoration(
              color: p.shell,
              borderRadius: BorderRadius.circular(11),
              border: Border.all(color: p.line),
            ),
            child: ZiEffortSparkleSlider(
              palette: p,
              compact: true,
              language: widget.lang,
              value: _editEffort,
              defaultLabel: en ? 'Follow Global' : '跟随默认',
              headerTrailing: ZiButton(
                label: (_editEffort == null || _editEffort!.isEmpty)
                    ? (en ? 'Following Global' : '已跟随默认')
                    : (en ? 'Reset to Default' : '恢复默认'),
                variant: ZiButtonVariant.chip,
                selected: _editEffort == null || _editEffort!.isEmpty,
                palette: p,
                fontSize: 10.8,
                padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
                onTap: () => setState(() => _editEffort = null),
              ),
              onChanged: (v) => setState(() => _editEffort = v),
            ),
          ),

          const SizedBox(height: 14),
          // 折叠的高级设置：收纳作用域、执行角色、技能、上下文/输出上限、压缩阈值、输出风格、红线约束等低频调参项
          Container(
            decoration: BoxDecoration(
              color: p.shell.withValues(alpha: 0.7),
              borderRadius: BorderRadius.circular(11),
              border: Border.all(color: p.line),
            ),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                ZiHoverTap(
                  onTap: () => setState(() => _advancedOpen = !_advancedOpen),
                  builder: (_, hovered, _) => Container(
                    padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 9),
                    decoration: BoxDecoration(
                      color: hovered ? p.hover : null,
                      borderRadius: BorderRadius.circular(10),
                    ),
                    child: Row(
                      children: [
                        ziAnimatedChevron(_advancedOpen, icon: 'down', openTurns: 0.0, closedTurns: -0.25, color: p.muted),
                        const SizedBox(width: 6),
                        Text(
                          en ? 'Advanced Settings' : '高级设置',
                          style: TextStyle(fontSize: 12.2, fontWeight: FontWeight.w600, color: p.ink),
                        ),
                        const SizedBox(width: 8),
                        Expanded(
                          child: Text(
                            _advancedSummary(en),
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            textAlign: TextAlign.right,
                            style: TextStyle(fontSize: 11.0, color: p.muted),
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
                ZiCollapsible(
                  expanded: _advancedOpen,
                  duration: const Duration(milliseconds: 190),
                  reverseDuration: const Duration(milliseconds: 155),
                  child: Padding(
                    padding: const EdgeInsets.fromLTRB(12, 2, 12, 12),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: [
                        fieldLabel(en ? 'Scope & Built-in Execution Profile' : '作用域与内置执行角色 Profile（默认全局通用）'),
                        Wrap(
                          spacing: 6,
                          runSpacing: 6,
                          children: [
                            chip(en ? 'Global (~/.ziagent/bots)' : '全局共享', _editScope == 'global', () => setState(() => _editScope = 'global')),
                            chip(en ? 'Current Project' : '当前项目', _editScope == 'project', () => setState(() => _editScope = 'project')),
                            const SizedBox(width: 8),
                            for (final prof in profiles) chip(prof, _editProfile == prof, () => setState(() => _editProfile = prof)),
                          ],
                        ),

                        labeledBox(
                          en ? 'Skills (comma-separated, optional)' : '关联技能（逗号分隔，可选）',
                          'skills',
                          'skill:web, skill:arxiv',
                        ),

                        Row(
                          children: [
                            Expanded(
                              child: labeledBox(
                                en ? 'Context Window Override (e.g. 500K / 1M)' : '上下文窗口覆写（留空跟随默认）',
                                'ctx',
                                en ? 'Inherit model/global' : '留空继承默认',
                              ),
                            ),
                            const SizedBox(width: 12),
                            Expanded(
                              child: labeledBox(
                                en ? 'Max Output Tokens (e.g. 32K / 64K)' : '最大输出上限（留空跟随默认）',
                                'maxOut',
                                en ? 'Inherit model/global' : '留空继承默认',
                              ),
                            ),
                          ],
                        ),

                        Row(
                          children: [
                            Expanded(
                              child: labeledBox(
                                en ? 'Auto-Compact Trigger % (60–120)' : '自动压缩触发阈值 %（60–120，可选）',
                                'compactSummary',
                                '90',
                              ),
                            ),
                            const SizedBox(width: 12),
                            Expanded(
                              child: labeledBox(
                                en ? 'Compaction Keep % (1–40)' : '压缩保留尾比 %（1–40，可选）',
                                'compactKeep',
                                '5',
                              ),
                            ),
                          ],
                        ),

                        fieldLabel(en ? 'Output Rhythm & Pre-Stop Verification' : '输出风格与停机前验证门控'),
                        Wrap(
                          spacing: 6,
                          runSpacing: 6,
                          children: [
                            chip(en ? 'Style: Global' : '风格：跟随全局', _editOutputStyle == null, () => setState(() => _editOutputStyle = null)),
                            ZiHoverTooltip(
                              tooltip: ZiStrings.tr(widget.lang, 'general.outputStyle.explanatoryTip'),
                              palette: p,
                              wrapChrome: false,
                              maxWidth: 250,
                              child: chip(ZiStrings.tr(widget.lang, 'general.outputStyle.explanatory'), _editOutputStyle == 'explanatory', () => setState(() => _editOutputStyle = 'explanatory')),
                            ),
                            ZiHoverTooltip(
                              tooltip: ZiStrings.tr(widget.lang, 'general.outputStyle.milestoneTip'),
                              palette: p,
                              wrapChrome: false,
                              maxWidth: 250,
                              child: chip(ZiStrings.tr(widget.lang, 'general.outputStyle.milestone'), _editOutputStyle == 'milestone', () => setState(() => _editOutputStyle = 'milestone')),
                            ),
                            ZiHoverTooltip(
                              tooltip: ZiStrings.tr(widget.lang, 'general.outputStyle.silentTip'),
                              palette: p,
                              wrapChrome: false,
                              maxWidth: 250,
                              child: chip(ZiStrings.tr(widget.lang, 'general.outputStyle.silent'), _editOutputStyle == 'silent', () => setState(() => _editOutputStyle = 'silent')),
                            ),
                            const SizedBox(width: 8),
                            chip(en ? 'Verify: Auto' : '核验门控：自动', _editVerifyGate == null, () => setState(() => _editVerifyGate = null)),
                            chip(en ? 'Verify: On' : '强制核验', _editVerifyGate == true, () => setState(() => _editVerifyGate = true)),
                            chip(en ? 'Verify: Off' : '关闭核验', _editVerifyGate == false, () => setState(() => _editVerifyGate = false)),
                          ],
                        ),

                        multiBox(
                          en ? 'Pinned Red-Line Constraints (one per line, preserved across compactions)' : 'Bot 专属红线约束（每行一条，跨压缩永久置顶保留）',
                          'constraints',
                          2,
                          11.8,
                          en ? 'Never push without explicit approval' : '严禁跳过测试直接声明完成',
                        ),

                        const SizedBox(height: 10),
                        ZiMenuRow(
                          icon: _editCanDelegate ? 'check-circle' : 'pending',
                          label: en ? 'Allow spawning child subagents' : '允许在任务内继续委派子代理',
                          selected: _editCanDelegate,
                          palette: p,
                          onTap: () => setState(() => _editCanDelegate = !_editCanDelegate),
                        ),
                      ],
                    ),
                  ),
                ),
              ],
            ),
          ),

          if (widget.showActions) ...[
            const SizedBox(height: 14),
            _botFormActions(p, en, _editingKey != null, widget.onCancel, submit),
          ],
        ],
      );
  }

  String _advancedSummary(bool en) {
    final parts = <String>[];
    if (_editScope != 'global' || _editProfile != 'general') {
      parts.add('$_editScope/$_editProfile');
    }
    if (_ctrl('ctx').text.trim().isNotEmpty) parts.add('ctx:${_ctrl('ctx').text.trim()}');
    if (_ctrl('maxOut').text.trim().isNotEmpty) parts.add('out:${_ctrl('maxOut').text.trim()}');
    if (_ctrl('skills').text.trim().isNotEmpty) parts.add(en ? 'skills' : '含技能');
    if (_editOutputStyle != null || _editVerifyGate != null || _editCanDelegate) {
      parts.add(en ? 'custom rules' : '自定义策略');
    }
    if (parts.isEmpty) {
      return en ? 'Using global defaults (scope, context, thresholds)' : '全部跟随全局默认（作用域 / 上下文 / 阈值）';
    }
    return parts.join(' · ');
  }
}
