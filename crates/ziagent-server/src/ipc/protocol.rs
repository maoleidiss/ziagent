//! ZIMP 本地二进制 IPC 帧协议类型与编解码。
use std::io::{self, IoSlice};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::daemon::{ForkSessionParams, OpenSessionParams, SessionCatalog, SessionSummary, ViewPatch};
use crate::group_orchestrator::GroupPushEvent;
use crate::group_store::{BotRef, GroupCreateRequest, GroupUpdateRequest};
use crate::msgpack::{self, MsgBytes};
use crate::protocol::{
    ArtifactRef, BotSettingsUpdate, BotUpsertRequest, CommandRequest, Failure, Reply,
};
use crate::scheduler::{SchedulePushEvent, ScheduleUpsertRequest};

pub const FRAME_MAGIC: [u8; 4] = *b"ZIMP";
pub const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;
pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcRequest {
    Hello {
        protocol_version: u32,
        token: String,
        #[serde(default)]
        client_name: String,
    },
    Ping {
        ts_ms: u64,
    },
    ListSessions {
        id: String,
        #[serde(default)]
        workspace: Option<PathBuf>,
    },
    OpenSession {
        id: String,
        #[serde(default)]
        params: OpenSessionParams,
    },
    ForkSession {
        id: String,
        #[serde(default)]
        params: ForkSessionParams,
    },
    CloseSession {
        id: String,
        session_id: String,
    },
    DeleteSession {
        id: String,
        session_id: String,
    },
    DeleteSavedSession {
        id: String,
        #[serde(default)]
        workspace: Option<PathBuf>,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        session_dir: Option<PathBuf>,
    },
    Subscribe {
        id: String,
        session_id: String,
        #[serde(default)]
        tail_limit: Option<usize>,
    },
    Unsubscribe {
        id: String,
        session_id: String,
    },
    LoadHistoryBefore {
        id: String,
        session_id: String,
        before_index: usize,
        #[serde(default)]
        limit: Option<usize>,
    },
    Preconnect {
        id: String,
        #[serde(default)]
        session_id: Option<String>,
        #[serde(default)]
        model_reference: Option<String>,
    },
    Command {
        id: String,
        session_id: String,
        request: CommandRequest,
    },
    ReadArtifact {
        id: String,
        session_id: String,
        reference: ArtifactRef,
    },
    ListBots {
        id: String,
        #[serde(default)]
        scope: Option<String>,
    },
    UpsertBot {
        id: String,
        bot: BotUpsertRequest,
    },
    DeleteBot {
        id: String,
        scope: String,
        name: String,
    },
    DispatchBot {
        id: String,
        scope: String,
        name: String,
        prompt: String,
        #[serde(default)]
        urgent: bool,
    },
    GetBotSettings {
        id: String,
    },
    UpdateBotSettings {
        id: String,
        settings: BotSettingsUpdate,
    },
    OpenBotSession {
        id: String,
        scope: String,
        name: String,
        #[serde(default)]
        new_topic: bool,
        #[serde(default)]
        topic: Option<String>,
    },
    ListBotSessions {
        id: String,
        scope: String,
        name: String,
        #[serde(default)]
        include_archived: bool,
    },
    RenameBotSession {
        id: String,
        scope: String,
        name: String,
        topic: String,
        title: String,
    },
    ArchiveBotSession {
        id: String,
        scope: String,
        name: String,
        topic: String,
        archived: bool,
    },
    DeleteBotSession {
        id: String,
        scope: String,
        name: String,
        topic: String,
    },
    ListGroups {
        id: String,
    },
    GetGroup {
        id: String,
        group_id: String,
    },
    CreateGroup {
        id: String,
        req: GroupCreateRequest,
    },
    UpdateGroup {
        id: String,
        group_id: String,
        patch: GroupUpdateRequest,
    },
    DeleteGroup {
        id: String,
        group_id: String,
    },
    SubscribeGroup {
        id: String,
        group_id: String,
    },
    UnsubscribeGroup {
        id: String,
        group_id: String,
    },
    SendGroupMessage {
        id: String,
        group_id: String,
        text: String,
        #[serde(default)]
        mentions: Vec<BotRef>,
        #[serde(default)]
        reply_to_id: Option<String>,
    },
    SetGroupPaused {
        id: String,
        group_id: String,
        paused: bool,
    },
    ContinueGroupRounds {
        id: String,
        group_id: String,
        #[serde(default)]
        new_limit: Option<u32>,
    },
    StopGroupMember {
        id: String,
        group_id: String,
        bot_key: String,
    },
    ClearGroupHistory {
        id: String,
        group_id: String,
    },
    RelayGroupMessage {
        id: String,
        from_group_id: String,
        to_group_id: String,
        text: String,
    },
    OpenPersonalMuse {
        id: String,
        #[serde(default)]
        resume: Option<String>,
    },
    GatewayStatus {
        id: String,
    },
    GatewayConnect {
        id: String,
        platform: String,
        #[serde(default)]
        config: crate::gateway::PlatformConfig,
    },
    GatewayDisconnect {
        id: String,
        platform: String,
        #[serde(default)]
        only_if_pairing: bool,
    },
    MobilePairStart {
        id: String,
        #[serde(default)]
        mode: Option<String>,
    },
    MobilePairCancel {
        id: String,
    },
    MobileDeviceRevoke {
        id: String,
        device_id: String,
    },
    PtyOpen {
        id: String,
        #[serde(default)]
        cwd: Option<String>,
        #[serde(default)]
        cols: Option<u16>,
        #[serde(default)]
        rows: Option<u16>,
        #[serde(default)]
        shell: Option<String>,
        #[serde(default)]
        key: Option<String>,
        #[serde(default)]
        force_new: bool,
    },
    PtyWrite {
        id: String,
        pty_id: String,
        data: MsgBytes,
    },
    PtyResize {
        id: String,
        pty_id: String,
        cols: u16,
        rows: u16,
    },
    PtyClose {
        id: String,
        pty_id: String,
    },
    PreviewServeStart {
        id: String,
        root: String,
    },
    PreviewServeStop {
        id: String,
        #[serde(default)]
        root: Option<String>,
    },
    ReadDocumentPreview {
        id: String,
        path: String,
    },
    ReadPdfOutline {
        id: String,
        path: String,
    },
    ReadTablePreview {
        id: String,
        path: String,
        #[serde(default)]
        sheet: Option<usize>,
        #[serde(default)]
        row_offset: Option<usize>,
        #[serde(default)]
        row_limit: Option<usize>,
    },
    ReadFileChunk {
        id: String,
        path: String,
        #[serde(default)]
        offset: u64,
        #[serde(default)]
        length: Option<u32>,
    },
    StatPath {
        id: String,
        path: String,
    },
    WriteTextFile {
        id: String,
        path: String,
        content: String,
        #[serde(default)]
        expected_modified_ms: Option<u64>,
        #[serde(default)]
        force: bool,
    },
    ProbeWorkspace {
        id: String,
        path: String,
    },
    CreateOrOpenProject {
        id: String,
        path: String,
        #[serde(default)]
        create_new: bool,
        #[serde(default)]
        init_git: bool,
        #[serde(default)]
        create_agents_md: bool,
    },
    ListDirectory {
        id: String,
        #[serde(default)]
        path: Option<String>,
    },
    SetDefaultWorkspace {
        id: String,
        #[serde(default)]
        workspace: Option<String>,
    },
    SetDefaultModel {
        id: String,
        model: String,
    },
    GetModelAdminState {
        id: String,
    },
    SaveModelProvider {
        id: String,
        req: crate::model_admin::SaveProviderRequest,
    },
    DeleteModelProvider {
        id: String,
        provider_id: String,
    },
    FetchProviderModels {
        id: String,
        req: crate::model_admin::FetchProviderModelsRequest,
    },
    DetectProviderProtocol {
        id: String,
        req: crate::model_admin::DetectProviderProtocolRequest,
    },
    UpsertProviderModel {
        id: String,
        req: crate::model_admin::UpsertProviderModelRequest,
    },
    DeleteProviderModel {
        id: String,
        provider_id: String,
        model_id: String,
    },
    AddFetchedModels {
        id: String,
        provider_id: String,
        request_ids: Vec<String>,
    },
    UpdateModelPolicy {
        id: String,
        req: crate::model_admin::UpdateModelPolicyRequest,
    },
    SyncModelsDev {
        id: String,
    },
    GetUsageStats {
        id: String,
        #[serde(default)]
        query: ziagent_harness::usage::UsageQuery,
    },
    ListModelPricing {
        id: String,
    },
    UpsertModelPricing {
        id: String,
        rule: ziagent_harness::usage::ModelPricingRule,
    },
    DeleteModelPricing {
        id: String,
        pattern: String,
        #[serde(default)]
        provider: Option<String>,
    },
    ListSchedules {
        id: String,
    },
    GetScheduleTimeline {
        id: String,
        range_start_ms: u64,
        range_end_ms: u64,
        #[serde(default)]
        project: Option<String>,
        #[serde(default)]
        status: Option<String>,
    },
    UpsertSchedule {
        id: String,
        req: ScheduleUpsertRequest,
    },
    DeleteSchedule {
        id: String,
        job_id: String,
    },
    ToggleSchedule {
        id: String,
        job_id: String,
        enabled: bool,
    },
    RunScheduleNow {
        id: String,
        job_id: String,
    },
    GetScheduleRuns {
        id: String,
        job_id: String,
        #[serde(default)]
        limit: Option<usize>,
    },
    PeerMeshList {
        id: String,
    },
    PeerMeshPair {
        id: String,
        qr_payload: String,
    },
    PeerMeshRemove {
        id: String,
        peer: String,
    },
    PeerMeshSyncPersonal {
        id: String,
        peer: String,
    },
    PeerMeshRemoteSessions {
        id: String,
        peer: String,
    },
    PeerMeshRemoteCommand {
        id: String,
        peer: String,
        #[serde(default)]
        session_id: Option<String>,
        #[serde(default)]
        workspace: Option<String>,
        message: String,
    },
    ListArchivedSessions {
        id: String,
    },
    ArchiveSession {
        id: String,
        #[serde(default)]
        session_id: Option<String>,
        #[serde(default)]
        workspace: Option<PathBuf>,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        session_dir: Option<PathBuf>,
        #[serde(default)]
        title: Option<String>,
    },
    RestoreArchivedSession {
        id: String,
        #[serde(default)]
        unique_key: Option<String>,
        #[serde(default)]
        session_dir: Option<String>,
        #[serde(default)]
        session_id: Option<String>,
    },
    DeleteArchivedSession {
        id: String,
        #[serde(default)]
        unique_key: Option<String>,
        #[serde(default)]
        workspace: Option<PathBuf>,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        session_dir: Option<PathBuf>,
        #[serde(default)]
        session_id: Option<String>,
    },
    ShutdownDaemon {
        id: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RpcBody {
    Catalog { catalog: SessionCatalog },
    Opened { summary: SessionSummary },
    Closed { session_id: String },
    Subscribed { session_id: String },
    Unsubscribed { session_id: String },
    HistoryPage {
        session_id: String,
        items_offset: usize,
        total_items: usize,
        items: Vec<crate::protocol::DisplayItem>,
    },
    CommandReply { reply: Reply },
    CommandFailure { failure: Failure },
    Artifact { mime: String, data: MsgBytes },
    Json { data: serde_json::Value },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcPush {
    HelloAck {
        protocol_version: u32,
        daemon_pid: u32,
        catalog: SessionCatalog,
        #[serde(default)]
        default_model: String,
        #[serde(default)]
        model_catalog: Vec<serde_json::Value>,
        #[serde(default)]
        configured_providers: Vec<serde_json::Value>,
    },
    Pong {
        ts_ms: u64,
    },
    Response {
        id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<RpcBody>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    Patch {
        session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stable_history: Option<bool>,
        patch: Box<ViewPatch>,
    },
    CatalogChanged {
        catalog: SessionCatalog,
    },
    ModelCatalogChanged {
        default_model: String,
        model_catalog: Vec<serde_json::Value>,
        configured_providers: Vec<serde_json::Value>,
        admin: crate::model_admin::ModelAdminSnapshot,
    },
    GroupEvent {
        event: GroupPushEvent,
    },
    BotEvent {
        event: serde_json::Value,
    },
    ScheduleEvent {
        event: SchedulePushEvent,
    },
    GatewayEvent {
        snapshot: crate::gateway::GatewaySnapshot,
    },
    PtyOutput {
        pty_id: String,
        data: MsgBytes,
    },
    PtyScreen {
        pty_id: String,
        screen: ziagent_tools::TermScreenSnapshot,
    },
    PtyExit {
        pty_id: String,
        code: Option<i32>,
    },
    Error {
        message: String,
    },
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(super) enum IpcJsonResponseRef<'a, T: Serialize> {
    Response {
        id: &'a str,
        ok: bool,
        body: RpcJsonBodyRef<'a, T>,
    },
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(super) enum RpcJsonBodyRef<'a, T: Serialize> {
    Json { data: &'a T },
}

pub fn encode_frame<T: Serialize>(msg: &T) -> Result<Vec<u8>, String> {
    msgpack::to_framed_vec(FRAME_MAGIC, MAX_FRAME_BYTES, msg).map_err(|e| e.to_string())
}

pub(super) fn encode_json_rpc_frame<T: Serialize>(id: &str, res: Result<T, String>) -> Result<Vec<u8>, String> {
    match res {
        Ok(data) => encode_frame(&IpcJsonResponseRef::Response {
            id,
            ok: true,
            body: RpcJsonBodyRef::Json { data: &data },
        }),
        Err(err) => encode_frame(&IpcPush::Response {
            id: id.to_owned(),
            ok: false,
            body: None,
            error: Some(err),
        }),
    }
}

pub(super) fn parse_frame_len(header: [u8; 8]) -> io::Result<usize> {
    if header[0..4] != FRAME_MAGIC {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "非法 ZIMP 帧头"));
    }
    let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if len == 0 || len > MAX_FRAME_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("非法帧长度：{len}")));
    }
    Ok(len)
}

