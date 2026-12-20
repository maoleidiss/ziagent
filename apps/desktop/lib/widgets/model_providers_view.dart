import 'dart:async';

import 'package:flutter/widgets.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:ziagent_ui_core/ziagent_ui_core.dart';

import '../l10n/strings.g.dart';
import '../protocol/models.dart';
import '../state/workbench_state.dart';
import '../theme/design_tokens.g.dart';
import '../theme/icons.g.dart';
import '../theme/zi_theme.dart';
import 'model_providers_parts.dart';
import 'zi_controls.dart';

/// 1:1 Open Design「设置 → 模型 → 模型供应商与模型管理」主从工作台：
/// 左侧供应商导航轨 + 右侧详情区（连接参数与协议、端点预览、/models 拉取候选池与筛选、已配置模型列表及行内参数/单价编辑）。
/// 获取模型大弹窗：居中展示服务端拉取到的全部候选模型，勾选后批量添加；
/// 已添加模型以「已添加」锁定行呈现，页面下方「已配置模型」区承接后续逐项调节。
class _FetchedModelsDialog extends ConsumerStatefulWidget {
  const _FetchedModelsDialog({required this.providerId, required this.palette, required this.lang});

  final String providerId;
  final ZiDesignPalette palette;
  final String lang;

  @override
  ConsumerState<_FetchedModelsDialog> createState() => _FetchedModelsDialogState();
}

class _FetchedModelsDialogState extends ConsumerState<_FetchedModelsDialog> {
  final _searchCtrl = TextEditingController();
  final _searchFocus = FocusNode();
  String _query = '';
  final Set<String> _selected = {};
  bool _adding = false;

  @override
  void dispose() {
    _searchCtrl.dispose();
    _searchFocus.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final p = widget.palette;
    final en = widget.lang == 'en';
    final providers = ref.watch(workbenchProvider.select((w) => w.adminProviders));
    ModelProviderAdminView? prov;
    for (final item in providers) {
      if (item.id == widget.providerId) prov = item;
    }
    final fetched = prov?.fetchedModels ?? const <String>[];
    final addedIds = <String>{if (prov != null) for (final m in prov.models) m.requestId};
    final q = _query.trim().toLowerCase();
    final filtered = q.isEmpty ? fetched : fetched.where((id) => id.toLowerCase().contains(q)).toList();
    final selectedVisible = _selected.where((id) => !addedIds.contains(id)).length;
    final winW = MediaQuery.sizeOf(context).width;
    return ZiGlassCard(
      palette: p,
      useGradient: true,
      padding: const EdgeInsets.fromLTRB(20, 18, 20, 16),
      child: SizedBox(
        width: winW.clamp(320.0, 720.0),
        height: 560,
          child: Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
            Row(children: [
              Expanded(child: Text(ZiStrings.tr(widget.lang, 'models.provider.fetchedTitle'), style: TextStyle(fontSize: 15, fontWeight: FontWeight.w600, color: p.ink))),
              Text(ZiStrings.tr(widget.lang, 'models.provider.fetchedCount', {'selected': selectedVisible, 'total': fetched.length}), style: TextStyle(fontSize: 12, color: p.muted)),
            ]),
            const SizedBox(height: 12),
            ZiTextFieldBox(
              controller: _searchCtrl,
              focusNode: _searchFocus,
              palette: p,
              placeholder: ZiStrings.tr(widget.lang, 'models.provider.fetchedFilter'),
              onChanged: (v) => setState(() => _query = v),
            ),
            const SizedBox(height: 10),
            Expanded(
              child: fetched.isEmpty
                  ? Center(child: Text(ZiStrings.tr(widget.lang, 'models.provider.fetchedEmptyHint'), style: TextStyle(fontSize: 12.5, color: p.muted, height: 1.5)))
                  : filtered.isEmpty
                      ? Center(child: Text(ZiStrings.tr(widget.lang, 'models.provider.fetchedNoMatch', {'query': _query}), style: TextStyle(fontSize: 12.5, color: p.muted)))
                      : ListView.builder(
                          itemCount: filtered.length,
                          itemBuilder: (context, index) {
                            final id = filtered[index];
                            final isAdded = addedIds.contains(id);
                            final isSelected = isAdded || _selected.contains(id);
                            return GestureDetector(behavior: HitTestBehavior.opaque,
                              onTap: isAdded
                                  ? null
                                  : () => setState(() {
                                      if (_selected.contains(id)) {
                                        _selected.remove(id);
                                      } else {
                                        _selected.add(id);
                                      }
                                    }),
                              child: Padding(
                                padding: const EdgeInsets.symmetric(vertical: 7, horizontal: 4),
                                child: Row(children: [
                                  Container(
                                    width: 20,
                                    height: 20,
                                    decoration: BoxDecoration(
                                      color: isSelected ? p.brand : p.surface,
                                      borderRadius: BorderRadius.circular(6),
                                      border: Border.all(color: isSelected ? p.brand : p.line, width: 1.2),
                                    ),
                                    child: isSelected ? const ZiIcon('check', size: 12, color: Color(0xFFFFFFFF)) : null,
                                  ),
                                  const SizedBox(width: 12),
                                  Expanded(child: Text(id, style: TextStyle(fontSize: 13, color: isAdded ? p.muted : p.ink))),
                                  if (isAdded)
                                    Text(en ? 'Added' : '已添加', style: TextStyle(fontSize: 11.5, fontWeight: FontWeight.w500, color: p.brand)),
                                ]),
                              ),
                            );
                          },
                        ),
            ),
            const SizedBox(height: 12),
            Row(children: [
              ZiButton(label: en ? 'Cancel' : '取消', palette: p, onTap: () => Navigator.of(context).pop()),
              const Spacer(),
              ZiButton(label: ZiStrings.tr(widget.lang, 'models.provider.fetchedAddAll'), variant: ZiButtonVariant.secondary, palette: p, onTap: _adding ? null : () => setState(() => _selected.addAll(fetched.where((id) => !addedIds.contains(id))))),
              const SizedBox(width: 8),
              ZiButton(label: _adding ? (en ? 'Adding…' : '添加中…') : "${en ? 'Add selected' : '添加已选'} ($selectedVisible)", variant: ZiButtonVariant.primary, palette: p, enabled: selectedVisible > 0 && !_adding, onTap: selectedVisible == 0 || _adding
                  ? null
                  : () async {
                      setState(() => _adding = true);
                      final notifier = ref.read(workbenchProvider.notifier);
                      await notifier.addFetchedModels(providerId: widget.providerId, requestIds: _selected.where((id) => !addedIds.contains(id)).toList());
                      if (context.mounted) Navigator.of(context).pop();
                    }),
            ]),
          ]),
        ),
    );
  }
}

class ZiModelProvidersView extends ConsumerStatefulWidget {
  const ZiModelProvidersView({super.key, required this.palette, required this.lang, this.startAdding = false});
  final bool startAdding;

  final ZiDesignPalette palette;
  final String lang;

  @override
  ConsumerState<ZiModelProvidersView> createState() => _ZiModelProvidersViewState();
}

class _ZiModelProvidersViewState extends ConsumerState<ZiModelProvidersView> {
  String? _openProviderId;
  String? _syncedProviderId;
  String? _syncedBaseUrl;
  String? _syncedName;
  ZiModelProtocol? _syncedProtocol;
  late bool _addingProvider = widget.startAdding;

  final _newNameCtrl = TextEditingController();
  final _newNameFocus = FocusNode();
  final _newUrlCtrl = TextEditingController();
  final _newUrlFocus = FocusNode();
  final _newKeyCtrl = TextEditingController();
  final _newKeyFocus = FocusNode();
  ZiModelProtocol _newProtocol = ZiModelProtocol.openaiChat;
  bool _newProtocolManual = false;
  bool _newProtocolAuto = true;
  bool _newDetectingProtocol = false;
  String _newProtocolHint = '';
  bool _newRevealKey = false;
  bool _newErrName = false;
  bool _newErrUrl = false;
  String _newErrMsg = '';

  final _editNameCtrl = TextEditingController();
  final _editNameFocus = FocusNode();
  final _editUrlCtrl = TextEditingController();
  final _editUrlFocus = FocusNode();
  final _editKeyCtrl = TextEditingController();
  final _editKeyFocus = FocusNode();
  ZiModelProtocol _editProtocol = ZiModelProtocol.openaiChat;
  bool _editProtocolManual = false;
  bool _editProtocolAuto = false;
  bool _editDetectingProtocol = false;
  String _editProtocolHint = '';
  bool _editRevealKey = false;
  String _editErrMsg = '';
  String? _confirmDeleteProviderId;

  final _fetchedFilterCtrl = TextEditingController();
  final _fetchedFilterFocus = FocusNode();
  final Map<String, String> _fetchedFilters = {};

