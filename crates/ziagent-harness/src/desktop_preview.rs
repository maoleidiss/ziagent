//! Desktop 右侧预览区宿主指令工具：仅当活动入口 `sidebar_preview = true` 时自动注入根 Agent，
//! 允许模型主动在右侧打开 HTML 网页、小游戏、浏览器、PDF/Word 文档、可编辑代码或终端预览。
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use ziagent_core::tool::{Scope, ToolExecutionError, ToolOutput, ToolResult, Touches};
use ziagent_runtime::prelude::*;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewDirective {
    pub seq: u64,
    /// Directive action: `open` (default/omitted), `focus`, or `close`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    pub kind: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Optional terminal job_id or working directory when kind="terminal".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Target presentation: preview (default) | preview_tab | split | window
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// Optional target entity kind when target="window": session | bot | group (plus preview kinds)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_kind: Option<String>,
    /// Optional entity identifier (session_id / scope:name / group_id) when opening a window
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PreviewBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PreviewTabSummary {
    pub id: String,
    pub kind: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default)]
    pub dirty: bool,
    #[serde(default)]
    pub active: bool,
    /// Client-area logical bounds reported by the desktop client (visible tab only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<PreviewBounds>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewAckRecord {
    pub seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_id: Option<String>,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub at_ms: u64,
}

#[derive(Default)]
pub struct PreviewHost {
    seq: u64,
    pub latest: Option<PreviewDirective>,
    pub directives: std::collections::VecDeque<PreviewDirective>,
    pub open_tabs: Vec<PreviewTabSummary>,
    pub recent_acks: std::collections::VecDeque<PreviewAckRecord>,
    pub recent_deltas: std::collections::VecDeque<String>,
}

impl PreviewHost {
    /// 当前已分配的最大指令序号（只读；供 `probe section=self` 做回执对齐）。
    pub fn seq(&self) -> u64 {
        self.seq
    }
}

fn default_preview_action() -> String {
    "open".to_owned()
}

#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DesktopPreviewArgs {
    /// Action: open (default, push a preview directive), state (inspect open tabs & acks), focus (activate an open tab by tab_id/path/title), or close (close an open tab by tab_id/path/title).
    #[serde(default = "default_preview_action")]
    pub action: String,
    /// Preview kind (required when action="open"): html | game | browser | document | code | terminal | image | window
    #[serde(default)]
    pub kind: Option<String>,
    /// Optional target tab ID for `action="focus"` / `action="close"`.
    #[serde(default)]
    pub tab_id: Option<String>,
    /// Optional title shown in the preview header or new window (also matches tabs in focus/close).
    #[serde(default)]
    pub title: Option<String>,
    /// Workspace-relative or absolute file path (html/game/document/code/image; also matches tabs in focus/close).
    #[serde(default)]
    pub path: Option<String>,
    /// Public HTTP/HTTPS URL or local dev URL (browser/html/game).
    #[serde(default)]
    pub url: Option<String>,
    /// Optional inline content for quick code or single-page HTML.
    #[serde(default)]
    pub content: Option<String>,
    /// Optional code language identifier.
    #[serde(default)]
    pub language: Option<String>,
    /// Optional background bash `job_id` to attach when `kind="terminal"`.
    #[serde(default)]
    pub job_id: Option<String>,
    /// Optional working directory when `kind="terminal"`.
    #[serde(default)]
    pub cwd: Option<String>,
    /// Presentation target: preview (default, reuse or focus right pane) | preview_tab (open dedicated tab without replacing prior previews) | split (open in split comparison pane) | window (open in an independent Desktop window).
    #[serde(default)]
    pub target: Option<String>,
    /// Optional window entity kind when target="window" (session | bot | group).
    #[serde(default)]
    pub open_kind: Option<String>,
    /// Optional entity identifier (session_id, scope:name, or group_id) when opening a session/bot/group window.
    #[serde(default)]
    pub target_id: Option<String>,
}

