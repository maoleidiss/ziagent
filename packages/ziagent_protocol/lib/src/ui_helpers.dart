import 'models.dart';

final RegExp _invalidProjectNameChars = RegExp(r'[\\/:*?"<>|]');
final RegExp _trailingPathSeps = RegExp(r'[\\/]+$');
final RegExp _mentionWhitespace = RegExp(r'\s');
final RegExp _leadingSlashTokenRe = RegExp(r'^\/([a-z][a-z0-9_-]{0,24})(?=\s|$)', caseSensitive: false);
final RegExp _dailyDefaultWorkspaceRe = RegExp(
  r'(?:^|[\\/])ziagent[\\/]\d{4}-\d{2}-\d{2}$',
  caseSensitive: false,
);
final RegExp _nonAsciiSlugRe = RegExp(r'[^a-z0-9_-]+');
final RegExp _edgeDashRe = RegExp(r'^-+|-+$');
final RegExp _lineSplitRe = RegExp(r'\r?\n');

/// 从当前输入框文本与光标位置提取活跃 `@提及` 过滤词（未命中 `@` 或包含空白时返回 `null`）。
String? ziExtractMentionQuery(String text, int cursor) {
  final prefix =
      (cursor >= 0 && cursor <= text.length) ? text.substring(0, cursor) : text;
  final atIdx = prefix.lastIndexOf('@');
  if (atIdx >= 0 && (atIdx == 0 || prefix[atIdx - 1].trim().isEmpty)) {
    final tail = prefix.substring(atIdx + 1);
    if (!_mentionWhitespace.hasMatch(tail)) {
      return tail.toLowerCase();
    }
  }
  return null;
}

/// 将选中的 `@成员` 标签插入或替换到光标处，返回更新后的文本与新光标偏移。
({String text, int cursor}) ziInsertMentionText({
  required String text,
  required int cursor,
  required String label,
  required bool replaceActive,
}) {
  final pos = (cursor >= 0 && cursor <= text.length) ? cursor : text.length;
  final prefix = text.substring(0, pos);
  final atIdx = prefix.lastIndexOf('@');
  final insertText = '@$label ';
  if (replaceActive && atIdx >= 0) {
    return (
      text: '${text.substring(0, atIdx)}$insertText${text.substring(pos)}',
      cursor: atIdx + insertText.length,
    );
  }
  return (
    text: '${text.substring(0, pos)}$insertText${text.substring(pos)}',
    cursor: pos + insertText.length,
  );
}

/// 校验新建项目文件夹名称（拒绝空值、`.`/`..` 及跨平台非法路径字符）。
bool ziIsValidProjectFolderName(String rawName) {
  final name = rawName.trim();
  return name.isNotEmpty &&
      name != '.' &&
      name != '..' &&
      !_invalidProjectNameChars.hasMatch(name);
}

/// 清理父目录尾部斜杠并按指定分隔符拼接子目录名。
String ziJoinWorkspacePath(
  String parent,
  String leaf, {
  String separator = '/',
}) {
  final cleanParent = parent.trim().replaceAll(_trailingPathSeps, '');
  final cleanLeaf = leaf.trim();
  if (cleanParent.isEmpty) return cleanLeaf;
  if (cleanLeaf.isEmpty) return cleanParent;
  return '$cleanParent$separator$cleanLeaf';
}

/// 跨端统一耗时格式化（无前缀零、小写单位）：
/// - `< 60s`：`45s`（`tenthsBelowMinute: true` 时保留 1 位小数如 `12.3s`）；
/// - `60s ~ 3599s`：`5m23s`；
/// - `>= 3600s`：`1h2m3s`。
String ziFormatDuration(int totalMs, {bool tenthsBelowMinute = false}) {
  final clampedMs = totalMs < 0 ? 0 : totalMs;
  final totalSecs = clampedMs ~/ 1000;
  if (totalSecs >= 3600) {
    final h = totalSecs ~/ 3600;
    final m = (totalSecs % 3600) ~/ 60;
    final s = totalSecs % 60;
    return '${h}h${m}m${s}s';
  }
  if (totalSecs >= 60) {
    final m = totalSecs ~/ 60;
    final s = totalSecs % 60;
    return '${m}m${s}s';
  }
  if (tenthsBelowMinute) {
    final tenths = (clampedMs / 1000).clamp(0.1, 59.9);
    return '${tenths.toStringAsFixed(1)}s';
  }
  return '${totalSecs.clamp(0, 59)}s';
}

