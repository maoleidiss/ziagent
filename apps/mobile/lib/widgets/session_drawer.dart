part of 'nav_dock_and_stage.dart';

typedef _DrawerSessionItem = ({
  bool isOpen,
  bool isFresh,
  SessionSummary? open,
  SavedSessionEntry? saved,
  String idKey,
  String title,
  String workspace,
  int updatedMs,
  String source,
  bool isPinned,
});

typedef _ProjectBucket = ({
  String key,
  String workspace,
  String label,
  List<_DrawerSessionItem> items,
  int latestMs,
});

/// 懒加载行构造器：ListView.builder 按需调用，只建可见行（桌面端同款行式渲染）。
typedef _DrawerRowBuilder = Widget Function();

extension _SessionDrawerExt on _ZiMobilePerspectiveShellState {
  static String _normWs(String raw) => ziNormalizeWorkspace(raw);

  /// 远程渠道会话名形如 im-<渠道>-<聊天键>；打开中的会话据此识别来源。
  static String _channelSourceOfName(String name) {
    for (final id in const ['qq', 'wechat', 'feishu', 'telegram', 'discord']) {
      if (name.startsWith('im-$id-')) return id;
    }
    return '';
  }

  static String _channelLabelOf(String source) => switch (source) {
        'qq' => 'QQ',
        'wechat' => '微信',
        'feishu' => '飞书',
        'telegram' => 'Telegram',
        'discord' => 'Discord',
        _ => source,
      };
  String _projectLabel(String workspace) => ziProjectLabel(workspace);

  void _clearDrawerMenus() => _mutate(() {
        _groupMenuOpen = false;
        _sessionMenuId = null;
        _confirmDeleteSessionId = null;
      });

  String _activeProjectWorkspace() {
    final activeId = widget.state.activeSessionId;
    if (activeId != null) {
      for (final s in widget.state.catalog.open) {
        if (s.sessionId == activeId && s.workspace.trim().isNotEmpty) return s.workspace.trim();
      }
    }
    return widget.state.catalog.workspace.trim();
  }

  void _togglePinnedSession(_DrawerSessionItem item) {
    _mutate(() {
      if (!_pinnedSessionKeys.remove(item.idKey)) _pinnedSessionKeys.add(item.idKey);
    });
    final store = ProviderScope.containerOf(context).read(mobileStoreProvider);
    unawaited(store.savePrefs({...store.prefs, 'pinned_sessions': _pinnedSessionKeys.toList()}));
  }

  void _openAnchoredSessionMenu(_DrawerSessionItem item, BuildContext anchorCtx) {
    final idKey = item.idKey;
    if (_sessionMenuId == idKey) {
      _mutate(() { _sessionMenuId = null; _confirmDeleteSessionId = null; });
      return;
    }
    var anchorY = 108.0;
    var fromBottom = false;
    final stackBox = _drawerStackKey.currentContext?.findRenderObject() as RenderBox?;
    final btnBox = anchorCtx.findRenderObject() as RenderBox?;
    if (stackBox != null && stackBox.hasSize && btnBox != null && btnBox.hasSize) {
      final local = stackBox.globalToLocal(btnBox.localToGlobal(Offset(0, btnBox.size.height)));
      final h = stackBox.size.height;
      if (local.dy + 290.0 > h - 18) {
        fromBottom = true;
        anchorY = (h - local.dy + btnBox.size.height + 4).clamp(16.0, h - 80);
      } else {
        anchorY = (local.dy + 4).clamp(56.0, h - 80);
      }
    }
    _mutate(() {
      _groupMenuOpen = false;
      _confirmDeleteSessionId = null;
      _sessionMenuId = idKey;
      _lastSessionMenuItem = item;
      _sessionMenuAnchorY = anchorY;
      _sessionMenuFromBottom = fromBottom;
    });
  }

  String _timeBucketFor(int updatedMs, {bool isFresh = false}) => switch (ziTimeBucketKey(updatedMs, isFresh: isFresh)) {
        'today' => '今天',
        'yesterday' => '昨天',
        'week' => '7 天内',
        _ => '更早',
      };

  /// 抽屉分组模式：会话内以本地状态为准（点击同帧生效），首次播种自持久化状态；展开态同步播种到本地缓存。
  String _currentGroupMode() {
    _groupModeLocal ??= widget.state.drawerGroupMode;
    if (!_groupExpandedSeeded) {
      _groupExpandedSeeded = true;
      if (widget.state.drawerGroupExpanded.isNotEmpty) {
        _groupExpanded.addAll(widget.state.drawerGroupExpanded);
      }
    }
    final m = _groupModeLocal!;
    return (m == 'project' || m == 'time_project' || m == 'project_time') ? m : 'time';
  }

  /// 偏好落盘防抖：本地状态先行，350ms 后台静默写入（不触发全站重建）。
  void _persistDrawerPrefs() {
    _drawerPrefsPersistTimer?.cancel();
    _drawerPrefsPersistTimer = Timer(const Duration(milliseconds: 350), () {
      if (!mounted) return;
      widget.onDrawerGroupPrefsChanged?.call(_currentGroupMode(), Map<String, bool>.of(_groupExpanded));
    });
  }

  void _selectGroupMode(String mode) {
    _mutate(() {
      _groupModeLocal = mode;
      _groupMenuOpen = false;
      _sessionMenuId = null;
      _confirmDeleteSessionId = null;
    });
    _persistDrawerPrefs();
  }

  Future<void> _handleExportMarkdown(_DrawerSessionItem item) async {
    var md = await widget.onExportSession?.call(open: item.open, saved: item.saved);
    if (md == null || md.trim().isEmpty) {
      final open = item.open;
      final full = open != null ? widget.state.sessions[open.sessionId] : null;
      final buf = StringBuffer('# ${item.title.isNotEmpty ? item.title : 'ZiAgent 会话'}\n\n');
      if (full != null) {
        for (final m in full.items) {
          if (m.text.trim().isEmpty) continue;
          if (m.kind == 'user') buf.writeln('## User\n\n${m.text.trim()}\n');
          if (m.kind == 'assistant') buf.writeln('## ZiAgent\n\n${m.text.trim()}\n');
        }
      } else {
        buf.writeln('- 工作区：${item.workspace}\n- 模型：${open?.model ?? '默认'}');
      }
      md = buf.toString().trimRight();
    }
    await Clipboard.setData(ClipboardData(text: md));
    widget.onToast?.call('已复制会话 Markdown');
  }

