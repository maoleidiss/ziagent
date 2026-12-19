//! 进程内零拷贝 `/v1/*` REST 路由层（专供 `iroh_remote` 单栈 QUIC `0x01 RPC` 分发，不绑定任何 TCP 端口或旧 WS 服务）。
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::json;
use std::{net::SocketAddr, path::PathBuf, sync::Arc, sync::atomic::Ordering, time::Duration};
use tokio::sync::{RwLock, Semaphore};
use ziagent_harness::{
    command_service::{Command, CommandRequest, Reply},
    execution::{ArtifactRef, Failure, FailureCode, RunBudget},
};

use crate::daemon::{OpenSessionParams, SessionManager};
use crate::group_store::{BotRef, GroupCreateRequest, GroupUpdateRequest};
use crate::protocol::{
    BotSettingsUpdate, BotUpsertRequest, ClientKind, ClientProfile, EntrypointCapabilities,
    EntrypointKind, EntrypointProfile,
};

const MAX_ARTIFACT: u64 = 16 * 1024 * 1024;

#[path = "history_mirror.rs"]
mod history_mirror;

struct Api {
    pub(super) manager: Arc<SessionManager>,
    history: Arc<tokio::sync::Mutex<Vec<history_mirror::Snapshot>>>,
    default_session_id: RwLock<String>,
    token: String,
    address: SocketAddr,
    requests: Semaphore,
    pairing: Arc<crate::pairing::PairingGate>,
    iroh_endpoint: Option<iroh::Endpoint>,
}

#[derive(Clone, Copy)]
pub(super) struct PairedMobileAuth;

/// 供 `iroh_remote` 单栈 QUIC 服务端在进程内零拷贝分发全量 `/v1/*` 路由（不绑定任何 TCP 端口）。
pub(crate) fn build_inprocess_router_with_iroh(
    manager: Arc<SessionManager>,
    default_session_id: String,
    pairing: Arc<crate::pairing::PairingGate>,
    iroh_endpoint: Option<iroh::Endpoint>,
) -> Router {
    build_router_with_token(manager, default_session_id, pairing, iroh_endpoint).0
}

fn build_router_with_token(
    manager: Arc<SessionManager>,
    default_session_id: String,
    pairing: Arc<crate::pairing::PairingGate>,
    iroh_endpoint: Option<iroh::Endpoint>,
) -> (Router, String) {
    pairing.allow_host("ziagent-iroh.local");
    // 内部随机占位令牌，永远不对外暴露；外部移动端仅凭 PairingGate 签发的 zidev_ 设备令牌鉴权。
    let token = format!(
        "internal_{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    let api = Arc::new(Api {
        manager,
        default_session_id: RwLock::new(default_session_id),
        token: token.clone(),
        address: SocketAddr::from(([127, 0, 0, 1], 0)),
        requests: Semaphore::new(32),
        history: Default::default(),
        pairing,
        iroh_endpoint,
    });
    (build_router(api), token)
}

fn build_router(api: Arc<Api>) -> Router {
    let command_routes = Router::new()
        .route("/v1/sessions/{id}/commands", post(named_command))
        .route("/v1/commands", post(command))
        .layer(DefaultBodyLimit::max(16 * 1024 * 1024));
    let protected = Router::new()
        .route("/health", get(health))
        .route("/v1/pair", post(issue_pair))
        .route("/v1/pair/cancel", post(cancel_pair))
        .route("/v1/devices", get(list_devices))
        .route("/v1/devices/{id}", axum::routing::delete(revoke_device))
        .route("/v1/session", get(session))
        .route("/v1/sessions", get(list_sessions))
        .route("/v1/sessions/open", post(open_session))
        .route("/v1/sessions/fork", post(session_ops::fork_session))
        .route("/v1/sessions/saved/delete", post(session_ops::delete_saved_session))
        .route("/v1/sessions/archive", post(session_ops::archive_session))
        .route("/v1/sessions/archived", get(session_ops::list_archived_sessions))
        .route("/v1/sessions/archived/restore", post(session_ops::restore_archived_session))
        .route("/v1/sessions/archived/delete", post(session_ops::delete_archived_session))
        .route("/v1/sessions/export", post(session_ops::export_session_markdown))
        .route(
            "/v1/sessions/{id}",
            get(named_session).delete(session_ops::delete_open_session),
        )
        .route("/v1/sessions/{id}/close", post(close_session))
        .route("/v1/workspaces", get(session_ops::list_workspaces))
        .route("/v1/workspaces/project", post(session_ops::create_or_open_project))
        .route("/v1/sessions/{id}/events", get(named_events))
        .route("/v1/sessions/{id}/history", get(load_history_before))
        .route("/v1/sessions/{id}/mirror", get(history_mirror::serve))
        .route("/v1/history/changes", post(history_mirror::changes))
        .route("/v1/sessions/{id}/artifacts", post(named_artifact))
        .route("/v1/runs/{id}", get(run))
        .route("/v1/agents", get(agents))
        .route("/v1/bots", get(list_bots).post(upsert_bot))
        .route("/v1/bots/{scope}/{name}", get(get_bot).delete(delete_bot))
        .route("/v1/bots/{scope}/{name}/open", post(open_bot))
        .route("/v1/bots/{scope}/{name}/dispatch", post(dispatch_bot))
        .route("/v1/bots/{scope}/{name}/sessions", get(list_bot_sessions))
        .route("/v1/bots/{scope}/{name}/sessions/rename", post(rename_bot_session))
        .route("/v1/bots/{scope}/{name}/sessions/archive", post(archive_bot_session))
        .route("/v1/bots/{scope}/{name}/sessions/delete", post(delete_bot_session))
        .route("/v1/bot-settings", get(get_bot_settings).post(update_bot_settings))
        .route("/v1/groups", get(list_groups).post(create_group))
        .route(
            "/v1/groups/{id}",
            get(get_group).patch(update_group).delete(delete_group),
        )
        .route("/v1/groups/{id}/messages", post(send_group_message))
        .route("/v1/groups/{id}/pause", post(pause_group))
        .route("/v1/groups/{id}/continue", post(continue_group))
        .route("/v1/groups/{id}/stop-member", post(stop_group_member))
        .route("/v1/groups/{id}/clear", post(clear_group))
        .route("/v1/groups/{id}/relay", post(relay_group))
        .route("/v1/personal/open", post(open_personal_muse))
        .route("/v1/personal/memory", get(personal_memory))
        .merge(personal_api::personal_routes())
        .route("/v1/peers", get(list_peers))
        .route("/v1/peers/pair", post(pair_peer))
        .route("/v1/peers/{id}", axum::routing::delete(remove_peer))
        .route("/v1/peers/incoming-message", post(incoming_peer_message))
        .route("/v1/peers/sync-personal", post(sync_personal_peer))
        .route("/v1/usage", get(usage_stats))
        .route(
            "/v1/model-pricing",
            get(list_pricing).post(upsert_pricing).delete(delete_pricing),
        )
        .route(
            "/v1/model-providers",
            get(get_model_providers).post(save_model_provider_http),
        )
        .route(
            "/v1/model-providers/{id}",
            axum::routing::delete(delete_model_provider_http),
        )
        .route(
            "/v1/model-providers/{id}/fetch",
            post(fetch_provider_models_http),
        )
        .route(
            "/v1/model-providers/detect-protocol",
            post(detect_provider_protocol_http),
        )
        .route(
            "/v1/model-providers/{id}/models",
            post(upsert_provider_model_http),
        )
        .route(
            "/v1/model-providers/{id}/models/batch",
            post(add_fetched_models_http),
        )
        .route(
            "/v1/model-providers/{id}/models/{model_id}",
            axum::routing::delete(delete_provider_model_http),
        )
        .route("/v1/default-model", post(set_default_model_http))
        .route("/v1/model-policy", post(update_model_policy_http))
        .route("/v1/models-dev/sync", post(sync_models_dev_http))
        .route("/v1/schedules", get(list_schedules).post(upsert_schedule))
        .route("/v1/schedules/timeline", get(schedule_timeline))
        .route(
            "/v1/schedules/{id}",
            axum::routing::delete(delete_schedule),
        )
        .route("/v1/schedules/{id}/toggle", post(toggle_schedule))
        .route("/v1/schedules/{id}/run", post(run_schedule))
        .route("/v1/schedules/{id}/runs", get(schedule_runs))
        .route("/v1/events", get(events))
        .route("/v1/artifacts", post(artifact))
        .layer(DefaultBodyLimit::max(512 * 1024))
        .merge(command_routes)
        .route_layer(middleware::from_fn_with_state(api.clone(), authorize));
    let public = Router::new()
        .route("/v1/auth/connect/{code}", post(redeem_pair))
        .layer(DefaultBodyLimit::max(16 * 1024));
    protected.merge(public).with_state(api)
}

