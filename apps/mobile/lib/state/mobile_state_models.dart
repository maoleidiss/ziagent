part of 'mobile_state.dart';

enum MobileTab { sessions, home, moments, settings }

class MobileOptimisticInput {
  const MobileOptimisticInput({
    required this.clientId,
    required this.text,
    required this.mode,
    required this.createdMs,
    this.attachments = const [],
    this.rawAttachments = const [],
    this.rawImages = const [],
    this.failedError,
    this.isCompanion = false,
    this.intentId,
  });

  final String clientId;
  final String text;
  final String mode;
  final int createdMs;
  final List<DisplayAttachment> attachments;
  final List<Map<String, Object?>> rawAttachments;
  final List<Map<String, String>> rawImages;
  final String? failedError;
  final bool isCompanion;

  /// 首次提交铸造的命令意图 ID（与首次下发的 request_id/clientId 同值）：失败记录必须保存
  /// 并由重试复用，服务端按 request_id 去重、且乐观气泡靠该值与服务端回显对齐调和。
  /// 旧记录缺失时回退到 [clientId]。
  final String? intentId;

  String get requestIntentId => intentId ?? clientId;

  bool get hasFailed => failedError != null && failedError!.isNotEmpty;

  MobileOptimisticInput withFailure(String? error) => MobileOptimisticInput(
        clientId: clientId,
        text: text,
        mode: mode,
        createdMs: createdMs,
        attachments: attachments,
        rawAttachments: rawAttachments,
        rawImages: rawImages,
        failedError: error,
        isCompanion: isCompanion,
        intentId: intentId,
      );
}

class MobileAppState {
  static const String localNewPrefix = 'local_new_';
  static bool isLocalDraftId(String? sessionId) =>
      sessionId != null && sessionId.startsWith(localNewPrefix);

  const MobileAppState({
    this.tab = MobileTab.sessions,
    this.drawerOpen = false,
    this.fontScale = 1.0,
    this.auraIntensity = 1.0,
    this.ziAvatarSize = 70.0,
    this.ziNameScale = 1.0,
    this.telemetry = const LinkTelemetryView(),
    this.hostVault = const ZiHostVault(),
    ZiLinkCredentials? credentials,
    this.hostLastSessions = const {},
    this.catalog = const SessionCatalog(workspace: '', open: []),
    this.activeSessionId,
    this.sessions = const {},
    this.optimisticInputs = const {},
    this.loadingSessionIds = const {},
    this.creatingSession = false,
    this.historyStatus = '',
    this.sessionFailure = '',
    this.companionSessionId,
    this.companionStatus = const CompanionStatusView(),
    this.delegations = const [],
    this.bots = const [],
    this.botSettings = const BotGlobalSettingsView(),
    this.botSessions = const {},
    this.groups = const [],
    this.activeBotScope,
    this.activeBotName,
    this.activeBotSessionId,
    this.activeGroup,
    this.momentsPosts = const [],
    this.momentsNotes = const [],
    this.profile = const PersonalProfileView(),
    this.momentsSubTab = 'posts',
    this.momentsCategory = 'all',
    this.momentsPostFilter = 'all',
    this.momentsTag,
    this.postsSearchQuery = '',
    this.notesSearchQuery = '',
    this.hideNavDock = false,
    this.modelAdmin = const ModelAdminSnapshotView(),
    this.selectedEffort,
    this.thoughtDefaultExpanded = false,
    this.archivedSessions = const [],
    this.sendOnEnter = true,
    this.asyncMode = 'steer',
    this.streamRender = true,
    this.autoScrollOnReply = true,
    this.copyPlainText = false,
    this.highFpsWave = true,
    this.glassBoost = true,
    this.hapticsEnabled = true,
    this.localAvatarPreset = 'initial',
    this.formFactor = 'phone',
    this.toastMessage,
    this.uploadProgress,
    this.draftRestoreEvent,
    this.commandDataEvent,
    this.sessionMigratedEvent,
    this.deepChatDraft,
    this.openMomentComposeRequested = false,
    this.pairingBusy = false,
    this.botChatOpen = false,
    this.drawerTabRequest,
    this.glassParams = const {},
    this.drawerGroupMode = 'time',
    this.drawerGroupExpanded = const {},
    this.settingsSectionRequest,
  }) : _legacyCredentials = credentials;