  void _copySessionIds(_DrawerSessionItem item) {
    final open = item.open, saved = item.saved;
    final sid = (open?.sessionId ?? '').isNotEmpty
        ? open!.sessionId
        : ((saved?.sessionId ?? '').isNotEmpty ? saved!.sessionId! : (saved?.name ?? ''));
    if (sid.isEmpty) return;
    Clipboard.setData(ClipboardData(text: sid));
    widget.onToast?.call('已复制会话 ID：$sid');
  }

  List<_DrawerSessionItem> _computeDrawerItems(
    SessionCatalog catalog,
    Map<String, SessionStateView> sessions,
    String? activeSid,
    String rawSearch,
  ) {
    final openIds = <String>{for (final s in catalog.open) s.sessionId};
    bool isSameOpenSession(String name, String entryWs) {
      final normEntry = _normWs(entryWs);
      for (final o in catalog.open) {
        if (o.name != name) continue;
        final normOpen = _normWs(o.workspace);
        if (normEntry.isEmpty || normOpen.isEmpty || normOpen == normEntry) return true;
      }
      return false;
    }
    final q = rawSearch.trim().toLowerCase();
    final items = <_DrawerSessionItem>[];
    for (final s in catalog.open) {
      if (s.name == 'personal_companion') continue;
      final isLocalDraft = MobileAppState.isLocalDraftId(s.sessionId);
      final isBlankUuid = !isLocalDraft && MobileNotifier.uuidSessionRe.hasMatch(s.name) && s.title.trim().isEmpty;
      if (isBlankUuid && !s.busy && s.sessionId != activeSid) continue;
      final title = s.title.isNotEmpty ? s.title : (isBlankUuid || isLocalDraft ? '新会话' : s.name);
      if (q.isNotEmpty && !title.toLowerCase().contains(q) && !s.workspace.toLowerCase().contains(q)) continue;
      final sessView = sessions[s.sessionId];
      final isFresh = isLocalDraft || (sessView == null
          ? (isBlankUuid && !s.busy)
          : (!sessView.busy &&
              sessView.sessionTitle.trim().isEmpty &&
              sessView.partialText.trim().isEmpty &&
              !sessView.items.any((it) => it.kind == 'user' || it.kind == 'assistant' || it.kind == 'tool')));
      final viewMs = sessView?.lastRequestMs ?? 0;
      items.add((
        isOpen: true,
        isFresh: isFresh,
        open: s,
        saved: null,
        idKey: s.sessionId,
        title: title,
        workspace: s.workspace,
        source: _channelSourceOfName(s.name),
        updatedMs: viewMs > 0 ? viewMs : (catalog.openUpdatedMs[s.sessionId] ?? 0),
        isPinned: _pinnedSessionKeys.contains(s.sessionId),
      ));
    }
    for (final s in catalog.saved) {
      if (s.name == 'personal_companion') continue;
      if ((s.sessionId != null && openIds.contains(s.sessionId)) || isSameOpenSession(s.name, s.workspace)) continue;
      if (MobileNotifier.uuidSessionRe.hasMatch(s.name) && s.title.trim().isEmpty) continue;
      final title = s.displayTitle;
      if (q.isNotEmpty && !title.toLowerCase().contains(q) && !s.workspace.toLowerCase().contains(q) && !s.name.toLowerCase().contains(q)) continue;
      items.add((
        isOpen: false,
        isFresh: false,
        open: null,
        saved: s,
        idKey: 'saved:${s.uniqueKey}',
        title: title,
        workspace: s.workspace,
        source: s.source,
        updatedMs: s.updatedMs,
        isPinned: _pinnedSessionKeys.contains('saved:${s.uniqueKey}'),
      ));
    }
    items.sort((a, b) => a.isPinned != b.isPinned ? (a.isPinned ? -1 : 1) : (a.isOpen != b.isOpen ? (a.isOpen ? -1 : 1) : b.updatedMs.compareTo(a.updatedMs)));
    return items;
  }

  /// 会话项缓存：目录/会话表/搜索/活跃会话不变时直接复用，分组切换零重算。
  List<_DrawerSessionItem> _drawerItemsCached() {
    if (!_pinnedSeeded) {
      _pinnedSeeded = true;
      final rawPinned = ProviderScope.containerOf(context).read(mobileStoreProvider).prefs['pinned_sessions'];
      if (rawPinned is List) _pinnedSessionKeys = {for (final e in rawPinned) e.toString()};
    }
    final pinHash = Object.hashAllUnordered(_pinnedSessionKeys);
    final catalog = widget.state.catalog;
    final sessions = widget.state.sessions;
    final search = _drawerSearch;
    final activeSid = widget.state.activeSessionId;
    final cached = _drawerItemsCache;
    if (cached != null &&
        identical(_drawerCacheCatalog, catalog) &&
        identical(_drawerCacheSessions, sessions) &&
        _drawerCacheSearch == search &&
        _drawerCacheActiveSid == activeSid &&
        _drawerCachePinnedHash == pinHash) {
      return cached;
    }
    final items = _computeDrawerItems(catalog, sessions, activeSid, search);
    _drawerCacheCatalog = catalog;
    _drawerCacheSessions = sessions;
    _drawerCacheSearch = search;
    _drawerCacheActiveSid = activeSid;
    _drawerCachePinnedHash = pinHash;
    _drawerItemsCache = items;
    return items;
  }