final RegExp _durationParseRe = RegExp(r'^(?:(\d+)h)?(?:(\d+)m)?(\d+(?:\.\d+)?)s$');

/// 解析 `45s` / `12.3s` / `5m23s` / `1h2m3s` 等耗时字符串为秒数，用于数字动效方向判定。
double? ziParseDurationSeconds(String raw) {
  final m = _durationParseRe.firstMatch(raw.trim());
  if (m == null) return null;
  final h = int.tryParse(m.group(1) ?? '0') ?? 0;
  final min = int.tryParse(m.group(2) ?? '0') ?? 0;
  final sec = double.tryParse(m.group(3) ?? '');
  if (sec == null) return null;
  return h * 3600.0 + min * 60.0 + sec;
}

/// 判断用户输入是否会启动一轮真实对话（而非纯控制类斜杠指令）。
bool ziWillStartUserTurn(String clean, List<String> cmds, {required bool hasAttachments}) {
  if (hasAttachments) return true;
  final effective = cmds.isEmpty
      ? clean
      : [for (final c in cmds) '/$c', if (clean.isNotEmpty) clean].join(' ').trim();
  if (!effective.startsWith('/')) return effective.isNotEmpty;
  final firstSpace = effective.indexOf(_mentionWhitespace);
  final head = (firstSpace < 0 ? effective : effective.substring(0, firstSpace)).toLowerCase();
  if (head.length > 1 && head.substring(1).contains('/')) return true;
  final rest = firstSpace < 0 ? '' : effective.substring(firstSpace).trim();
  const controlOnly = {
    '/help', '/status', '/model', '/agents', '/bots', '/bot',
    '/usage', '/trace', '/compact', '/uncompact', '/context', '/evolve', '/memory', '/normal',
    '/rename', '/rewind',
  };
  if (controlOnly.contains(head)) return false;
  if (head == '/effort') {
    if (rest.isEmpty) return false;
    final sp = rest.indexOf(_mentionWhitespace);
    return sp >= 0 && rest.substring(sp).trim().startsWith('/') ? true : false;
  }
  if (head == '/goal') return rest.isNotEmpty && rest.toLowerCase() != 'clear' && rest.toLowerCase() != 'status';
  if (head == '/todo') return rest.isNotEmpty && !const {'show', 'require', 'off', 'clear'}.contains(rest.toLowerCase());
  if (head == '/plan' || head == '/swarm') {
    final stripped = ziStripCombinableSlashes(effective).rest.trim().toLowerCase();
    return stripped.isNotEmpty && !const {'on', 'off', 'status', 'reset', 'approve', 'reject'}.contains(stripped);
  }
  return true;
}

/// 识别后端写入的「用户已手动停止」内部标记，避免在对话流中被渲染为普通用户消息或误作重试源文本。
bool ziIsStoppedMarkerText(String text) {
  final t = text.trim();
  return t.startsWith('[The user stopped the request above') || t.contains('without repeating what was already emitted');
}

/// 识别压缩后本地回溯分界线标记。
bool ziIsCompactedMarkerText(String text) => text.trim() == '__ZIAGENT_COMPACTED__';

/// 构造切换策略模式（`plan` / `normal`）时的乐观增量补丁。
/// 「代理」为隐形触发（计划、ultra、模型意图），不进入模式呈现，故不在此列。
Map<String, Object?> ziBuildStrategyModeDelta(SessionStateView cur, String mode, bool enabled) {
  const cap = {'plan': 'Plan'};
  final nextModes = List<String>.of(cur.modes);
  if (mode == 'normal') {
    nextModes.removeWhere(cap.values.contains);
  } else if (cap.containsKey(mode)) {
    final label = cap[mode]!;
    if (enabled && !nextModes.contains(label)) nextModes.add(label);
    if (!enabled) nextModes.remove(label);
  }
  return <String, Object?>{
    'modes': nextModes,
    if (mode == 'normal') 'explore_phase': null,
  };
}

