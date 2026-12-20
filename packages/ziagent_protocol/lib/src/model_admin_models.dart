part of 'models.dart';

enum ZiModelProtocol {
  openaiChat('openai_chat', 'OpenAI Chat'),
  openaiResponses('openai_responses', 'OpenAI Responses'),
  anthropic('anthropic', 'Anthropic'),
  gemini('gemini', 'Gemini');

  const ZiModelProtocol(this.wire, this.label);

  final String wire;
  final String label;

  static ZiModelProtocol fromWire(String? raw) {
    final clean = (raw ?? '').trim().toLowerCase();
    return switch (clean) {
      'openai_responses' || 'openairesponses' => ZiModelProtocol.openaiResponses,
      'anthropic' || 'anthropic_messages' => ZiModelProtocol.anthropic,
      'gemini' => ZiModelProtocol.gemini,
      _ => ZiModelProtocol.openaiChat,
    };
  }

  static ZiModelProtocol suggestFromUrl(String rawUrl) {
    final lower = rawUrl.trim().toLowerCase();
    if (lower.isEmpty) return ZiModelProtocol.openaiChat;
    if (lower.contains('api.anthropic.com') || lower.contains('/anthropic')) {
      return ZiModelProtocol.anthropic;
    }
    if (lower.contains('generativelanguage.googleapis.com')) {
      return lower.contains('/openai') ? ZiModelProtocol.openaiChat : ZiModelProtocol.gemini;
    }
    if (lower.contains('/responses')) {
      return ZiModelProtocol.openaiResponses;
    }
    return ZiModelProtocol.openaiChat;
  }
}

final RegExp _versionSuffixRe = RegExp(r'/v\d+(?:alpha|beta)?(?:/openai)?$', caseSensitive: false);
final RegExp _openaiSuffixRe = RegExp(r'/openai$', caseSensitive: false);

String ziNormalizeModelsEndpoint(String rawUrl, ZiModelProtocol protocol) {
  final cleaned = rawUrl.trim().replaceAll(RegExp(r'/+$'), '');
  if (cleaned.isEmpty) return '';
  final String base;
  if (_versionSuffixRe.hasMatch(cleaned) || _openaiSuffixRe.hasMatch(cleaned)) {
    base = cleaned;
  } else if (protocol == ZiModelProtocol.gemini &&
      cleaned.toLowerCase().contains('generativelanguage.googleapis.com')) {
    base = '$cleaned/v1beta';
  } else {
    base = '$cleaned/v1';
  }
  return '$base/models';
}

({bool valid, int? value}) ziParseTokenLengthInput(String raw) {
  final trimmed = raw.trim().replaceAll(',', '').replaceAll('_', '').toLowerCase();
  if (trimmed.isEmpty) return (valid: true, value: null);
  final m = RegExp(r'^(\d+(?:\.\d+)?)\s*([km])?$').firstMatch(trimmed);
  if (m == null) return (valid: false, value: null);
  final numVal = double.tryParse(m.group(1)!);
  if (numVal == null || !numVal.isFinite || numVal <= 0) return (valid: false, value: null);
  final unit = m.group(2);
  final mult = unit == 'm' ? 1000000.0 : (unit == 'k' ? 1000.0 : 1.0);
  final rounded = (numVal * mult).round();
  if (rounded <= 0 || rounded > 2147483647) return (valid: false, value: null);
  return (valid: true, value: rounded);
}

String ziFormatCompactTokenCount(int? value, {String unset = '--'}) {
  if (value == null || value <= 0) return unset;
  if (value >= 1000000) {
    final m = value / 1000000.0;
    return m == m.roundToDouble() ? '${m.round()}M' : '${m.toStringAsFixed(1)}M';
  }
  if (value >= 1000) {
    final k = value / 1000.0;
    return k == k.roundToDouble() ? '${k.round()}K' : '${k.toStringAsFixed(1)}K';
  }
  return '$value';
}