  Widget _buildSessionDrawer(ZiMobilePalette p, ZiMobileResponsive r) {
    final drawerTabReq = widget.state.drawerTabRequest;
    if (drawerTabReq != null) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!mounted) return;
        _mutate(() => _drawerTab = drawerTabReq);
        widget.onConsumeDrawerTabRequest?.call();
      });
    }
    final items = _drawerItemsCached();
    // 四种分组模式（与桌面端侧边栏对齐）：time / project / time_project / project_time。
    final groupMode = _currentGroupMode();
    final isProjectFirst = groupMode == 'project' || groupMode == 'project_time';
    final isCombined = groupMode == 'time_project' || groupMode == 'project_time';

    final activeProjKey = _normWs(_activeProjectWorkspace());
    final projectBuckets = <_ProjectBucket>[];
    final timeBuckets = <String, List<_DrawerSessionItem>>{};
    final activeSid = widget.state.activeSessionId;
    final activeSidChanged = _lastTrackedActiveSid != activeSid;
    if (activeSidChanged) _lastTrackedActiveSid = activeSid;

    final anyDrawerBusy = widget.state.drawerOpen &&
        (widget.state.catalog.open.any((s) => s.busy) || widget.state.sessions.values.any((s) => s.busy));
    if (anyDrawerBusy && !_drawerSpin.isAnimating) {
      _drawerSpin.repeat();
    } else if (!anyDrawerBusy && _drawerSpin.isAnimating) {
      _drawerSpin.stop();
    }

    // 远程渠道收纳（与桌面端一致）：已配置渠道且有实际消息的会话单独成组，不混入时间/项目分组。
    final channelItems = [for (final it in items) if (it.source.isNotEmpty) it];
    final plainItems = [for (final it in items) if (it.source.isEmpty) it];
    final channelBuckets = <_ProjectBucket>[];
    if (channelItems.isNotEmpty) {
      final bySource = <String, List<_DrawerSessionItem>>{};
      for (final it in channelItems) {
        (bySource[it.source] ??= []).add(it);
      }
      int latestOf(List<_DrawerSessionItem> list) => list.fold<int>(0, (m, it) => it.updatedMs > m ? it.updatedMs : m);
      final chanEntries = bySource.entries.toList()..sort((a, b) => latestOf(b.value).compareTo(latestOf(a.value)));
      for (final e in chanEntries) {
        final chanKey = 'chan:${e.key}';
        final sortedItems = [...e.value]..sort((a, b) => a.isOpen != b.isOpen ? (a.isOpen ? -1 : 1) : b.updatedMs.compareTo(a.updatedMs));
        if (activeSidChanged && activeSid != null && sortedItems.any((it) => it.open?.sessionId == activeSid)) _groupExpanded[chanKey] = true;
        channelBuckets.add((key: chanKey, workspace: '', label: _channelLabelOf(e.key), items: sortedItems, latestMs: latestOf(sortedItems)));
      }
    }

    if (isProjectFirst) {
      final map = <String, ({String ws, List<_DrawerSessionItem> items, int latest})>{};
      for (final item in plainItems) {
        final ws = item.workspace.trim().isNotEmpty ? item.workspace.trim() : widget.state.catalog.workspace.trim();
        final k = _normWs(ws).isNotEmpty ? _normWs(ws) : 'default';
        final cur = map[k];
        if (cur == null) {
          map[k] = (ws: ws, items: [item], latest: item.updatedMs);
        } else {
          cur.items.add(item);
          if (item.updatedMs > cur.latest) map[k] = (ws: cur.ws, items: cur.items, latest: item.updatedMs);
        }
      }
      final entries = map.entries.toList()
        ..sort((a, b) {
          final aActive = activeProjKey.isNotEmpty && a.key == activeProjKey;
          final bActive = activeProjKey.isNotEmpty && b.key == activeProjKey;
          return aActive != bActive ? (aActive ? -1 : 1) : b.value.latest.compareTo(a.value.latest);
        });
      for (final e in entries) {
        final projKey = 'proj:${e.key}';
        if (activeSidChanged && activeSid != null && e.value.items.any((it) => it.open?.sessionId == activeSid)) _groupExpanded[projKey] = true;
        projectBuckets.add((key: projKey, workspace: e.value.ws, label: _projectLabel(e.value.ws), items: e.value.items, latestMs: e.value.latest));
      }
    }
    if (!isProjectFirst || isCombined) {
      for (final bucket in const ['今天', '昨天', '7 天内', '更早']) {
        final list = [for (final item in plainItems) if (_timeBucketFor(item.updatedMs, isFresh: item.isFresh) == bucket) item];
        if (list.isNotEmpty) {
          timeBuckets[bucket] = list;
          if (activeSidChanged && activeSid != null && list.any((it) => it.open?.sessionId == activeSid)) _groupExpanded['time:$bucket'] = true;
        }
      }
    }
    if (activeSidChanged) {
      // 展开态持久化延后到帧后执行，避免构建期触发父级状态变更。
      WidgetsBinding.instance.addPostFrameCallback((_) => _persistDrawerPrefs());
    }

    final menuItem = _sessionMenuId == null
        ? null
        : items.cast<_DrawerSessionItem?>().firstWhere((it) => it!.idKey == _sessionMenuId, orElse: () => null);
    if (menuItem != null) _lastSessionMenuItem = menuItem;
    final activeMenuItem = menuItem ?? _lastSessionMenuItem;
    final kb = MediaQuery.viewInsetsOf(context).bottom;

    return GestureDetector(
      behavior: HitTestBehavior.translucent,
      onTap: () {
        FocusManager.instance.primaryFocus?.unfocus();
        if (_groupMenuOpen || _sessionMenuId != null) _clearDrawerMenus();
      },
      child: ZiLiquidGlass(
        palette: p,
        scope: GlassScope.sheet,
        backgroundOverride: p.surface,
        borderRadius: const BorderRadius.horizontal(right: Radius.circular(22)),
        
        child: SafeArea(
          right: false,
          child: Stack(
            key: _drawerStackKey,
            children: [
              Column(children: [
                Padding(
                  padding: const EdgeInsets.fromLTRB(14, 10, 12, 6),
                  child: Row(children: [
                    Expanded(
                      child: ZiBlockShellSwipe(
                        child: ZiLiquidGlass(
                          palette: p,
                          scope: GlassScope.chip,
                          flat: true,
                          borderRadius: BorderRadius.circular(999),
                          padding: const EdgeInsets.symmetric(horizontal: 11),
                          child: SizedBox(
                            height: 36,
                            child: Row(children: [
                            ZiMobileIcon('search', size: 14, color: p.fgMuted),
                            const SizedBox(width: 7),
                            Expanded(
                              child: ZiMobileEditableField(
                                palette: p,
                                controller: _searchCtrl,
                                focusNode: _searchFocus,
                                placeholder: '搜索会话…',
                                style: TextStyle(fontSize: 13.2, color: p.fg),
                                onChanged: (v) => _mutate(() => _drawerSearch = v),
                              ),
                            ),
                            if (_drawerSearch.isNotEmpty)
                              ZiSpringTap(
                                onTap: () { _searchCtrl.clear(); _mutate(() => _drawerSearch = ''); },
                                child: Container(
                                  width: 19,
                                  height: 19,
                                  decoration: BoxDecoration(shape: BoxShape.circle, color: p.borderSoft),
                                  child: Center(child: ZiMobileIcon('close', size: 10.5, color: p.fgSecondary)),
                                ),
                              ),
                          ]),
                          ),
                        ),
                      ),
                    ),
                    const SizedBox(width: 6),
                    ZiSpringTap(
                      onTap: () => _mutate(() { _groupMenuOpen = !_groupMenuOpen; _sessionMenuId = null; _confirmDeleteSessionId = null; }),
                      child: ZiLiquidGlass(
                        palette: p,
                        borderRadius: BorderRadius.circular(11),
                        scope: GlassScope.chip,
                        backgroundOverride: _groupMenuOpen ? p.brandSoft : null,
                        edgeColorOverride: _groupMenuOpen ? p.brandRing : null,
                        child: SizedBox(width: 36, height: 36, child: Center(child: ZiMobileIcon('list-filter', size: 15.5, color: _groupMenuOpen ? p.brand : p.fgSecondary))),
                      ),
                    ),
                    const SizedBox(width: 6),
                    Semantics(
                      label: isProjectFirst ? '创建新项目' : '新建对话',
                      child: ZiSpringTap(
                        onTap: () {
                          _clearDrawerMenus();
                          if (isProjectFirst) {
                            _mutate(() => _projectSheetOpen = true);
                          } else {
                            widget.onNewSession(null);
                          }
                        },
                        child: ZiLiquidGlass(
                          palette: p,
                          borderRadius: BorderRadius.circular(11),
                          scope: GlassScope.chip,
                          child: SizedBox(
                            width: 36,
                            height: 36,
                            child: Center(
                              child: AnimatedSwitcher(
                                duration: const Duration(milliseconds: 170),
                                switchInCurve: ZiMobileMotion.out,
                                child: ZiMobileIcon(isProjectFirst ? 'plus' : 'new-chat', key: ValueKey(isProjectFirst), size: 16.0, color: p.fg),
                              ),
                            ),
                          ),
                        ),
                      ),
                    ),
                  ]),
                ),
                if (widget.state.isPaired) ...[
                  const SizedBox(height: 2),
                  Padding(
                    padding: const EdgeInsets.fromLTRB(14, 0, 14, 6),
                    child: Row(children: [
                      Expanded(child: _drawerTabChip('sessions', '会话', p)),
                      const SizedBox(width: 8),
                      Expanded(child: _drawerTabChip('bots', 'Bot', p)),
                    ]),
                  ),
                ],
                if (widget.state.hasMultipleHosts)
                  ZiMobileHostSwitcherBar(
                    hosts: widget.state.pairedHosts,
                    activeHostId: widget.state.credentials?.peerEndpointId,
                    palette: p,
                    padding: const EdgeInsets.fromLTRB(14, 0, 14, 6),
                    fontSize: 11.4,
                    onSelectHost: (id) => widget.onSwitchHost?.call(id),
                  ),
                Expanded(
                  child: _drawerTab == 'bots'
                      ? _buildDrawerBotList(p)
                      : (items.isEmpty
                          ? Center(child: Text(widget.state.isPaired ? '暂无匹配会话' : '请先在设置中扫码连接 PC', style: TextStyle(fontSize: 13, color: p.fgMuted)))
                          : _buildDrawerSessionSections(groupMode, projectBuckets, timeBuckets, activeProjKey, p, kb, channelBuckets)),
                ),
                _buildDrawerFooter(p),
              ]),
              Positioned(
                top: 52,
                right: 54,
                child: ZiLiquidPopover(
                  open: _groupMenuOpen,
                  palette: p,
                  auraIntensity: widget.state.auraIntensity,
                  width: 188,
                  padding: const EdgeInsets.all(6),
                  borderRadius: BorderRadius.circular(18),
                  child: Column(mainAxisSize: MainAxisSize.min, children: [
                    ziBuildPopoverOption(p, icon: 'clock', label: '按时间', selected: groupMode == 'time', onTap: () => _selectGroupMode('time')),
                    const SizedBox(height: 3),
                    ziBuildPopoverOption(p, icon: 'folder', label: '按项目', selected: groupMode == 'project', onTap: () => _selectGroupMode('project')),
                    const SizedBox(height: 3),
                    ziBuildPopoverOption(p, icon: 'clock', label: '时间 → 项目', selected: groupMode == 'time_project', onTap: () => _selectGroupMode('time_project')),
                    const SizedBox(height: 3),
                    ziBuildPopoverOption(p, icon: 'folder', label: '项目 → 时间', selected: groupMode == 'project_time', onTap: () => _selectGroupMode('project_time')),
                  ]),
                ),
              ),
              if (activeMenuItem != null)
                Positioned(
                  top: _sessionMenuFromBottom ? null : _sessionMenuAnchorY,
                  bottom: _sessionMenuFromBottom ? _sessionMenuAnchorY : null,
                  right: 14,
                  child: ZiLiquidPopover(
                    open: menuItem != null,
                    palette: p,
                    auraIntensity: widget.state.auraIntensity,
                    fromBottom: _sessionMenuFromBottom,
                    alignment: _sessionMenuFromBottom ? Alignment.bottomRight : Alignment.topRight,
                    width: 202,
                    padding: const EdgeInsets.all(6),
                    borderRadius: BorderRadius.circular(18),
                    onClosed: () { if (mounted && _sessionMenuId == null) _mutate(() => _lastSessionMenuItem = null); },
                    child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
                      ziBuildPopoverOption(p, icon: 'pin', label: activeMenuItem.isPinned ? '取消置顶' : '置顶', onTap: () {
                        _togglePinnedSession(activeMenuItem);
                        _clearDrawerMenus();
                      }),
                      const SizedBox(height: 2),
                      ziBuildPopoverOption(p, icon: 'pencil', label: '重命名', onTap: () {
                        _renameCtrl.text = activeMenuItem.title.isNotEmpty ? activeMenuItem.title : '新会话';
                        _mutate(() { _renamingSessionId = activeMenuItem.idKey; _sessionMenuId = null; _confirmDeleteSessionId = null; });
                        _renameFocus.requestFocus();
                      }),
                      if (!MobileAppState.isLocalDraftId(activeMenuItem.open?.sessionId)) ...[
                        const SizedBox(height: 2),
                        ziBuildPopoverOption(p, icon: 'git-branch', label: '创建分支', onTap: () {
                          _clearDrawerMenus();
                          widget.onForkSession?.call(open: activeMenuItem.open, saved: activeMenuItem.saved);
                        }),
                      ],
                      const SizedBox(height: 2),
                      ziBuildPopoverOption(p, icon: 'copy', label: '复制会话 ID', onTap: () { _copySessionIds(activeMenuItem); _clearDrawerMenus(); }),
                      const SizedBox(height: 2),
                      ziBuildPopoverOption(p, icon: 'export', label: '导出 Markdown', onTap: () { _clearDrawerMenus(); unawaited(_handleExportMarkdown(activeMenuItem)); }),
                      const SizedBox(height: 2),
                      ziBuildPopoverOption(p, icon: 'new-chat', label: '新建同目录会话', onTap: () {
                        _clearDrawerMenus();
                        widget.onNewSession(activeMenuItem.workspace.isNotEmpty ? activeMenuItem.workspace : null);
                      }),
                      if (!MobileAppState.isLocalDraftId(activeMenuItem.open?.sessionId)) ...[
                        Padding(padding: const EdgeInsets.symmetric(vertical: 4), child: Container(height: 0.5, color: p.borderSubtle)),
                        ziBuildPopoverOption(p, icon: 'archive', label: '归档会话', onTap: () {
                          _clearDrawerMenus();
                          widget.onArchiveSession?.call(open: activeMenuItem.open, saved: activeMenuItem.saved);
                        }),
                      ] else
                        Padding(padding: const EdgeInsets.symmetric(vertical: 4), child: Container(height: 0.5, color: p.borderSubtle)),
                      const SizedBox(height: 2),
                      if (_confirmDeleteSessionId == activeMenuItem.idKey)
                        ziBuildConfirmDeleteRow(
                          p,
                          onConfirm: () {
                            _clearDrawerMenus();
                            if (activeMenuItem.open != null) {
                              widget.onDeleteSession?.call(activeMenuItem.open!.sessionId);
                            } else if (activeMenuItem.saved != null) {
                              widget.onDeleteSavedSession?.call(activeMenuItem.saved!);
                            }
                          },
                          onCancel: () => _mutate(() => _confirmDeleteSessionId = null),
                        )
                      else
                        ziBuildPopoverOption(p, icon: 'trash', label: '删除会话', danger: true, onTap: () => _mutate(() => _confirmDeleteSessionId = activeMenuItem.idKey)),
                    ]),
                  ),
                ),
            ],
          ),
        ),
      ),
    );
  }

  Widget _buildSectionHeader({
    required ZiMobilePalette p,
    required String icon,
    required String label,
    required bool collapsed,
    required VoidCallback onToggle,
    double iconSize = 12.5,
    double fontSize = 11.2,
    FontWeight fontWeight = FontWeight.w600,
    Color? iconColor,
    Color? textColor,
    int? count,
    Widget? trailing,
    EdgeInsetsGeometry padding = const EdgeInsets.fromLTRB(4, 3, 6, 3),
  }) =>
      Container(
        margin: const EdgeInsets.only(top: 2, bottom: 3),
        padding: padding,
        child: Row(children: [
          Expanded(
            child: GestureDetector(
              behavior: HitTestBehavior.opaque,
              onTap: onToggle,
              child: Row(children: [
                // 左侧图标下移 3px 与标题字形中心对齐（图标盒居中时视觉偏高）。
                Padding(padding: const EdgeInsets.only(top: 3), child: AnimatedRotation(turns: collapsed ? -0.25 : 0.0, duration: const Duration(milliseconds: 180), curve: ZiMobileMotion.out, child: ZiMobileIcon('chev-d', size: 12.0, color: p.fgMuted))),
                const SizedBox(width: 4),
                Padding(padding: const EdgeInsets.only(top: 3), child: ZiMobileIcon(icon, size: iconSize, color: iconColor ?? p.fgMuted.withValues(alpha: 0.88))),
                const SizedBox(width: 6),
                Expanded(child: Text(label, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: fontSize, fontWeight: fontWeight, color: textColor ?? p.fgMuted.withValues(alpha: 0.90)))),
                if (count != null) ...[
                  const SizedBox(width: 6),
                  ZiHopNumber(text: '$count', style: TextStyle(fontFamily: 'monospace', fontSize: 10.5, fontWeight: FontWeight.w500, color: p.fgSubtle)),
                ],
              ]),
            ),
          ),
          if (trailing != null) ...[const SizedBox(width: 2), trailing],
        ]),
      );

  void _appendChannelSectionRows(List<_DrawerRowBuilder> rows, _ProjectBucket bucket, ZiMobilePalette p) {
    final expanded = _drawerSearch.isNotEmpty || (_groupExpanded[bucket.key] ?? true);
    rows.add(() => _buildSectionHeader(
          p: p,
          icon: 'folder',
          label: bucket.label,
          collapsed: !expanded,
          count: bucket.items.length,
          iconSize: 15.0,
          fontSize: 13.2,
          fontWeight: FontWeight.w700,
          textColor: p.fg,
          padding: const EdgeInsets.fromLTRB(4, 5, 2, 4),
          onToggle: () { _mutate(() => _groupExpanded[bucket.key] = !expanded); _persistDrawerPrefs(); },
        ));
    if (expanded) {
      for (final s in bucket.items) {
        rows.add(() => _buildSessionTile(s, p));
      }
    }
    rows.add(() => const SizedBox(height: 6));
  }

  void _appendProjectSectionRows(List<_DrawerRowBuilder> rows, _ProjectBucket bucket, {required bool isActiveProj, required ZiMobilePalette p}) {
    final expanded = _drawerSearch.isNotEmpty || (_groupExpanded[bucket.key] ?? true);
    rows.add(() => _buildSectionHeader(
          p: p,
          icon: 'folder',
          label: bucket.label,
          collapsed: !expanded,
          iconSize: 15.0,
          fontSize: 13.2,
          fontWeight: FontWeight.w700,
          iconColor: isActiveProj ? p.brand : p.fg.withValues(alpha: 0.82),
          textColor: p.fg,
          padding: const EdgeInsets.fromLTRB(4, 5, 2, 4),
          onToggle: () { _mutate(() => _groupExpanded[bucket.key] = !expanded); _persistDrawerPrefs(); },
          trailing: Semantics(
            label: '在此项目中新建会话',
            child: ZiSpringTap(
              onTap: () {
                _clearDrawerMenus();
                widget.onNewSession(bucket.workspace.isNotEmpty ? bucket.workspace : null);
              },
              child: Padding(padding: const EdgeInsets.all(5), child: ZiMobileIcon('new-chat', size: 14.0, color: p.fgSecondary)),
            ),
          ),
        ));
    if (expanded) {
      for (final s in bucket.items) {
        rows.add(() => _buildSessionTile(s, p));
      }
    }
    rows.add(() => const SizedBox(height: 6));
  }

  void _appendTimeSectionRows(List<_DrawerRowBuilder> rows, String title, List<_DrawerSessionItem> items, ZiMobilePalette p) {
    final key = 'time:$title';
    final expanded = _drawerSearch.isNotEmpty || (_groupExpanded[key] ?? (title == '今天' || title == '昨天'));
    rows.add(() => _buildSectionHeader(
          p: p,
          icon: 'clock',
          label: title,
          collapsed: !expanded,
          iconSize: 12.0,
          fontSize: 11.2,
          fontWeight: FontWeight.w600,
          count: items.length,
          onToggle: () { _mutate(() => _groupExpanded[key] = !expanded); _persistDrawerPrefs(); },
        ));
    if (expanded) {
      for (final s in items) {
        rows.add(() => _buildSessionTile(s, p));
      }
    }
    rows.add(() => const SizedBox(height: 6));
  }

  Widget _drawerTabChip(String tab, String label, ZiMobilePalette p) {
    final selected = _drawerTab == tab;
    return ZiSpringTap(
      onTap: () => _mutate(() {
        _drawerTab = tab;
        _groupMenuOpen = false;
        _sessionMenuId = null;
      }),
      child: ZiLiquidGlass(
        palette: p,
        scope: GlassScope.chip,
        flat: true,
        borderRadius: BorderRadius.circular(999),
        backgroundOverride: selected ? p.brandSoft : null,
        edgeColorOverride: selected ? p.brandRing : null,
        child: SizedBox(
          height: 30,
          child: Center(
          child: Text(
            label,
            style: TextStyle(fontSize: 12.5, fontWeight: FontWeight.w600, color: selected ? p.brand : p.fgSecondary),
          ),
          ),
        ),
      ),
    );
  }

  Widget _buildDrawerSessionSections(
    String mode,
    List<_ProjectBucket> projectBuckets,
    Map<String, List<_DrawerSessionItem>> timeBuckets,
    String activeProjKey,
    ZiMobilePalette p,
    double kb,
    List<_ProjectBucket> channelBuckets,
  ) {
    final rows = <_DrawerRowBuilder>[];
    if (mode == 'project') {
      for (final b in projectBuckets) {
        _appendProjectSectionRows(rows, b, isActiveProj: activeProjKey.isNotEmpty && _normWs(b.workspace) == activeProjKey, p: p);
      }
    } else if (mode == 'time_project') {
      for (final e in timeBuckets.entries) {
        _appendTimeProjectSectionRows(rows, e.key, e.value, p, activeProjKey);
      }
    } else if (mode == 'project_time') {
      for (final b in projectBuckets) {
        _appendProjectTimeSectionRows(rows, b, p);
      }
    } else {
      for (final e in timeBuckets.entries) {
        _appendTimeSectionRows(rows, e.key, e.value, p);
      }
    }
    // 远程渠道分区放在分组列表最下方（时间分组的「更早」之后），与桌面端一致。
    if (channelBuckets.isNotEmpty) {
      rows.add(() => const SizedBox(height: 4));
      rows.add(() => _buildSectionHeader(p: p, icon: 'folder', label: '远程渠道', collapsed: false, count: channelBuckets.fold<int>(0, (s, b) => s + b.items.length), onToggle: () {}));
      for (final b in channelBuckets) {
        _appendChannelSectionRows(rows, b, p);
      }
    }
    return ListView.builder(
      key: ValueKey('drawer-$mode'),
      padding: EdgeInsets.fromLTRB(12, 4, 12, 24 + kb),
      itemCount: rows.length,
      itemBuilder: (_, i) => rows[i](),
    );
  }

  void _appendTimeProjectSectionRows(List<_DrawerRowBuilder> rows, String title, List<_DrawerSessionItem> timeItems, ZiMobilePalette p, String activeProjKey) {
    final key = 'time:$title';
    final expanded = _drawerSearch.isNotEmpty || (_groupExpanded[key] ?? (title == '今天' || title == '昨天'));
    final byProj = <String, ({String ws, List<_DrawerSessionItem> items, int latest})>{};
    for (final item in timeItems) {
      final ws = item.workspace.trim().isNotEmpty ? item.workspace.trim() : widget.state.catalog.workspace.trim();
      final k = _normWs(ws).isNotEmpty ? _normWs(ws) : 'default';
      final cur = byProj[k];
      if (cur == null) {
        byProj[k] = (ws: ws, items: [item], latest: item.updatedMs);
      } else {
        cur.items.add(item);
        if (item.updatedMs > cur.latest) byProj[k] = (ws: cur.ws, items: cur.items, latest: item.updatedMs);
      }
    }
    final entries = byProj.entries.toList()
      ..sort((a, b) {
        final aActive = activeProjKey.isNotEmpty && a.key == activeProjKey;
        final bActive = activeProjKey.isNotEmpty && b.key == activeProjKey;
        return aActive != bActive ? (aActive ? -1 : 1) : b.value.latest.compareTo(a.value.latest);
      });
    rows.add(() => _buildSectionHeader(p: p, icon: 'clock', label: title, collapsed: !expanded, count: timeItems.length, onToggle: () { _mutate(() => _groupExpanded[key] = !expanded); _persistDrawerPrefs(); }));
    if (expanded) {
      for (final e in entries) {
        final subKey = 'tp:$key:${e.key}';
        final subExpanded = _drawerSearch.isNotEmpty || (_groupExpanded[subKey] ?? true);
        rows.add(() => _buildSectionHeader(p: p, icon: 'folder', label: _projectLabel(e.value.ws), collapsed: !subExpanded, count: e.value.items.length, padding: const EdgeInsets.fromLTRB(10, 3, 6, 3), fontSize: 11.4, onToggle: () { _mutate(() => _groupExpanded[subKey] = !subExpanded); _persistDrawerPrefs(); }));
        if (subExpanded) {
          for (final s in e.value.items) {
            rows.add(() => _buildSessionTile(s, p));
          }
        }
      }
    }
    rows.add(() => const SizedBox(height: 6));
  }

  void _appendProjectTimeSectionRows(List<_DrawerRowBuilder> rows, _ProjectBucket bucket, ZiMobilePalette p) {
    final expanded = _drawerSearch.isNotEmpty || (_groupExpanded[bucket.key] ?? true);
    rows.add(() => _buildSectionHeader(
          p: p,
          icon: 'folder',
          label: bucket.label,
          collapsed: !expanded,
          iconSize: 15.0,
          fontSize: 13.2,
          fontWeight: FontWeight.w700,
          textColor: p.fg,
          padding: const EdgeInsets.fromLTRB(4, 5, 2, 4),
          onToggle: () { _mutate(() => _groupExpanded[bucket.key] = !expanded); _persistDrawerPrefs(); },
          trailing: Semantics(
            label: '在此项目中新建会话',
            child: ZiSpringTap(
              onTap: () {
                _clearDrawerMenus();
                widget.onNewSession(bucket.workspace.isNotEmpty ? bucket.workspace : null);
              },
              child: Padding(padding: const EdgeInsets.all(5), child: ZiMobileIcon('new-chat', size: 14.0, color: p.fgSecondary)),
            ),
          ),
        ));
    if (expanded) {
      for (final bucketName in const ['今天', '昨天', '7 天内', '更早']) {
        final subItems = [for (final it in bucket.items) if (_timeBucketFor(it.updatedMs, isFresh: it.isFresh) == bucketName) it];
        if (subItems.isEmpty) continue;
        final subKey = 'pt:${bucket.key}:$bucketName';
        final subExpanded = _drawerSearch.isNotEmpty || (_groupExpanded[subKey] ?? (bucketName == '今天' || bucketName == '昨天'));
        rows.add(() => _buildSectionHeader(p: p, icon: 'clock', label: bucketName, collapsed: !subExpanded, count: subItems.length, padding: const EdgeInsets.fromLTRB(10, 3, 6, 3), fontSize: 11.4, onToggle: () { _mutate(() => _groupExpanded[subKey] = !subExpanded); _persistDrawerPrefs(); }));
        if (subExpanded) {
          for (final s in subItems) {
            rows.add(() => _buildSessionTile(s, p));
          }
        }
      }
    }
    rows.add(() => const SizedBox(height: 6));
  }

  Widget _buildDrawerBotList(ZiMobilePalette p) {
    final q = _drawerSearch.trim().toLowerCase();
    bool hit(String s) => q.isEmpty || s.toLowerCase().contains(q);
    final bots = [for (final b in widget.state.bots) if (hit(b.label) || hit(b.name)) b];
    final groups = [for (final g in widget.state.groups) if (hit(g.group.name)) g];
    if (bots.isEmpty && groups.isEmpty) {
      return Center(child: Text(widget.state.isPaired ? '暂无匹配 Bot' : '请先在设置中扫码连接 PC', style: TextStyle(fontSize: 13, color: p.fgMuted)));
    }
    Widget rowShell({required Widget leading, required String title, required String subtitle, required bool active, required VoidCallback onTap, Widget? trailing}) {
      return ZiSpringTap(
        onTap: onTap,
        pressDelta: 0.02,
        child: Padding(
          padding: const EdgeInsets.only(bottom: 6),
          child: ZiLiquidGlass(
            palette: p,
            scope: GlassScope.panel,
            flat: true,
            borderRadius: BorderRadius.circular(13),
            padding: const EdgeInsets.fromLTRB(12, 9, 12, 9),
            backgroundOverride: active ? p.brandSoft : null,
            edgeColorOverride: active ? p.brandRing : null,
            child: Row(children: [
            leading,
            const SizedBox(width: 9),
            Expanded(child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
              Text(title, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 13.5, fontWeight: active ? FontWeight.w700 : FontWeight.w600, color: p.fg)),
              if (subtitle.isNotEmpty) ...[const SizedBox(height: 2), Text(subtitle, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 11.4, color: p.fgMuted))],
            ])),
            ?trailing,
            ]),
          ),
        ),
      );
    }
    Widget avatarCircle(String text, {bool brand = false}) => Container(
          width: 34,
          height: 34,
          decoration: BoxDecoration(color: brand ? p.brandSoft : p.surfaceSubtle, shape: BoxShape.circle),
          child: Center(child: Text(text, style: TextStyle(fontSize: 14, fontWeight: FontWeight.w700, color: brand ? p.brand : p.fgSecondary))),
        );
    final botRows = <_DrawerRowBuilder>[];
    if (groups.isNotEmpty) {
      botRows.add(() => _buildSectionHeader(p: p, icon: 'users', label: '群聊', collapsed: false, onToggle: () {}));
      for (final g in groups) {
        botRows.add(() => rowShell(
              leading: avatarCircle('群', brand: true),
              title: g.group.name,
              subtitle: g.group.lastMessagePreview ?? '',
              active: widget.state.activeGroup?.group.id == g.group.id,
              onTap: () { _clearDrawerMenus(); widget.onToggleDrawer(false); widget.onOpenGroupChat?.call(g.group.id); },
            ));
      }
    }
    if (bots.isNotEmpty) {
      botRows.add(() => _buildSectionHeader(p: p, icon: 'bot', label: 'Bot', collapsed: false, onToggle: () {}));
      for (final b in bots) {
        botRows.add(() => rowShell(
              leading: ZiBotAvatar(spec: b.resolvedAvatar, size: 38, isCoordinator: widget.state.groups.any((g) => g.group.coordinator.key == b.key), busy: b.busy, haloColor: p.surfaceElevated),
              title: b.label,
              subtitle: b.hasError ? '运行异常' : b.busy ? (b.activity?.trim().isNotEmpty == true ? b.activity!.trim() : '正在运行…') : ((b.lastTopic ?? '').trim().isNotEmpty ? b.lastTopic!.trim() : (b.sessionCount > 0 ? '${b.sessionCount} 个话题' : (b.tagline?.trim().isNotEmpty == true ? b.tagline!.trim() : b.scope))),
              active: widget.state.activeBotScope == b.scope && widget.state.activeBotName == b.name,
              onTap: () { _clearDrawerMenus(); widget.onToggleDrawer(false); widget.onOpenBotChat?.call(b.scope, b.name); },
              trailing: b.hasError ? const ZiMobileIcon('alert', size: 14, color: Color(0xFFEF4444)) : b.busy ? ZiRadialSpinner(animation: _drawerSpin, size: 13.5, color: p.brand) : null,
            ));
      }
    }
    return ListView.builder(
      padding: const EdgeInsets.fromLTRB(12, 4, 12, 24),
      itemCount: botRows.length,
      itemBuilder: (_, i) => botRows[i](),
    );
  }

  Widget _buildDrawerFooter(ZiMobilePalette p) {
    final archivedCount = widget.state.archivedSessions.length;
    Widget btn(String icon, String label, int badge, VoidCallback onTap) => ZiSpringTap(
          onTap: onTap,
          child: ZiLiquidGlass(
            palette: p,
            scope: GlassScope.panel,
            flat: true,
            borderRadius: BorderRadius.circular(12),
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 7),
            child: Row(mainAxisAlignment: MainAxisAlignment.center, children: [
              ZiMobileIcon(icon, size: 15, color: p.fgSecondary),
              const SizedBox(width: 6),
              Text(label, style: TextStyle(fontSize: 12.5, fontWeight: FontWeight.w600, color: p.fg)),
              if (badge > 0) ...[
                const SizedBox(width: 6),
                Container(
                  padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1),
                  decoration: BoxDecoration(color: p.brandSoft, borderRadius: BorderRadius.circular(999)),
                  child: Text('$badge', style: TextStyle(fontSize: 10.5, fontWeight: FontWeight.w700, color: p.brand)),
                ),
              ],
            ]),
          ),
        );
    return Container(
      padding: const EdgeInsets.fromLTRB(14, 8, 14, 10),
      decoration: BoxDecoration(border: Border(top: BorderSide(color: p.borderSubtle, width: 0.5))),
      child: Row(children: [
        Expanded(child: btn('archive', '归档', archivedCount, () { _clearDrawerMenus(); widget.onOpenSettingsSection?.call('archived'); })),
        const SizedBox(width: 8),
        Expanded(child: btn('settings', '连接', 0, () { _clearDrawerMenus(); widget.onOpenSettingsSection?.call('connection'); })),
      ]),
    );
  }

  /// 会话行（桌面端同款单行）：状态图标 + 标题省略 + 右侧相对时间/待答点 + 菜单。
  /// 项目名不再逐行展示（分组标题已说明），避免标题行+项目行+时间行三行膨胀。
  Widget _buildSessionTile(_DrawerSessionItem item, ZiMobilePalette p) {
    final open = item.open, saved = item.saved;
    final active = open != null && open.sessionId == widget.state.activeSessionId;
    final liveView = open != null ? widget.state.sessions[open.sessionId] : null;
    final busy = open != null && (liveView?.busy == true || open.busy);
    final hasError = open != null && (liveView?.error?.trim().isNotEmpty ?? false);
    final rel = ziRelativeTimeLabel(item.updatedMs);
    final hasPending = liveView?.pendingQuestion != null;

    void submitRename(String v) {
      _mutate(() => _renamingSessionId = null);
      if (open != null) {
        unawaited(widget.onRenameSession?.call(open.sessionId, v));
      } else if (saved != null) {
        unawaited(widget.onRenameSavedSession?.call(saved, v));
      }
    }

    if (_renamingSessionId == item.idKey) {
      return Padding(
        padding: const EdgeInsets.only(bottom: 6),
        child: ZiLiquidGlass(
          palette: p,
          scope: GlassScope.panel,
          flat: true,
          borderRadius: BorderRadius.circular(13),
          padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 7),
          edgeColorOverride: p.brandRing,
          child: Row(children: [
          Expanded(child: ZiMobileEditableField(palette: p, controller: _renameCtrl, focusNode: _renameFocus, style: TextStyle(fontSize: 13.4, color: p.fg), onSubmitted: submitRename)),
          ZiSpringTap(onTap: () => submitRename(_renameCtrl.text), child: Padding(padding: const EdgeInsets.all(5), child: ZiMobileIcon('check', size: 15, color: p.brand))),
          ZiSpringTap(onTap: () => _mutate(() => _renamingSessionId = null), child: Padding(padding: const EdgeInsets.all(5), child: ZiMobileIcon('close', size: 14, color: p.fgMuted))),
        ]),
        ),
      );
    }

    // 左侧状态图标下移 3px 与标题字形中心对齐（行高由右侧菜单按钮撑起，图标居中时视觉偏高）。
    final leadingIcon = Padding(
      padding: const EdgeInsets.only(top: 3),
      child: busy
          ? ZiRadialSpinner(animation: _drawerSpin, size: 13.5, color: p.brand)
          : hasError
          ? const ZiMobileIcon('alert', size: 13.5, color: Color(0xFFEF4444))
          : ZiMobileIcon('chat', size: 13.5, color: active ? p.fg : p.fgMuted),
    );

    return ZiSpringTap(
      onTap: () {
        _clearDrawerMenus();
        if (open != null) {
          widget.onSelectSession(open.sessionId);
        } else if (saved != null) {
          widget.onOpenSavedSession?.call(saved);
        }
      },
      pressDelta: 0.02,
      child: Padding(
        padding: const EdgeInsets.only(bottom: 6),
        child: ZiLiquidGlass(
          palette: p,
          scope: GlassScope.panel,
          flat: true,
          borderRadius: BorderRadius.circular(13),
          padding: const EdgeInsets.fromLTRB(12, 8, 6, 8),
          backgroundOverride: active ? p.brandSoft : null,
          edgeColorOverride: active ? p.brandRing : null,
          child: Row(children: [
          leadingIcon,
          const SizedBox(width: 9),
          Expanded(
            child: Text(item.title.isNotEmpty ? item.title : '新会话', maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(fontSize: 13.5, fontWeight: active ? FontWeight.w700 : FontWeight.w600, color: item.isOpen ? p.fg : p.fgSecondary)),
          ),
          if (hasPending) ...[
            Container(width: 8, height: 8, decoration: BoxDecoration(color: p.brand, shape: BoxShape.circle)),
            const SizedBox(width: 6),
          ],
          if (item.isPinned) ...[
            ZiMobileIcon('pin', size: 11, color: p.brand),
            const SizedBox(width: 5),
          ],
          if (rel.isNotEmpty) ...[
            Text(rel, maxLines: 1, style: TextStyle(fontSize: 11, color: p.fgMuted)),
            const SizedBox(width: 6),
          ],
          Builder(
            builder: (btnCtx) => ZiMobileMoreMenuButton(
              open: _sessionMenuId == item.idKey,
              palette: p,
              size: 26,
              iconSize: 14.5,
              onTap: () => _openAnchoredSessionMenu(item, btnCtx),
            ),
          ),
          ]),
          ),
        ),
      );
  }
}