pub fn install(rt: &mut Runtime) {
    rt.store.init_resource::<PreviewHost>();
    rt.tools.register_stateful(
        "desktop_preview",
        "Open, focus, close, or inspect Desktop preview tabs, split panes, or independent windows (images, documents, code, HTML/games, browser, terminal with optional job_id/cwd, or another session/Bot/group). Actions: `open` (default), `state`, `focus`, `close`. Available when Desktop preview is active.",
        ToolOptions {
            footprint: Some(Touches::Reads(Scope::Paths(vec![]))),
            deferred: Some(DeferredTool {
                capability: "ui.desktop_preview".into(),
                version: "2".into(),
                load_hint: Some("desktop_preview is automatically enabled on active Desktop sessions (including their subagents); remote sessions may also use it while a Desktop client session is live in this daemon".into()),
            }),
            metadata: Some(ToolMetadata {
                source: "ziagent.desktop".into(),
                side_effect_scope: "ui_projection".into(),
                concurrency_safe: true,
                ..Default::default()
            }),
            ..Default::default()
        },
        handle_preview,
    );
    if let Some(caps) = rt.store.get_resource_mut::<crate::capabilities::Capabilities>() {
        caps.register_native(
            crate::capabilities::CapabilityDescriptor {
                name: "desktop_preview".into(),
                kind: "native".into(),
                description: "Open, focus, close, or inspect Desktop preview tabs, split panes, or independent windows (documents/code/HTML/browser/terminal/images)."
                    .into(),
                source: "ziagent.desktop".into(),
            },
            "desktop_preview".into(),
        );
    }
    rt.hooks.on_pre_tick(maintain);
}

pub fn latest(rt: &Runtime) -> Option<PreviewDirective> {
    rt.store
        .get_resource::<PreviewHost>()
        .and_then(|h| h.latest.clone())
}

pub fn directives(rt: &Runtime) -> Vec<PreviewDirective> {
    rt.store
        .get_resource::<PreviewHost>()
        .map(|h| h.directives.iter().cloned().collect())
        .unwrap_or_default()
}

pub fn record_ack(
    rt: &mut Runtime,
    agent: Entity,
    seq: u64,
    tab_id: Option<String>,
    ok: bool,
    error: Option<String>,
    open_tabs: Vec<PreviewTabSummary>,
) {
    let note = {
        let host = rt.store.resource_mut::<PreviewHost>();
        host.directives.retain(|d| d.seq > seq);
        host.open_tabs = open_tabs;
        if host.recent_acks.len() >= 16 {
            host.recent_acks.pop_front();
        }
        host.recent_acks.push_back(PreviewAckRecord {
            seq,
            tab_id: tab_id.clone(),
            ok,
            error: error.clone(),
            at_ms: ziagent_core::now_ms(),
        });
        if !ok {
            let reason = error.as_deref().unwrap_or("unknown desktop render error");
            let msg = format!("Desktop preview seq={seq} failed to render: {reason}");
            if host.recent_deltas.len() >= 8 {
                host.recent_deltas.pop_front();
            }
            host.recent_deltas.push_back(msg);
            Some(host.recent_deltas.iter().cloned().collect::<Vec<_>>().join("\n"))
        } else {
            None
        }
    };
    if let Some(body) = note {
        rt.set_prompt_section(
            PromptSection::new("ziagent.preview_delta", body)
                .order(19)
                .dynamic()
                .for_agent(agent),
        );
    }
}

pub fn record_interaction(
    rt: &mut Runtime,
    agent: Entity,
    kind: &str,
    tab_id: Option<&str>,
    path: Option<&str>,
    summary: Option<&str>,
) {
    let line = match kind {
        "file_saved" => {
            if let Some(p) = path {
                if let Some(seen) = rt.store.get_resource::<crate::extensions::SharedSeen>() {
                    seen.0.forget(std::path::Path::new(p));
                }
                format!("User saved edited file in Desktop preview pane: `{p}` (re-read before editing).")
            } else {
                "User saved an edited file in Desktop preview pane.".to_owned()
            }
        }
        "tab_closed" => format!(
            "User closed Desktop preview tab{}.",
            tab_id.map(|id| format!(" ({id})")).unwrap_or_default()
        ),
        other => {
            if let Some(s) = summary.filter(|s| !s.trim().is_empty()) {
                format!("Desktop preview interaction ({other}): {s}")
            } else {
                format!("Desktop preview interaction: {other}")
            }
        }
    };
    let body = {
        let host = rt.store.resource_mut::<PreviewHost>();
        if host.recent_deltas.back().map(String::as_str) != Some(line.as_str()) {
            if host.recent_deltas.len() >= 8 {
                host.recent_deltas.pop_front();
            }
            host.recent_deltas.push_back(line);
        }
        host.recent_deltas.iter().cloned().collect::<Vec<_>>().join("\n")
    };
    rt.set_prompt_section(
        PromptSection::new("ziagent.preview_delta", body)
            .order(19)
            .dynamic()
            .for_agent(agent),
    );
}

