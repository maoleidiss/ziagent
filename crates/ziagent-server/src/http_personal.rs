//! 个人智能空间（动态/笔记/画像/委派/增量游标同步/sha256 分片媒体）HTTP 路由处理器。
use super::*;

#[derive(Default, Deserialize)]
#[serde(default)]
struct ListMomentsQuery {
    q: Option<String>,
    tag: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct CreateMomentHttp {
    #[serde(default)]
    id: Option<String>,
    text: String,
    #[serde(default)]
    media: Vec<crate::personal_space::MomentMedia>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    device_id: Option<String>,
}

#[derive(Deserialize)]
struct AppendReplyHttp {
    text: String,
    #[serde(default)]
    author_name: Option<String>,
    #[serde(default)]
    reply_to_id: Option<String>,
    #[serde(default)]
    device_id: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ListNotesQuery {
    q: Option<String>,
    tag: Option<String>,
    category: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct UpsertNoteHttp {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    body: String,
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    media: Vec<crate::personal_space::MomentMedia>,
    #[serde(default)]
    pinned: Option<bool>,
    #[serde(default)]
    device_id: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SyncPullQuery {
    since_seq: u64,
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct SyncPushHttp {
    ops: Vec<crate::personal_space::SyncOp>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SyncExchangeHttp {
    cursors: std::collections::BTreeMap<String, u64>,
    ops: Vec<crate::personal_space::SyncOp>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct BlobCheckHttp {
    hashes: Vec<String>,
    #[serde(default)]
    thumb: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct BlobChunkQuery {
    thumb: bool,
    offset: u64,
    total_bytes: u64,
    #[serde(rename = "final")]
    final_chunk: bool,
    len: Option<usize>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ListMemoriesQuery {
    q: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct ClassifyPersonalHttp {
    #[serde(default = "default_classify_kind")]
    kind: String,
    #[serde(default)]
    title: Option<String>,
    text: String,
    #[serde(default)]
    tags: Vec<String>,
}

fn default_classify_kind() -> String {
    "post".to_owned()
}

pub(super) fn personal_routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/v1/personal/status", get(personal_status))
        .route("/v1/personal/profile", get(get_personal_profile).post(update_personal_profile))
        .route("/v1/personal/delegations", get(list_delegations))
        .route("/v1/personal/memories", get(list_memories))
        .route("/v1/personal/memories/{id}", axum::routing::delete(forget_memory))
        .route("/v1/personal/classify", post(classify_personal))
        .route("/v1/personal/moments", get(list_moments).post(create_moment))
        .route("/v1/personal/moments/{id}/replies", post(reply_moment))
        .route("/v1/personal/moments/{id}/react-now", post(react_moment_now))
        .route("/v1/personal/notes", get(list_notes).post(upsert_note))
        .route("/v1/personal/sync/pull", get(sync_pull))
        .route("/v1/personal/sync/push", post(sync_push))
        .route("/v1/personal/sync/exchange", post(sync_exchange))
        .route("/v1/personal/blobs/check", post(check_blobs))
        .route(
            "/v1/personal/blobs/{sha256}",
            get(read_blob_chunk)
                .put(write_blob_chunk)
                .layer(DefaultBodyLimit::max(512 * 1024)),
        )
}

async fn personal_status(State(api): State<Arc<Api>>) -> Response {
    let space = api.manager.personal();
    Json(json!({
        "status": space.status(),
        "active_delegations": space.list_delegations(true),
    }))
    .into_response()
}

async fn get_personal_profile(State(api): State<Arc<Api>>) -> Response {
    Json(json!({ "profile": api.manager.personal().profile() })).into_response()
}

async fn update_personal_profile(
    State(api): State<Arc<Api>>,
    Json(profile): Json<crate::personal_space::PersonalProfile>,
) -> Response {
    let saved = api.manager.personal().update_profile(profile, "remote");
    Json(json!({ "profile": saved })).into_response()
}

async fn list_delegations(State(api): State<Arc<Api>>) -> Response {
    Json(json!({ "delegations": api.manager.personal().list_delegations(false) })).into_response()
}

async fn list_memories(
    State(api): State<Arc<Api>>,
    Query(q): Query<ListMemoriesQuery>,
) -> Response {
    let memories = api
        .manager
        .personal()
        .recall_memories(q.q.as_deref(), q.limit.unwrap_or(30));
    Json(json!({ "memories": memories })).into_response()
}

async fn forget_memory(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
) -> Response {
    let deleted = api.manager.personal().forget_memory(&id);
    if deleted {
        Json(json!({ "deleted": true, "id": id })).into_response()
    } else {
        error(StatusCode::NOT_FOUND, &format!("未找到记忆：{id}"))
    }
}

async fn classify_personal(
    State(api): State<Arc<Api>>,
    Json(body): Json<ClassifyPersonalHttp>,
) -> Response {
    let combined = format!(
        "{} {}",
        body.title.as_deref().unwrap_or("").trim(),
        body.text.trim()
    );
    if combined.trim().is_empty() {
        return error(StatusCode::BAD_REQUEST, "待分类内容不能为空");
    }
    let cfg = api.manager.current_default_config();
    if !cfg.is_unconfigured()
        && let Ok(res) = ziagent_harness::personal_companion::classify_personal_entry(
            cfg,
            &body.kind,
            body.title.as_deref(),
            &body.text,
            &body.tags,
        )
        .await
    {
        return Json(res).into_response();
    }

    let auto_tags = crate::personal_space::extract_auto_tags(&combined);
    let raw_cat = crate::personal_space::classify_category(
        &combined,
        &body.tags,
        &auto_tags,
    );
    let is_note = body.kind.eq_ignore_ascii_case("note")
        || body.kind.eq_ignore_ascii_case("notes");
    let category = if is_note {
        match raw_cat.as_str() {
            "tech" => "硬件与参数".to_owned(),
            "work" => "待办提醒".to_owned(),
            "idea" => "灵感规则".to_owned(),
            "reading" => "影音阅读".to_owned(),
            _ => "生活备忘".to_owned(),
        }
    } else {
        raw_cat
    };
    Json(json!({
        "tags": auto_tags,
        "category": category,
        "source": "heuristic",
    }))
    .into_response()
}

async fn react_moment_now(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
) -> Response {
    json_or_err(
        api.manager
            .personal()
            .trigger_reaction_now(&id)
            .map(|queued| json!({ "queued": queued, "post_id": id })),
        Some("未找到动态"),
    )
}

async fn list_moments(
    State(api): State<Arc<Api>>,
    Query(q): Query<ListMomentsQuery>,
) -> Response {
    let posts = api
        .manager
        .personal()
        .list_moments(q.q.as_deref(), q.tag.as_deref(), q.limit.unwrap_or(30));
    Json(json!({ "posts": posts })).into_response()
}

async fn create_moment(
    State(api): State<Arc<Api>>,
    Json(body): Json<CreateMomentHttp>,
) -> Response {
    let dev = body.device_id.as_deref().unwrap_or("remote");
    json_or_bad(
        api.manager
            .personal()
            .create_moment(body.id, body.text, body.media, body.tags, body.category, dev, None)
            .map(|post| json!({ "post": post })),
    )
}

async fn reply_moment(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
    Json(body): Json<AppendReplyHttp>,
) -> Response {
    let author = body.author_name.as_deref().unwrap_or("我");
    let dev = body.device_id.as_deref().unwrap_or("remote");
    json_or_bad(
        api.manager
            .personal()
            .append_moment_reply(&id, "user", author, body.text, body.reply_to_id, dev, None)
            .map(|reply| json!({ "reply": reply })),
    )
}

async fn list_notes(State(api): State<Arc<Api>>, Query(q): Query<ListNotesQuery>) -> Response {
    let notes = api.manager.personal().list_notes(
        q.q.as_deref(),
        q.tag.as_deref(),
        q.category.as_deref(),
        q.limit.unwrap_or(50),
    );
    Json(json!({ "notes": notes })).into_response()
}

async fn upsert_note(
    State(api): State<Arc<Api>>,
    Json(body): Json<UpsertNoteHttp>,
) -> Response {
    let dev = body.device_id.as_deref().unwrap_or("remote");
    let space = api.manager.personal();
    match space.upsert_note(
        body.id,
        body.title,
        body.body,
        body.category,
        body.tags,
        body.media,
        body.pinned,
        dev,
    ) {
        Ok(note) => {
            if !note.deleted {
                let text = format!("{}\n{}", note.title.trim(), note.body.trim());
                crate::personal_space::memory_auto::schedule_entry_memory_distill_with_key(
                    space.clone(),
                    Arc::downgrade(&api.manager),
                    "note",
                    Some(format!("note:{}:{}", note.id, note.updated_at_ms)),
                    text,
                );
            }
            Json(json!({ "note": note })).into_response()
        }
        Err(err) => error(StatusCode::BAD_REQUEST, &err),
    }
}

async fn sync_pull(State(api): State<Arc<Api>>, Query(q): Query<SyncPullQuery>) -> Response {
    let res = api.manager.personal().pull_ops(
        q.since_seq,
        q.limit.unwrap_or(crate::personal_space::DEFAULT_SYNC_PAGE_LIMIT),
    );
    Json(res).into_response()
}

async fn sync_push(State(api): State<Arc<Api>>, Json(body): Json<SyncPushHttp>) -> Response {
    json_or_bad(api.manager.personal().push_ops(body.ops, None))
}

async fn sync_exchange(
    State(api): State<Arc<Api>>,
    Json(body): Json<SyncExchangeHttp>,
) -> Response {
    let space = api.manager.personal();
    let push_res = if body.ops.is_empty() {
        Ok(crate::personal_space::SyncPushResponse {
            applied: 0,
            deduped: 0,
            latest_seq: 0,
            assigned_seqs: Vec::new(),
        })
    } else {
        space.push_ops(body.ops, None)
    };
    match push_res {
        Ok(pushed) => {
            let pulled = space.pull_ops_vector(
                &body.cursors,
                body.limit.unwrap_or(crate::personal_space::DEFAULT_SYNC_PAGE_LIMIT),
            );
            Json(crate::personal_space::SyncVectorExchangeResponse {
                applied: pushed.applied,
                deduped: pushed.deduped,
                ops: pulled.ops,
                cursors: pulled.cursors,
                has_more: pulled.has_more,
                node_id: pulled.node_id,
            })
            .into_response()
        }
        Err(err) => error(StatusCode::BAD_REQUEST, &err),
    }
}

async fn check_blobs(State(api): State<Arc<Api>>, Json(body): Json<BlobCheckHttp>) -> Response {
    Json(api.manager.personal().check_blobs(&body.hashes, body.thumb)).into_response()
}

async fn write_blob_chunk(
    State(api): State<Arc<Api>>,
    Path(sha256): Path<String>,
    Query(q): Query<BlobChunkQuery>,
    body: axum::body::Bytes,
) -> Response {
    json_or_bad(api.manager.personal().write_blob_chunk(
        &sha256,
        q.thumb,
        q.offset,
        &body,
        q.total_bytes,
        q.final_chunk,
    ))
}

async fn read_blob_chunk(
    State(api): State<Arc<Api>>,
    Path(sha256): Path<String>,
    Query(q): Query<BlobChunkQuery>,
) -> Response {
    let len = q
        .len
        .unwrap_or(crate::personal_space::MEDIA_CHUNK_MAX_BYTES);
    match api
        .manager
        .personal()
        .read_blob_chunk(&sha256, q.thumb, q.offset, len)
    {
        Ok((bytes, total, eof)) => (
            [
                (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
                (
                    header::HeaderName::from_static("x-ziagent-total-bytes"),
                    total.to_string(),
                ),
                (
                    header::HeaderName::from_static("x-ziagent-eof"),
                    if eof { "1" } else { "0" }.to_owned(),
                ),
            ],
            bytes,
        )
            .into_response(),
        Err(e) => error(StatusCode::NOT_FOUND, &e),
    }
}