pub(crate) async fn read_tokio_frame<R: AsyncRead + Unpin>(reader: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut header = [0u8; 8];
    let n = reader.read(&mut header).await?;
    if n == 0 {
        return Ok(None);
    }
    if n < header.len() {
        reader.read_exact(&mut header[n..]).await?;
    }
    let mut body = vec![0u8; parse_frame_len(header)?];
    reader.read_exact(&mut body).await?;
    Ok(Some(body))
}

pub(crate) async fn write_tokio_frame<W: AsyncWrite + Unpin>(writer: &mut W, frame: &[u8]) -> io::Result<()> {
    writer.write_all(frame).await?;
    writer.flush().await
}

pub(super) async fn write_frame_batch<W: AsyncWrite + Unpin>(
    writer: &mut W,
    frames: &[Vec<u8>],
) -> io::Result<()> {
    if frames.len() == 1 {
        return write_tokio_frame(writer, &frames[0]).await;
    }
    let mut idx = 0usize;
    let mut offset = 0usize;
    while idx < frames.len() {
        let mut slices = [IoSlice::new(&[]); 16];
        let mut count = 0usize;
        while idx + count < frames.len() && count < slices.len() {
            let slice = if count == 0 {
                &frames[idx][offset..]
            } else {
                &frames[idx + count][..]
            };
            slices[count] = IoSlice::new(slice);
            count += 1;
        }
        let written = writer.write_vectored(&slices[..count]).await?;
        if written == 0 {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "IPC 写入归零"));
        }
        let mut remain = written;
        while remain > 0 && idx < frames.len() {
            let avail = frames[idx].len() - offset;
            if remain < avail {
                offset += remain;
                remain = 0;
            } else {
                remain -= avail;
                idx += 1;
                offset = 0;
            }
        }
    }
    writer.flush().await
}