/// 导出会话为 Markdown 文本（桌面与手机共源）。
String ziFormatSessionMarkdown(SessionStateView s, {String? fallbackTitle}) {
  final header = s.sessionTitle.trim().isNotEmpty
      ? s.sessionTitle.trim()
      : ((fallbackTitle ?? '').trim().isNotEmpty ? fallbackTitle!.trim() : s.sessionId);
  final buf = StringBuffer('# $header\n\n');
  for (final item in s.items) {
    if (item.kind == 'user') {
      if (ziIsStoppedMarkerText(item.text) || ziIsCompactedMarkerText(item.text)) continue;
      buf.writeln('## User\n\n${item.text}\n');
    } else if (item.kind == 'assistant') {
      buf.writeln('## ZiAgent\n\n${item.text}\n');
    } else if (item.kind == 'tool') {
      buf.writeln('> Tool `${item.name}`${item.isError ? ' (error)' : ''}\n');
    }
  }
  return buf.toString();
}

/// 会话引用请求体（双端共源）：按非空字段拼 session_id/workspace/name/session_dir/title，
/// 供归档/分叉/导出/删除已存档等按引用操作共用，避免两端各写一份参数表。
Map<String, Object?> ziSessionRefBody({
  String? sessionId,
  String? workspace,
  String? name,
  String? sessionDir,
  String? title,
}) => {
  if (sessionId != null && sessionId.isNotEmpty) 'session_id': sessionId,
  if (workspace != null && workspace.isNotEmpty) 'workspace': workspace,
  if (name != null && name.isNotEmpty) 'name': name,
  if (sessionDir != null && sessionDir.isNotEmpty) 'session_dir': sessionDir,
  if (title != null && title.isNotEmpty) 'title': title,
};

/// 跨端紧凑短时间标签（`HH:mm` / `昨天`/`Yest` / `M/D`）。
String ziFormatShortTime(int ms, {bool en = false, DateTime? now}) {
  if (ms <= 0) return '';
  final dt = DateTime.fromMillisecondsSinceEpoch(ms);
  final cur = now ?? DateTime.now();
  if (dt.year == cur.year && dt.month == cur.month && dt.day == cur.day) {
    return '${dt.hour.toString().padLeft(2, '0')}:${dt.minute.toString().padLeft(2, '0')}';
  }
  final yest = cur.subtract(const Duration(days: 1));
  if (dt.year == yest.year && dt.month == yest.month && dt.day == yest.day) {
    return en ? 'Yest' : '昨天';
  }
  return '${dt.month}/${dt.day}';
}

/// 跨端相对时间标签：默认「刚刚/N分钟前/今天 HH:mm/昨天 HH:mm/M/D HH:mm/YYYY/M/D」；
/// [hourStyle] 为动态流样式「刚刚/N 分钟前/N 小时前/M/D」（手机动态页沿用）。
String ziRelativeTimeLabel(int ms, {bool hourStyle = false, DateTime? now}) {
  if (ms <= 0) return '';
  final cur = now ?? DateTime.now();
  final d = DateTime.fromMillisecondsSinceEpoch(ms);
  final diffMs = cur.millisecondsSinceEpoch - ms;
  if (diffMs < 60 * 1000) return '刚刚';
  if (diffMs < 3600 * 1000) return hourStyle ? '${diffMs ~/ 60000} 分钟前' : '${diffMs ~/ 60000}分钟前';
  if (hourStyle && diffMs < 24 * 3600 * 1000) return '${diffMs ~/ 3600000} 小时前';
  if (hourStyle) return '${d.month}/${d.day}';
  final hh = d.hour.toString().padLeft(2, '0');
  final mm = d.minute.toString().padLeft(2, '0');
  final todayStart = DateTime(cur.year, cur.month, cur.day);
  if (!d.isBefore(todayStart)) return '$hh:$mm';
  final yesterdayStart = todayStart.subtract(const Duration(days: 1));
  if (!d.isBefore(yesterdayStart)) return '昨天 $hh:$mm';
  if (diffMs < 7 * 24 * 3600 * 1000) return '${d.month}/${d.day} $hh:$mm';
  return '${d.year}/${d.month}/${d.day}';
}

/// 工作区路径归一化（用于项目分组 key 去重）。
String ziNormalizeWorkspace(String ws) =>
    ws.trim().replaceAll('\\', '/').replaceAll(_trailingPathSeps, '').toLowerCase();

/// 判断路径是否为本地按日隔离的默认工作区（如 `~/ziagent/YYYY-MM-DD`）。
bool ziIsDefaultDailyWorkspace(String ws) {
  final clean = ws.trim().replaceAll('\\', '/').replaceAll(_trailingPathSeps, '');
  if (clean.isEmpty) return false;
  return _dailyDefaultWorkspaceRe.hasMatch(clean);
}

