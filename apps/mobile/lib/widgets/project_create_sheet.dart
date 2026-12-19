part of 'nav_dock_and_stage.dart';

class _ZiMobileProjectCreateSheet extends StatefulWidget {
  const _ZiMobileProjectCreateSheet({
    required this.palette,
    required this.responsive,
    required this.auraIntensity,
    this.onFetchWorkspaces,
    required this.onSubmit,
    required this.onClose,
    this.onToast,
  });

  final ZiMobilePalette palette;
  final ZiMobileResponsive responsive;
  final double auraIntensity;
  final Future<
      ({
        String defaultWorkspace,
        String defaultParent,
        List<Map<Object?, Object?>> workspaces,
      })?> Function()? onFetchWorkspaces;
  final Future<bool> Function({
    String? path,
    String? parent,
    String? name,
    bool createNew,
    bool initGit,
    bool createAgentsMd,
  }) onSubmit;
  final VoidCallback onClose;
  final ValueChanged<String>? onToast;

  @override
  State<_ZiMobileProjectCreateSheet> createState() =>
      _ZiMobileProjectCreateSheetState();
}

class _ZiMobileProjectCreateSheetState
    extends State<_ZiMobileProjectCreateSheet> {
  final TextEditingController _nameCtrl = TextEditingController();
  final FocusNode _nameFocus = FocusNode();
  final TextEditingController _parentCtrl = TextEditingController();
  final FocusNode _parentFocus = FocusNode();
  final TextEditingController _openPathCtrl = TextEditingController();
  final FocusNode _openPathFocus = FocusNode();

  String _mode = 'create'; // create | open
  bool _initGit = true;
  bool _initAgentsMd = true;
  bool _submitting = false;
  bool _loadingWs = true;
  List<Map<Object?, Object?>> _workspaces = const [];

  @override
  void initState() {
    super.initState();
    unawaited(_loadWorkspaces());
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && _mode == 'create') _nameFocus.requestFocus();
    });
  }

  Future<void> _loadWorkspaces() async {
    final res = await widget.onFetchWorkspaces?.call();
    if (!mounted) return;
    setState(() {
      _loadingWs = false;
      if (res != null) {
        _workspaces = res.workspaces;
        if (_parentCtrl.text.trim().isEmpty && res.defaultParent.isNotEmpty) {
          _parentCtrl.text = res.defaultParent;
        }
        if (_openPathCtrl.text.trim().isEmpty && res.workspaces.isNotEmpty) {
          _openPathCtrl.text =
              (res.workspaces.first['path'] ?? '').toString();
        }
      }
    });
  }

  @override
  void dispose() {
    _nameCtrl.dispose();
    _nameFocus.dispose();
    _parentCtrl.dispose();
    _parentFocus.dispose();
    _openPathCtrl.dispose();
    _openPathFocus.dispose();
    super.dispose();
  }

  Future<void> _submit() async {
    if (_submitting) return;
    if (_mode == 'create') {
      final name = _nameCtrl.text.trim();
      if (!ziIsValidProjectFolderName(name)) {
        widget.onToast?.call('请输入有效的项目文件夹名称');
        _nameFocus.requestFocus();
        return;
      }
      setState(() => _submitting = true);
      final ok = await widget.onSubmit(
        parent: _parentCtrl.text.trim(),
        name: name,
        createNew: true,
        initGit: _initGit,
        createAgentsMd: _initAgentsMd,
      );
      if (!ok && mounted) setState(() => _submitting = false);
      return;
    }

    final path = _openPathCtrl.text.trim();
    if (path.isEmpty) {
      widget.onToast?.call('请输入或选择 PC 本地目录');
      _openPathFocus.requestFocus();
      return;
    }
    setState(() => _submitting = true);
    final ok = await widget.onSubmit(
      path: path,
      createNew: false,
    );
    if (!ok && mounted) setState(() => _submitting = false);
  }

  Widget _fieldBox(
    ZiMobilePalette p, {
    required TextEditingController ctrl,
    required FocusNode focus,
    required String placeholder,
  }) =>
      Container(
        decoration: BoxDecoration(
          color: p.surfaceSubtle,
          borderRadius: BorderRadius.circular(12),
          border: Border.all(color: p.borderSubtle),
        ),
        child: ZiMobileEditableField(
          palette: p,
          controller: ctrl,
          focusNode: focus,
          placeholder: placeholder,
          placeholderStyle: TextStyle(fontSize: 13.2, color: p.fgMuted),
          style: TextStyle(fontSize: 13.5, color: p.fg),
          padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 10),
          onChanged: (_) => setState(() {}),
        ),
      );

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final kb = MediaQuery.viewInsetsOf(context).bottom;
    final padBot = MediaQuery.paddingOf(context).bottom;
    final sep = _parentCtrl.text.contains('/') ? '/' : '\\';
    final preview = _parentCtrl.text.trim().isNotEmpty &&
            _nameCtrl.text.trim().isNotEmpty
        ? '${_parentCtrl.text.trim().replaceAll(RegExp(r'[\\/]+$'), '')}$sep${_nameCtrl.text.trim()}'
        : '';

    return GestureDetector(
      behavior: HitTestBehavior.opaque,
      onTap: () {
        FocusManager.instance.primaryFocus?.unfocus();
        widget.onClose();
      },
      child: Container(
        color: const Color(0x33000000),
        alignment: Alignment.bottomCenter,
        child: GestureDetector(
          onTap: () {},
          child: AnimatedPadding(
            duration: const Duration(milliseconds: 180),
            curve: ZiMobileMotion.out,
            padding: EdgeInsets.fromLTRB(
                12, 24, 12, (kb > 0 ? kb : padBot) + 10),
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 480, maxHeight: 580),
              child: ZiLiquidGlass(
                palette: p,
                isSheet: true,
                borderRadius: BorderRadius.circular(24),
                padding: const EdgeInsets.fromLTRB(18, 16, 18, 16),
                child: SingleChildScrollView(
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    crossAxisAlignment: CrossAxisAlignment.stretch,
                    children: [
                      Row(
                        children: [
                          ZiMobileIcon('folder', size: 17, color: p.brand),
                          const SizedBox(width: 8),
                          Expanded(
                            child: Text(
                              '项目工作区',
                              style: TextStyle(
                                fontSize: 15.5,
                                fontWeight: FontWeight.w700,
                                color: p.fg,
                              ),
                            ),
                          ),
                          ZiSpringTap(
                            onTap: widget.onClose,
                            child: Padding(
                              padding: const EdgeInsets.all(4),
                              child: ZiMobileIcon('close',
                                  size: 16, color: p.fgMuted),
                            ),
                          ),
                        ],
                      ),
                      const SizedBox(height: 12),
                      Container(
                        padding: const EdgeInsets.all(3),
                        decoration: BoxDecoration(
                          color: p.surfaceSubtle,
                          borderRadius: BorderRadius.circular(12),
                        ),
                        child: Row(
                          children: [
                            for (final tab in const [
                              ('create', '新建项目'),
                              ('open', '打开已有目录'),
                            ])
                              Expanded(
                                child: ZiSpringTap(
                                  onTap: () => setState(() => _mode = tab.$1),
                                  child: Container(
                                    padding:
                                        const EdgeInsets.symmetric(vertical: 8),
                                    decoration: BoxDecoration(
                                      color: _mode == tab.$1
                                          ? p.surfaceElevated
                                          : const Color(0x00000000),
                                      borderRadius: BorderRadius.circular(9),
                                    ),
                                    alignment: Alignment.center,
                                    child: Text(
                                      tab.$2,
                                      style: TextStyle(
                                        fontSize: 12.8,
                                        fontWeight: _mode == tab.$1
                                            ? FontWeight.w700
                                            : FontWeight.w500,
                                        color: _mode == tab.$1
                                            ? p.fg
                                            : p.fgMuted,
                                      ),
                                    ),
                                  ),
                                ),
                              ),
                          ],
                        ),
                      ),
                      const SizedBox(height: 14),
                      if (_mode == 'create') ...[
                        Text(
                          '项目名称',
                          style: TextStyle(
                              fontSize: 12,
                              fontWeight: FontWeight.w600,
                              color: p.fgSecondary),
                        ),
                        const SizedBox(height: 6),
                        _fieldBox(
                          p,
                          ctrl: _nameCtrl,
                          focus: _nameFocus,
                          placeholder: '例如 my-app',
                        ),
                        const SizedBox(height: 12),
                        Text(
                          'PC 存放父目录（留空则使用默认 Projects）',
                          style: TextStyle(
                              fontSize: 12,
                              fontWeight: FontWeight.w600,
                              color: p.fgSecondary),
                        ),
                        const SizedBox(height: 6),
                        _fieldBox(
                          p,
                          ctrl: _parentCtrl,
                          focus: _parentFocus,
                          placeholder: '例如 C:\\Projects 或 ~/Projects',
                        ),
                        if (preview.isNotEmpty) ...[
                          const SizedBox(height: 6),
                          Text(
                            preview,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: TextStyle(
                              fontFamily: 'monospace',
                              fontSize: 11.2,
                              color: p.fgMuted,
                            ),
                          ),
                        ],
                        const SizedBox(height: 12),
                        Row(
                          children: [
                            Expanded(
                              child: Text(
                                '初始化 Git 仓库 (git init)',
                                style: TextStyle(fontSize: 13, color: p.fg),
                              ),
                            ),
                            ZiSpringSwitch(
                              value: _initGit,
                              palette: p,
                              onChanged: (v) => setState(() => _initGit = v),
                            ),
                          ],
                        ),
                        const SizedBox(height: 8),
                        Row(
                          children: [
                            Expanded(
                              child: Text(
                                '生成 AGENTS.md 工程说明',
                                style: TextStyle(fontSize: 13, color: p.fg),
                              ),
                            ),
                            ZiSpringSwitch(
                              value: _initAgentsMd,
                              palette: p,
                              onChanged: (v) =>
                                  setState(() => _initAgentsMd = v),
                            ),
                          ],
                        ),
                      ] else ...[
                        Text(
                          'PC 项目完整路径',
                          style: TextStyle(
                              fontSize: 12,
                              fontWeight: FontWeight.w600,
                              color: p.fgSecondary),
                        ),
                        const SizedBox(height: 6),
                        _fieldBox(
                          p,
                          ctrl: _openPathCtrl,
                          focus: _openPathFocus,
                          placeholder: '输入或点选下方 PC 已知项目路径',
                        ),
                        const SizedBox(height: 10),
                        if (_loadingWs)
                          Padding(
                            padding: const EdgeInsets.symmetric(vertical: 12),
                            child: Text(
                              '正在读取 PC 工作区…',
                              style:
                                  TextStyle(fontSize: 12, color: p.fgMuted),
                            ),
                          )
                        else if (_workspaces.isNotEmpty) ...[
                          Text(
                            'PC 已知项目',
                            style: TextStyle(
                                fontSize: 11.8,
                                fontWeight: FontWeight.w600,
                                color: p.fgMuted),
                          ),
                          const SizedBox(height: 6),
                          ConstrainedBox(
                            constraints: const BoxConstraints(maxHeight: 165),
                            child: ListView(
                              shrinkWrap: true,
                              children: [
                                for (final w in _workspaces)
                                  Padding(
                                    padding: const EdgeInsets.only(bottom: 5),
                                    child: ZiSpringTap(
                                      onTap: () {
                                        setState(() {
                                          _openPathCtrl.text =
                                              (w['path'] ?? '').toString();
                                        });
                                      },
                                      child: Container(
                                        padding: const EdgeInsets.symmetric(
                                            horizontal: 10, vertical: 8),
                                        decoration: BoxDecoration(
                                          color: _openPathCtrl.text.trim() ==
                                                  (w['path'] ?? '').toString()
                                              ? p.brandSoft
                                              : p.surfaceSubtle,
                                          borderRadius:
                                              BorderRadius.circular(10),
                                          border: Border.all(
                                            color: _openPathCtrl.text.trim() ==
                                                    (w['path'] ?? '').toString()
                                                ? p.brandRing
                                                : p.borderSubtle,
                                          ),
                                        ),
                                        child: Row(
                                          children: [
                                            ZiMobileIcon('folder',
                                                size: 14, color: p.brand),
                                            const SizedBox(width: 8),
                                            Expanded(
                                              child: Column(
                                                crossAxisAlignment:
                                                    CrossAxisAlignment.start,
                                                children: [
                                                  Text(
                                                    (w['name'] ?? '')
                                                        .toString(),
                                                    maxLines: 1,
                                                    overflow:
                                                        TextOverflow.ellipsis,
                                                    style: TextStyle(
                                                      fontSize: 12.6,
                                                      fontWeight:
                                                          FontWeight.w600,
                                                      color: p.fg,
                                                    ),
                                                  ),
                                                  Text(
                                                    (w['path'] ?? '')
                                                        .toString(),
                                                    maxLines: 1,
                                                    overflow:
                                                        TextOverflow.ellipsis,
                                                    style: TextStyle(
                                                      fontSize: 10.8,
                                                      color: p.fgMuted,
                                                    ),
                                                  ),
                                                ],
                                              ),
                                            ),
                                            if (w['has_git'] == true)
                                              Container(
                                                padding:
                                                    const EdgeInsets.symmetric(
                                                        horizontal: 6,
                                                        vertical: 2),
                                                decoration: BoxDecoration(
                                                  color: p.surfaceElevated,
                                                  borderRadius:
                                                      BorderRadius.circular(6),
                                                ),
                                                child: Text(
                                                  'Git',
                                                  style: TextStyle(
                                                    fontSize: 10,
                                                    fontWeight: FontWeight.w600,
                                                    color: p.fgSecondary,
                                                  ),
                                                ),
                                              ),
                                          ],
                                        ),
                                      ),
                                    ),
                                  ),
                              ],
                            ),
                          ),
                        ],
                      ],
                      const SizedBox(height: 16),
                      Row(
                        children: [
                          Expanded(
                            child: ZiSpringTap(
                              onTap: widget.onClose,
                              child: Container(
                                padding:
                                    const EdgeInsets.symmetric(vertical: 11),
                                decoration: BoxDecoration(
                                  color: p.surfaceSubtle,
                                  borderRadius: BorderRadius.circular(13),
                                ),
                                alignment: Alignment.center,
                                child: Text(
                                  '取消',
                                  style: TextStyle(
                                    fontSize: 13.5,
                                    fontWeight: FontWeight.w600,
                                    color: p.fgSecondary,
                                  ),
                                ),
                              ),
                            ),
                          ),
                          const SizedBox(width: 10),
                          Expanded(
                            flex: 2,
                            child: ZiSpringTap(
                              onTap: _submitting ? null : () => unawaited(_submit()),
                              enabled: !_submitting,
                              child: Container(
                                padding:
                                    const EdgeInsets.symmetric(vertical: 11),
                                decoration: BoxDecoration(
                                  color: p.brand,
                                  borderRadius: BorderRadius.circular(13),
                                ),
                                alignment: Alignment.center,
                                child: Text(
                                  _submitting
                                      ? '正在处理…'
                                      : (_mode == 'create'
                                          ? '创建并进入'
                                          : '打开项目'),
                                  style: TextStyle(
                                    fontSize: 13.5,
                                    fontWeight: FontWeight.w700,
                                    color: p.onBrand,
                                  ),
                                ),
                              ),
                            ),
                          ),
                        ],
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