  String? _manualAddProviderId;
  final _manualDisplayCtrl = TextEditingController();
  final _manualDisplayFocus = FocusNode();
  final _manualReqCtrl = TextEditingController();
  final _manualReqFocus = FocusNode();
  final _manualCtxCtrl = TextEditingController();
  final _manualCtxFocus = FocusNode();
  final _manualOutCtrl = TextEditingController();
  final _manualOutFocus = FocusNode();
  bool? _manualImg, _manualAud, _manualVid, _manualPdf;
  String _manualErrMsg = '';
  bool _manualErrReq = false;

  String? _editingModelKey;
  final _itemDisplayCtrl = TextEditingController();
  final _itemDisplayFocus = FocusNode();
  final _itemReqCtrl = TextEditingController();
  final _itemReqFocus = FocusNode();
  final _itemCtxCtrl = TextEditingController();
  final _itemCtxFocus = FocusNode();
  final _itemOutCtrl = TextEditingController();
  final _itemOutFocus = FocusNode();
  bool? _itemImg, _itemAud, _itemVid, _itemPdf;
  bool _syncingModelsDev = false;
  String _itemErrMsg = '';
  bool _itemErrReq = false;

  @override
  void dispose() {
    for (final c in [
      _newNameCtrl, _newUrlCtrl, _newKeyCtrl,
      _editNameCtrl, _editUrlCtrl, _editKeyCtrl,
      _fetchedFilterCtrl,
      _manualDisplayCtrl, _manualReqCtrl, _manualCtxCtrl, _manualOutCtrl,
      _itemDisplayCtrl, _itemReqCtrl, _itemCtxCtrl, _itemOutCtrl,
    ]) {
      c.dispose();
    }
    for (final f in [
      _newNameFocus, _newUrlFocus, _newKeyFocus,
      _editNameFocus, _editUrlFocus, _editKeyFocus,
      _fetchedFilterFocus,
      _manualDisplayFocus, _manualReqFocus, _manualCtxFocus, _manualOutFocus,
      _itemDisplayFocus, _itemReqFocus, _itemCtxFocus, _itemOutFocus,
    ]) {
      f.dispose();
    }
    super.dispose();
  }

  List<ModelProviderAdminView> _resolveProviders(WorkbenchState wb) {
    if (wb.adminLoaded) return wb.adminProviders;
    final s = wb.activeSession;
    final catalog = wb.effectiveCatalogFor(s);
    final rawProviders = wb.effectiveProvidersFor(s);
    final grouped = <String, List<AdminModelItemView>>{};
    final meta = <String, ProviderCatalogEntry>{
      for (final prov in rawProviders)
        if (prov.id.isNotEmpty) prov.id: prov,
    };
    for (final m in catalog) {
      final pid = m.provider.isNotEmpty ? m.provider : 'default';
      meta.putIfAbsent(pid, () => ProviderCatalogEntry(id: pid, name: pid, protocol: m.protocol, baseUrl: m.baseUrl));
      final shortId = ziShortModelId(m.id);
      final reqId = m.requestId.trim().isNotEmpty ? m.requestId.trim() : shortId;
      final explicitDisplay = m.displayName.trim().isNotEmpty
          ? m.displayName.trim()
          : (m.name.trim().isNotEmpty && m.name.trim() != reqId ? m.name.trim() : null);
      grouped.putIfAbsent(pid, () => []).add(AdminModelItemView(
            id: shortId,
            providerId: pid,
            requestId: reqId,
            displayName: explicitDisplay,
            contextLength: m.contextWindow,
            maxOutputTokens: m.maxOutputTokens,
          ));
    }
    return [
      for (final entry in meta.entries)
        ModelProviderAdminView(
          id: entry.key,
          name: entry.value.displayName,
          baseUrl: entry.value.baseUrl,
          protocol: ZiModelProtocol.fromWire(entry.value.protocol),
          hasApiKey: entry.value.hasApiKey,
          apiKeySource: entry.value.apiKeySource,
          enabled: entry.value.enabled,
          models: grouped[entry.key] ?? const [],
        ),
    ];
  }

  void _syncEditControllers(ModelProviderAdminView? active) {
    if (active == null) {
      _syncedProviderId = null;
      return;
    }
    final changedProvider = _syncedProviderId != active.id;
    final backendUpdated =
        _syncedName != active.name || _syncedBaseUrl != active.baseUrl || _syncedProtocol != active.protocol;
    if (!changedProvider && !backendUpdated) {
      // 保存后控制器被清空/仅改密钥时：后端已回填完整密钥且输入框为空则补回， reveal 可见。
      if (_editKeyCtrl.text.isEmpty && (active.apiKey ?? '').isNotEmpty) {
        _editKeyCtrl.text = active.apiKey!;
      }
      return;
    }

    _syncedProviderId = active.id;
    _syncedName = active.name;
    _syncedBaseUrl = active.baseUrl;
    _syncedProtocol = active.protocol;
    if (changedProvider || !_editNameFocus.hasFocus) _editNameCtrl.text = active.name;
    if (changedProvider || !_editUrlFocus.hasFocus) _editUrlCtrl.text = active.baseUrl;
    if (changedProvider) {
      _editKeyCtrl.text = active.apiKey ?? '';
      _editProtocol = active.protocol;
      _editProtocolManual = false;
      _editProtocolAuto = false;
      _editDetectingProtocol = false;
      _editProtocolHint = '';
      _editRevealKey = false;
      _editErrMsg = '';
      _fetchedFilterCtrl.text = _fetchedFilters[active.id] ?? '';
    } else {
      _editProtocol = active.protocol;
    }
  }

  void _selectProvider(String id, List<ModelProviderAdminView> providers) {
    final target = providers.cast<ModelProviderAdminView?>().firstWhere((p) => p?.id == id, orElse: () => null);
    setState(() {
      _addingProvider = false;
      _openProviderId = id;
      _confirmDeleteProviderId = null;
      _editingModelKey = null;
      _manualAddProviderId = null;
      _itemErrMsg = '';
      _manualErrMsg = '';
      _editErrMsg = '';
      if (target != null) _syncEditControllers(target);
    });
  }