  final MobileTab tab;
  final bool drawerOpen;
  final double fontScale;
  final double auraIntensity;
  final double ziAvatarSize;
  final double ziNameScale;
  final LinkTelemetryView telemetry;
  final ZiHostVault hostVault;
  final ZiLinkCredentials? _legacyCredentials;
  final Map<String, String> hostLastSessions;
  final SessionCatalog catalog;
  final String? activeSessionId;
  final Map<String, SessionStateView> sessions;
  final Map<String, List<MobileOptimisticInput>> optimisticInputs;
  final Set<String> loadingSessionIds;
  final bool creatingSession;
  final String historyStatus, sessionFailure;
  final String? companionSessionId;
  final CompanionStatusView companionStatus;
  final List<DelegationRecordView> delegations;
  final List<BotSummaryView> bots;
  final BotGlobalSettingsView botSettings;
  final Map<String, List<BotSessionEntryView>> botSessions;
  final List<GroupSummaryView> groups;
  final String? activeBotScope;
  final String? activeBotName;
  final String? activeBotSessionId;
  final GroupViewState? activeGroup;
  final List<MomentPostView> momentsPosts;
  final List<PersonalNoteView> momentsNotes;
  final PersonalProfileView profile;
  final String momentsSubTab; // posts | notes
  final String momentsCategory; // all | <category from items>
  final String momentsPostFilter; // all | media | text | liked
  final String? momentsTag;
  final String postsSearchQuery;
  final String notesSearchQuery;
  final bool hideNavDock;
  final ModelAdminSnapshotView modelAdmin;
  final String? selectedEffort;
  final bool thoughtDefaultExpanded;
  final List<SessionSummary> archivedSessions;
  final bool sendOnEnter;
  final String asyncMode; // steer | queue
  final bool streamRender;
  final bool autoScrollOnReply;
  final bool copyPlainText;
  final bool highFpsWave;
  final bool glassBoost;
  final bool hapticsEnabled;
  final String localAvatarPreset;
  final String formFactor; // phone | tablet
  final String? toastMessage;
  final String? uploadProgress;
  final ({int seq, String sessionId, String text, List<Map<String, Object?>> attachments})? draftRestoreEvent;
  final ({int seq, String title, Object? data})? commandDataEvent;
  final ({int seq, String fromId, String toId})? sessionMigratedEvent;
  final String? deepChatDraft;
  final bool openMomentComposeRequested;
  final bool pairingBusy;
  /// 会话抽屉分组模式：time | project | time_project | project_time（持久化，与桌面端四模式对齐）。
  final String drawerGroupMode;
  final Map<String, bool> drawerGroupExpanded;
  /// 外部（抽屉底部快捷栏）请求打开设置页指定分区，消费后清除。
  final String? settingsSectionRequest;
  /// Bot 对话内嵌层是否打开（融合进会话页后替代独立 Bot 页）。
  final bool botChatOpen;
  /// 外部请求切换抽屉页签（通知点击 Bot 消息时落到会话页 Bot 页签），消费后清除。
  final String? drawerTabRequest;
  /// 分组件液态玻璃参数（缺省分组件走来源包默认参数）。
  final Map<GlassScope, LiquidGlassParams> glassParams;

  ZiMobilePalette get palette => ZiMobilePalette.white;
  ZiHostVault get hostsVault {
    if (!hostVault.isEmpty) return hostVault;
    final legacy = _legacyCredentials;
    if (legacy != null && legacy.deviceToken.isNotEmpty) {
      return ZiHostVault(
        hosts: [legacy],
        primaryHostId: legacy.peerEndpointId,
        activeHostId: legacy.peerEndpointId,
      );
    }
    return const ZiHostVault();
  }

  ZiLinkCredentials? get credentials => hostsVault.activeHost;
  List<ZiLinkCredentials> get pairedHosts => hostsVault.hosts;
  bool get hasMultipleHosts => hostsVault.isMulti;
  SessionStateView? get activeSession =>
      activeSessionId == null ? null : sessions[activeSessionId];
  SessionStateView? get companionSession =>
      companionSessionId == null ? null : sessions[companionSessionId];
  SessionStateView? get activeBotSession =>
      activeBotSessionId == null ? null : sessions[activeBotSessionId];
  bool get isPaired =>
      credentials != null && credentials!.deviceToken.isNotEmpty;