fn preview_allowed(rt: &Runtime) -> bool {
    if crate::entrypoint::active_profile(rt).capabilities.sidebar_preview {
        return true;
    }
    // Remote entrypoints may drive the preview pane while a Desktop client
    // session is live in this daemon: directives are UI projections the
    // connected desktop consumes and acks. Without any live desktop there is
    // nobody to render them, so keep the gate closed.
    rt.live_agents().iter().any(|a| {
        rt.store
            .get::<crate::entrypoint::EntrypointHost>(*a)
            .is_some_and(|h| h.active.kind == crate::entrypoint::EntrypointKind::Desktop)
    })
}

fn handle_preview(
    rt: &mut Runtime,
    _event: StatefulCall,
    args: DesktopPreviewArgs,
) -> Result<StatefulReply, ziagent_core::error::ErrorReport> {
    let action = args.action.trim().to_ascii_lowercase();
    if action == "state" {
        if !preview_allowed(rt) {
            return Ok(StatefulReply::Immediate(ToolResult::failed(
                ToolExecutionError::invalid_args(
                    "Desktop preview pane is not enabled on this entrypoint",
                ),
            )));
        }
        let host = rt.store.resource::<PreviewHost>();
        let pending: Vec<serde_json::Value> = host
            .directives
            .iter()
            .map(|d| json!({"seq": d.seq, "kind": d.kind, "title": d.title}))
            .collect();
        let last_ack = host.recent_acks.back();
        return Ok(StatefulReply::Immediate(ToolResult::success(
            ToolOutput::json(json!({
                "latest_seq": host.seq,
                "open_tabs": host.open_tabs,
                "recent_acks": host.recent_acks,
                "pending_directives": host.directives.len(),
                "pending": pending,
                "last_ack_ok": last_ack.map(|a| a.ok),
                "last_ack_seq": last_ack.map(|a| a.seq),
                "render_note": if host.directives.is_empty() {
                    "all directives acked; an ack confirms the client handled the directive, not pixel-perfect rendering — use desktop_screenshot to visually verify when it matters"
                } else {
                    "directives still pending ack; if this persists the client may be disconnected — use desktop_screenshot to check the actual state"
                },
            })),
        )));
    }
    if matches!(action.as_str(), "focus" | "close") {
        if !preview_allowed(rt) {
            return Ok(StatefulReply::Immediate(ToolResult::failed(
                ToolExecutionError::invalid_args(
                    "Desktop preview pane is not enabled on this entrypoint",
                ),
            )));
        }
        let wanted_id = args.tab_id.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let wanted_path = args.path.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let wanted_title = args.title.as_deref().map(str::trim).filter(|s| !s.is_empty());
        if wanted_id.is_none() && wanted_path.is_none() && wanted_title.is_none() {
            return Ok(StatefulReply::Immediate(ToolResult::failed(
                ToolExecutionError::invalid_args(format!(
                    "action=\"{action}\" requires tab_id, path, or title"
                )),
            )));
        }
        let host = rt.store.resource_mut::<PreviewHost>();
        let matched = host.open_tabs.iter().find(|t| {
            wanted_id.is_some_and(|id| t.id == id)
                || wanted_path.is_some_and(|p| t.path.as_deref().is_some_and(|tp| tp.eq_ignore_ascii_case(p) || tp.ends_with(p)))
                || wanted_title.is_some_and(|ttl| t.title.eq_ignore_ascii_case(ttl))
        }).cloned();
        let resolved_tab_id = matched
            .as_ref()
            .map(|t| t.id.clone())
            .or_else(|| wanted_id.map(ToOwned::to_owned));
        let title = matched
            .as_ref()
            .map(|t| t.title.clone())
            .or_else(|| wanted_title.map(ToOwned::to_owned))
            .or_else(|| resolved_tab_id.clone())
            .unwrap_or_else(|| action.clone());
        let kind = matched
            .as_ref()
            .map(|t| t.kind.clone())
            .unwrap_or_else(|| "preview".to_owned());
        host.seq = host.seq.saturating_add(1);
        let directive = PreviewDirective {
            seq: host.seq,
            action: Some(action.clone()),
            kind,
            title,
            tab_id: resolved_tab_id.clone(),
            path: matched.as_ref().and_then(|t| t.path.clone()).or_else(|| wanted_path.map(ToOwned::to_owned)),
            url: matched.as_ref().and_then(|t| t.url.clone()),
            content: None,
            language: None,
            job_id: None,
            cwd: None,
            target: matched.as_ref().and_then(|t| t.pane.clone()),
            open_kind: None,
            target_id: None,
        };
        if action == "close"
            && let Some(ref tid) = resolved_tab_id
        {
            host.open_tabs.retain(|t| t.id != *tid);
        } else if action == "focus"
            && let Some(ref tid) = resolved_tab_id
        {
            for t in &mut host.open_tabs {
                t.active = t.id == *tid;
            }
        }
        host.latest = Some(directive.clone());
        if host.directives.len() >= 24 {
            host.directives.pop_front();
        }
        host.directives.push_back(directive.clone());
        let open_tabs_count = host.open_tabs.len();
        return Ok(StatefulReply::Immediate(ToolResult::success(
            ToolOutput::json(json!({
                "accepted": true,
                "action": action,
                "seq": directive.seq,
                "tab_id": resolved_tab_id,
                "title": directive.title,
                "ack_status": "queued",
                "open_tabs_count": open_tabs_count,
            })),
        )));
    }
    if action != "open" {
        return Ok(StatefulReply::Immediate(ToolResult::failed(
            ToolExecutionError::invalid_args("action must be \"open\", \"state\", \"focus\", or \"close\""),
        )));
    }
    let res = (|| -> Result<(PreviewDirective, usize), String> {
        if !preview_allowed(rt) {
            return Err("Desktop preview pane is not enabled on this entrypoint".into());
        }
        let kind = args
            .kind
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "kind is required when action=\"open\"".to_owned())?
            .to_ascii_lowercase();
        if !matches!(
            kind.as_str(),
            "html" | "game" | "browser" | "document" | "code" | "terminal" | "image" | "window"
        ) {
            return Err(
                "kind must be one of: html, game, browser, document, code, terminal, image, window"
                    .into(),
            );
        }
        let target = args
            .target
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase());
        if let Some(ref t) = target
            && !matches!(t.as_str(), "preview" | "preview_tab" | "split" | "window")
        {
            return Err("target must be one of: preview, preview_tab, split, window".into());
        }
        let open_kind = args
            .open_kind
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase());
        if let Some(ref ok) = open_kind
            && !matches!(
                ok.as_str(),
                "session" | "bot" | "group" | "html" | "game" | "browser" | "document" | "code" | "terminal" | "image"
            )
        {
            return Err("open_kind must be session/bot/group or a valid preview kind".into());
        }
        let target_id = args
            .target_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let resolved_path = match args.path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => {
                let p = std::path::Path::new(raw);
                let full = if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    rt.store
                        .resource::<crate::extensions::RuntimePaths>()
                        .workspace
                        .join(p)
                };
                Some(ziagent_tools::clean_path_str(&full.display().to_string()).to_owned())
            }
            None => None,
        };
        let url = args
            .url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        if let Some(ref u) = url
            && !(u.starts_with("http://") || u.starts_with("https://"))
        {
            return Err("url must start with http:// or https://".into());
        }
        let content = args.content.filter(|s| !s.is_empty());
        let content_bytes = content.as_ref().map_or(0, String::len);
        if let Some(ref p) = resolved_path
            && content.is_none()
            && matches!(kind.as_str(), "image" | "code" | "document" | "html" | "game")
        {
            let fs_path = std::path::Path::new(p);
            match std::fs::metadata(fs_path) {
                Ok(meta) if meta.is_file() => {}
                Ok(_) => {
                    return Err(format!(
                        "preview path `{p}` is a directory, not a file; pass a regular file path"
                    ));
                }
                Err(e) => {
                    return Err(format!(
                        "preview path `{p}` is not readable ({e}); verify the path exists before calling desktop_preview"
                    ));
                }
            }
        }
        let is_entity_window = kind == "window"
            || matches!(open_kind.as_deref(), Some("session" | "bot" | "group"));
        if is_entity_window {
            if target_id.is_none()
                && resolved_path.is_none()
                && url.is_none()
                && content.is_none()
            {
                return Err("provide target_id or path/url/content when opening a window".into());
            }
        } else if kind != "terminal"
            && resolved_path.is_none()
            && url.is_none()
            && content.is_none()
        {
            return Err("provide at least one of path, url, or content (except for terminal)".into());
        }
        let title = args
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| {
                resolved_path
                    .as_deref()
                    .and_then(|p| std::path::Path::new(p).file_name())
                    .and_then(|n| n.to_str())
                    .map(ToOwned::to_owned)
            })
            .or_else(|| url.clone())
            .or_else(|| target_id.clone())
            .unwrap_or_else(|| kind.clone());

        let resolved_cwd = match args.cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => {
                let p = std::path::Path::new(raw);
                let full = if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    rt.store
                        .resource::<crate::extensions::RuntimePaths>()
                        .workspace
                        .join(p)
                };
                if !full.is_dir() {
                    return Err(format!(
                        "terminal preview cwd `{}` is not a readable directory",
                        ziagent_tools::clean_path_str(&full.display().to_string())
                    ));
                }
                Some(ziagent_tools::clean_path_str(&full.display().to_string()).to_owned())
            }
            None => None,
        };
        let job_id = args
            .job_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        let host = rt.store.resource_mut::<PreviewHost>();
        host.seq = host.seq.saturating_add(1);
        let directive = PreviewDirective {
            seq: host.seq,
            action: Some("open".to_owned()),
            kind,
            title,
            tab_id: None,
            path: resolved_path,
            url,
            content,
            language: args.language,
            job_id,
            cwd: resolved_cwd,
            target: target.or_else(|| is_entity_window.then(|| "window".to_owned())),
            open_kind,
            target_id,
        };
        host.latest = Some(directive.clone());
        if host.directives.len() >= 24 {
            host.directives.pop_front();
        }
        host.directives.push_back(directive.clone());
        Ok((directive, content_bytes))
    })();

    match res {
        Ok((directive, content_bytes)) => {
            let open_tabs_count = rt.store.resource::<PreviewHost>().open_tabs.len();
            Ok(StatefulReply::Immediate(ToolResult::success(
                ToolOutput::json(json!({
                    "accepted": true,
                    "opened": true,
                    "seq": directive.seq,
                    "kind": directive.kind,
                    "title": directive.title,
                    "target": directive.target.as_deref().unwrap_or("preview"),
                    "path": directive.path,
                    "url": directive.url,
                    "content_bytes": content_bytes,
                    "ack_status": "queued",
                    "open_tabs_count": open_tabs_count,
                })),
            )))
        }
        Err(msg) => Ok(StatefulReply::Immediate(ToolResult::failed(
            ToolExecutionError::invalid_args(msg),
        ))),
    }
}

fn maintain(rt: &mut Runtime) {
    let enabled = crate::entrypoint::active_profile(rt).capabilities.sidebar_preview;
    let any_desktop_live = preview_allowed(rt);
    let agents: Vec<Entity> = rt.live_agents().to_vec();
    for agent in agents {
        if rt.store.has::<ForkedFrom>(agent)
            || rt
                .store
                .get::<crate::agents::AgentTask>(agent)
                .is_some_and(|t| t.lifetime == "fork")
        {
            continue;
        }
        let allow = enabled || any_desktop_live;
        let has = rt
            .store
            .get::<LoadedTools>(agent)
            .is_some_and(|l| l.0.contains("desktop_preview"));
        if has == allow {
            continue;
        }
        if !rt.store.has::<LoadedTools>(agent) {
            rt.store.insert(agent, LoadedTools::default());
        }
        let loaded = rt.store.get_mut::<LoadedTools>(agent).unwrap();
        if allow {
            loaded.0.insert("desktop_preview".into());
        } else {
            loaded.0.remove("desktop_preview");
        }
    }
}