fn valid_host_and_origin(api: &Api, headers: &axum::http::HeaderMap) -> bool {
    let host_ok = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| api.pairing.is_host_allowed(v, api.address));
    let origin_ok = match headers.get(header::ORIGIN) {
        None => true,
        Some(value) => value.to_str().ok().is_some_and(|v| {
            url::Url::parse(v).ok().is_some_and(|u| {
                let host = match (u.host_str(), u.port()) {
                    (Some(h), Some(p)) => format!("{h}:{p}"),
                    (Some(h), None) => h.to_owned(),
                    _ => return false,
                };
                api.pairing.is_host_allowed(&host, api.address)
            })
        }),
    };
    host_ok && origin_ok
}

async fn authorize(State(api): State<Arc<Api>>, mut request: Request, next: Next) -> Response {
    let headers = request.headers();
    if !valid_host_and_origin(&api, headers) {
        return error(StatusCode::FORBIDDEN, "来源不在服务允许范围内");
    }
    if headers.get("x-ziagent-protocol").is_some_and(|v| v != "1") {
        return error(StatusCode::BAD_REQUEST, "协议版本需要 1");
    }
    let bearer_tok = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    let local_bearer_ok =
        bearer_tok.is_some_and(|v| equal_token(v.as_bytes(), api.token.as_bytes()));
    let paired_bearer_ok =
        !local_bearer_ok && bearer_tok.is_some_and(|v| api.pairing.verify_device_token(v).is_some());
    if !local_bearer_ok && !paired_bearer_ok {
        return error(StatusCode::UNAUTHORIZED, "需要本机或已配对设备的 Bearer 令牌");
    }
    if paired_bearer_ok {
        request.extensions_mut().insert(PairedMobileAuth);
    }
    let Ok(_permit) = api.requests.try_acquire() else {
        return error(StatusCode::TOO_MANY_REQUESTS, "本机请求队列已满");
    };
    let mut response = match tokio::time::timeout(Duration::from_secs(20), next.run(request)).await {
        Ok(response) => response,
        Err(_) => error(
            StatusCode::REQUEST_TIMEOUT,
            "请求超时。可用同一 request_id 查询结果",
        ),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

use crate::ipc_transport::equal_token;

pub(super) fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({"error":message,"protocol_version":1}))).into_response()
}

fn failed(f: Failure) -> Response {
    let status = match f.code {
        FailureCode::InvalidRequest | FailureCode::InvalidArguments => StatusCode::BAD_REQUEST,
        FailureCode::PermissionDenied => StatusCode::FORBIDDEN,
        FailureCode::NotFound => StatusCode::NOT_FOUND,
        FailureCode::Conflict | FailureCode::Cancelled => StatusCode::CONFLICT,
        FailureCode::RateLimited => StatusCode::TOO_MANY_REQUESTS,
        _ => StatusCode::UNPROCESSABLE_ENTITY,
    };
    (status, Json(f)).into_response()
}

async fn resolve_default_id(api: &Api) -> Result<String, Response> {
    let preferred = api.default_session_id.read().await.clone();
    if api.manager.subscribe(&preferred).await.is_ok() {
        return Ok(preferred);
    }
    if let Some(first) = api.manager.first_session_id().await {
        *api.default_session_id.write().await = first.clone();
        return Ok(first);
    }
    Err(error(StatusCode::NOT_FOUND, "当前宿主没有活动会话"))
}

async fn dispatch_to(
    api: &Api,
    session_id: &str,
    request_id: Option<String>,
    command: Command,
) -> Result<Reply, Response> {
    match api
        .manager
        .dispatch(
            session_id,
            CommandRequest {
                request_id,
                command,
            },
        )
        .await
    {
        Ok(result) => result.map_err(failed),
        Err(msg) if msg.contains("未找到活动会话") => Err(error(StatusCode::NOT_FOUND, &msg)),
        Err(_) => Err(error(StatusCode::SERVICE_UNAVAILABLE, "后端已停止")),
    }
}

async fn dispatch_mapped(
    api: &Api,
    session_id: &str,
    command: Command,
    bad_type: &str,
    map: impl FnOnce(Reply) -> Option<Response>,
) -> Response {
    match dispatch_to(api, session_id, None, command).await {
        Ok(reply) => map(reply).unwrap_or_else(|| error(StatusCode::INTERNAL_SERVER_ERROR, bad_type)),
        Err(e) => e,
    }
}

async fn health(State(api): State<Arc<Api>>) -> Response {
    let open = api.manager.session_count().await;
    let ready = if let Ok(id) = resolve_default_id(&api).await
        && let Ok(rx) = api.manager.subscribe(&id).await
    {
        let view = rx.borrow();
        !view.closed && view.ready
    } else {
        open > 0
    };
    let mut payload = json!({"ready": ready, "protocol_version": 1, "open_sessions": open});
    if let Some(ep) = api.iroh_endpoint.as_ref() {
        let hint = crate::iroh_remote::endpoint_hint_fast(ep);
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("peer_endpoint_id".into(), json!(hint.id));
            // 直连优先、中继兜底：relay_url 透出服务端当前中继接入点（无则 null）。
            obj.insert("relay_url".into(), json!(hint.relay));
            if !hint.addrs.is_empty() {
                obj.insert("direct_addrs".into(), json!(hint.addrs));
            }
        }
    }
    Json(payload).into_response()
}