/// 从工作区路径提取展示用项目名称。
String ziProjectLabel(String ws, {bool en = false, String? defaultLabel}) {
  final clean = ws.trim().replaceAll('\\', '/').replaceAll(_trailingPathSeps, '');
  final fallback = defaultLabel ?? (en ? 'Default Workspace' : '默认工作区');
  if (clean.isEmpty) return fallback;
  final parts = clean.split('/').where((s) => s.isNotEmpty).toList();
  if (parts.isEmpty) return clean;
  final leaf = parts.last;
  return (defaultLabel != null && leaf.toLowerCase() == 'workspace') ? defaultLabel : leaf;
}

/// 按真实请求时间归入时间桶（`today` | `yesterday` | `week` | `older`）。
String ziTimeBucketKey(int ms, {bool isFresh = false, DateTime? now}) {
  if (isFresh) return 'today';
  if (ms <= 0) return 'older';
  final cur = now ?? DateTime.now();
  final todayStart = DateTime(cur.year, cur.month, cur.day).millisecondsSinceEpoch;
  if (ms >= todayStart) return 'today';
  final yestStart = todayStart - Duration.millisecondsPerDay;
  if (ms >= yestStart) return 'yesterday';
  final weekStart = todayStart - 7 * Duration.millisecondsPerDay;
  if (ms >= weekStart) return 'week';
  return 'older';
}

/// 从用户消息开头拆出前导斜杠命令胶囊列表（如 `/plan /swarm ...`）与剩余正文。
({List<String> commands, String rest}) ziSplitLeadingSlashCommands(String raw) {
  final cmds = <String>[];
  var rest = raw.trimLeft();
  while (cmds.length < 4) {
    final m = _leadingSlashTokenRe.firstMatch(rest);
    if (m == null) break;
    final cmd = m.group(1)!.toLowerCase();
    if (!ziKnownLeadingSlashIds.contains(cmd)) break;
    cmds.add(cmd);
    rest = rest.substring(m.end).trimLeft();
  }
  return (commands: cmds, rest: rest);
}

const Set<String> ziKnownLeadingSlashIds = {
  'goal', 'plan', 'todo', 'normal',
  'effort', 'model', 'compact', 'uncompact', 'context', 'agents', 'bots', 'evolve', 'memory', 'help',
};

/// 跨端共享斜杠命令注册表（桌面与手机 `/` 联想菜单单一真源）。
typedef ZiSlashCommandSpec = ({
  String id,
  String icon,
  String labelZh,
  String descZh,
  String labelKey,
  String descKey,
  String hintKey,
  bool combinable,
});

