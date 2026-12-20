import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import '../protocol/models.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'bot_avatar.dart';
import 'group_round_input.dart';
import 'zi_controls.dart';

/// 液态玻璃新建 / 编辑群聊浮窗：
/// - 从已注册 Bot 花名册中挑选 2..12 个成员，一键设定「★ 统筹」；
/// - 配置群名称与自动来回上限，支持从右键菜单直接带预选 Bot 拉起新群。
class ZiGroupCreateModal extends ConsumerStatefulWidget {
  const ZiGroupCreateModal({
    super.key,
    required this.palette,
    required this.prefs,
  });

  final ZiDesignPalette palette;
  final ZiThemePrefs prefs;

  @override
  ConsumerState<ZiGroupCreateModal> createState() => _ZiGroupCreateModalState();
}

class _ZiGroupCreateModalState extends ConsumerState<ZiGroupCreateModal> {
  final TextEditingController _nameCtrl = TextEditingController();
  final FocusNode _nameFocus = FocusNode();
  final Set<String> _selectedKeys = {};
  String? _coordinatorKey;
  int? _initialLimit, _roundLimit;
  bool _roundEdited = false;
  String? _loadedSignature;

  @override
  void dispose() {
    _nameCtrl.dispose();
    _nameFocus.dispose();
    super.dispose();
  }

  void _syncInitialState(WorkbenchState wb) {
    final editId = wb.groupModalEditId;
    final preKey = wb.groupModalPreselectBot?.key ?? '';
    final sig = '$editId|$preKey';
    if (_loadedSignature == sig) return;
    _loadedSignature = sig;
    _initialLimit = _roundLimit = null;
    _roundEdited = false;
    _selectedKeys.clear();

    if (editId != null) {
      final view = wb.groupViews[editId];
      final summary = wb.groups.cast<GroupSummaryView?>().firstWhere(
            (g) => g != null && g.group.id == editId,
            orElse: () => null,
          );
      final rec = view?.group ?? summary?.group;
      if (rec != null) {
        _nameCtrl.text = rec.name;
        for (final m in rec.members) {
          _selectedKeys.add(m.key);
        }
        _coordinatorKey = rec.coordinator.key;
        _initialLimit = rec.autoRoundLimit;
        return;
      }
    }

    _nameCtrl.clear();
    if (preKey.isNotEmpty) {
      _selectedKeys.add(preKey);
      _coordinatorKey = preKey;
    } else if (wb.bots.length >= 2) {
      _selectedKeys.add(wb.bots[0].key);
      _selectedKeys.add(wb.bots[1].key);
      _coordinatorKey = wb.bots[0].key;
    } else {
      _coordinatorKey = null;
    }
  }