String ziFormatGroupedInt(int value) {
  final s = value.toString();
  final out = StringBuffer();
  for (var i = 0; i < s.length; i++) {
    if (i > 0 && (s.length - i) % 3 == 0) out.write(',');
    out.write(s[i]);
  }
  return out.toString();
}

String? _adminOptStr(Object? raw) {
  final s = raw?.toString().trim();
  return (s == null || s.isEmpty) ? null : s;
}

class AdminModelPricingView {
  const AdminModelPricingView({
    required this.input,
    required this.output,
    this.cacheRead,
    this.cacheWrite,
    this.currency = 'USD',
  });

  final double input, output;
  final double? cacheRead, cacheWrite;
  final String currency;

  factory AdminModelPricingView.fromMap(Map<Object?, Object?> m) => AdminModelPricingView(
        input: _asNullableDouble(m['input']) ?? 0.0,
        output: _asNullableDouble(m['output']) ?? 0.0,
        cacheRead: _asNullableDouble(m['cache_read']),
        cacheWrite: _asNullableDouble(m['cache_write']),
        currency: _adminOptStr(m['currency']) ?? 'USD',
      );

  Map<String, Object?> toJson() => {
        'input': input,
        'output': output,
        if (cacheRead != null) 'cache_read': cacheRead,
        if (cacheWrite != null) 'cache_write': cacheWrite,
        'currency': currency,
      };
}

class AdminModelItemView {
  const AdminModelItemView({
    required this.id,
    required this.providerId,
    required this.requestId,
    this.displayName,
    this.contextLength,
    this.maxOutputTokens,
    this.matchedModelId,
    this.matchedProvider,
    this.builtinContextLength,
    this.builtinMaxOutputTokens,
    this.imageInput,
    this.audioInput,
    this.videoInput,
    this.pdfInput,
    this.supportsImage = true,
    this.supportsAudio = false,
    this.supportsVideo = false,
    this.supportsPdf = true,
    this.pricing,
    this.builtinPricing,
  });

  final String id;
  final String providerId;
  final String requestId;
  final String? displayName;
  final int? contextLength;
  final int? maxOutputTokens;
  final String? matchedModelId;
  final String? matchedProvider;
  final int? builtinContextLength;
  final int? builtinMaxOutputTokens;
  final bool? imageInput;
  final bool? audioInput;
  final bool? videoInput;
  final bool? pdfInput;
  final bool supportsImage;
  final bool supportsAudio;
  final bool supportsVideo;
  final bool supportsPdf;
  final AdminModelPricingView? pricing;
  final AdminModelPricingView? builtinPricing;

  String get title => (displayName?.trim().isNotEmpty == true) ? displayName!.trim() : requestId;
  AdminModelPricingView? get effectivePricing => pricing ?? builtinPricing;
  int? get effectiveMaxOutputTokens => maxOutputTokens ?? builtinMaxOutputTokens;

  factory AdminModelItemView.fromMap(Map<Object?, Object?> m) => AdminModelItemView(
        id: _str(m['id']),
        providerId: _str(m['provider_id']),
        requestId: _str(m['request_id'] ?? m['id']),
        displayName: _adminOptStr(m['display_name']),
        contextLength: _asNullableInt(m['context_length']),
        maxOutputTokens: _asNullableInt(m['max_output_tokens']),
        matchedModelId: _adminOptStr(m['matched_model_id']),
        matchedProvider: _adminOptStr(m['matched_provider']),
        builtinContextLength: _asNullableInt(m['builtin_context_length']),
        builtinMaxOutputTokens: _asNullableInt(m['builtin_max_output_tokens']),
        imageInput: m['image_input'] is bool ? m['image_input'] as bool : null,
        audioInput: m['audio_input'] is bool ? m['audio_input'] as bool : null,
        videoInput: m['video_input'] is bool ? m['video_input'] as bool : null,
        pdfInput: m['pdf_input'] is bool ? m['pdf_input'] as bool : null,
        supportsImage: m['supports_image'] is bool ? m['supports_image'] as bool : true,
        supportsAudio: m['supports_audio'] == true,
        supportsVideo: m['supports_video'] == true,
        supportsPdf: m['supports_pdf'] is bool ? m['supports_pdf'] as bool : true,
        pricing: m['pricing'] is Map ? AdminModelPricingView.fromMap(m['pricing'] as Map) : null,
        builtinPricing: m['builtin_pricing'] is Map ? AdminModelPricingView.fromMap(m['builtin_pricing'] as Map) : null,
      );

