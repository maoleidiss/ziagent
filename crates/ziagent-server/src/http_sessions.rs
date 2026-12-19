//! 会话删除/归档/Markdown 导出与工作区项目创建路由处理。

use std::{path::PathBuf, sync::Arc};

use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;

use crate::daemon::{ForkSessionParams, OpenSessionParams};

use super::{Api, OpenSessionQuery, PairedMobileAuth, error, mobile_or_web_client, view_envelope_json};

pub(super) async fn delete_open_session(
    State(api): State<Arc<Api>>,
    Path(id): Path<String>,
) -> Response {
    match api.manager.delete_session(&id).await {
        Ok(()) => Json(json!({ "deleted": id })).into_response(),
        Err(e) if e.contains("未找到活动会话") => error(StatusCode::NOT_FOUND, &e),
        Err(e) => error(StatusCode::BAD_REQUEST, &e),
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct SavedSessionActionHttp {
    session_id: Option<String>,
    workspace: Option<PathBuf>,
    name: Option<String>,
    session_dir: Option<PathBuf>,
    title: Option<String>,
    unique_key: Option<String>,
}

pub(super) async fn delete_saved_session(
    State(api): State<Arc<Api>>,
    Json(req): Json<SavedSessionActionHttp>,
) -> Response {
    match api
        .manager
        .delete_saved_session(
            req.workspace.as_deref(),
            req.name.as_deref(),
            req.session_dir.as_deref(),
        )
        .await
    {
        Ok(()) => Json(json!({ "deleted": true })).into_response(),
        Err(e) => error(StatusCode::BAD_REQUEST, &e),
    }
}

pub(super) async fn archive_session(
    State(api): State<Arc<Api>>,
    Json(req): Json<SavedSessionActionHttp>,
) -> Response {
    match api
        .manager
        .archive_session(
            req.session_id.as_deref(),
            req.workspace.as_deref(),
            req.name.as_deref(),
            req.session_dir.as_deref(),
            req.title.as_deref(),
        )
        .await
    {
        Ok(_) => Json(json!({ "archived": true })).into_response(),
        Err(e) => error(StatusCode::BAD_REQUEST, &e),
    }
}

pub(super) async fn list_archived_sessions(State(api): State<Arc<Api>>) -> Response {
    Json(json!({ "archived": api.manager.list_archived_sessions() })).into_response()
}

pub(super) async fn restore_archived_session(
    State(api): State<Arc<Api>>,
    Json(req): Json<SavedSessionActionHttp>,
) -> Response {
    let dir_str = req.session_dir.as_ref().map(|p| p.to_string_lossy().into_owned());
    api.manager.restore_archived_session(
        req.unique_key.as_deref(),
        dir_str.as_deref(),
        req.session_id.as_deref(),
    );
    Json(json!({ "restored": true })).into_response()
}

pub(super) async fn delete_archived_session(
    State(api): State<Arc<Api>>,
    Json(req): Json<SavedSessionActionHttp>,
) -> Response {
    match api
        .manager
        .delete_archived_session(
            req.unique_key.as_deref(),
            req.workspace.as_deref(),
            req.name.as_deref(),
            req.session_dir.as_deref(),
            req.session_id.as_deref(),
        )
        .await
    {
        Ok(()) => Json(json!({ "deleted": true })).into_response(),
        Err(e) => error(StatusCode::BAD_REQUEST, &e),
    }
}

pub(super) async fn fork_session(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    Query(query): Query<OpenSessionQuery>,
    paired: Option<axum::Extension<PairedMobileAuth>>,
    Json(req): Json<SavedSessionActionHttp>,
) -> Response {
    let client = mobile_or_web_client(&headers, paired.is_some());
    let params = ForkSessionParams {
        session_id: req.session_id,
        workspace: req.workspace,
        name: req.name,
        session_dir: req.session_dir,
        title: req.title,
        client,
    };
    match api.manager.fork_session(params).await {
        Ok(summary) => {
            let current = api.default_session_id.read().await.clone();
            if api.manager.subscribe(&current).await.is_err() {
                *api.default_session_id.write().await = summary.session_id.clone();
            }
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

pub(super) async fn export_session_markdown(
    State(api): State<Arc<Api>>,
    Json(req): Json<SavedSessionActionHttp>,
) -> Response {
    match api
        .manager
        .export_session_markdown(
            req.session_id.as_deref(),
            req.workspace.as_deref(),
            req.name.as_deref(),
            req.session_dir.as_deref(),
            req.title.as_deref(),
        )
        .await
    {
        Ok((markdown, title)) => {
            Json(json!({ "markdown": markdown, "title": title })).into_response()
        }
        Err(e) => error(StatusCode::BAD_REQUEST, &e),
    }
}

pub(super) async fn list_workspaces(State(api): State<Arc<Api>>) -> Response {
    Json(api.manager.list_workspaces_overview().await).into_response()
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct CreateProjectHttp {
    path: Option<PathBuf>,
    parent: Option<PathBuf>,
    name: Option<String>,
    create_new: Option<bool>,
    init_git: Option<bool>,
    create_agents_md: Option<bool>,
    open_session: Option<bool>,
}

pub(super) async fn create_or_open_project(
    State(api): State<Arc<Api>>,
    headers: HeaderMap,
    paired: Option<axum::Extension<PairedMobileAuth>>,
    Json(req): Json<CreateProjectHttp>,
) -> Response {
    let create_new = req.create_new.unwrap_or(req.name.is_some());
    let init_git = req.init_git.unwrap_or(true);
    let create_agents_md = req.create_agents_md.unwrap_or(true);
    let (ws_path, name) = match api
        .manager
        .create_or_open_project(
            req.path,
            req.parent,
            req.name,
            create_new,
            init_git,
            create_agents_md,
        )
        .await
    {
        Ok(res) => res,
        Err(e) => return error(StatusCode::BAD_REQUEST, &e),
    };
    let mut summary = None;
    if req.open_session.unwrap_or(true) {
        let client = mobile_or_web_client(&headers, paired.is_some());
        if let Ok(sum) = api
            .manager
            .open_or_attach(OpenSessionParams {
                workspace: Some(PathBuf::from(&ws_path)),
                name: None,
                resume: None,
                session_dir: None,
                client,
                run_budget: None,
            })
            .await
        {
            summary = Some(sum);
        }
    }
    Json(json!({
        "workspace": ws_path,
        "name": name,
        "session": summary,
    }))
    .into_response()
}
