part of 'workbench_state.dart';

mixin _WorkbenchModelAdmin on Notifier<WorkbenchState> {
  ZiIpcClient? get _client;
  void showToast(String message, {bool isError = false});

  void _applyModelAdminSnapshot(
    ModelAdminSnapshotView snap, {
    List<ModelCatalogEntry>? modelCatalog,
    List<ProviderCatalogEntry>? configuredProviders,
  }) {
    final nextProviders = configuredProviders ??
        [
          for (final p in snap.providers)
            ProviderCatalogEntry(
              id: p.id,
              name: p.name,
              protocol: p.protocol.wire,
              baseUrl: p.baseUrl,
              hasApiKey: p.hasApiKey,
              apiKeySource: p.apiKeySource,
              enabled: p.enabled,
            ),
        ];
    final nextCatalog = modelCatalog ??
        [
          for (final p in snap.providers)
            if (p.enabled)
              for (final m in p.models)
              ModelCatalogEntry(
                id: m.id,
                name: m.title,
                displayName: m.displayName ?? '',
                requestId: m.requestId,
                provider: p.id,
                protocol: p.protocol.wire,
                baseUrl: p.baseUrl,
                contextWindow: m.contextLength ?? m.builtinContextLength,
                maxOutputTokens: m.effectiveMaxOutputTokens,
                supportsImage: m.supportsImage,
                supportsAudio: m.supportsAudio,
                supportsVideo: m.supportsVideo,
                supportsPdf: m.supportsPdf,
              ),
        ];
    state = state.copyWith(
      defaultModel: snap.defaultModel,
      adminProviders: snap.providers,
      adminDefaultContextWindow: snap.defaultContextWindow,
      adminCompactionSummaryPercent: snap.compactionSummaryPercent,
      adminCompactionKeepPercent: snap.compactionKeepPercent,
      adminGlobalEffort: snap.globalEffort,
      clearAdminGlobalEffort: snap.globalEffort == null,
      adminImageModel: snap.imageModel,
      clearAdminImageModel: snap.imageModel == null,
      adminModelsDevCount: snap.modelsDevCount,
      adminModelsDevCached: snap.modelsDevCached,
      adminLoaded: true,
      adminLoading: false,
      defaultProviders: nextProviders,
      defaultModelCatalog: nextCatalog,
      modelCatalogRevision: state.modelCatalogRevision + 1,
    );
  }

  Future<bool> updateModelPolicy({
    int? defaultContextWindow,
    bool resetContextWindow = false,
    int? compactionSummaryPercent,
    int? compactionKeepPercent,
    String? globalEffort,
    String? imageModel,
    String? toastMessage,
  }) async {
    final c = _client;
    if (c == null) {
      showToast('尚未连接 ZiAgent 守护进程');
      return false;
    }
    final prev = state;
    final normEffort = globalEffort?.trim().toLowerCase();
    final clearEffort = normEffort != null && (normEffort.isEmpty || normEffort == 'default' || normEffort == 'inherit' || normEffort == 'unset');
    final normImg = imageModel?.trim();
    final clearImg = normImg != null && (normImg.isEmpty || const {'default', 'inherit', 'unset', 'clear', 'none'}.contains(normImg.toLowerCase()));
    state = state.copyWith(
      adminDefaultContextWindow: resetContextWindow ? 400000 : (defaultContextWindow ?? state.adminDefaultContextWindow),
      adminCompactionSummaryPercent: compactionSummaryPercent ?? state.adminCompactionSummaryPercent,
      adminCompactionKeepPercent: compactionKeepPercent ?? state.adminCompactionKeepPercent,
      adminGlobalEffort: clearEffort ? null : normEffort,
      clearAdminGlobalEffort: clearEffort,
      adminImageModel: clearImg ? null : normImg,
      clearAdminImageModel: clearImg,
      adminLoaded: true,
    );
    try {
      final snap = await c.updateModelPolicy(
        defaultContextWindow: defaultContextWindow,
        resetContextWindow: resetContextWindow,
        compactionSummaryPercent: compactionSummaryPercent,
        compactionKeepPercent: compactionKeepPercent,
        globalEffort: globalEffort,
        imageModel: imageModel,
      );
      _applyModelAdminSnapshot(snap);
      if (toastMessage != null && toastMessage.isNotEmpty) {
        showToast(toastMessage);
      }
      return true;
    } catch (e) {
      state = state.copyWith(
        adminDefaultContextWindow: prev.adminDefaultContextWindow,
        adminCompactionSummaryPercent: prev.adminCompactionSummaryPercent,
        adminCompactionKeepPercent: prev.adminCompactionKeepPercent,
        adminGlobalEffort: prev.adminGlobalEffort,
        clearAdminGlobalEffort: prev.adminGlobalEffort == null,
        adminImageModel: prev.adminImageModel,
        clearAdminImageModel: prev.adminImageModel == null,
        adminLoaded: prev.adminLoaded,
      );
      showToast(e.toString(), isError: true);
      return false;
    }
  }

  void _onModelCatalogChanged(ZiModelCatalogChangedEvent ev) {
    _applyModelAdminSnapshot(
      ev.admin,
      modelCatalog: ev.modelCatalog,
      configuredProviders: ev.configuredProviders,
    );
  }

  Future<void> refreshModelAdmin({bool silent = true, void Function()? onEmpty}) async {
    final c = _client;
    if (c == null) return;
    state = state.copyWith(adminLoading: true);
    try {
      final snap = await c.getModelAdminState();
      if (!ref.mounted || !identical(c, _client)) return;
      _applyModelAdminSnapshot(snap);
      if (snap.providers.isEmpty && snap.defaultModel.trim().isEmpty) onEmpty?.call();
    } catch (e) {
      if (!ref.mounted || !identical(c, _client)) return;
      state = state.copyWith(adminLoading: false);
      if (!silent) showToast('加载模型配置失败：$e');
    }
  }

  Future<T?> _runAdminOp<T>(
    Future<({ModelAdminSnapshotView snapshot, T value})> Function(ZiIpcClient c) op, {
    String? Function(String lang, T value)? toastBuilder,
  }) async {
    final c = _client;
    if (c == null) return null;
    final lang = ref.read(themePrefsProvider).language;
    try {
      final res = await op(c);
      _applyModelAdminSnapshot(res.snapshot);
      final msg = toastBuilder?.call(lang, res.value);
      if (msg != null && msg.isNotEmpty) showToast(msg);
      return res.value;
    } catch (e) {
      showToast(e.toString());
      return null;
    }
  }

  Future<String?> saveModelProvider({
    String? id,
    required String name,
    required String baseUrl,
    required ZiModelProtocol protocol,
    String? apiKey,
    bool clearApiKey = false,
    bool? enabled,
    bool silentToast = false,
  }) {
    final trimmedName = name.trim();
    final trimmedKey = apiKey?.trim();
    return _runAdminOp<String>(
      (c) async {
        final res = await c.saveModelProvider(
          id: id, name: trimmedName, baseUrl: baseUrl.trim(), protocol: protocol.wire,
          apiKey: (trimmedKey != null && trimmedKey.isNotEmpty) ? trimmedKey : null, clearApiKey: clearApiKey, enabled: enabled,
        );
        return (snapshot: res.snapshot, value: res.providerId);
      },
      toastBuilder: silentToast ? null : (lang, _) => ZiStrings.tr(lang, id == null ? 'models.provider.addedToast' : 'models.provider.savedToast', {'name': trimmedName}),
    );
  }

  Future<bool> deleteModelProvider(String providerId, {required String providerName}) async =>
      await _runAdminOp<bool>(
        (c) async => (snapshot: await c.deleteModelProvider(providerId), value: true),
        toastBuilder: (lang, _) => ZiStrings.tr(lang, 'models.provider.deletedToast', {'name': providerName}),
      ) ??
      false;

  Future<DetectProviderProtocolResultView> detectProviderProtocol({
    String? providerId,
    required String baseUrl,
    String? apiKey,
  }) async {
    final c = _client;
    if (c == null) {
      return const DetectProviderProtocolResultView(ok: false, error: '尚未连接 ZiAgent 守护进程');
    }
    final cleanKey = apiKey?.trim();
    try {
      return await c.detectProviderProtocol(
        providerId: providerId,
        baseUrl: baseUrl.trim(),
        apiKey: (cleanKey != null && cleanKey.isNotEmpty) ? cleanKey : null,
      );
    } catch (e) {
      return DetectProviderProtocolResultView(ok: false, error: e.toString());
    }
  }

  Future<FetchProviderModelsResultView?> fetchProviderModels({
    required String providerId,
    required String providerName,
    String? name,
    String? baseUrl,
    ZiModelProtocol? protocol,
    String? apiKey,
  }) async {
    final c = _client;
    if (c == null || state.fetchingProviderIds.contains(providerId)) return null;
    final lang = ref.read(themePrefsProvider).language;
    state = state.copyWith(fetchingProviderIds: {...state.fetchingProviderIds, providerId});
    try {
      final trimmedKey = apiKey?.trim();
      final res = await c.fetchProviderModels(
        providerId: providerId, name: name?.trim(), baseUrl: baseUrl?.trim(), protocol: protocol?.wire,
        apiKey: (trimmedKey != null && trimmedKey.isNotEmpty) ? trimmedKey : null,
      );
      _applyModelAdminSnapshot(res.snapshot);
      showToast(res.ok
          ? ZiStrings.tr(lang, 'models.provider.fetchOkToast', {'name': providerName, 'count': res.models.length, 'ms': res.latencyMs ?? 0})
          : ZiStrings.tr(lang, 'models.provider.fetchFailToast', {'name': providerName, 'err': res.error ?? 'Failed'}));
      return res;
    } catch (e) {
      showToast(ZiStrings.tr(lang, 'models.provider.fetchFailToast', {'name': providerName, 'err': e.toString()}));
      return null;
    } finally {
      state = state.copyWith(fetchingProviderIds: Set<String>.of(state.fetchingProviderIds)..remove(providerId));
    }
  }

  Future<bool> upsertProviderModel({
    required String providerId,
    String? modelId,
    required String requestId,
    String? displayName,
    int? contextLength,
    int? maxOutputTokens,
    bool? imageInput,
    bool? audioInput,
    bool? videoInput,
    bool? pdfInput,
    Map<String, Object?>? pricing,
    bool clearPricing = false,
    bool resetOverrides = false,
    bool isEdit = false,
  }) async {
    final cleanReq = requestId.trim();
    final cleanDisplay = displayName?.trim();
    final shown = (cleanDisplay != null && cleanDisplay.isNotEmpty) ? cleanDisplay : cleanReq;
    return await _runAdminOp<bool>(
          (c) async => (
            snapshot: await c.upsertProviderModel(
              providerId: providerId, modelId: modelId, requestId: cleanReq,
              displayName: (cleanDisplay != null && cleanDisplay.isNotEmpty) ? cleanDisplay : null,
              contextLength: contextLength, maxOutputTokens: maxOutputTokens,
              imageInput: imageInput, audioInput: audioInput, videoInput: videoInput, pdfInput: pdfInput,
              pricing: pricing, clearPricing: clearPricing, resetOverrides: resetOverrides,
            ),
            value: true,
          ),
          toastBuilder: (lang, _) => ZiStrings.tr(lang, isEdit ? 'models.item.savedToast' : 'models.item.addedToast', {'name': shown}),
        ) ??
        false;
  }

  Future<bool> syncModelsDev() async =>
      await _runAdminOp<int>(
        (c) async {
          final res = await c.syncModelsDev();
          return (snapshot: res.snapshot, value: res.count);
        },
        toastBuilder: (lang, count) => lang == 'en' ? 'Synced $count models from models.dev' : '已从 models.dev 同步 $count 款模型能力库',
      ) !=
      null;

  Future<bool> deleteProviderModel({
    required String providerId,
    required String modelId,
    required String displayTitle,
    bool silentToast = false,
  }) async =>
      await _runAdminOp<bool>(
        (c) async => (snapshot: await c.deleteProviderModel(providerId: providerId, modelId: modelId), value: true),
        toastBuilder: silentToast ? null : (lang, _) => ZiStrings.tr(lang, 'models.item.removedToast', {'name': displayTitle}),
      ) ??
      false;

  Future<bool> addFetchedModels({
    required String providerId,
    required List<String> requestIds,
    bool showAllToast = false,
  }) async =>
      await _runAdminOp<bool>(
        (c) async => (snapshot: (await c.addFetchedModels(providerId: providerId, requestIds: requestIds)).snapshot, value: true),
        toastBuilder: showAllToast ? (lang, _) => ZiStrings.tr(lang, 'models.provider.allAddedToast') : null,
      ) ??
      false;
}