  Map<String, Object?> toJson() => {
        'id': id,
        'provider_id': providerId,
        'request_id': requestId,
        if (displayName != null) 'display_name': displayName,
        if (contextLength != null) 'context_length': contextLength,
        if (maxOutputTokens != null) 'max_output_tokens': maxOutputTokens,
        if (matchedModelId != null) 'matched_model_id': matchedModelId,
        if (matchedProvider != null) 'matched_provider': matchedProvider,
        if (builtinContextLength != null) 'builtin_context_length': builtinContextLength,
        if (builtinMaxOutputTokens != null) 'builtin_max_output_tokens': builtinMaxOutputTokens,
        if (imageInput != null) 'image_input': imageInput,
        if (audioInput != null) 'audio_input': audioInput,
        if (videoInput != null) 'video_input': videoInput,
        if (pdfInput != null) 'pdf_input': pdfInput,
        'supports_image': supportsImage,
        'supports_audio': supportsAudio,
        'supports_video': supportsVideo,
        'supports_pdf': supportsPdf,
        if (pricing != null) 'pricing': pricing!.toJson(),
        if (builtinPricing != null) 'builtin_pricing': builtinPricing!.toJson(),
      };
}

class ModelProviderAdminView {
  const ModelProviderAdminView({
    required this.id,
    required this.name,
    required this.baseUrl,
    this.protocol = ZiModelProtocol.openaiChat,
    this.hasApiKey = false,
    this.apiKeySource = 'none',
    this.enabled = true,
    this.apiKeyHint,
    this.apiKey,
    this.fetchStatus = 'idle',
    this.fetchLatencyMs,
    this.fetchError,
    this.fetchedModels = const [],
    this.models = const [],
  });

  final String id;
  final String name;
  final String baseUrl;
  final ZiModelProtocol protocol;
  final bool hasApiKey;
  final String apiKeySource;
  final bool enabled;
  final String? apiKeyHint;
  final String? apiKey;
  final String fetchStatus; // idle | ok | auth | error
  final int? fetchLatencyMs;
  final String? fetchError;
  final List<String> fetchedModels;
  final List<AdminModelItemView> models;

  factory ModelProviderAdminView.fromMap(Map<Object?, Object?> m) => ModelProviderAdminView(
        id: _str(m['id']),
        name: _str(m['name'] ?? m['id']),
        baseUrl: _str(m['base_url']),
        protocol: ZiModelProtocol.fromWire(m['protocol']?.toString()),
        hasApiKey: m['has_api_key'] == true,
        apiKeySource: _str(m['api_key_source'] ?? 'none'),
        enabled: m['enabled'] != false,
        apiKeyHint: _adminOptStr(m['api_key_hint']),
        apiKey: _adminOptStr(m['api_key']),
        fetchStatus: _str(m['fetch_status'] ?? 'idle'),
        fetchLatencyMs: _asNullableInt(m['fetch_latency_ms']),
        fetchError: _adminOptStr(m['fetch_error']),
        fetchedModels: _strList(m['fetched_models']),
        models: _mapList(m['models'], AdminModelItemView.fromMap),
      );

  Map<String, Object?> toJson() => {
        'id': id,
        'name': name,
        'base_url': baseUrl,
        'protocol': protocol.wire,
        'has_api_key': hasApiKey,
        'api_key_source': apiKeySource,
        'enabled': enabled,
        if (apiKeyHint != null) 'api_key_hint': apiKeyHint,
        if (apiKeyHint != null) if (apiKey != null) 'api_key': apiKey,
        'fetch_status': fetchStatus,
        if (fetchLatencyMs != null) 'fetch_latency_ms': fetchLatencyMs,
        if (fetchError != null) 'fetch_error': fetchError,
        'fetched_models': fetchedModels,
        'models': [for (final item in models) item.toJson()],
      };
}