const List<ZiSlashCommandSpec> ziBuiltinSlashCommands = [
  (id: 'goal', icon: 'mode-goal', labelZh: '目标', descZh: '设定长期目标并自主推进达成', labelKey: 'composer.cmd.goal', descKey: 'composer.cmd.goalDesc', hintKey: 'composer.slashHintGoal', combinable: true),
  (id: 'plan', icon: 'mode-plan', labelZh: '计划', descZh: '只读调研并直接流式输出方案，不修改项目', labelKey: 'composer.cmd.planMode', descKey: 'composer.cmd.planModeDesc', hintKey: 'composer.slashHintPlanMode', combinable: true),
  (id: 'todo', icon: 'check-circle', labelZh: '清单', descZh: '启用或管理星轨 To-Do 清单', labelKey: 'composer.cmd.todo', descKey: 'composer.cmd.todoDesc', hintKey: 'composer.slashHintTodo', combinable: true),
  (id: 'normal', icon: 'sliders', labelZh: '普通', descZh: '关闭当前全部策略模式回到默认', labelKey: 'composer.cmd.normal', descKey: 'composer.cmd.normalDesc', hintKey: 'composer.slashHintNormal', combinable: true),
  (id: 'effort', icon: 'bolt', labelZh: '思考强度', descZh: '切换当前会话的思考深度档位', labelKey: 'composer.cmd.effort', descKey: 'composer.cmd.effortDesc', hintKey: 'composer.slashHintEffort', combinable: true),
  (id: 'model', icon: 'command', labelZh: '切换模型', descZh: '切换当前会话所使用的模型', labelKey: 'composer.cmd.model', descKey: 'composer.cmd.modelDesc', hintKey: 'composer.slashHintModel', combinable: false),
  (id: 'compact', icon: 'compact', labelZh: '压缩', descZh: '立即摘要历史对话释放上下文窗口', labelKey: 'composer.cmd.compact', descKey: 'composer.cmd.compactDesc', hintKey: 'composer.slashHintCompact', combinable: false),
  (id: 'uncompact', icon: 'refresh', labelZh: '恢复上下文', descZh: '撤销最近一次上下文摘要压缩', labelKey: 'composer.cmd.uncompact', descKey: 'composer.cmd.uncompactDesc', hintKey: 'composer.slashHintUncompact', combinable: false),
  (id: 'context', icon: 'doc', labelZh: '上下文', descZh: '查看当前上下文各部分 Token 占比', labelKey: 'composer.cmd.context', descKey: 'composer.cmd.contextDesc', hintKey: 'composer.slashHintContext', combinable: false),
  (id: 'agents', icon: 'skill', labelZh: '子代理', descZh: '查看当前会话中全部子代理状态', labelKey: 'composer.cmd.agents', descKey: 'composer.cmd.agentsDesc', hintKey: 'composer.slashHintAgents', combinable: false),
  (id: 'bots', icon: 'terminal', labelZh: 'Bot', descZh: '查看可用专业 Bot 与配置', labelKey: 'composer.cmd.bots', descKey: 'composer.cmd.botsDesc', hintKey: 'composer.slashHintBots', combinable: false),
  (id: 'evolve', icon: 'code', labelZh: '进化', descZh: '查看或触发经验提炼与自进化记录', labelKey: 'composer.cmd.evolve', descKey: 'composer.cmd.evolveDesc', hintKey: 'composer.slashHintEvolve', combinable: false),
  (id: 'memory', icon: 'archive', labelZh: '记忆', descZh: '查看本工作区与会话的持久化记忆', labelKey: 'composer.cmd.memory', descKey: 'composer.cmd.memoryDesc', hintKey: 'composer.slashHintMemory', combinable: false),
  (id: 'help', icon: 'alert', labelZh: '帮助', descZh: '查看全部可用斜杠指令说明', labelKey: 'composer.cmd.help', descKey: 'composer.cmd.helpDesc', hintKey: 'composer.slashHintHelp', combinable: false),
];

const Map<String, String> _slashTagEn = {
  'goal': 'Goal',
  'plan': 'Plan',
  'swarm': 'Agents',
  'todo': 'To-Do',
  'normal': 'Normal',
  'effort': 'Effort',
  'model': 'Model',
  'compact': 'Compact',
  'uncompact': 'Uncompact',
  'context': 'Context',
  'agents': 'Agents',
  'bots': 'Bots',
  'evolve': 'Evolve',
  'memory': 'Memory',
  'help': 'Help',
  'status': 'Status',
  'usage': 'Usage',
  'rewind': 'Rewind',
  'rename': 'Rename',
};

const Map<String, String> _slashTagZh = {
  'status': '状态',
  'usage': '用量',
  'rewind': '回退',
  'rename': '重命名',
};

/// 判断命令是否属于可叠加策略前缀（含 `/effort` 与 `/normal`）。
bool ziIsCombinableSlash(String cmd) {
  final clean = cmd.trim().toLowerCase();
  for (final c in ziBuiltinSlashCommands) {
    if (c.id == clean) return c.combinable;
  }
  return false;
}

/// 返回输入框内联胶囊的简洁语义标签（例如 `计划` / `目标` / `探索` / `Plan`）。
String ziSlashTagLabel(String cmd, String lang) {
  final clean = cmd.trim().toLowerCase();
  if (lang == 'en') {
    return _slashTagEn[clean] ?? (clean.isEmpty ? '' : '${clean[0].toUpperCase()}${clean.substring(1)}');
  }
  for (final c in ziBuiltinSlashCommands) {
    if (c.id == clean) return c.labelZh;
  }
  return _slashTagZh[clean] ?? clean;
}

final RegExp _leadingSlashWhitespaceRe = RegExp(
  r'^\/([a-z][a-z0-9_-]{0,24})\s+([\s\S]*)$',
  caseSensitive: false,
);

/// 从输入框前导文本剥离已输入空白确认的 `/指令` 为内联标签，保留剩余正文。
({List<String> cmds, String rest}) ziStripLeadingSlashTags(
  String input, {
  bool allowControlCommand = true,
}) {
  var rem = input;
  final cmds = <String>[];
  while (true) {
    final m = _leadingSlashWhitespaceRe.firstMatch(rem);
    if (m == null) break;
    final cmd = m.group(1)!.toLowerCase();
    if (!ziKnownLeadingSlashIds.contains(cmd) &&
        !_slashTagZh.containsKey(cmd)) {
      break;
    }
    final combinable = ziIsCombinableSlash(cmd);
    if (!combinable && (!allowControlCommand || cmds.isNotEmpty)) break;
    if (!cmds.contains(cmd)) cmds.add(cmd);
    rem = m.group(2) ?? '';
    if (!combinable) break;
  }
  return (cmds: cmds, rest: rem);
}