#[derive(Default, Deserialize)]
struct ListSessionsQuery {
    /// 客户端已知目录 epoch；与当前 epoch 相同则短路返回 unchanged，避免全量目录重建+传输。
    since_epoch: Option<u64>,
    /// 游标分页：既有排序中 `after`（会话游标键，见 daemon::paginate_session_catalog）之后的条目起取。
    after: Option<String>,
    /// 游标分页：本次最多条数；缺省 = 取到尾。
    limit: Option<usize>,
}

/// epoch 短路与游标分页的优先级（合同约定）：
/// - 未带任一分页参数（after/limit 皆缺省）时保持旧语义：`since_epoch` 与当前 epoch 相等且 >0
///   => `{unchanged, epoch}` 空增量短路；
/// - 带分页参数时 epoch 短路必须让位——分页客户端显式翻页，若被短路吞掉将拿不到切片与
///   `next_cursor`，后续页永远无法推进。故分页请求无论 epoch 是否相等都走真实切片。
fn epoch_shortcut_applies(query: &ListSessionsQuery, epoch: u64) -> bool {
    query.since_epoch.is_some_and(|since| since > 0 && since == epoch)
        && query.after.is_none()
        && query.limit.is_none()
}

async fn list_sessions(
    State(api): State<Arc<Api>>,
    Query(q): Query<ListSessionsQuery>,
) -> Response {
    let epoch = api.manager.catalog_epoch.load(Ordering::Acquire);
    if epoch_shortcut_applies(&q, epoch) {
        return Json(json!({"unchanged": true, "epoch": epoch})).into_response();
    }
    if q.after.is_some() || q.limit.is_some() {
        // 分页响应新信封 {catalog, next_cursor, epoch}（next_cursor=null 表示到底）；
        // 仅当客户端显式带分页参数时启用，旧客户端（不带参数）走下方全量路径，响应形状不变。
        return match api.manager.catalog_page(None, q.after.as_deref(), q.limit).await {
            Ok((catalog, next_cursor)) => {
                Json(json!({"catalog": catalog, "next_cursor": next_cursor, "epoch": epoch}))
                    .into_response()
            }
            Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e),
        };
    }
    match api.manager.catalog(None).await {
        Ok(catalog) => Json(catalog).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

fn deserialize_query_bool<'de, D>(de: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = String::deserialize(de)?;
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "" | "0" | "false" | "no" | "off" => Ok(false),
        other => Err(serde::de::Error::custom(format!("invalid boolean query value: {other}"))),
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct OpenSessionQuery {
    #[serde(deserialize_with = "deserialize_query_bool")]
    pub(super) include_view: bool,
    /// 手机端请求有界窗口视图：只回最新一批条目（字节上限内），旧历史按需分页拉取。
    #[serde(deserialize_with = "deserialize_query_bool")]
    pub(super) window: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct OpenSessionHttp {
    workspace: Option<PathBuf>,
    name: Option<String>,
    resume: Option<String>,
    session_dir: Option<PathBuf>,
    run_budget: Option<RunBudget>,
    client: Option<ClientProfile>,
    include_view: Option<bool>,
}

pub(super) async fn view_envelope_json(
    manager: &SessionManager,
    session_id: &str,
    window: bool,
) -> Option<serde_json::Value> {
    let rx = manager.subscribe(session_id).await.ok()?;
    let arc = rx.borrow().clone();
    let view = apply_view_window(&arc, window);
    Some(json!({
        "event_revision": view.event_revision,
        "session": view.session,
        "error": view.error,
        "notice": view.notice,
    }))
}

/// 按需把会话视图裁剪为有界字节窗口（保留最新条目并推进 `items_offset`，
/// 使手机端仍可用 `/history` 继续向上翻页）；`window=false` 时原样克隆不改行为。
fn apply_view_window(view: &crate::worker::View, window: bool) -> crate::worker::View {
    if !window {
        return view.clone();
    }
    let mut start = None;
    crate::ipc::slice_byte_window_view(view, &mut start)
}

async fn open_session(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    Query(query): Query<OpenSessionQuery>,
    paired: Option<axum::Extension<PairedMobileAuth>>,
    body: Option<Json<OpenSessionHttp>>,
) -> Response {
    let req = body.map(|Json(v)| v).unwrap_or_default();
    let include_view = query.include_view || req.include_view.unwrap_or(false);
    let mut client = req.client.unwrap_or_else(|| mobile_or_web_client(&headers, paired.is_some()));
    if paired.is_some() && client.kind == ClientKind::Desktop {
        client.kind = ClientKind::MobileChat;
        client.sidebar_preview = false;
        client.visual_components = false;
    }
    let params = OpenSessionParams {
        workspace: req.workspace,
        name: req.name,
        resume: req.resume,
        session_dir: req.session_dir,
        run_budget: req.run_budget,
        client,
    };
    match api.manager.open_or_attach(params).await {
        Ok(summary) => {
            let current = api.default_session_id.read().await.clone();
            if api.manager.subscribe(&current).await.is_err() {
                *api.default_session_id.write().await = summary.session_id.clone();
            }
            if include_view
                && let Some(view) = view_envelope_json(&api.manager, &summary.session_id, query.window).await
            {
                return Json(json!({ "summary": summary, "view": view })).into_response();
            }
            Json(summary).into_response()
        }
        Err(e) => error(StatusCode::BAD_REQUEST, &e),
    }
}

async fn close_session(State(api): State<Arc<Api>>, Path(id): Path<String>) -> Response {
    if api.manager.subscribe(&id).await.is_err() {
        return error(StatusCode::NOT_FOUND, "当前宿主没有该会话");
    }
    if api.manager.sub_count(&id) > 0 {
        return Json(json!({ "closed": id, "kept_alive_for_other_subscribers": true })).into_response();
    }
    match api.manager.close_session(&id).await {
        Ok(()) => Json(json!({ "closed": id })).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

async fn with_default_id<F, Fut>(api: Arc<Api>, f: F) -> Response
where
    F: FnOnce(Arc<Api>, String) -> Fut,
    Fut: std::future::Future<Output = Response>,
{
    match resolve_default_id(&api).await {
        Ok(id) => f(api, id).await,
        Err(resp) => resp,
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SessionQuery {
    known_rev: Option<u64>,
    #[serde(deserialize_with = "deserialize_query_bool")]
    force_snapshot: bool,
    #[serde(deserialize_with = "deserialize_query_bool")]
    window: bool,
}

async fn session(State(api): State<Arc<Api>>) -> Response {
    with_default_id(api, |api, id| async move {
        named_session(State(api), Path(id), Query(SessionQuery::default())).await
    })
    .await
}

async fn named_session(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    Query(query): Query<SessionQuery>,
) -> Response {
    if query.window || query.known_rev.is_some() {
        let known_rev = query.known_rev.unwrap_or_default();
        let Ok(rx) = api.manager.subscribe(&id).await else {
            return error(StatusCode::NOT_FOUND, &format!("未找到活动会话：{id}"));
        };
        let view = rx.borrow().clone();
        if !query.force_snapshot && known_rev > 0 && known_rev == view.event_revision && view.event_revision > 0 && view.is_idle_stable() {
            return Json(json!({
                "unchanged": true,
                "session_id": id,
                "event_revision": view.event_revision,
                "session_title": view.session.session_title,
                "model": view.session.model,
                "effort": view.session.effort,
                "context_limit": view.session.context_limit,
                "context_limit_override": view.session.context_limit_override,
                "output_style": view.session.output_style,
                "content_style": view.session.content_style,
                "pinned_constraints": view.session.pinned_constraints,
            }))
            .into_response();
        }
        let view = apply_view_window(&view, query.window);
        if query.known_rev.is_none() {
            return Json(view.session).into_response();
        }
        return Json(json!({
            "unchanged": false,
            "event_revision": view.event_revision,
            "session": view.session,
            "error": view.error,
            "notice": view.notice,
        }))
        .into_response();
    }
    dispatch_mapped(&api, &id, Command::Session, "会话响应类型错误", |r| match r {
        Reply::Session(view) => Some(Json(view).into_response()),
        _ => None,
    })
    .await
}

fn parse_platform_header(headers: &HeaderMap) -> crate::protocol::ClientPlatform {
    match headers
        .get("x-ziagent-platform")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("android") => crate::protocol::ClientPlatform::Android,
        Some("ios") => crate::protocol::ClientPlatform::Ios,
        Some("windows") => crate::protocol::ClientPlatform::Windows,
        Some("macos") => crate::protocol::ClientPlatform::Macos,
        Some("linux") => crate::protocol::ClientPlatform::Linux,
        _ => crate::protocol::ClientPlatform::Unknown,
    }
}

fn parse_form_factor_header(headers: &HeaderMap) -> crate::protocol::FormFactor {
    match headers
        .get("x-ziagent-form-factor")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("phone") => crate::protocol::FormFactor::Phone,
        Some("tablet") => crate::protocol::FormFactor::Tablet,
        Some("desktop") => crate::protocol::FormFactor::Desktop,
        _ => crate::protocol::FormFactor::Unknown,
    }
}

pub(super) fn mobile_or_web_client(headers: &HeaderMap, is_paired: bool) -> ClientProfile {
    let origin = origin_from_headers(headers, is_paired);
    ClientProfile {
        kind: if is_paired { ClientKind::MobileChat } else { ClientKind::Web },
        interactive: true,
        supports_images: true,
        sidebar_preview: false,
        visual_components: false,
        prompt_hint: None,
        platform: origin.as_ref().map_or(crate::protocol::ClientPlatform::Unknown, |o| o.platform),
        form_factor: origin.as_ref().map_or(crate::protocol::FormFactor::Unknown, |o| o.form_factor),
    }
}

pub(super) fn origin_from_headers(headers: &HeaderMap, is_paired_mobile: bool) -> Option<EntrypointProfile> {
    let platform = parse_platform_header(headers);
    let form_factor = parse_form_factor_header(headers);
    let raw = headers
        .get("x-ziagent-entrypoint")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_ascii_lowercase());
    let mut kind = match raw.as_deref() {
        Some("desktop") => EntrypointKind::Desktop,
        Some("mobile" | "mobile_chat") => EntrypointKind::MobileChat,
        Some("mobile_muse" | "muse") => EntrypointKind::MobileMuse,
        Some("mobile_bot_admin" | "bot_admin") => EntrypointKind::MobileBotAdmin,
        Some("qq" | "gateway_qq") => EntrypointKind::GatewayQq,
        Some("wechat" | "gateway_wechat") => EntrypointKind::GatewayWechat,
        Some("wecom" | "gateway_wecom") => EntrypointKind::GatewayWecom,
        Some("feishu" | "gateway_feishu") => EntrypointKind::GatewayFeishu,
        Some("telegram" | "gateway_telegram") => EntrypointKind::GatewayTelegram,
        Some("discord" | "gateway_discord") => EntrypointKind::GatewayDiscord,
        Some("web") => EntrypointKind::Web,
        None if is_paired_mobile => EntrypointKind::MobileChat,
        _ => return None,
    };
    // 严禁远程配对手机端伪造本地 Desktop 入口提权
    if is_paired_mobile && kind == EntrypointKind::Desktop {
        kind = EntrypointKind::MobileChat;
    }
    let visual = headers
        .get("x-ziagent-visual-components")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    Some(EntrypointProfile {
        kind,
        capabilities: EntrypointCapabilities {
            sidebar_preview: kind == EntrypointKind::Desktop,
            visual_components: kind == EntrypointKind::Desktop && visual,
            supports_images: true,
        },
        platform,
        form_factor,
    })
}

async fn named_command(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    paired: Option<axum::Extension<PairedMobileAuth>>,
    Json(mut request): Json<CommandRequest>,
) -> Response {
    if request.command.changes_session() && request.request_id.is_none() {
        return error(StatusCode::BAD_REQUEST, "变更命令需要 request_id");
    }
    if matches!(request.command, Command::Artifact { .. }) {
        return error(StatusCode::BAD_REQUEST, "产物使用 /v1/artifacts");
    }
    crate::uploads::materialize_command_attachments(api.manager.personal(), &mut request.command);
    let origin = origin_from_headers(&headers, paired.is_some());
    match api
        .manager
        .dispatch_from(&id, origin, request)
        .await
    {
        Ok(Ok(reply)) => Json(reply).into_response(),
        Ok(Err(f)) => failed(f),
        Err(msg) if msg.contains("未找到活动会话") => error(StatusCode::NOT_FOUND, &msg),
        Err(_) => error(StatusCode::SERVICE_UNAVAILABLE, "后端已停止"),
    }
}

async fn named_events(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    Query(cursor): Query<Cursor>,
) -> Response {
    let cmd = Command::Events { after: cursor.after, limit: cursor.limit.unwrap_or(100) };
    dispatch_mapped(&api, &id, cmd, "事件响应类型错误", |r| match r {
        Reply::Events(page) => Some(Json(page).into_response()),
        _ => None,
    })
    .await
}

#[derive(Default, Deserialize)]
struct HistoryQuery {
    before_index: Option<usize>,
    limit: Option<usize>,
    max_bytes: Option<usize>,
}

/// 加载更早历史分页（与 IPC LoadHistoryBefore 同语义）：按 before_index 往前取一页。
async fn load_history_before(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    Query(query): Query<HistoryQuery>,
) -> Response {
    let Ok(rx) = api.manager.subscribe(&id).await else {
        return error(StatusCode::NOT_FOUND, &format!("未找到活动会话：{id}"));
    };
    let view = rx.borrow().clone();
    let total = view.session.items.len();
    let end = query.before_index.unwrap_or(total).min(total);
    let take_n = query.limit.unwrap_or(60).clamp(1, 400);
    let mut start = end.saturating_sub(take_n);
    // max_bytes>0 时取页后按 JSON 近似字节逐最旧条目收缩并推进 start（保持 [start..end] 连续切片；至少保留最新一条保证分页推进）。
    if let Some(max_bytes) = query.max_bytes.filter(|&b| b > 0) {
        let mut used = 0usize;
        for idx in (start..end).rev() {
            used += serde_json::to_vec(&view.session.items[idx]).map_or(0, |b| b.len() + 1);
            if used > max_bytes {
                start = (idx + 1).min(end - 1);
                break;
            }
        }
    }
    Json(json!({
        "session_id": id,
        "items_offset": start,
        "total_items": total,
        "items": view.session.items[start..end].to_vec(),
    }))
    .into_response()
}

async fn named_artifact(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    Json(reference): Json<ArtifactRef>,
) -> Response {
    if reference.bytes > MAX_ARTIFACT {
        return error(StatusCode::PAYLOAD_TOO_LARGE, "产物超过本机 API 单次响应上限");
    }
    dispatch_mapped(&api, &id, Command::Artifact { reference }, "产物响应类型错误", |r| match r {
        Reply::Artifact(bytes) => Some(
            ([(header::CONTENT_TYPE, "application/octet-stream"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff")], bytes)
                .into_response(),
        ),
        _ => None,
    })
    .await
}

async fn run(State(api): State<Arc<Api>>, Path(id): Path<String>) -> Response {
    let Ok(sid) = resolve_default_id(&api).await else {
        return error(StatusCode::NOT_FOUND, "当前宿主没有活动会话");
    };
    let Ok(rx) = api.manager.subscribe(&sid).await else {
        return error(StatusCode::NOT_FOUND, "当前宿主没有活动会话");
    };
    let view = rx.borrow();
    match view.session.run.as_ref().filter(|r| r.id == id) {
        Some(run) => Json(run).into_response(),
        None => error(StatusCode::NOT_FOUND, "当前会话没有该任务"),
    }
}

async fn agents(State(api): State<Arc<Api>>) -> Response {
    with_default_id(api, |api, sid| async move {
        dispatch_mapped(&api, &sid, Command::Agents, "代理响应类型错误", |r| match r {
            Reply::Data(value) => Some(Json(value).into_response()),
            _ => None,
        })
        .await
    })
    .await
}

async fn command(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    paired: Option<axum::Extension<PairedMobileAuth>>,
    request: Json<CommandRequest>,
) -> Response {
    with_default_id(api, |api, sid| async move {
        named_command(State(api), Path(sid), headers, paired, request).await
    })
    .await
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct IssuePairHttp {
    ttl_secs: Option<u64>,
    urls: Vec<String>,
}

async fn issue_pair(
    State(api): State<Arc<Api>>,
    body: Option<Json<IssuePairHttp>>,
) -> Response {
    let req = body.map(|Json(v)| v).unwrap_or_default();
    let mut urls = req.urls;
    if urls.is_empty() {
        if let Some(ip) = crate::pairing::detect_lan_ipv4() {
            let hp = format!("{ip}:{}", api.address.port());
            api.pairing.allow_host(hp.clone());
            urls.push(format!("http://{hp}"));
        }
        urls.push(format!("http://{}", api.address));
    }
    let ticket = api
        .pairing
        .issue(urls, req.ttl_secs.unwrap_or(crate::pairing::DEFAULT_PAIRING_TTL_SECS));
    Json(ticket).into_response()
}

async fn cancel_pair(State(api): State<Arc<Api>>) -> Response {
    api.pairing.cancel();
    Json(json!({ "cancelled": true })).into_response()
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct RedeemPairHttp {
    device_name: Option<String>,
    endpoint_id: Option<String>,
}

async fn redeem_pair(
    State(api): State<Arc<Api>>,
    Path(code): Path<String>,
    body: Option<Json<RedeemPairHttp>>,
) -> Response {
    let (name, endpoint_id) = match body {
        Some(Json(v)) => (v.device_name, v.endpoint_id),
        None => (None, None),
    };
    match api.pairing.consume_with_endpoint(&code, name.as_deref(), endpoint_id.as_deref()) {
        Ok(session) => Json(session).into_response(),
        Err(msg) if msg.contains("频繁") => error(StatusCode::TOO_MANY_REQUESTS, msg),
        Err(msg) => error(StatusCode::UNAUTHORIZED, msg),
    }
}

async fn list_devices(State(api): State<Arc<Api>>) -> Response {
    Json(json!({ "devices": api.pairing.list_devices() })).into_response()
}

async fn revoke_device(State(api): State<Arc<Api>>, Path(id): Path<String>) -> Response {
    if api.pairing.revoke_device(&id) {
        Json(json!({ "revoked": id })).into_response()
    } else {
        error(StatusCode::NOT_FOUND, "未找到该已配对设备")
    }
}

#[derive(Default, Deserialize)]
struct BotListQuery { scope: Option<String> }

fn json_or_err<T: serde::Serialize>(res: Result<T, String>, not_found_hint: Option<&str>) -> Response {
    match res {
        Ok(data) => Json(data).into_response(),
        Err(e) if not_found_hint.is_some_and(|h| e.contains(h)) => error(StatusCode::NOT_FOUND, &e),
        Err(e) => error(StatusCode::BAD_REQUEST, &e),
    }
}

fn json_or_bad<T: serde::Serialize>(res: Result<T, String>) -> Response {
    json_or_err(res, None)
}

fn group_view_resp(res: Result<crate::group_store::GroupView, String>) -> Response {
    json_or_bad(res.map(|view| json!({ "view": view })))
}

async fn list_bots(State(api): State<Arc<Api>>, Query(q): Query<BotListQuery>) -> Response {
    json_or_bad(api.manager.list_bots(q.scope.as_deref()).map(|bots| json!({ "bots": bots })))
}

async fn get_bot(State(api): State<Arc<Api>>, Path((scope, name)): Path<(String, String)>) -> Response {
    match api.manager.get_bot(&scope, &name) {
        Ok(Some((bot, memories))) => Json(json!({ "bot": bot, "memories": memories })).into_response(),
        Ok(None) => error(StatusCode::NOT_FOUND, "未找到该 Bot"),
        Err(e) => error(StatusCode::BAD_REQUEST, &e),
    }
}

async fn upsert_bot(State(api): State<Arc<Api>>, Json(req): Json<BotUpsertRequest>) -> Response {
    json_or_bad(api.manager.upsert_bot(req).map(|bot| json!({ "bot": bot })))
}

async fn delete_bot(State(api): State<Arc<Api>>, Path((scope, name)): Path<(String, String)>) -> Response {
    match api.manager.delete_bot(&scope, &name) {
        Ok(true) => Json(json!({ "deleted": true, "scope": scope, "name": name })).into_response(),
        Ok(false) => error(StatusCode::NOT_FOUND, "未找到该 Bot"),
        Err(e) => error(StatusCode::BAD_REQUEST, &e),
    }
}

#[derive(Deserialize)]
struct BotDispatchHttp {
    prompt: String,
    #[serde(default)]
    urgent: bool,
}

async fn dispatch_bot(
    State(api): State<Arc<Api>>,
    Path((scope, name)): Path<(String, String)>,
    headers: HeaderMap,
    paired: Option<axum::Extension<PairedMobileAuth>>,
    Json(body): Json<BotDispatchHttp>,
) -> Response {
    let origin = origin_from_headers(&headers, paired.is_some())
        .unwrap_or_else(|| EntrypointProfile::remote(EntrypointKind::MobileBotAdmin));
    json_or_err(api.manager.dispatch_to_bot(&scope, &name, body.prompt, origin, body.urgent).await, Some("未找到 Bot"))
}

#[derive(Default, Deserialize)]
struct OpenBotHttp {
    #[serde(default)]
    new_topic: bool,
    #[serde(default)]
    topic: Option<String>,
}

async fn open_bot(
    State(api): State<Arc<Api>>,
    Path((scope, name)): Path<(String, String)>,
    headers: HeaderMap,
    Query(query): Query<OpenSessionQuery>,
    paired: Option<axum::Extension<PairedMobileAuth>>,
    body: Option<Json<OpenBotHttp>>,
) -> Response {
    let origin = origin_from_headers(&headers, paired.is_some())
        .unwrap_or_else(|| EntrypointProfile::remote(EntrypointKind::MobileBotAdmin));
    let client_kind = if origin.kind == EntrypointKind::Desktop { ClientKind::Desktop } else { ClientKind::MobileBotAdmin };
    let (new_topic, topic) = match body {
        Some(Json(v)) => (v.new_topic, v.topic),
        None => (false, None),
    };
    match api
        .manager
        .open_bot_session_topic(&scope, &name, new_topic, topic.as_deref(), client_kind)
        .await
    {
        Ok((summary, bot)) => {
            if query.include_view
                && let Some(view) = view_envelope_json(&api.manager, &summary.session_id, query.window).await
            {
                return Json(json!({ "summary": summary, "bot": bot, "view": view })).into_response();
            }
            Json(json!({ "summary": summary, "bot": bot })).into_response()
        }
        Err(e) if e.contains("未找到 Bot") => error(StatusCode::NOT_FOUND, &e),
        Err(e) => error(StatusCode::BAD_REQUEST, &e),
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ListBotSessionsQuery {
    #[serde(deserialize_with = "deserialize_query_bool")]
    include_archived: bool,
}

async fn list_bot_sessions(
    State(api): State<Arc<Api>>,
    Path((scope, name)): Path<(String, String)>,
    Query(q): Query<ListBotSessionsQuery>,
) -> Response {
    json_or_bad(
        api.manager
            .list_bot_sessions(&scope, &name, q.include_archived)
            .await
            .map(|sessions| json!({ "sessions": sessions })),
    )
}

#[derive(Deserialize)]
struct RenameBotSessionHttp {
    topic: String,
    title: String,
}

async fn rename_bot_session(
    State(api): State<Arc<Api>>,
    Path((scope, name)): Path<(String, String)>,
    Json(body): Json<RenameBotSessionHttp>,
) -> Response {
    json_or_bad(
        api.manager
            .rename_bot_session(&scope, &name, &body.topic, &body.title)
            .await
            .map(|sessions| json!({ "sessions": sessions })),
    )
}

#[derive(Deserialize)]
struct ArchiveBotSessionHttp {
    topic: String,
    archived: bool,
}

async fn archive_bot_session(
    State(api): State<Arc<Api>>,
    Path((scope, name)): Path<(String, String)>,
    Json(body): Json<ArchiveBotSessionHttp>,
) -> Response {
    json_or_bad(
        api.manager
            .archive_bot_session(&scope, &name, &body.topic, body.archived)
            .await
            .map(|sessions| json!({ "sessions": sessions })),
    )
}

#[derive(Deserialize)]
struct DeleteBotSessionHttp {
    topic: String,
}

async fn delete_bot_session(
    State(api): State<Arc<Api>>,
    Path((scope, name)): Path<(String, String)>,
    Json(body): Json<DeleteBotSessionHttp>,
) -> Response {
    json_or_bad(
        api.manager
            .delete_bot_session(&scope, &name, &body.topic)
            .await
            .map(|deleted| json!({ "deleted": deleted, "topic": body.topic })),
    )
}

async fn get_bot_settings(State(api): State<Arc<Api>>) -> Response {
    json_or_bad(api.manager.get_bot_settings().map(|settings| json!({ "settings": settings })))
}

async fn update_bot_settings(State(api): State<Arc<Api>>, Json(req): Json<BotSettingsUpdate>) -> Response {
    json_or_bad(api.manager.update_bot_settings(req).map(|settings| json!({ "settings": settings })))
}

async fn list_groups(State(api): State<Arc<Api>>) -> Response {
    json_or_bad(api.manager.groups().list_group_summaries().map(|groups| json!({ "groups": groups })))
}

async fn create_group(State(api): State<Arc<Api>>, Json(req): Json<GroupCreateRequest>) -> Response {
    group_view_resp(api.manager.groups().create_group(req).await)
}

async fn get_group(State(api): State<Arc<Api>>, Path(id): Path<String>) -> Response {
    json_or_err(api.manager.groups().get_group_view(&id).map(|view| json!({ "view": view })), Some("未找到"))
}

async fn update_group(State(api): State<Arc<Api>>, Path(id): Path<String>, Json(patch): Json<GroupUpdateRequest>) -> Response {
    group_view_resp(api.manager.groups().update_group(&id, patch).await)
}

async fn delete_group(State(api): State<Arc<Api>>, Path(id): Path<String>) -> Response {
    json_or_bad(api.manager.groups().delete_group(&id).await.map(|deleted| json!({ "deleted": deleted, "group_id": id })))
}

#[derive(Deserialize)]
struct GroupSendHttp {
    text: String,
    #[serde(default)]
    mentions: Vec<BotRef>,
    #[serde(default)]
    reply_to_id: Option<String>,
}

async fn send_group_message(State(api): State<Arc<Api>>, Path(id): Path<String>, Json(body): Json<GroupSendHttp>) -> Response {
    group_view_resp(api.manager.groups().send_group_message(&id, body.text, body.mentions, body.reply_to_id).await)
}

#[derive(Deserialize)]
struct GroupPauseHttp { paused: bool }

async fn pause_group(State(api): State<Arc<Api>>, Path(id): Path<String>, Json(body): Json<GroupPauseHttp>) -> Response {
    group_view_resp(api.manager.groups().set_group_paused(&id, body.paused).await)
}

#[derive(Default, Deserialize)]
struct GroupContinueHttp {
    #[serde(default)]
    new_limit: Option<u32>,
}

async fn continue_group(State(api): State<Arc<Api>>, Path(id): Path<String>, body: Option<Json<GroupContinueHttp>>) -> Response {
    group_view_resp(api.manager.groups().continue_group_rounds(&id, body.and_then(|Json(v)| v.new_limit)).await)
}

#[derive(Deserialize)]
struct GroupStopMemberHttp { bot_key: String }

async fn stop_group_member(State(api): State<Arc<Api>>, Path(id): Path<String>, Json(body): Json<GroupStopMemberHttp>) -> Response {
    group_view_resp(api.manager.groups().stop_group_member(&id, &body.bot_key).await)
}

async fn clear_group(State(api): State<Arc<Api>>, Path(id): Path<String>) -> Response {
    group_view_resp(api.manager.groups().clear_group_history(&id).await)
}

#[derive(Deserialize)]
struct GroupRelayHttp { to_group_id: String, text: String }

async fn relay_group(State(api): State<Arc<Api>>, Path(id): Path<String>, Json(body): Json<GroupRelayHttp>) -> Response {
    json_or_bad(api.manager.groups().relay_between_groups(&id, &body.to_group_id, body.text, None, 0).await)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct OpenPersonalHttp { resume: Option<String> }

async fn open_personal_muse(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    Query(query): Query<OpenSessionQuery>,
    paired: Option<axum::Extension<PairedMobileAuth>>,
    _body: Option<Json<OpenPersonalHttp>>,
) -> Response {
    let origin = origin_from_headers(&headers, paired.is_some());
    let profile = origin.map(|o| ClientProfile {
        kind: ClientKind::MobileMuse,
        interactive: true,
        supports_images: true,
        sidebar_preview: false,
        visual_components: false,
        prompt_hint: None,
        platform: o.platform,
        form_factor: o.form_factor,
    });
    match api.manager.open_personal_companion(profile).await {
        Ok(summary) => {
            if query.include_view
                && let Some(view) = view_envelope_json(&api.manager, &summary.session_id, query.window).await
            {
                return Json(json!({ "summary": summary, "view": view })).into_response();
            }
            Json(summary).into_response()
        }
        Err(e) => error(StatusCode::BAD_REQUEST, &e),
    }
}

#[derive(Default, Deserialize)]
struct MemoryQuery {
    #[serde(default)]
    q: String,
    limit: Option<usize>,
}

async fn personal_memory(State(api): State<Arc<Api>>, Query(query): Query<MemoryQuery>) -> Response {
    match api.manager.personal_memory(&query.q, query.limit.unwrap_or(16)) {
        Ok(data) => Json(data).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct UsageHttpQuery {
    days: Option<u32>,
    sort: Option<String>,
    refresh: Option<bool>,
}

async fn usage_stats(State(api): State<Arc<Api>>, Query(q): Query<UsageHttpQuery>) -> Response {
    let sort = match q.sort.as_deref() {
        Some("recent_desc") => ziagent_harness::usage::SessionUsageSort::RecentDesc,
        _ => ziagent_harness::usage::SessionUsageSort::TokensDesc,
    };
    json_or_bad(
        api.manager
            .usage_report(ziagent_harness::usage::UsageQuery {
                days: q.days,
                workspace: None,
                sort,
                force_refresh: q.refresh.unwrap_or(false),
            })
            .await,
    )
}

async fn list_pricing(State(api): State<Arc<Api>>) -> Response {
    json_or_bad(api.manager.list_model_pricing().map(|rules| json!({ "rules": rules })))
}

async fn upsert_pricing(
    State(api): State<Arc<Api>>,
    Json(rule): Json<ziagent_harness::usage::ModelPricingRule>,
) -> Response {
    json_or_bad(api.manager.upsert_model_pricing(rule).map(|rules| json!({ "rules": rules })))
}

#[derive(Deserialize)]
struct DeletePricingQuery {
    pattern: String,
    #[serde(default)]
    provider: Option<String>,
}

async fn delete_pricing(
    State(api): State<Arc<Api>>,
    Query(q): Query<DeletePricingQuery>,
) -> Response {
    json_or_bad(
        api.manager
            .delete_model_pricing(&q.pattern, q.provider.as_deref())
            .map(|rules| json!({ "rules": rules })),
    )
}

async fn get_model_providers(State(api): State<Arc<Api>>) -> Response {
    Json(api.manager.model_admin_snapshot()).into_response()
}

async fn save_model_provider_http(
    State(api): State<Arc<Api>>,
    Json(req): Json<crate::model_admin::SaveProviderRequest>,
) -> Response {
    json_or_bad(
        api.manager
            .save_model_provider(req)
            .await
            .map(|(provider_id, snapshot)| json!({ "provider_id": provider_id, "snapshot": snapshot })),
    )
}

async fn delete_model_provider_http(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
) -> Response {
    json_or_err(
        api.manager
            .delete_model_provider(&id)
            .await
            .map(|snapshot| json!({ "deleted": true, "provider_id": id, "snapshot": snapshot })),
        Some("找不到供应商"),
    )
}

async fn fetch_provider_models_http(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    body: Option<Json<crate::model_admin::FetchProviderModelsRequest>>,
) -> Response {
    let mut req = body.map(|Json(v)| v).unwrap_or_default();
    req.provider_id = id;
    json_or_err(api.manager.fetch_provider_models(req).await, Some("找不到供应商"))
}

async fn detect_provider_protocol_http(
    State(api): State<Arc<Api>>,
    Json(req): Json<crate::model_admin::DetectProviderProtocolRequest>,
) -> Response {
    json_or_bad(api.manager.detect_provider_protocol(req).await)
}

async fn upsert_provider_model_http(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    Json(mut req): Json<crate::model_admin::UpsertProviderModelRequest>,
) -> Response {
    req.provider_id = id;
    json_or_err(
        api.manager
            .upsert_provider_model(req)
            .await
            .map(|snapshot| json!({ "snapshot": snapshot })),
        Some("找不到"),
    )
}

#[derive(Default, Deserialize)]
struct BatchModelsHttp {
    #[serde(default)]
    request_ids: Vec<String>,
}

async fn add_fetched_models_http(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    Json(body): Json<BatchModelsHttp>,
) -> Response {
    json_or_err(
        api.manager
            .add_fetched_models(&id, &body.request_ids)
            .await
            .map(|(added, snapshot)| json!({ "added": added, "snapshot": snapshot })),
        Some("找不到供应商"),
    )
}

async fn delete_provider_model_http(
    State(api): State<Arc<Api>>,
    Path((id, model_id)): Path<(String, String)>,
) -> Response {
    json_or_err(
        api.manager
            .delete_provider_model(&id, &model_id)
            .await
            .map(|snapshot| json!({ "deleted": true, "snapshot": snapshot })),
        Some("找不到模型"),
    )
}

#[derive(Deserialize)]
struct SetDefaultModelHttp {
    model: String,
}

async fn set_default_model_http(
    State(api): State<Arc<Api>>,
    Json(body): Json<SetDefaultModelHttp>,
) -> Response {
    json_or_bad(
        api.manager
            .apply_default_model(&body.model)
            .await
            .map(|snapshot| json!({ "model": snapshot.default_model, "snapshot": snapshot })),
    )
}

async fn update_model_policy_http(
    State(api): State<Arc<Api>>,
    Json(req): Json<crate::model_admin::UpdateModelPolicyRequest>,
) -> Response {
    json_or_bad(
        api.manager
            .update_model_policy(req)
            .await
            .map(|snapshot| json!({ "snapshot": snapshot })),
    )
}

async fn sync_models_dev_http(State(api): State<Arc<Api>>) -> Response {
    json_or_bad(
        api.manager
            .sync_models_dev_catalog()
            .await
            .map(|(meta, snapshot)| json!({ "meta": meta, "snapshot": snapshot })),
    )
}

async fn list_schedules(State(api): State<Arc<Api>>) -> Response {
    Json(json!({ "jobs": api.manager.schedules().list_jobs().await })).into_response()
}

#[derive(Deserialize)]
struct TimelineHttpQuery {
    start_ms: u64,
    end_ms: u64,
    #[serde(default)]
    project: Option<String>,
    #[serde(default)]
    status: Option<String>,
}

async fn schedule_timeline(
    State(api): State<Arc<Api>>,
    Query(q): Query<TimelineHttpQuery>,
) -> Response {
    Json(
        api.manager
            .schedules()
            .timeline(q.start_ms, q.end_ms, q.project.as_deref(), q.status.as_deref())
            .await,
    )
    .into_response()
}

async fn upsert_schedule(
    State(api): State<Arc<Api>>,
    Json(req): Json<crate::scheduler::ScheduleUpsertRequest>,
) -> Response {
    json_or_bad(api.manager.schedules().create_or_update(req).await.map(|job| json!({ "job": job })))
}

async fn delete_schedule(State(api): State<Arc<Api>>, Path(id): Path<String>) -> Response {
    json_or_bad(api.manager.schedules().delete_job(&id).await.map(|deleted| json!({ "deleted": deleted })))
}

#[derive(Deserialize)]
struct ToggleScheduleHttp {
    enabled: bool,
}

async fn toggle_schedule(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    Json(body): Json<ToggleScheduleHttp>,
) -> Response {
    json_or_bad(api.manager.schedules().toggle_job(&id, body.enabled).await.map(|job| json!({ "job": job })))
}

async fn run_schedule(State(api): State<Arc<Api>>, Path(id): Path<String>) -> Response {
    json_or_bad(api.manager.schedules().run_now(&id).await.map(|run| json!({ "run": run })))
}

async fn schedule_runs(State(api): State<Arc<Api>>, Path(id): Path<String>) -> Response {
    Json(json!({ "runs": api.manager.schedules().get_runs(&id, 50).await })).into_response()
}

#[derive(Default, Deserialize)]
struct Cursor { after: Option<u64>, limit: Option<usize> }

async fn events(State(api): State<Arc<Api>>, cursor: Query<Cursor>) -> Response {
    with_default_id(api, |api, sid| async move { named_events(State(api), Path(sid), cursor).await }).await
}

async fn artifact(State(api): State<Arc<Api>>, reference: Json<ArtifactRef>) -> Response {
    with_default_id(api, |api, sid| async move { named_artifact(State(api), Path(sid), reference).await }).await
}

#[derive(Deserialize)]
struct PairPeerHttp {
    qr_payload: String,
}

#[derive(Deserialize)]
struct IncomingPeerMessageHttp {
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    workspace: Option<String>,
    #[serde(default)]
    title: Option<String>,
    message: String,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    sender_host: Option<String>,
}

#[derive(Deserialize)]
struct SyncPersonalPeerHttp {
    peer: String,
}

async fn list_peers(State(api): State<Arc<Api>>) -> Response {
    let mesh = api.manager.peer_mesh();
    Json(json!({
        "local": mesh.local_node_info(),
        "peers": mesh.list_peers().await,
    }))
    .into_response()
}

async fn pair_peer(State(api): State<Arc<Api>>, Json(body): Json<PairPeerHttp>) -> Response {
    let res = api
        .manager
        .peer_mesh()
        .pair_with_qr(&body.qr_payload)
        .await;
    json_or_bad(res.map(|peer| json!({ "peer": peer })))
}

async fn remove_peer(State(api): State<Arc<Api>>, Path(id): Path<String>) -> Response {
    let removed = api.manager.peer_mesh().remove_peer(&id).await;
    if removed {
        Json(json!({ "removed": true, "peer": id })).into_response()
    } else {
        error(StatusCode::NOT_FOUND, "未找到该互联电脑")
    }
}

async fn incoming_peer_message(
    State(api): State<Arc<Api>>,
    Json(body): Json<IncomingPeerMessageHttp>,
) -> Response {
    json_or_bad(
        crate::peer_mesh::handle_incoming_peer_message(
            &api.manager,
            body.session_id,
            body.workspace,
            body.title,
            body.message,
            body.mode,
            body.sender_host,
        )
        .await,
    )
}

async fn sync_personal_peer(
    State(api): State<Arc<Api>>,
    Json(body): Json<SyncPersonalPeerHttp>,
) -> Response {
    json_or_bad(
        api.manager
            .peer_mesh()
            .sync_personal_with_peer(&body.peer)
            .await,
    )
}

#[path = "http_fs.rs"]
mod http_fs;
pub(crate) use http_fs::{write_private_file, write_private_file_atomic};
#[path = "http_personal.rs"]
mod personal_api;
#[path = "http_sessions.rs"]
mod session_ops;

#[cfg(test)]
#[path = "http_tests.rs"]
mod tests;

#[cfg(test)]
mod list_sessions_pagination_tests {
    use super::*;

    fn query(since_epoch: Option<u64>, after: Option<&str>, limit: Option<usize>) -> ListSessionsQuery {
        ListSessionsQuery {
            since_epoch,
            after: after.map(str::to_owned),
            limit,
        }
    }

    #[test]
    fn epoch_shortcut_only_without_pagination_params() {
        // 旧路径：epoch 相等且无分页参数 => 短路（行为不变）。
        assert!(epoch_shortcut_applies(&query(Some(7), None, None), 7));
        // 分页参数存在时短路让位（after 与 limit 任一存在均算分页请求）。
        assert!(!epoch_shortcut_applies(&query(Some(7), Some("s1"), None), 7));
        assert!(!epoch_shortcut_applies(&query(Some(7), None, Some(10)), 7));
        assert!(!epoch_shortcut_applies(&query(Some(7), Some("s1"), Some(10)), 7));
        // epoch 不相等 / 为 0 / 缺省：从不短路。
        assert!(!epoch_shortcut_applies(&query(Some(6), None, None), 7));
        assert!(!epoch_shortcut_applies(&query(Some(0), None, None), 0));
        assert!(!epoch_shortcut_applies(&query(None, None, None), 7));
    }
}