class ModelAdminSnapshotView {
  const ModelAdminSnapshotView({
    this.defaultModel = '',
    this.imageModel,
    this.defaultContextWindow = 400000,
    this.compactionSummaryPercent = 95,
    this.compactionKeepPercent = 8,
    this.globalEffort,
    this.modelsDevCount = 0,
    this.modelsDevCached = false,
    this.providers = const [],
  });

  final String defaultModel;
  final String? imageModel;
  final int defaultContextWindow;
  final int compactionSummaryPercent;
  final int compactionKeepPercent;
  final String? globalEffort;
  final int modelsDevCount;
  final bool modelsDevCached;
  final List<ModelProviderAdminView> providers;

  List<ModelCatalogEntry> get catalogEntries => [
        for (final p in providers)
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

  factory ModelAdminSnapshotView.fromMap(Map<Object?, Object?> m) => ModelAdminSnapshotView(
        defaultModel: _str(m['default_model']),
        imageModel: _adminOptStr(m['image_model']),
        defaultContextWindow: _asNullableInt(m['default_context_window']) ?? 400000,
        compactionSummaryPercent: (_asNullableInt(m['compaction_summary_percent']) ?? 95).clamp(60, 100),
        compactionKeepPercent: (_asNullableInt(m['compaction_keep_percent']) ?? 8).clamp(1, 40),
        globalEffort: _adminOptStr(m['global_effort']),
        modelsDevCount: _asNullableInt(m['models_dev_count']) ?? 0,
        modelsDevCached: m['models_dev_cached'] == true,
        providers: _mapList(m['providers'], ModelProviderAdminView.fromMap),
      );

  Map<String, Object?> toJson() => {
        'default_model': defaultModel,
        if (imageModel != null) 'image_model': imageModel,
        'default_context_window': defaultContextWindow,
        'compaction_summary_percent': compactionSummaryPercent,
        'compaction_keep_percent': compactionKeepPercent,
        if (globalEffort != null) 'global_effort': globalEffort,
        'models_dev_count': modelsDevCount,
        'models_dev_cached': modelsDevCached,
        'providers': [for (final p in providers) p.toJson()],
      };
}

class FetchProviderModelsResultView {
  const FetchProviderModelsResultView({
    required this.providerId,
    required this.ok,
    this.statusCode,
    required this.fetchStatus,
    this.latencyMs,
    this.endpointUrl = '',
    this.models = const [],
    this.error,
    this.snapshot = const ModelAdminSnapshotView(),
  });

  final String providerId;
  final bool ok;
  final int? statusCode;
  final String fetchStatus;
  final int? latencyMs;
  final String endpointUrl;
  final List<String> models;
  final String? error;
  final ModelAdminSnapshotView snapshot;

  factory FetchProviderModelsResultView.fromMap(Map<Object?, Object?> m) => FetchProviderModelsResultView(
        providerId: _str(m['provider_id']),
        ok: m['ok'] == true,
        statusCode: _asNullableInt(m['status_code']),
        fetchStatus: _str(m['fetch_status'] ?? 'error'),
        latencyMs: _asNullableInt(m['latency_ms']),
        endpointUrl: _str(m['endpoint_url']),
        models: _strList(m['models']),
        error: _adminOptStr(m['error']),
        snapshot: m['snapshot'] is Map
            ? ModelAdminSnapshotView.fromMap(m['snapshot'] as Map)
            : const ModelAdminSnapshotView(),
      );
}

class ProtocolProbeDetailView {
  const ProtocolProbeDetailView({
    required this.protocol,
    required this.supported,
    required this.verified,
    this.statusCode,
    this.latencyMs,
    this.endpointUrl = '',
    this.reason,
  });

  final ZiModelProtocol protocol;
  final bool supported;
  final bool verified;
  final int? statusCode;
  final int? latencyMs;
  final String endpointUrl;
  final String? reason;