  MobileAppState copyWith({
    MobileTab? tab,
    bool? drawerOpen,
    double? fontScale,
    double? auraIntensity,
    double? ziAvatarSize,
    double? ziNameScale,
    LinkTelemetryView? telemetry,
    ZiHostVault? hostVault,
    ZiLinkCredentials? credentials,
    bool clearCredentials = false,
    Map<String, String>? hostLastSessions,
    SessionCatalog? catalog,
    String? activeSessionId,
    bool clearActiveSession = false,
    Map<String, SessionStateView>? sessions,
    Map<String, List<MobileOptimisticInput>>? optimisticInputs,
    Set<String>? loadingSessionIds,
    bool? creatingSession,
    String? historyStatus, String? sessionFailure,
    String? companionSessionId,
    bool clearCompanionSession = false,
    CompanionStatusView? companionStatus,
    List<DelegationRecordView>? delegations,
    List<BotSummaryView>? bots,
    BotGlobalSettingsView? botSettings,
    Map<String, List<BotSessionEntryView>>? botSessions,
    List<GroupSummaryView>? groups,
    String? activeBotScope,
    String? activeBotName,
    String? activeBotSessionId,
    bool clearActiveBot = false,
    GroupViewState? activeGroup,
    bool clearActiveGroup = false,
    List<MomentPostView>? momentsPosts,
    List<PersonalNoteView>? momentsNotes,
    PersonalProfileView? profile,
    String? momentsSubTab,
    String? momentsCategory,
    String? momentsPostFilter,
    String? momentsTag,
    bool clearMomentsTag = false,
    String? postsSearchQuery,
    String? notesSearchQuery,
    bool? hideNavDock,
    ModelAdminSnapshotView? modelAdmin,
    String? selectedEffort,
    bool clearSelectedEffort = false,
    bool? thoughtDefaultExpanded,
    List<SessionSummary>? archivedSessions,
    bool? sendOnEnter,
    String? asyncMode,
    bool? streamRender,
    bool? autoScrollOnReply,
    bool? copyPlainText,
    bool? highFpsWave,
    bool? glassBoost,
    bool? hapticsEnabled,
    String? localAvatarPreset,
    String? formFactor,
    String? toastMessage,
    bool clearToast = false,
    String? uploadProgress,
    bool clearUploadProgress = false,
    ({int seq, String sessionId, String text, List<Map<String, Object?>> attachments})? draftRestoreEvent,
    ({int seq, String title, Object? data})? commandDataEvent,
    bool clearCommandDataEvent = false,
    ({int seq, String fromId, String toId})? sessionMigratedEvent,
    String? deepChatDraft,
    bool clearDeepChatDraft = false,
    bool? openMomentComposeRequested,
    bool? pairingBusy,
    bool? botChatOpen,
    String? drawerTabRequest,
    bool clearDrawerTabRequest = false,
    Map<GlassScope, LiquidGlassParams>? glassParams,
    String? drawerGroupMode,
    Map<String, bool>? drawerGroupExpanded,
    String? settingsSectionRequest,
    bool clearSettingsSectionRequest = false,
  }) {
    final resolvedVault = clearCredentials
        ? const ZiHostVault()
        : (hostVault ??
            (credentials != null
                ? hostsVault.upsertHost(credentials)
                : hostsVault));
    return MobileAppState(
      tab: tab ?? this.tab,
      drawerOpen: drawerOpen ?? this.drawerOpen,
      fontScale: fontScale ?? this.fontScale,
      auraIntensity: auraIntensity ?? this.auraIntensity,
      ziAvatarSize: ziAvatarSize ?? this.ziAvatarSize,
      ziNameScale: ziNameScale ?? this.ziNameScale,
      telemetry: telemetry ?? this.telemetry,
      hostVault: resolvedVault,
      hostLastSessions: hostLastSessions ?? this.hostLastSessions,
      catalog: catalog ?? this.catalog,
      activeSessionId: clearActiveSession
          ? null
          : (activeSessionId ?? this.activeSessionId),
      sessions: sessions ?? this.sessions,
      optimisticInputs: optimisticInputs ?? this.optimisticInputs,
      loadingSessionIds: resolvedVault.activeHostId != hostsVault.activeHostId ? const {} : loadingSessionIds ?? this.loadingSessionIds,
      creatingSession: creatingSession ?? this.creatingSession,
      historyStatus: historyStatus ?? (resolvedVault.activeHostId != hostsVault.activeHostId ? '' : this.historyStatus),
      sessionFailure: sessionFailure ?? (clearActiveSession || activeSessionId != null && activeSessionId != this.activeSessionId ? '' : this.sessionFailure),
      companionSessionId: clearCompanionSession
          ? null
          : (companionSessionId ?? this.companionSessionId),
      companionStatus: companionStatus ?? this.companionStatus,
      delegations: delegations ?? this.delegations,
      bots: bots ?? this.bots,
      botSettings: botSettings ?? this.botSettings,
      botSessions: botSessions ?? this.botSessions,
      groups: groups ?? this.groups,
      activeBotScope:
          clearActiveBot ? null : (activeBotScope ?? this.activeBotScope),
      activeBotName:
          clearActiveBot ? null : (activeBotName ?? this.activeBotName),
      activeBotSessionId: clearActiveBot
          ? null
          : (activeBotSessionId ?? this.activeBotSessionId),
      activeGroup:
          clearActiveGroup ? null : (activeGroup ?? this.activeGroup),
      momentsPosts: momentsPosts ?? this.momentsPosts,
      momentsNotes: momentsNotes ?? this.momentsNotes,
      profile: profile ?? this.profile,
      momentsSubTab: momentsSubTab ?? this.momentsSubTab,
      momentsCategory: momentsCategory ?? this.momentsCategory,
      momentsPostFilter: momentsPostFilter ?? this.momentsPostFilter,
      momentsTag: clearMomentsTag ? null : (momentsTag ?? this.momentsTag),
      postsSearchQuery: postsSearchQuery ?? this.postsSearchQuery,
      notesSearchQuery: notesSearchQuery ?? this.notesSearchQuery,
      hideNavDock: hideNavDock ?? this.hideNavDock,
      modelAdmin: modelAdmin ?? this.modelAdmin,
      selectedEffort: clearSelectedEffort ? null : (selectedEffort ?? this.selectedEffort),
      thoughtDefaultExpanded: thoughtDefaultExpanded ?? this.thoughtDefaultExpanded,
      archivedSessions: archivedSessions ?? this.archivedSessions,
      sendOnEnter: sendOnEnter ?? this.sendOnEnter,
      asyncMode: asyncMode ?? this.asyncMode,
      streamRender: streamRender ?? this.streamRender,
      autoScrollOnReply: autoScrollOnReply ?? this.autoScrollOnReply,
      copyPlainText: copyPlainText ?? this.copyPlainText,
      highFpsWave: highFpsWave ?? this.highFpsWave,
      glassBoost: glassBoost ?? this.glassBoost,
      hapticsEnabled: hapticsEnabled ?? this.hapticsEnabled,
      localAvatarPreset: localAvatarPreset ?? this.localAvatarPreset,
      formFactor: formFactor ?? this.formFactor,
      toastMessage: clearToast ? null : (toastMessage ?? this.toastMessage),
      uploadProgress: clearUploadProgress ? null : (uploadProgress ?? this.uploadProgress),
      draftRestoreEvent: draftRestoreEvent ?? this.draftRestoreEvent,
      commandDataEvent: clearCommandDataEvent ? null : (commandDataEvent ?? this.commandDataEvent),
      sessionMigratedEvent: sessionMigratedEvent ?? this.sessionMigratedEvent,
      deepChatDraft:
          clearDeepChatDraft ? null : (deepChatDraft ?? this.deepChatDraft),
      openMomentComposeRequested:
          openMomentComposeRequested ?? this.openMomentComposeRequested,
      pairingBusy: pairingBusy ?? this.pairingBusy,
      botChatOpen: botChatOpen ?? this.botChatOpen,
      drawerTabRequest: clearDrawerTabRequest
          ? null
          : (drawerTabRequest ?? this.drawerTabRequest),
      glassParams: glassParams ?? this.glassParams,
      drawerGroupMode: drawerGroupMode ?? this.drawerGroupMode,
      drawerGroupExpanded: drawerGroupExpanded ?? this.drawerGroupExpanded,
      settingsSectionRequest: clearSettingsSectionRequest
          ? null
          : (settingsSectionRequest ?? this.settingsSectionRequest),
    );
  }
}