  @override
  Widget build(BuildContext context) {
    ref.watch(workbenchProvider.select((s) => (s.bots, s.groupModalEditId, s.groupViews, s.botSettings?.defaultGroupRoundLimit)));
    final wb = ref.read(workbenchProvider);
    _syncInitialState(wb);
    final initialLimit = _initialLimit ?? wb.botSettings?.defaultGroupRoundLimit ?? kDefaultGroupRoundLimit;
    final notifier = ref.read(workbenchProvider.notifier);
    final p = widget.palette;
    final en = widget.prefs.language == 'en';
    final isEdit = wb.groupModalEditId != null;
    final bots = wb.bots;

    return ZiModalShell(
      palette: p,
      prefs: widget.prefs,
      maxWidth: 520,
      maxHeight: 620,
      padding: const EdgeInsets.all(20),
      onClose: notifier.closeGroupModal,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          ziModalHeaderRow(
            p,
            isEdit ? (en ? 'Manage Group Members' : '管理群成员与统筹') : (en ? 'Create Bot Group Chat' : '拉起新群聊'),
            notifier.closeGroupModal,
            subtitle: en ? 'Pick 2+ registered Bots and designate 1 coordinator.' : '挑选至少 2 位已注册 Bot 加入群聊，并指定 1 位统筹。',
            leading: ZiGroupAvatar(
              avatars: [for (final b in bots) if (_selectedKeys.contains(b.key)) b.resolvedAvatar],
              palette: p,
              size: 32,
            ),
          ),
          const SizedBox(height: 16),
          Text(en ? 'Group Name' : '群聊名称', style: TextStyle(fontSize: 11.8, fontWeight: FontWeight.w600, color: p.ink)),
          const SizedBox(height: 5),
          ZiTextFieldBox(
            controller: _nameCtrl,
            focusNode: _nameFocus,
            palette: p,
            placeholder: en ? 'e.g. Core Dev Squad' : '例如：灵感小分队 / 轻量研发组',
          ),
          const SizedBox(height: 14),
          Row(
            children: [
              Expanded(
                child: ZiHopNumber(
                  prefix: en ? 'Select Members (' : '选择入群 Bot（已选 ',
                  text: '${_selectedKeys.length}',
                  suffix: en ? ' chosen)' : ' 位）',
                  style: TextStyle(fontSize: 11.8, fontWeight: FontWeight.w600, color: p.ink),
                ),
              ),
              if (bots.length < 2)
                ZiButton(
                  label: en ? 'Go Register Bots' : '去设置注册 Bot',
                  variant: ZiButtonVariant.link,
                  palette: p,
                  onTap: () {
                    notifier.closeGroupModal();
                    notifier.setSettingsSection('bots');
                  },
                ),
            ],
          ),
          const SizedBox(height: 8),
          Flexible(
            child: bots.isEmpty
                ? Container(
                    padding: const EdgeInsets.all(18),
                    decoration: BoxDecoration(color: p.shell, borderRadius: BorderRadius.circular(12), border: Border.all(color: p.line)),
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      children: [
                        Text(en ? 'No registered Bots yet.' : '暂无已注册 Bot，无法组建群聊。', style: TextStyle(fontSize: 12.5, color: p.muted)),
                        const SizedBox(height: 10),
                        ZiButton(
                          label: en ? 'Open Bot Management' : '前往设置 › Bot 管理',
                          variant: ZiButtonVariant.primary,
                          palette: p,
                          onTap: () {
                            notifier.closeGroupModal();
                            notifier.setSettingsSection('bots');
                          },
                        ),
                      ],
                    ),
                  )
                : ListView.builder(
                    shrinkWrap: true,
                    itemCount: bots.length,
                    itemBuilder: (_, idx) {
                      final b = bots[idx];
                      final selected = _selectedKeys.contains(b.key);
                      final isCoord = selected && _coordinatorKey == b.key;
                      return Padding(
                        padding: const EdgeInsets.only(bottom: 6),
                        child: ZiHoverTap(
                          onTap: () => setState(() {
                            if (selected) {
                              _selectedKeys.remove(b.key);
                              if (_coordinatorKey == b.key) _coordinatorKey = _selectedKeys.firstOrNull;
                            } else {
                              _selectedKeys.add(b.key);
                              _coordinatorKey ??= b.key;
                            }
                          }),
                          builder: (_, hovered, _) => AnimatedContainer(
                            duration: const Duration(milliseconds: 130),
                            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
                            decoration: BoxDecoration(
                              color: selected
                                  ? p.brandSoft.withValues(alpha: p.isDark ? 0.28 : 0.65)
                                  : (hovered ? p.hover : p.shell.withValues(alpha: 0.65)),
                              borderRadius: BorderRadius.circular(11),
                              border: Border.all(color: selected ? p.brandRing : p.line),
                            ),
                            child: Row(
                              children: [
                                ZiIcon(selected ? 'check-circle' : 'pending', size: 16, color: selected ? p.brand : p.muted),
                                const SizedBox(width: 9),
                                ZiBotAvatar(spec: b.resolvedAvatar, size: 28, isCoordinator: isCoord),
                                const SizedBox(width: 9),
                                Expanded(
                                  child: Column(
                                    crossAxisAlignment: CrossAxisAlignment.start,
                                    children: [
                                      Text(b.label, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 12.6, fontWeight: FontWeight.w600, color: p.ink)),
                                      if ((b.tagline ?? b.rolePrompt ?? '').isNotEmpty)
                                        Text((b.tagline ?? b.rolePrompt ?? '').trim(), maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.0, color: p.muted)),
                                    ],
                                  ),
                                ),
                                if (selected)
                                  ZiButton(
                                    label: isCoord ? '★ 统筹' : (en ? 'Set Lead' : '设为统筹'),
                                    variant: ZiButtonVariant.chip,
                                    selected: isCoord,
                                    palette: p,
                                    fontSize: 10.8,
                                    padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
                                    onTap: () => setState(() => _coordinatorKey = b.key),
                                  ),
                              ],
                            ),
                          ),
                        ),
                      );
                    },
                  ),
          ),
          const SizedBox(height: 12),
          Row(
            children: [
              Text(en ? 'Auto-Round Limit:' : '自动来回上限：', style: TextStyle(fontSize: 11.6, fontWeight: FontWeight.w600, color: p.ink)),
              const SizedBox(width: 8),
              Expanded(child: ZiGroupRoundInput(
                key: ValueKey((_loadedSignature, initialLimit)), initialValue: initialLimit, palette: p, en: en,
                // 未手动编辑则省略字段，让后端继承全局设置或保留群原值。
                onChanged: (limit) => setState(() {
                  _initialLimit = initialLimit;
                  _roundEdited = true;
                  _roundLimit = limit;
                }),
              )),
            ],
          ),
          const SizedBox(height: 16),
          Row(
            mainAxisAlignment: MainAxisAlignment.end,
            children: [
              ZiButton(label: en ? 'Cancel' : '取消', palette: p, onTap: notifier.closeGroupModal),
              const SizedBox(width: 8),
              ZiButton(
                label: isEdit ? (en ? 'Save Group' : '保存群设置') : (en ? 'Create Group' : '创建群聊'),
                variant: ZiButtonVariant.primary,
                enabled: (!_roundEdited || _roundLimit != null) && _selectedKeys.length >= 2 && _coordinatorKey != null,
                palette: p,
                onTap: () async {
                  final name = _nameCtrl.text.trim();
                  if (name.isEmpty) {
                    notifier.showToast(en ? 'Please enter a group name' : '请输入群聊名称');
                    return;
                  }
                  final members = [for (final b in bots) if (_selectedKeys.contains(b.key)) BotRefView(scope: b.scope, name: b.name)];
                  final coordBot = bots.firstWhere((b) => b.key == _coordinatorKey, orElse: () => bots.first);
                  final coordRef = BotRefView(scope: coordBot.scope, name: coordBot.name);
                  if (isEdit) {
                    await notifier.updateGroup(groupId: wb.groupModalEditId!, name: name, members: members, coordinator: coordRef, autoRoundLimit: _roundLimit);
                  } else {
                    await notifier.createGroup(name: name, members: members, coordinator: coordRef, autoRoundLimit: _roundLimit);
                  }
                },
              ),
            ],
          ),
        ],
      ),
    );
  }
}