/// Explore 运行阶段双语标签表（桌面与手机共源）。
const Map<String, (String en, String zh)> ziStrategyPhaseLabels = {
  'broad_scan': ('scan', '广域扫描'),
  'concept_reframe': ('reframe', '概念重构'),
  'evidence_gather': ('gather', '证据收集'),
  'hypothesis_check': ('falsify', '假说检验'),
  'synthesize': ('synthesize', '综合收敛'),
};

String ziSlashCommandIcon(String cmd) {
  for (final c in ziBuiltinSlashCommands) {
    if (c.id == cmd) return c.icon;
  }
  return 'command';
}

/// 按 Bot 显示名生成安全 ASCII slug。
String ziAutoBotSlug(String display) {
  final ascii = display.toLowerCase().replaceAll(_nonAsciiSlugRe, '-').replaceAll(_edgeDashRe, '');
  if (ascii.length >= 2) return ascii.length > 28 ? ascii.substring(0, 28) : ascii;
  var hash = 0x811c9dc5;
  for (final cu in display.codeUnits) {
    hash = ((hash ^ cu) * 0x01000193) & 0xffffffff;
  }
  return 'bot-${hash.toRadixString(36)}';
}

/// 跨端共享 Bot 数值字段解析与校验（统一上限/范围边界，消除双端漂移）。
({
  String slug,
  List<String> skills,
  List<String> starters,
  List<String> constraints,
  int? contextLimit,
  int? maxOutputTokens,
  int? compactSummary,
  int? compactKeep,
  String? error,
}) ziParseBotFormFields({
  required String displayName,
  required String rawSlug,
  required String rawSkills,
  required String rawStarters,
  required String rawConstraints,
  required String rawContextLimit,
  required String rawMaxOutput,
  required String rawCompactSummary,
  required String rawCompactKeep,
  bool en = false,
}) {
  final disp = displayName.trim();
  var slug = rawSlug.trim();
  if (slug.isEmpty && disp.isNotEmpty) slug = ziAutoBotSlug(disp);
  final skills = rawSkills.split(',').map((e) => e.trim()).where((e) => e.isNotEmpty).toList();
  final starters = rawStarters.split(_lineSplitRe).map((e) => e.trim()).where((e) => e.isNotEmpty).take(4).toList();
  final constraints = rawConstraints.split(_lineSplitRe).map((e) => e.trim()).where((e) => e.isNotEmpty).take(12).toList();
  String? err;
  final ctxParsed = ziParseTokenLengthInput(rawContextLimit);
  if (!ctxParsed.valid) {
    err = en ? 'Context window must be positive (e.g. 500K, 1M)' : '上下文窗口覆写需为正整数（如 500K / 1M）';
  }
  final maxOutParsed = ziParseTokenLengthInput(rawMaxOutput);
  if (err == null && !maxOutParsed.valid) {
    err = en ? 'Max output tokens must be positive (e.g. 32K, 64K)' : '最大输出上限需为正整数（如 32K / 64K）';
  }
  final sumRaw = rawCompactSummary.trim();
  final compactSum = int.tryParse(sumRaw);
  if (err == null && sumRaw.isNotEmpty && (compactSum == null || compactSum < 60 || compactSum > 120)) {
    err = en ? 'Auto-compact trigger % must be 60–120' : '自动压缩触发阈值须在 60–120 之间';
  }
  final keepRaw = rawCompactKeep.trim();
  final compactKeep = int.tryParse(keepRaw);
  if (err == null && keepRaw.isNotEmpty && (compactKeep == null || compactKeep < 1 || compactKeep > 40)) {
    err = en ? 'Compaction keep % must be 1–40' : '压缩保留尾比须在 1–40 之间';
  }
  return (
    slug: slug,
    skills: skills,
    starters: starters,
    constraints: constraints,
    contextLimit: ctxParsed.value,
    maxOutputTokens: maxOutParsed.value,
    compactSummary: compactSum,
    compactKeep: compactKeep,
    error: err,
  );
}