  factory ProtocolProbeDetailView.fromMap(Map<Object?, Object?> m) => ProtocolProbeDetailView(
        protocol: ZiModelProtocol.fromWire(_str(m['protocol'])),
        supported: m['supported'] == true,
        verified: m['verified'] == true,
        statusCode: _asNullableInt(m['status_code']),
        latencyMs: _asNullableInt(m['latency_ms']),
        endpointUrl: _str(m['endpoint_url']),
        reason: _adminOptStr(m['reason']),
      );
}

class DetectProviderProtocolResultView {
  const DetectProviderProtocolResultView({
    required this.ok,
    this.recommendedProtocol,
    this.supportedProtocols = const [],
    this.probeDetails = const [],
    this.discoveredModels = const [],
    this.error,
  });

  final bool ok;
  final ZiModelProtocol? recommendedProtocol;
  final List<ZiModelProtocol> supportedProtocols;
  final List<ProtocolProbeDetailView> probeDetails;
  final List<String> discoveredModels;
  final String? error;

  factory DetectProviderProtocolResultView.fromMap(Map<Object?, Object?> m) => DetectProviderProtocolResultView(
        ok: m['ok'] == true,
        recommendedProtocol:
            m['recommended_protocol'] != null ? ZiModelProtocol.fromWire(_str(m['recommended_protocol'])) : null,
        supportedProtocols: [
          if (m['supported_protocols'] is List)
            for (final raw in m['supported_protocols'] as List)
              if (_adminOptStr(raw) != null) ZiModelProtocol.fromWire(_str(raw)),
        ],
        probeDetails: [
          if (m['probe_details'] is List)
            for (final raw in m['probe_details'] as List)
              if (raw is Map) ProtocolProbeDetailView.fromMap(raw),
        ],
        discoveredModels: _strList(m['discovered_models']),
        error: _adminOptStr(m['error']),
      );
}

class ZiProviderModelGroup {
  const ZiProviderModelGroup({required this.provider, required this.models});
  final ProviderCatalogEntry provider;
  final List<ModelCatalogEntry> models;
}

ModelCatalogEntry? ziResolveCatalogEntry(List<ModelCatalogEntry> catalog, String? raw) {
  final target = (raw ?? '').trim();
  if (target.isEmpty || catalog.isEmpty) return null;
  final shortTarget = ziShortModelId(target);
  for (final m in catalog) {
    final shortId = ziShortModelId(m.id);
    if (m.id == target || (shortId.isNotEmpty && shortId == shortTarget)) return m;
  }
  for (final m in catalog) {
    if (m.matchesModel(target)) return m;
  }
  return null;
}

List<ZiProviderModelGroup> ziGroupModelsByProvider(
  List<ProviderCatalogEntry> providers,
  List<ModelCatalogEntry> catalog, {
  bool includeEmpty = false,
}) {
  final ordered = <ProviderCatalogEntry>[];
  final buckets = <String, List<ModelCatalogEntry>>{};
  final disabledIds = <String>{for (final prov in providers) if (!prov.enabled && prov.id.isNotEmpty) prov.id};
  for (final prov in providers) {
    if (prov.id.isNotEmpty && prov.enabled && !buckets.containsKey(prov.id)) {
      ordered.add(prov);
      buckets[prov.id] = <ModelCatalogEntry>[];
    }
  }
  for (final m in catalog) {
    final pid = m.provider.isNotEmpty
        ? m.provider
        : (ordered.length == 1 ? ordered.first.id : 'default');
    if (disabledIds.contains(pid)) continue;
    final list = buckets.putIfAbsent(pid, () {
      ordered.add(ProviderCatalogEntry(id: pid, name: pid, protocol: m.protocol, baseUrl: m.baseUrl));
      return <ModelCatalogEntry>[];
    });
    list.add(m);
  }
  return [
    for (final p in ordered)
      if (includeEmpty || buckets[p.id]!.isNotEmpty)
        ZiProviderModelGroup(provider: p, models: buckets[p.id]!),
  ];
}