  void _openAddProvider() {
    setState(() {
      _addingProvider = true;
      _confirmDeleteProviderId = null;
      _editingModelKey = null;
      _manualAddProviderId = null;
      _newErrName = false;
      _newErrUrl = false;
      _newErrMsg = '';
      _newProtocol = ZiModelProtocol.openaiChat;
      _newProtocolManual = false;
      _newProtocolAuto = true;
      _newDetectingProtocol = false;
      _newProtocolHint = '';
      _newRevealKey = false;
    });
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _newNameFocus.requestFocus();
    });
  }

  String _formatAutoMatchedHint(String lang, DetectProviderProtocolResultView res, ZiModelProtocol picked) {
    final supported = res.supportedProtocols;
    if (supported.length > 1) {
      final sep = lang == 'en' ? ', ' : '、';
      return ZiStrings.tr(lang, 'models.provider.protocolAutoMatchedMulti', {
        'all': supported.map((e) => e.label).join(sep),
        'picked': picked.label,
      });
    }
    return ZiStrings.tr(lang, 'models.provider.protocolAutoMatchedSingle', {'proto': picked.label});
  }

  Future<ZiModelProtocol?> _autoMatchNewProtocol(WorkbenchNotifier notifier, {bool showToast = true}) async {
    final lang = widget.lang;
    final baseUrl = _newUrlCtrl.text.trim();
    if (baseUrl.isEmpty) {
      setState(() {
        _newProtocolAuto = true;
        _newErrUrl = true;
        _newErrMsg = ZiStrings.tr(lang, 'models.provider.protocolAutoNeedUrl');
      });
      _newUrlFocus.requestFocus();
      return null;
    }
    setState(() {
      _newDetectingProtocol = true;
      _newErrUrl = false;
      _newErrMsg = '';
    });
    final res = await notifier.detectProviderProtocol(
      baseUrl: baseUrl,
      apiKey: _newKeyCtrl.text.trim(),
    );
    if (!mounted) return null;
    if (res.ok && res.recommendedProtocol != null) {
      final picked = res.recommendedProtocol!;
      setState(() {
        _newDetectingProtocol = false;
        _newProtocol = picked;
        _newProtocolAuto = false;
        _newProtocolManual = true;
        _newProtocolHint = _formatAutoMatchedHint(lang, res, picked);
        _newErrMsg = '';
      });
      if (showToast) {
        notifier.showToast(ZiStrings.tr(lang, 'models.provider.protocolAutoToast', {'proto': picked.label}));
      }
      return picked;
    }
    setState(() {
      _newDetectingProtocol = false;
      _newProtocolAuto = true;
      _newProtocolHint = '';
      _newErrMsg = res.error ?? ZiStrings.tr(lang, 'models.provider.protocolAutoNeedUrl');
    });
    return null;
  }

  Future<ZiModelProtocol?> _autoMatchEditProtocol(
    WorkbenchNotifier notifier,
    ModelProviderAdminView prov, {
    bool showToast = true,
  }) async {
    final lang = widget.lang;
    final baseUrl = _editUrlCtrl.text.trim();
    if (baseUrl.isEmpty) {
      setState(() {
        _editProtocolAuto = true;
        _editErrMsg = ZiStrings.tr(lang, 'models.provider.protocolAutoNeedUrl');
      });
      _editUrlFocus.requestFocus();
      return null;
    }
    setState(() {
      _editDetectingProtocol = true;
      _editErrMsg = '';
    });
    final res = await notifier.detectProviderProtocol(
      providerId: prov.id,
      baseUrl: baseUrl,
      apiKey: _editKeyCtrl.text.trim(),
    );
    if (!mounted) return null;
    if (res.ok && res.recommendedProtocol != null) {
      final picked = res.recommendedProtocol!;
      setState(() {
        _editDetectingProtocol = false;
        _editProtocol = picked;
        _editProtocolAuto = false;
        _editProtocolManual = true;
        _editProtocolHint = _formatAutoMatchedHint(lang, res, picked);
        _editErrMsg = '';
      });
      if (showToast) {
        notifier.showToast(ZiStrings.tr(lang, 'models.provider.protocolAutoToast', {'proto': picked.label}));
      }
      return picked;
    }
    setState(() {
      _editDetectingProtocol = false;
      _editProtocolAuto = true;
      _editProtocolHint = '';
      _editErrMsg = res.error ?? ZiStrings.tr(lang, 'models.provider.protocolAutoNeedUrl');
    });
    return null;
  }

  Future<void> _submitCreateProvider(WorkbenchNotifier notifier, {required bool fetchAfter}) async {
    final lang = widget.lang;
    final name = _newNameCtrl.text.trim();
    final baseUrl = _newUrlCtrl.text.trim();
    final apiKey = _newKeyCtrl.text.trim();
    if (name.isEmpty || baseUrl.isEmpty) {
      setState(() {
        _newErrName = name.isEmpty;
        _newErrUrl = baseUrl.isEmpty;
        _newErrMsg = ZiStrings.tr(lang, 'models.provider.needUrlToast');
      });
      return;
    }
    setState(() {
      _newErrName = false;
      _newErrUrl = false;
      _newErrMsg = '';
    });
    var chosenProtocol = _newProtocol;
    if (_newProtocolAuto && ref.read(workbenchProvider).connected) {
      final matched = await _autoMatchNewProtocol(notifier, showToast: false);
      if (!mounted || matched == null) return;
      chosenProtocol = matched;
    }
    final createdId = await notifier.saveModelProvider(
      name: name,
      baseUrl: baseUrl,
      protocol: chosenProtocol,
      apiKey: apiKey.isNotEmpty ? apiKey : null,
      silentToast: fetchAfter,
    );
    if (!mounted || createdId == null) return;
    _newNameCtrl.clear();
    _newUrlCtrl.clear();
    _newKeyCtrl.clear();
    setState(() {
      _addingProvider = false;
      _openProviderId = createdId;
      _syncedProviderId = null;
      _newProtocol = ZiModelProtocol.openaiChat;
      _newProtocolManual = false;
      _newProtocolAuto = true;
      _newDetectingProtocol = false;
      _newProtocolHint = '';
      _newRevealKey = false;
    });
    if (fetchAfter) {
      unawaited(notifier.fetchProviderModels(providerId: createdId, providerName: name));
    }
  }

  ({String name, String baseUrl, String keyDraft})? _readEditConnDraft() {
    final name = _editNameCtrl.text.trim();
    final baseUrl = _editUrlCtrl.text.trim();
    final keyDraft = _editKeyCtrl.text.trim();
    if (name.isEmpty || baseUrl.isEmpty) {
      setState(() => _editErrMsg = ZiStrings.tr(widget.lang, 'models.provider.needUrlToast'));
      return null;
    }
    setState(() => _editErrMsg = '');
    return (name: name, baseUrl: baseUrl, keyDraft: keyDraft);
  }

  Future<void> _saveProviderConn(WorkbenchNotifier notifier, ModelProviderAdminView p) async {
    final draft = _readEditConnDraft();
    if (draft == null) return;
    var chosenProtocol = _editProtocol;
    if (_editProtocolAuto && ref.read(workbenchProvider).connected) {
      final matched = await _autoMatchEditProtocol(notifier, p, showToast: false);
      if (!mounted || matched == null) return;
      chosenProtocol = matched;
    }
    final okId = await notifier.saveModelProvider(
      id: p.id,
      name: draft.name,
      baseUrl: draft.baseUrl,
      protocol: chosenProtocol,
      apiKey: draft.keyDraft.isNotEmpty ? draft.keyDraft : null,
    );
    if (!mounted || okId == null) return;
    _editKeyCtrl.clear();
    setState(() => _editRevealKey = false);
  }

  Future<void> _fetchModelsForProvider(WorkbenchNotifier notifier, ModelProviderAdminView p) async {
    final draft = _readEditConnDraft();
    if (draft == null) return;
    var chosenProtocol = _editProtocol;
    if (_editProtocolAuto && ref.read(workbenchProvider).connected) {
      final matched = await _autoMatchEditProtocol(notifier, p, showToast: false);
      if (!mounted || matched == null) return;
      chosenProtocol = matched;
    }
    final res = await notifier.fetchProviderModels(
      providerId: p.id,
      providerName: draft.name,
      name: draft.name,
      baseUrl: draft.baseUrl,
      protocol: chosenProtocol,
      apiKey: draft.keyDraft.isNotEmpty ? draft.keyDraft : null,
    );
    if (!mounted || res == null) return;
    if (draft.keyDraft.isNotEmpty) {
      _editKeyCtrl.text = draft.keyDraft;
      setState(() => _editRevealKey = false);
    }
  }

  void _openModelEditor(String provId, AdminModelItemView m) {
    final editorKey = '$provId::${m.id}';
    if (_editingModelKey == editorKey) {
      setState(() {
        _editingModelKey = null;
        _itemErrMsg = '';
        _itemErrReq = false;
      });
      return;
    }
    _itemDisplayCtrl.text = m.displayName ?? '';
    _itemReqCtrl.text = m.requestId;
    _itemCtxCtrl.text = m.contextLength?.toString() ?? '';
    _itemOutCtrl.text = m.maxOutputTokens?.toString() ?? '';
    _itemImg = m.imageInput;
    _itemAud = m.audioInput;
    _itemVid = m.videoInput;
    _itemPdf = m.pdfInput;
    setState(() {
      _editingModelKey = editorKey;
      _itemErrMsg = '';
      _itemErrReq = false;
    });
  }

  Future<void> _saveModelEditor(WorkbenchNotifier notifier, String provId, String modelId, {bool resetOverrides = false}) async {
    final lang = widget.lang;
    final reqId = _itemReqCtrl.text.trim();
    if (reqId.isEmpty) {
      setState(() {
        _itemErrReq = true;
        _itemErrMsg = ZiStrings.tr(lang, 'models.item.needIdsToast');
      });
      _itemReqFocus.requestFocus();
      return;
    }
    final ctxParsed = ziParseTokenLengthInput(_itemCtxCtrl.text);
    final outParsed = ziParseTokenLengthInput(_itemOutCtrl.text);
    if (!ctxParsed.valid || !outParsed.valid) {
      setState(() {
        _itemErrReq = false;
        _itemErrMsg = ZiStrings.tr(lang, 'models.item.invalidNumber');
      });
      return;
    }
    setState(() {
      _itemErrReq = false;
      _itemErrMsg = '';
    });
    final ok = await notifier.upsertProviderModel(
      providerId: provId,
      modelId: modelId,
      requestId: reqId,
      displayName: _itemDisplayCtrl.text.trim(),
      contextLength: resetOverrides ? null : ctxParsed.value,
      maxOutputTokens: resetOverrides ? null : outParsed.value,
      imageInput: resetOverrides ? null : _itemImg,
      audioInput: resetOverrides ? null : _itemAud,
      videoInput: resetOverrides ? null : _itemVid,
      pdfInput: resetOverrides ? null : _itemPdf,
      resetOverrides: resetOverrides,
      isEdit: true,
    );
    if (mounted && ok) setState(() => _editingModelKey = null);
  }

  void _toggleManualAdd(String provId) {
    if (_manualAddProviderId == provId) {
      setState(() {
        _manualAddProviderId = null;
        _manualErrMsg = '';
        _manualErrReq = false;
      });
      return;
    }
    _manualDisplayCtrl.clear();
    _manualReqCtrl.clear();
    _manualCtxCtrl.clear();
    _manualOutCtrl.clear();
    _manualImg = null;
    _manualAud = null;
    _manualVid = null;
    _manualPdf = null;
    setState(() {
      _manualAddProviderId = provId;
      _manualErrMsg = '';
      _manualErrReq = false;
    });
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _manualReqFocus.requestFocus();
    });
  }

  Future<void> _submitManualAdd(WorkbenchNotifier notifier, String provId) async {
    final lang = widget.lang;
    final reqId = _manualReqCtrl.text.trim();
    if (reqId.isEmpty) {
      setState(() {
        _manualErrReq = true;
        _manualErrMsg = ZiStrings.tr(lang, 'models.item.needIdsToast');
      });
      _manualReqFocus.requestFocus();
      return;
    }
    final ctxParsed = ziParseTokenLengthInput(_manualCtxCtrl.text);
    final outParsed = ziParseTokenLengthInput(_manualOutCtrl.text);
    if (!ctxParsed.valid || !outParsed.valid) {
      setState(() {
        _manualErrReq = false;
        _manualErrMsg = ZiStrings.tr(lang, 'models.item.invalidNumber');
      });
      return;
    }
    setState(() {
      _manualErrReq = false;
      _manualErrMsg = '';
    });
    final ok = await notifier.upsertProviderModel(
      providerId: provId,
      requestId: reqId,
      displayName: _manualDisplayCtrl.text.trim(),
      contextLength: ctxParsed.value,
      maxOutputTokens: outParsed.value,
      imageInput: _manualImg,
      audioInput: _manualAud,
      videoInput: _manualVid,
      pdfInput: _manualPdf,
    );
    if (mounted && ok) setState(() => _manualAddProviderId = null);
  }

  static ModelPricingRuleView? _matchPricing(List<ModelPricingRuleView> rules, AdminModelItemView m) {
    final shortId = ziShortModelId(m.id).toLowerCase();
    final reqId = m.requestId.toLowerCase();
    final prov = m.providerId.toLowerCase();
    for (final r in rules) {
      if (r.provider != null && r.provider!.isNotEmpty && r.provider!.toLowerCase() != prov) continue;
      final pat = r.pattern.toLowerCase();
      if (pat == shortId || pat == reqId) return r;
      if (pat.endsWith('*')) {
        final pfx = pat.substring(0, pat.length - 1);
        if (shortId.startsWith(pfx) || reqId.startsWith(pfx)) return r;
      }
    }
    return null;
  }

  @override
  Widget build(BuildContext context) {
    ref.watch(workbenchProvider.select((s) => (
          s.adminProviders,
          s.adminLoaded,
          s.adminLoading,
          s.adminModelsDevCount,
          s.adminModelsDevCached,
          s.fetchingProviderIds,
          s.modelCatalogRevision,
          s.defaultModel,
          s.connected,
          s.activeSession?.model,
          s.activeSession?.modelReference,
          s.pricingRules,
        )));
    final wb = ref.read(workbenchProvider);
    final notifier = ref.read(workbenchProvider.notifier);
    final p = widget.palette;
    final lang = widget.lang;

    final providers = _resolveProviders(wb);
    final totalModels = providers.fold<int>(0, (acc, prov) => acc + prov.models.length);
    final knownModels = [for (final prov in providers) for (final m in prov.models) ziShortModelId(m.id)];
    final effectiveModel = wb.effectiveModelFor(wb.activeSession);

    ModelProviderAdminView? activeProvider;
    if (!_addingProvider && providers.isNotEmpty) {
      activeProvider = providers.cast<ModelProviderAdminView?>().firstWhere(
            (pr) => pr?.id == _openProviderId,
            orElse: () => providers.first,
          );
      if (activeProvider != null && _openProviderId != activeProvider.id) {
        _openProviderId = activeProvider.id;
      }
      _syncEditControllers(activeProvider);
    } else if (_addingProvider && providers.isEmpty) {
      _syncEditControllers(null);
    }

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Row(
          children: [
            Expanded(
              child: Wrap(
                spacing: 8,
                runSpacing: 4,
                crossAxisAlignment: WrapCrossAlignment.center,
                children: [
                  ZiHopNumber(
                    prefix: '${ZiStrings.tr(lang, 'models.group.providers')} (',
                    text: '${providers.length}',
                    suffix: ')',
                    style: TextStyle(fontSize: 13.5, fontWeight: FontWeight.w600, color: p.ink),
                  ),
                  if (wb.adminModelsDevCount > 0)
                    ZiBadge(
                      label: lang == 'en'
                          ? 'models.dev · ${wb.adminModelsDevCount}${wb.adminModelsDevCached ? ' (synced)' : ''}'
                          : 'models.dev · ${wb.adminModelsDevCount}${wb.adminModelsDevCached ? ' (已同步)' : ' (内置)'}',
                      color: p.muted,
                      backgroundColor: p.ink.withValues(alpha: p.isDark ? 0.10 : 0.06),
                      fontSize: 10.2,
                      padding: const EdgeInsets.symmetric(horizontal: 6.5, vertical: 2),
                    ),
                ],
              ),
            ),
            ZiButton(
              label: _syncingModelsDev
                  ? (lang == 'en' ? 'Syncing...' : '同步中...')
                  : (lang == 'en' ? 'Sync models.dev' : '同步模型库'),
              enabled: wb.connected && !_syncingModelsDev,
              fontSize: 11.4,
              padding: const EdgeInsets.symmetric(horizontal: 9.5, vertical: 5.5),
              palette: p,
              onTap: (wb.connected && !_syncingModelsDev)
                  ? () async {
                      setState(() => _syncingModelsDev = true);
                      await notifier.syncModelsDev();
                      if (mounted) setState(() => _syncingModelsDev = false);
                    }
                  : null,
            ),
            const SizedBox(width: 6),
            ZiButton(
              label: lang == 'en' ? 'Set Pricing' : '配置单价',
              icon: 'sliders',
              palette: p,
              onTap: () => ziShowModelPricingDialog(
                context,
                palette: p,
                en: lang == 'en',
                knownModels: knownModels,
                initialPattern: effectiveModel.isNotEmpty ? ziShortModelId(effectiveModel) : '',
                onSave: notifier.upsertModelPricing,
              ),
            ),
          ],
        ),
        const SizedBox(height: 5),
        Text(ZiStrings.tr(lang, 'models.providers.desc'), style: TextStyle(fontSize: 12, color: p.muted, height: 1.55)),
        const SizedBox(height: 12),
        ZiGlassCard(
          palette: p,
          useGradient: true,
          radius: 12,
          child: LayoutBuilder(
            builder: (context, box) {
              final isNarrow = box.maxWidth < 680;
              final compactFields = (isNarrow ? box.maxWidth : (box.maxWidth - 212)) < 450;
              final railBg = p.shell.withValues(alpha: p.isDark ? 0.44 : 0.64);
              final addButton = _buildAddButton(p, enabled: wb.connected, compact: isNarrow);
              final detailKey = _addingProvider ? 'add' : (activeProvider?.id ?? 'empty');
              final detail = ZiCrossfadeEntrance(
                key: ValueKey('prov-detail-$detailKey'),
                offsetY: 4,
                duration: const Duration(milliseconds: 165),
                child: _addingProvider
                    ? _buildAddProviderPane(providers, p, lang, notifier, enabled: wb.connected, compactFields: compactFields)
                    : activeProvider != null
                        ? _buildProviderDetailPane(activeProvider, wb, totalModels, effectiveModel, p, lang, notifier, compactFields: compactFields)
                        : _buildEmptyPane(p, lang, enabled: wb.connected),
              );

              if (isNarrow) {
                return Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  children: [_buildNarrowRail(providers, activeProvider, p, lang, railBg: railBg, addButton: addButton), detail],
                );
              }
              return ConstrainedBox(
                constraints: const BoxConstraints(minHeight: 432),
                child: Stack(
                  children: [
                    Positioned(
                      left: 0,
                      top: 0,
                      bottom: 0,
                      width: 212,
                      child: DecoratedBox(
                        decoration: BoxDecoration(color: railBg, border: Border(right: BorderSide(color: p.line))),
                      ),
                    ),
                    Positioned(
                      left: 10,
                      bottom: 10,
                      width: 192,
                      child: Container(padding: const EdgeInsets.only(top: 8), decoration: ziTopLineDeco(p), child: addButton),
                    ),
                    Row(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        SizedBox(
                          width: 212,
                          child: Padding(
                            padding: const EdgeInsets.fromLTRB(10, 10, 10, 62),
                            child: _buildWideRailList(providers, activeProvider, p, lang),
                          ),
                        ),
                        Expanded(child: detail),
                      ],
                    ),
                  ],
                ),
              );
            },
          ),
        ),
      ],
    );
  }

  Widget _buildAddButton(ZiDesignPalette p, {required bool enabled, required bool compact}) => ZiHoverTap(
        enabled: enabled,
        pressScale: 0.97,
        onTap: enabled ? _openAddProvider : null,
        builder: (_, hovered, _) => AnimatedContainer(
          duration: const Duration(milliseconds: 140),
          height: compact ? 31 : 34,
          decoration: BoxDecoration(
            color: _addingProvider ? p.brandSoft : (hovered ? p.surface.withValues(alpha: 0.72) : p.surface.withValues(alpha: 0.42)),
            borderRadius: BorderRadius.circular(8),
            border: Border.all(color: _addingProvider ? p.brandRing : (hovered ? p.brandRing.withValues(alpha: 0.55) : p.line)),
          ),
          child: Center(child: ZiIcon('plus', size: 15.5, color: _addingProvider ? p.brand : (hovered ? p.ink : p.muted))),
        ),
      );

  Widget _buildNarrowRail(
    List<ModelProviderAdminView> providers,
    ModelProviderAdminView? activeProvider,
    ZiDesignPalette p,
    String lang, {
    required Color railBg,
    required Widget addButton,
  }) =>
      Container(
        padding: const EdgeInsets.all(9),
        decoration: BoxDecoration(color: railBg, border: Border(bottom: BorderSide(color: p.line))),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            if (providers.isEmpty)
              Padding(
                padding: const EdgeInsets.symmetric(vertical: 8),
                child: Text(ZiStrings.tr(lang, 'models.providers.emptyTitle'), textAlign: TextAlign.center, style: TextStyle(fontSize: 11.5, color: p.muted)),
              )
            else
              SingleChildScrollView(
                scrollDirection: Axis.horizontal,
                child: Row(
                  children: [
                    for (var i = 0; i < providers.length; i++) ...[
                      if (i > 0) const SizedBox(width: 6),
                      ConstrainedBox(
                        constraints: const BoxConstraints(maxWidth: 192),
                        child: ZiProviderRailItem(
                          provider: providers[i],
                          selected: !_addingProvider && activeProvider?.id == providers[i].id,
                          palette: p,
                          compact: true,
                          lang: lang,
                          onTap: () => _selectProvider(providers[i].id, providers),
                        ),
                      ),
                    ],
                  ],
                ),
              ),
            const SizedBox(height: 6),
            addButton,
          ],
        ),
      );

  Widget _buildWideRailList(List<ModelProviderAdminView> providers, ModelProviderAdminView? activeProvider, ZiDesignPalette p, String lang) {
    if (providers.isEmpty) {
      return Padding(
        padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 12),
        child: Text(ZiStrings.tr(lang, 'models.providers.emptyTitle'), textAlign: TextAlign.center, style: TextStyle(fontSize: 11.5, color: p.muted)),
      );
    }
    return ConstrainedBox(
      constraints: const BoxConstraints(maxHeight: 368),
      child: SingleChildScrollView(
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            for (var i = 0; i < providers.length; i++) ...[
              if (i > 0) const SizedBox(height: 3),
              ZiProviderRailItem(
                provider: providers[i],
                selected: !_addingProvider && activeProvider?.id == providers[i].id,
                palette: p,
                lang: lang,
                onTap: () => _selectProvider(providers[i].id, providers),
              ),
            ],
          ],
        ),
      ),
    );
  }

  Widget _buildEmptyPane(ZiDesignPalette p, String lang, {required bool enabled}) => Container(
        padding: const EdgeInsets.symmetric(horizontal: 20, vertical: 36),
        alignment: Alignment.center,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: [
            Text(ZiStrings.tr(lang, 'models.providers.emptyTitle'), style: TextStyle(fontSize: 14, fontWeight: FontWeight.w600, color: p.ink)),
            const SizedBox(height: 8),
            ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 380),
              child: Text(ZiStrings.tr(lang, 'models.providers.emptyDesc'), textAlign: TextAlign.center, style: TextStyle(fontSize: 12, color: p.muted, height: 1.55)),
            ),
            const SizedBox(height: 14),
            ZiButton(label: ZiStrings.tr(lang, 'models.providers.addBtn'), icon: 'plus', variant: ZiButtonVariant.primary, enabled: enabled, palette: p, onTap: enabled ? _openAddProvider : null),
          ],
        ),
      );

  Widget _buildAddProviderPane(
    List<ModelProviderAdminView> providers,
    ZiDesignPalette p,
    String lang,
    WorkbenchNotifier notifier, {
    required bool enabled,
    required bool compactFields,
  }) =>
      Padding(
        padding: const EdgeInsets.fromLTRB(17, 15, 17, 17),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Text(ZiStrings.tr(lang, 'models.providers.addTitle'), style: TextStyle(fontSize: 15, fontWeight: FontWeight.w600, color: p.ink)),
            const SizedBox(height: 3),
            Text(ZiStrings.tr(lang, 'models.providers.addDesc'), style: TextStyle(fontSize: 11.5, color: p.muted, height: 1.45)),
            const SizedBox(height: 14),
            ZiProviderConnCard(
              palette: p,
              lang: lang,
              compactFields: compactFields,
              nameCtrl: _newNameCtrl,
              nameFocus: _newNameFocus,
              urlCtrl: _newUrlCtrl,
              urlFocus: _newUrlFocus,
              keyCtrl: _newKeyCtrl,
              keyFocus: _newKeyFocus,
              protocol: _newProtocol,
              protocolManual: _newProtocolManual,
              autoProtocol: _newProtocolAuto,
              detectingProtocol: _newDetectingProtocol,
              protocolHintText: _newProtocolHint,
              revealKey: _newRevealKey,
              keyPlaceholder: ZiStrings.tr(lang, 'models.provider.apiKeyPlaceholder'),
              requiredStar: true,
              invalidName: _newErrName,
              invalidUrl: _newErrUrl,
              errorText: _newErrMsg,
              onNameChanged: (v) {
                if (_newErrName && v.trim().isNotEmpty) {
                  setState(() {
                    _newErrName = false;
                    if (!_newErrUrl) _newErrMsg = '';
                  });
                }
              },
              onUrlChanged: (v) => setState(() {
                if (_newErrUrl && v.trim().isNotEmpty) {
                  _newErrUrl = false;
                  if (!_newErrName) _newErrMsg = '';
                }
                _newProtocolHint = '';
                if (!_newProtocolManual) _newProtocol = ZiModelProtocol.suggestFromUrl(v);
              }),
              onAutoMatchProtocol: enabled ? () => unawaited(_autoMatchNewProtocol(notifier)) : null,
              onPickProtocol: (next) => setState(() {
                _newProtocol = next;
                _newProtocolManual = true;
                _newProtocolAuto = false;
                _newProtocolHint = '';
              }),
              onToggleReveal: () => setState(() => _newRevealKey = !_newRevealKey),
              onSubmitted: () => _submitCreateProvider(notifier, fetchAfter: true),
              actions: [
                if (providers.isNotEmpty)
                  ZiButton(
                    label: ZiStrings.tr(lang, 'models.provider.cancel'),
                    palette: p,
                    onTap: () => setState(() {
                      _addingProvider = false;
                      _newErrMsg = '';
                      _newErrName = false;
                      _newErrUrl = false;
                      _newProtocolAuto = true;
                      _newDetectingProtocol = false;
                      _newProtocolHint = '';
                    }),
                  ),
                ZiButton(label: ZiStrings.tr(lang, 'models.provider.addOnly'), enabled: enabled && !_newDetectingProtocol, palette: p, onTap: (enabled && !_newDetectingProtocol) ? () => _submitCreateProvider(notifier, fetchAfter: false) : null),
                ZiButton(label: ZiStrings.tr(lang, 'models.provider.addAndFetch'), variant: ZiButtonVariant.primary, enabled: enabled && !_newDetectingProtocol, palette: p, onTap: (enabled && !_newDetectingProtocol) ? () => _submitCreateProvider(notifier, fetchAfter: true) : null),
              ],
            ),
          ],
        ),
      );

  Future<void> _toggleProviderEnabled(WorkbenchNotifier notifier, ModelProviderAdminView prov, bool enabled) async {
    await notifier.saveModelProvider(id: prov.id, name: prov.name, baseUrl: prov.baseUrl, protocol: prov.protocol, enabled: enabled);
  }

  Widget _buildProviderDetailPane(
    ModelProviderAdminView prov,
    WorkbenchState wb,
    int totalModels,
    String effectiveModel,
    ZiDesignPalette p,
    String lang,
    WorkbenchNotifier notifier, {
    required bool compactFields,
  }) {
    final isFetching = wb.fetchingProviderIds.contains(prov.id);
    final isConfirmDel = _confirmDeleteProviderId == prov.id;
    final fetched = prov.fetchedModels;

    final connected = wb.connected;

    final (Color dotColor, Color pillBg, Color pillFg, String statusLabel) = switch (prov.fetchStatus) {
      'ok' => (
        p.success,
        p.success.withValues(alpha: 0.12),
        p.success,
        '${ZiStrings.tr(lang, 'models.provider.statusFetched', {'count': fetched.length})}${prov.fetchLatencyMs != null ? ' · ${prov.fetchLatencyMs}ms' : ''}',
      ),
      'auth' => (p.brand, p.brandSoft, p.brand, ZiStrings.tr(lang, 'models.provider.statusAuth')),
      'error' => (p.danger, p.danger.withValues(alpha: 0.12), p.danger, ZiStrings.tr(lang, 'models.provider.statusErr')),
      _ => (p.muted.withValues(alpha: 0.55), p.ink.withValues(alpha: p.isDark ? 0.10 : 0.06), p.muted, ZiStrings.tr(lang, 'models.provider.statusIdle', {'count': prov.models.length})),
    };

    final keyHintText = switch (prov.apiKeySource) {
      'inline' => ZiStrings.tr(lang, 'models.provider.apiKeyStoredHint', {'hint': prov.apiKeyHint ?? '••••'}),
      'env' => ZiStrings.tr(lang, 'models.provider.apiKeyEnvHint', {'hint': prov.apiKeyHint ?? 'ENV'}),
      _ => ZiStrings.tr(lang, 'models.provider.apiKeyPlaceholder'),
    };

    return Padding(
      padding: const EdgeInsets.fromLTRB(17, 15, 17, 17),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Wrap(
                      spacing: 8,
                      runSpacing: 4,
                      crossAxisAlignment: WrapCrossAlignment.center,
                      children: [
                        ZiProviderBadge(size: 26, dimmed: !prov.enabled, spec: ziProviderBadgeSpec(providerId: prov.id, name: prov.name, baseUrl: prov.baseUrl)),
                        Text(prov.name, style: TextStyle(fontSize: 15, fontWeight: FontWeight.w600, color: prov.enabled ? p.ink : p.muted)),
                        Container(
                          padding: const EdgeInsets.symmetric(horizontal: 7.5, vertical: 2.5),
                          decoration: BoxDecoration(color: pillBg, borderRadius: BorderRadius.circular(999)),
                          child: Row(
                            mainAxisSize: MainAxisSize.min,
                            children: [
                              Container(width: 6, height: 6, decoration: BoxDecoration(color: dotColor, shape: BoxShape.circle)),
                              const SizedBox(width: 5),
                              Text(statusLabel, style: TextStyle(fontSize: 10.8, fontWeight: FontWeight.w600, color: pillFg)),
                            ],
                          ),
                        ),
                        Container(
                          padding: const EdgeInsets.symmetric(horizontal: 7.5, vertical: 2.5),
                          decoration: BoxDecoration(color: prov.enabled ? p.success.withValues(alpha: 0.12) : p.ink.withValues(alpha: p.isDark ? 0.10 : 0.06), borderRadius: BorderRadius.circular(999)),
                          child: Text(ZiStrings.tr(lang, prov.enabled ? 'models.provider.enabledTag' : 'models.provider.disabledTag'), style: TextStyle(fontSize: 10.8, fontWeight: FontWeight.w600, color: prov.enabled ? p.success : p.muted)),
                        ),
                      ],
                    ),
                    if (prov.baseUrl.isNotEmpty) ...[
                      const SizedBox(height: 3),
                      Text(prov.baseUrl, style: ZiTypography.mono(fontSize: 11.5, color: p.muted, lang: lang)),
                    ],
                  ],
                ),
              ),
              const SizedBox(width: 10),
              if (isConfirmDel)
                ZiConfirmPair(
                  confirmLabel: ZiStrings.tr(lang, 'models.provider.confirmDelete'),
                  cancelLabel: ZiStrings.tr(lang, 'models.provider.cancel'),
                  palette: p,
                  fontSize: 11.2,
                  buttonPadding: const EdgeInsets.symmetric(horizontal: 9, vertical: 5),
                  onConfirm: () {
                    setState(() => _confirmDeleteProviderId = null);
                    unawaited(notifier.deleteModelProvider(prov.id, providerName: prov.name));
                  },
                  onCancel: () => setState(() => _confirmDeleteProviderId = null),
                )
              else
                ZiButton(
                  label: ZiStrings.tr(lang, 'models.provider.delete'),
                  variant: ZiButtonVariant.danger,
                  enabled: connected,
                  fontSize: 11.2,
                  padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
                  palette: p,
                  onTap: connected ? () => setState(() => _confirmDeleteProviderId = prov.id) : null,
                ),
            ],
          ),
          const SizedBox(height: 13),
          Container(
            padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 9),
            decoration: BoxDecoration(color: p.hover.withValues(alpha: 0.55), borderRadius: BorderRadius.circular(10), border: Border.all(color: p.line)),
            child: Row(children: [
              Expanded(child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                Text(ZiStrings.tr(lang, 'models.provider.enableLabel'), style: TextStyle(fontSize: 12.4, fontWeight: FontWeight.w600, color: p.ink)),
                const SizedBox(height: 2),
                Text(ZiStrings.tr(lang, prov.enabled ? 'models.provider.enableHint' : 'models.provider.disableHint'), style: TextStyle(fontSize: 11, color: p.muted)),
              ])),
              const SizedBox(width: 10),
              ZiToggleSwitch(value: prov.enabled, palette: p, enabled: connected, onChanged: (v) => unawaited(_toggleProviderEnabled(notifier, prov, v))),
            ]),
          ),
          const SizedBox(height: 13),
          ZiProviderConnCard(
            palette: p,
            lang: lang,
            compactFields: compactFields,
            nameCtrl: _editNameCtrl,
            nameFocus: _editNameFocus,
            urlCtrl: _editUrlCtrl,
            urlFocus: _editUrlFocus,
            keyCtrl: _editKeyCtrl,
            keyFocus: _editKeyFocus,
            protocol: _editProtocol,
            protocolManual: _editProtocolManual,
            autoProtocol: _editProtocolAuto,
            detectingProtocol: _editDetectingProtocol,
            protocolHintText: _editProtocolHint,
            revealKey: _editRevealKey,
            keyPlaceholder: keyHintText,
            errorText: _editErrMsg.isNotEmpty ? _editErrMsg : (prov.fetchError ?? ''),
            onUrlChanged: (v) => setState(() {
              _editProtocolHint = '';
              if (!_editProtocolManual && !_editProtocolAuto) _editProtocol = ZiModelProtocol.suggestFromUrl(v);
            }),
            onAutoMatchProtocol: connected ? () => unawaited(_autoMatchEditProtocol(notifier, prov)) : null,
            onPickProtocol: (next) => setState(() {
              _editProtocol = next;
              _editProtocolManual = true;
              _editProtocolAuto = false;
              _editProtocolHint = '';
            }),
            onToggleReveal: () => setState(() => _editRevealKey = !_editRevealKey),
            onSubmitted: () => _saveProviderConn(notifier, prov),
            actions: [
              ZiButton(label: ZiStrings.tr(lang, 'models.provider.save'), enabled: connected && !_editDetectingProtocol, palette: p, onTap: (connected && !_editDetectingProtocol) ? () => _saveProviderConn(notifier, prov) : null),
              ZiButton(
                label: ZiStrings.tr(lang, isFetching ? 'models.provider.fetching' : 'models.provider.fetch'),
                variant: ZiButtonVariant.primary,
                enabled: connected && !isFetching && !_editDetectingProtocol,
                palette: p,
                onTap: (connected && !isFetching && !_editDetectingProtocol) ? () => _fetchModelsForProvider(notifier, prov) : null,
              ),
            ],
          ),
          const SizedBox(height: 13),
          Padding(
            padding: const EdgeInsets.only(top: 12),
            child: ZiButton(
              label: isFetching ? ZiStrings.tr(lang, 'models.provider.fetching') : (lang == 'en' ? 'Fetch model list' : '获取模型列表'),
              variant: ZiButtonVariant.primary,
              enabled: connected && !isFetching,
              palette: p,
              onTap: connected && !isFetching ? () => _openFetchedModelsDialog(notifier, prov, p, lang) : null,
            ),
          ),
          const SizedBox(height: 13),
          _buildConfiguredModelsBlock(prov, wb, totalModels, effectiveModel, p, lang, notifier, connected, compactFields: compactFields),
        ],
      ),
    );
  }

  Future<void> _openFetchedModelsDialog(WorkbenchNotifier notifier, ModelProviderAdminView prov, ZiDesignPalette p, String lang) async {
    if (prov.fetchedModels.isEmpty) {
      await _fetchModelsForProvider(notifier, prov);
      if (!mounted) return;
    }
    await ziShowCenteredDialog<void>(
      context,
      barrierLabel: 'fetched-models',
      builder: (_) => _FetchedModelsDialog(providerId: prov.id, palette: p, lang: lang),
    );
  }


  Widget _buildModelParamEditorPanel({
    required bool expanded,
    required ZiDesignPalette p,
    required String lang,
    required bool compactFields,
    required TextEditingController displayCtrl,
    required FocusNode displayFocus,
    required TextEditingController reqCtrl,
    required FocusNode reqFocus,
    required TextEditingController ctxCtrl,
    required FocusNode ctxFocus,
    required TextEditingController outCtrl,
    required FocusNode outFocus,
    required bool invalidReq,
    required String errMsg,
    required VoidCallback onClearReqError,
    required VoidCallback onCancel,
    required String submitLabel,
    required VoidCallback onSubmit,
    required bool standaloneCard,
    required bool? imageVal,
    required bool? audioVal,
    required bool? videoVal,
    required bool? pdfVal,
    bool builtinImage = true,
    bool builtinAudio = false,
    bool builtinVideo = false,
    bool builtinPdf = true,
    int? builtinCtx,
    int? builtinOut,
    required VoidCallback onCycleImage,
    required VoidCallback onCycleAudio,
    required VoidCallback onCycleVideo,
    required VoidCallback onCyclePdf,
    VoidCallback? onResetOverrides,
  }) {
    final en = lang == 'en';
    final content = Container(
      padding: standaloneCard
          ? const EdgeInsets.all(11)
          : const EdgeInsets.fromLTRB(11, 10, 11, 11),
      decoration: BoxDecoration(
        color: p.ink.withValues(alpha: p.isDark ? 0.06 : 0.03),
        borderRadius: standaloneCard ? BorderRadius.circular(10) : null,
        border: standaloneCard
            ? Border.all(color: p.brandRing)
            : Border(top: BorderSide(color: p.line)),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          ZiModelParamGrid(
            palette: p,
            lang: lang,
            compactFields: compactFields,
            displayCtrl: displayCtrl,
            displayFocus: displayFocus,
            reqCtrl: reqCtrl,
            reqFocus: reqFocus,
            ctxCtrl: ctxCtrl,
            ctxFocus: ctxFocus,
            outCtrl: outCtrl,
            outFocus: outFocus,
            ctxHint: builtinCtx != null ? (en ? 'Auto: ${ziFormatGroupedInt(builtinCtx)} (models.dev)' : '留空自动 ${ziFormatCompactTokenCount(builtinCtx)} (models.dev)') : null,
            outHint: builtinOut != null ? (en ? 'Auto: ${ziFormatGroupedInt(builtinOut)} (models.dev)' : '留空自动 ${ziFormatCompactTokenCount(builtinOut)} (models.dev)') : null,
            invalidReq: invalidReq,
            onReqChanged: (v) {
              if (invalidReq && v.trim().isNotEmpty) onClearReqError();
            },
            onSubmit: onSubmit,
          ),
          const SizedBox(height: 9),
          ZiModelModalityBar(
            palette: p,
            lang: lang,
            imageVal: imageVal,
            audioVal: audioVal,
            videoVal: videoVal,
            pdfVal: pdfVal,
            builtinImage: builtinImage,
            builtinAudio: builtinAudio,
            builtinVideo: builtinVideo,
            builtinPdf: builtinPdf,
            onCycleImage: onCycleImage,
            onCycleAudio: onCycleAudio,
            onCycleVideo: onCycleVideo,
            onCyclePdf: onCyclePdf,
          ),
          if (errMsg.isNotEmpty) ...[const SizedBox(height: 8), ziInlineErrorBox(p, errMsg)],
          const SizedBox(height: 9),
          Row(
            children: [
              if (onResetOverrides != null)
                ZiButton(
                  label: en ? 'Reset to models.dev' : '重置为内置默认',
                  fontSize: 11.0,
                  padding: const EdgeInsets.symmetric(horizontal: 9, vertical: 5),
                  palette: p,
                  onTap: onResetOverrides,
                ),
              const Spacer(),
              ZiButton(
                label: ZiStrings.tr(lang, 'models.provider.cancel'),
                fontSize: 11.2,
                padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 5),
                palette: p,
                onTap: onCancel,
              ),
              const SizedBox(width: 7),
              ZiButton(
                label: submitLabel,
                variant: ZiButtonVariant.primary,
                fontSize: 11.2,
                padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 5),
                palette: p,
                onTap: onSubmit,
              ),
            ],
          ),
        ],
      ),
    );
    return ZiCollapsible(
      expanded: expanded,
      duration: const Duration(milliseconds: 185),
      reverseDuration: const Duration(milliseconds: 150),
      child: standaloneCard ? Padding(padding: const EdgeInsets.only(top: 8), child: content) : content,
    );
  }

  Widget _buildConfiguredModelsBlock(
    ModelProviderAdminView prov, WorkbenchState wb, int totalModels, String effectiveModel,
    ZiDesignPalette p, String lang, WorkbenchNotifier notifier, bool connected, {required bool compactFields,
  }) {
    final knownModels = [for (final m in prov.models) ziShortModelId(m.id)];
    return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
      Row(children: [
        Expanded(child: Text('${ZiStrings.tr(lang, 'models.provider.configuredTitle')} (${prov.models.length})', style: TextStyle(fontSize: 12, fontWeight: FontWeight.w600, color: p.ink))),
        ZiButton(label: '+ ${ZiStrings.tr(lang, 'models.provider.manualAddBtn')}', variant: ZiButtonVariant.link, enabled: connected, fontSize: 11.5, palette: p, onTap: connected ? () => _toggleManualAdd(prov.id) : null),
      ]),
      _buildModelParamEditorPanel(
        expanded: _manualAddProviderId == prov.id, p: p, lang: lang, compactFields: compactFields,
        displayCtrl: _manualDisplayCtrl, displayFocus: _manualDisplayFocus, reqCtrl: _manualReqCtrl, reqFocus: _manualReqFocus,
        ctxCtrl: _manualCtxCtrl, ctxFocus: _manualCtxFocus, outCtrl: _manualOutCtrl, outFocus: _manualOutFocus,
        invalidReq: _manualErrReq, errMsg: _manualErrMsg,
        onClearReqError: () => setState(() { _manualErrReq = false; _manualErrMsg = ''; }),
        onCancel: () => setState(() { _manualAddProviderId = null; _manualErrMsg = ''; _manualErrReq = false; }),
        submitLabel: ZiStrings.tr(lang, 'models.item.manualSubmit'), onSubmit: () => _submitManualAdd(notifier, prov.id), standaloneCard: true,
        imageVal: _manualImg, audioVal: _manualAud, videoVal: _manualVid, pdfVal: _manualPdf,
        onCycleImage: () => setState(() => _manualImg = ZiModelModalityBar.cycleTriState(_manualImg)),
        onCycleAudio: () => setState(() => _manualAud = ZiModelModalityBar.cycleTriState(_manualAud)),
        onCycleVideo: () => setState(() => _manualVid = ZiModelModalityBar.cycleTriState(_manualVid)),
        onCyclePdf: () => setState(() => _manualPdf = ZiModelModalityBar.cycleTriState(_manualPdf)),
      ),
      const SizedBox(height: 8),
      Container(
        decoration: BoxDecoration(color: p.surface.withValues(alpha: p.isDark ? 0.36 : 0.72), borderRadius: BorderRadius.circular(10), border: Border.all(color: p.line)),
        child: ClipRRect(
          borderRadius: BorderRadius.circular(9),
          child: prov.models.isEmpty
              ? Padding(padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 16), child: Text(ZiStrings.tr(lang, 'models.provider.noModels'), textAlign: TextAlign.center, style: TextStyle(fontSize: 12, color: p.muted)))
              : Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
                  for (var i = 0; i < prov.models.length; i++) ...[
                    if (i > 0) ziDivider(p),
                    _buildModelRow(prov, prov.models[i], wb, totalModels, effectiveModel, knownModels, p, lang, notifier, connected, compactFields: compactFields),
                  ],
                ]),
        ),
      ),
    ]);
  }

  Widget _buildModelRow(
    ModelProviderAdminView prov, AdminModelItemView m, WorkbenchState wb, int totalModels, String effectiveModel,
    List<String> knownModels, ZiDesignPalette p, String lang, WorkbenchNotifier notifier, bool connected, {required bool compactFields,
  }) {
    final editorKey = '${prov.id}::${m.id}', isEditing = _editingModelKey == editorKey;
    final matchedRule = _matchPricing(wb.pricingRules, m), effPrice = m.effectivePricing;
    final prefillRule = matchedRule == null && effPrice != null
        ? ModelPricingRuleView(pattern: ziShortModelId(m.id), provider: prov.id, currency: effPrice.currency, inputPerMillion: effPrice.input, outputPerMillion: effPrice.output, cacheReadPerMillion: effPrice.cacheRead, cacheWritePerMillion: effPrice.cacheWrite)
        : null;
    final resolved = wb.resolveModelEntryFor(wb.activeSession), shortEffective = ziShortModelId(effectiveModel);
    final isCurrent = resolved != null
        ? m.id == resolved.id
        : (shortEffective.isNotEmpty && (m.id == shortEffective || m.requestId == shortEffective || (m.displayName != null && m.displayName == shortEffective)));
    final unsetLabel = ZiStrings.tr(lang, 'models.item.unset');
    final effCtx = m.contextLength ?? (wb.adminDefaultContextWindow == 400000 ? m.builtinContextLength : null);
    final ctxText = m.contextLength != null ? '${ziFormatCompactTokenCount(m.contextLength)} (${ZiStrings.tr(lang, 'models.item.perModelTag')})' : (effCtx != null ? '${ziFormatCompactTokenCount(effCtx)} (models.dev)' : ZiStrings.tr(lang, 'models.item.followsGlobal', {'limit': ziFormatCompactTokenCount(wb.adminDefaultContextWindow)}));
    final effOut = m.effectiveMaxOutputTokens;
    final outText = m.maxOutputTokens != null ? ziFormatCompactTokenCount(m.maxOutputTokens, unset: unsetLabel) : (m.builtinMaxOutputTokens != null ? '${ziFormatCompactTokenCount(m.builtinMaxOutputTokens)} (models.dev)' : unsetLabel);
    final modTags = [if (m.supportsImage) (lang == 'en' ? 'Img' : '图'), if (m.supportsAudio) (lang == 'en' ? 'Aud' : '音'), if (m.supportsVideo) (lang == 'en' ? 'Vid' : '视'), if (m.supportsPdf) 'PDF'];

    Widget limitLabel(String prefix, String value, int? exact) {
      final text = Text.rich(TextSpan(children: [TextSpan(text: '$prefix: ', style: TextStyle(fontSize: 11, color: p.muted)), TextSpan(text: value, style: ZiTypography.mono(fontSize: 11, fontWeight: FontWeight.w600, color: p.ink, lang: lang))]));
      return exact == null ? text : ZiHoverTooltip(tooltip: ZiStrings.tr(lang, 'models.item.exactTokens', {'count': ziFormatGroupedInt(exact)}), palette: p, child: text);
    }

    return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: [
      Padding(
        padding: const EdgeInsets.symmetric(horizontal: 11, vertical: 9),
        child: Row(children: [
          Expanded(
            child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
              Wrap(spacing: 6, runSpacing: 4, crossAxisAlignment: WrapCrossAlignment.center, children: [
                Text(m.title, style: TextStyle(fontSize: 13, fontWeight: FontWeight.w600, color: p.ink)),
                ZiBadge(label: m.requestId, color: p.muted, backgroundColor: p.ink.withValues(alpha: p.isDark ? 0.10 : 0.06), fontSize: 10.8, fontWeight: FontWeight.w500, padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1.5), radius: 5, mono: true),
                if (isCurrent) ZiBadge(label: ZiStrings.tr(lang, 'models.badge.default'), color: p.brand, backgroundColor: p.brandSoft, padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 1.5)),
                if (m.matchedModelId != null)
                  ZiHoverTooltip(
                    tooltip: lang == 'en' ? 'Auto-matched models.dev: ${m.matchedProvider ?? ''}/${m.matchedModelId}' : '已自动匹配 models.dev: ${m.matchedProvider ?? ''}/${m.matchedModelId}',
                    palette: p,
                    child: ZiBadge(label: modTags.join('/'), color: p.brand, backgroundColor: p.brandSoft.withValues(alpha: 0.72), fontSize: 10.0, padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1.5)),
                  )
                else if (modTags.isNotEmpty)
                  ZiBadge(label: modTags.join('/'), color: p.muted, backgroundColor: p.ink.withValues(alpha: p.isDark ? 0.08 : 0.05), fontSize: 10.0, padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1.5)),
                if (matchedRule != null)
                  ZiBadge(label: '${ziFmtCost(matchedRule.currency, matchedRule.inputPerMillion)}/${ziFmtCost(matchedRule.currency, matchedRule.outputPerMillion)} /1M', color: p.success, backgroundColor: p.success.withValues(alpha: 0.12), mono: true, fontSize: 10.2, padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1.5))
                else if (effPrice != null)
                  ZiBadge(label: '${ziFmtCost(effPrice.currency, effPrice.input)}/${ziFmtCost(effPrice.currency, effPrice.output)} /1M', color: p.muted, backgroundColor: p.ink.withValues(alpha: p.isDark ? 0.08 : 0.05), mono: true, fontSize: 10.2, padding: const EdgeInsets.symmetric(horizontal: 6, vertical: 1.5)),
              ]),
              const SizedBox(height: 4),
              Wrap(spacing: 6, runSpacing: 2, crossAxisAlignment: WrapCrossAlignment.center, children: [
                limitLabel(ZiStrings.tr(lang, 'models.item.contextLen'), ctxText, m.contextLength ?? effCtx),
                Text('·', style: TextStyle(fontSize: 11, color: p.muted)),
                limitLabel(ZiStrings.tr(lang, 'models.item.maxOutputLen'), outText, effOut),
              ]),
            ]),
          ),
          const SizedBox(width: 8),
          Wrap(spacing: 6, runSpacing: 4, crossAxisAlignment: WrapCrossAlignment.center, children: [
            ZiButton(
              label: matchedRule != null ? (lang == 'en' ? 'Edit Price' : '改单价') : (lang == 'en' ? 'Set Price' : '设单价'),
              fontSize: 11, padding: const EdgeInsets.symmetric(horizontal: 8.5, vertical: 4), palette: p,
              onTap: () => ziShowModelPricingDialog(
                context, palette: p, en: lang == 'en', knownModels: knownModels,
                initialPattern: matchedRule?.pattern ?? ziShortModelId(m.id), initialProvider: matchedRule?.provider ?? prov.id,
                existing: matchedRule, prefill: prefillRule, onSave: notifier.upsertModelPricing,
                onDelete: matchedRule == null ? null : () => notifier.deleteModelPricing(matchedRule.pattern, provider: matchedRule.provider),
              ),
            ),
            ZiButton(label: ZiStrings.tr(lang, isEditing ? 'models.provider.close' : 'models.item.editParams'), fontSize: 11, padding: const EdgeInsets.symmetric(horizontal: 8.5, vertical: 4), enabled: connected, palette: p, onTap: connected ? () => _openModelEditor(prov.id, m) : null),
            ZiHoverTap(
              enabled: connected, pressScale: 0.92,
              onTap: connected ? () { if (totalModels <= 1) { notifier.showToast(ZiStrings.tr(lang, 'models.minOneToast')); return; } unawaited(notifier.deleteProviderModel(providerId: prov.id, modelId: m.id, displayTitle: m.title)); } : null,
              builder: (_, hovered, _) => AnimatedContainer(duration: const Duration(milliseconds: 55), curve: ZiMotion.out, width: 24, height: 24, decoration: BoxDecoration(color: hovered ? p.danger.withValues(alpha: 0.12) : p.danger.withValues(alpha: 0.0), borderRadius: BorderRadius.circular(6)), child: Center(child: ZiIcon('close', size: 12.5, color: hovered ? p.danger : p.muted))),
            ),
          ]),
        ]),
      ),
      _buildModelParamEditorPanel(
        expanded: isEditing, p: p, lang: lang, compactFields: compactFields,
        displayCtrl: _itemDisplayCtrl, displayFocus: _itemDisplayFocus, reqCtrl: _itemReqCtrl, reqFocus: _itemReqFocus,
        ctxCtrl: _itemCtxCtrl, ctxFocus: _itemCtxFocus, outCtrl: _itemOutCtrl, outFocus: _itemOutFocus,
        invalidReq: _itemErrReq, errMsg: _itemErrMsg,
        onClearReqError: () => setState(() { _itemErrReq = false; _itemErrMsg = ''; }),
        onCancel: () => setState(() { _editingModelKey = null; _itemErrMsg = ''; _itemErrReq = false; }),
        submitLabel: ZiStrings.tr(lang, 'models.item.saveParams'), onSubmit: () => _saveModelEditor(notifier, prov.id, m.id), standaloneCard: false,
        imageVal: _itemImg, audioVal: _itemAud, videoVal: _itemVid, pdfVal: _itemPdf,
        builtinImage: m.imageInput != null ? true : m.supportsImage,
        builtinAudio: m.audioInput != null ? (prov.protocol == ZiModelProtocol.gemini || prov.protocol == ZiModelProtocol.openaiChat) : m.supportsAudio,
        builtinVideo: m.videoInput != null ? (prov.protocol == ZiModelProtocol.gemini) : m.supportsVideo,
        builtinPdf: m.pdfInput != null ? true : m.supportsPdf,
        builtinCtx: m.builtinContextLength, builtinOut: m.builtinMaxOutputTokens,
        onCycleImage: () => setState(() => _itemImg = ZiModelModalityBar.cycleTriState(_itemImg)),
        onCycleAudio: () => setState(() => _itemAud = ZiModelModalityBar.cycleTriState(_itemAud)),
        onCycleVideo: () => setState(() => _itemVid = ZiModelModalityBar.cycleTriState(_itemVid)),
        onCyclePdf: () => setState(() => _itemPdf = ZiModelModalityBar.cycleTriState(_itemPdf)),
        onResetOverrides: (m.contextLength != null || m.maxOutputTokens != null || m.imageInput != null || m.audioInput != null || m.videoInput != null || m.pdfInput != null || m.pricing != null) ? () => _saveModelEditor(notifier, prov.id, m.id, resetOverrides: true) : null,
      ),
    ]);
  }
}
