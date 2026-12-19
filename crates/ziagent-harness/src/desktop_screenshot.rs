//! Deferred `desktop_screenshot` tool: capture an application window (or the
//! whole screen) via the user-installed `agent-desktop` CLI and embed the PNG
//! inline in chat, so the model can visually verify desktop/preview state
//! instead of only receiving queued acknowledgements. Path resolution and
//! error wording reuse `builtin_capabilities::resolve_agent_desktop_from`
//! (the same resolver the `components`/`desktop` skills use).
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use ziagent_core::message::{DocumentSourceKind, Image, ToolResultContent};
use ziagent_core::tool::{
    Scope, ToolExecutionError, ToolOutput, ToolResult, Touches,
};
use ziagent_runtime::prelude::*;
use crate::builtin_capabilities::resolve_agent_desktop_from;
use crate::capabilities::{Capabilities, CapabilityDescriptor};
use crate::extensions::RuntimePaths;

const SCREENSHOT_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct DesktopScreenshotArgs {
    /// Application name filter passed to `agent-desktop screenshot --app` — exact process name from `agent-desktop list-apps` (e.g. "ziagent_desktop.exe" for ZiAgent Desktop). Omit to capture the focused window.
    #[serde(default)]
    app: Option<String>,
    /// Single window ID from `agent-desktop list-windows`. Takes precedence over `app` when both are given.
    #[serde(default)]
    window_id: Option<String>,
    /// Display index to capture by index instead of a window (0 = primary), from `agent-desktop list-displays`.
    #[serde(default)]
    screen: Option<u32>,
    /// Optional path to also save the PNG copy there. Relative paths resolve against the SESSION workspace root, which may differ from the directory you intend - prefer an absolute path when the destination matters.
    #[serde(default)]
    save_path: Option<String>,
    /// Set false to skip embedding the PNG inline and only return the saved path/size. Use it when pixels are not needed in-context (huge captures otherwise flood the transcript); requires `save_path`. Defaults to true.
    #[serde(default)]
    inline: Option<bool>,
    /// Optional crop rectangle in captured-frame pixels (origin at the frame's top-left). Mutually exclusive with `relative`.
    #[serde(default)]
    rect: Option<CropRect>,
    /// Optional relative crop as fractions (0..=1) of the captured frame, e.g. {left:0.55,top:0,right:1,bottom:1} for the right pane. Mutually exclusive with `rect` and `tab_id`.
    #[serde(default)]
    relative: Option<RelativeRect>,
    /// Preview tab ID from `desktop_preview` state (or "active"): crops to the tab's reported bounds. Visible tab only; mutually exclusive with `rect`/`relative`.
    #[serde(default)]
    tab_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CropRect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct RelativeRect {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

pub fn install(rt: &mut Runtime) {
    let options = ToolOptions {
        dynamic: true,
        footprint: Some(Touches::Reads(Scope::Anything)),
        metadata: Some(ToolMetadata {
            source: "capability:desktop_screenshot".into(),
            version: "1".into(),
            side_effect_scope: "local".into(),
            read_only: true,
            concurrency_safe: true,
            ..Default::default()
        }),
        deferred: Some(DeferredTool {
            capability: "desktop_screenshot".into(),
            version: "1".into(),
            load_hint: None,
        }),
        ..Default::default()
    };
    rt.tools.register_stateful(
        "desktop_screenshot",
        "Capture a PNG screenshot of an application window or the screen via the `agent-desktop` CLI and embed it inline in chat so you can visually verify current desktop/preview state. Example: {app:'ziagent_desktop.exe'} captures the ZiAgent Desktop window (use exact process names from `agent-desktop list-apps`); {screen:0} captures the primary display; omit all filters for the focused window. Optional `tab_id` crops to that preview tab's reported bounds (visible tab only), `rect` crops in frame pixels, `relative` crops by 0..=1 fractions — e.g. `relative:{left:0.55,top:0,right:1,bottom:1}` for the right pane. Returns the image inline plus {ok, bytes, saved_path?, crop_applied?}. Requires `agent-desktop` on PATH (or ZIAGENT_AGENT_DESKTOP); the error tells you how to install it.",
        options,
        |rt, _event, args: DesktopScreenshotArgs| {
            let workspace = rt
                .store
                .get_resource::<RuntimePaths>()
                .map(|p| p.workspace.clone())
                .unwrap_or_default();
            let result = resolve_tab_bounds(rt, args.tab_id.as_deref()).and_then(|tab_bounds| {
                std::thread::scope(|scope| {
                    let handle = scope.spawn(move || {
                        let runtime = tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                            .map_err(|e| {
                                ToolExecutionError::other(format!("screenshot runtime build failed: {e}"))
                            })?;
                        runtime.block_on(run_desktop_screenshot(workspace, args, tab_bounds))
                    });
                    match handle.join() {
                        Ok(Ok(out)) => Ok(out),
                        Ok(Err(e)) => Err(e),
                        Err(_) => Err(ToolExecutionError::other("screenshot worker panicked")),
                    }
                })
            });
            Ok(match result {
                Ok(out) => StatefulReply::Immediate(ToolResult::success(out)),
                Err(e) => StatefulReply::Immediate(ToolResult::failed(e)),
            })
        },
    );
    rt.store
        .resource_mut::<Capabilities>()
        .register_native(
            CapabilityDescriptor {
                name: "desktop_screenshot".into(),
                kind: "native".into(),
                description: "Capture a PNG screenshot of an app window or the screen via agent-desktop and render it inline in chat (visual verification of desktop/preview state).".into(),
                source: "ziagent.builtin".into(),
            },
            "desktop_screenshot".into(),
        );
}

fn resolve_save_target(workspace: &Path, raw: &str) -> Result<PathBuf, ToolExecutionError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(ToolExecutionError::invalid_args("save_path is empty or invalid"));
    }
    let p = Path::new(trimmed);
    Ok(if p.is_absolute() { p.to_path_buf() } else { workspace.join(p) })
}

fn resolve_tab_bounds(
    rt: &Runtime,
    tab_id: Option<&str>,
) -> Result<Option<crate::desktop_preview::PreviewBounds>, ToolExecutionError> {
    let Some(want) = tab_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let host = rt
        .store
        .get_resource::<crate::desktop_preview::PreviewHost>()
        .ok_or_else(|| {
            ToolExecutionError::invalid_args("preview state unavailable; open a preview first")
        })?;
    let tab = host
        .open_tabs
        .iter()
        .find(|t| t.id == want || (want == "active" && t.active))
        .ok_or_else(|| {
            ToolExecutionError::invalid_args(format!(
                "preview tab `{want}` not found; open tabs: {}",
                host.open_tabs
                    .iter()
                    .map(|t| t.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        })?;
    tab.bounds.clone().map(Some).ok_or_else(|| {
        ToolExecutionError::invalid_args(format!(
            "preview tab `{}` has no reported bounds yet (bounds exist only for the visible tab); focus it via desktop_preview action=focus, then retry",
            tab.id
        ))
    })
}

async fn run_desktop_screenshot(
    workspace: PathBuf,
    args: DesktopScreenshotArgs,
    tab_bounds: Option<crate::desktop_preview::PreviewBounds>,
) -> Result<ToolOutput, ToolExecutionError> {
    if tab_bounds.is_some() && (args.rect.is_some() || args.relative.is_some()) {
        return Err(ToolExecutionError::invalid_args(
            "tab_id crop is mutually exclusive with rect/relative",
        ));
    }
    let explicit = std::env::var_os("ZIAGENT_AGENT_DESKTOP").map(PathBuf::from);
    let (cli, _version) = resolve_agent_desktop_from(explicit.as_deref())
        .await
        .map_err(|e| ToolExecutionError::other(format!("{e}; install agent-desktop (see `skill:desktop`) or set ZIAGENT_AGENT_DESKTOP to its executable")))?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let tmp = std::env::temp_dir().join(format!(
        "ziagent-screenshot-{}-{stamp}.png",
        std::process::id()
    ));
    let mut cmd = tokio::process::Command::new(&cli);
    cmd.arg("screenshot");
    if let Some(wid) = args.window_id.as_deref().filter(|s| !s.trim().is_empty()) {
        cmd.args(["--window-id", wid.trim()]);
    } else if let Some(app) = args.app.as_deref().filter(|s| !s.trim().is_empty()) {
        cmd.args(["--app", app.trim()]);
    } else if tab_bounds.is_some() {
        cmd.args(["--app", "ziagent_desktop.exe"]);
    } else if let Some(screen) = args.screen {
        cmd.args(["--screen", &screen.to_string()]);
    }
    cmd.arg(&tmp)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let output = tokio::time::timeout(SCREENSHOT_TIMEOUT, cmd.output())
        .await
        .map_err(|_| ToolExecutionError::other("agent-desktop screenshot timed out after 30s; try again or capture by --window-id from list-windows"))?
        .map_err(|e| ToolExecutionError::other(format!("failed to run {}: {e}", cli.display())))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let _ = std::fs::remove_file(&tmp);
        return Err(ToolExecutionError::other(format!(
            "agent-desktop screenshot failed ({}): {stderr}; run `agent-desktop list-apps` for exact process names or `agent-desktop list-windows` for a valid --window-id, or capture the whole screen with screen=0",
            output.status
        )));
    }
    let scale_factor = serde_json::from_slice::<Value>(&output.stdout)
        .ok()
        .and_then(|v| v.get("scale_factor").and_then(Value::as_f64))
        .unwrap_or(1.0)
        .clamp(0.25, 4.0);
    let bytes = std::fs::read(&tmp)
        .map_err(|e| ToolExecutionError::other(format!("screenshot output not readable: {e}")))?;
    let _ = std::fs::remove_file(&tmp);
    let (mt, norm) = ziagent_tools::normalize_image_bytes(None, bytes)
        .map_err(|e| ToolExecutionError::invalid_args(format!("screenshot is not a valid image: {e}")))?;
    let mut applied_crop: Option<Value> = None;
    let norm = if let Some(bounds) = &tab_bounds {
        let x = (bounds.x * scale_factor).round().max(0.0) as u32;
        let y = (bounds.y * scale_factor).round().max(0.0) as u32;
        let w = ((bounds.width * scale_factor).round() as u32).max(1);
        let h = ((bounds.height * scale_factor).round() as u32).max(1);
        let cropped = ziagent_tools::crop_png_rect(&norm, x, y, w, h)
            .map_err(ToolExecutionError::invalid_args)?;
        applied_crop = Some(json!({"x": x, "y": y, "width": w, "height": h, "tab_id": args.tab_id}));
        cropped
    } else if let Some(rect) = &args.rect {
        let cropped = ziagent_tools::crop_png_rect(&norm, rect.x, rect.y, rect.width, rect.height)
            .map_err(ToolExecutionError::invalid_args)?;
        applied_crop = Some(json!({"x": rect.x, "y": rect.y, "width": rect.width, "height": rect.height}));
        cropped
    } else if let Some(rel) = &args.relative {
        let (fw, fh) = ziagent_tools::png_dimensions(&norm)
            .ok_or_else(|| ToolExecutionError::invalid_args("relative crop requires a PNG capture"))?;
        let c01 = |v: f64| v.clamp(0.0, 1.0);
        let x0 = (c01(rel.left) * fw as f64).floor() as u32;
        let y0 = (c01(rel.top) * fh as f64).floor() as u32;
        let mut x1 = (c01(rel.right) * fw as f64).ceil() as u32;
        let mut y1 = (c01(rel.bottom) * fh as f64).ceil() as u32;
        if x1 <= x0 { x1 = (x0 + 1).min(fw); }
        if y1 <= y0 { y1 = (y0 + 1).min(fh); }
        let cropped = ziagent_tools::crop_png_rect(&norm, x0, y0, x1 - x0, y1 - y0)
            .map_err(ToolExecutionError::invalid_args)?;
        applied_crop = Some(json!({"x": x0, "y": y0, "width": x1 - x0, "height": y1 - y0}));
        cropped
    } else {
        norm
    };
    let mut saved_path_str: Option<String> = None;
    let mut save_was_relative = false;
    if let Some(save) = args.save_path.as_deref().filter(|s| !s.trim().is_empty()) {
        save_was_relative = !std::path::Path::new(save).is_absolute();
        let target = resolve_save_target(&workspace, save)?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        std::fs::write(&target, &norm)
            .map_err(|e| ToolExecutionError::other(format!("failed to save screenshot to {}: {e}", target.display())))?;
        saved_path_str = Some(ziagent_tools::clean_path_str(&target.display().to_string()).to_owned());
    }
    let mut note = "Screenshot is embedded inline above. It shows the OS-level window pixels only; for structured UI state also use desktop_preview state / agent-desktop snapshot.".to_owned();
    if save_was_relative {
        note.push_str(" save_path was relative and resolved against the workspace root; pass an absolute path to control the location.");
    }
    // v19.3: inline=false 只回已存路径与字节数，避免大截图（实测单张 base64 ≈1.3 MB）把上下文塞满。
    let want_inline = args.inline.unwrap_or(true);
    if !want_inline {
        if saved_path_str.is_none() {
            return Err(ToolExecutionError::invalid_args(
                "inline=false requires save_path (otherwise the capture would be discarded)",
            ));
        }
        note = format!(
            "Screenshot not embedded (inline=false); pixels were saved to the path above. It shows OS-level window pixels only."
        );
        let content = vec![ToolResultContent::json(json!({
            "ok": true,
            "app": args.app,
            "window_id": args.window_id,
            "screen": args.screen,
            "bytes": norm.len(),
            "save_path": saved_path_str,
            "save_path_relative": save_was_relative,
            "crop_applied": applied_crop,
            "tab_id": args.tab_id,
            "tab_bounds": tab_bounds,
            "inline": false,
            "note": note
        }))];
        return ToolOutput::content(content);
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(&norm);
    let content = vec![
        ToolResultContent::Image(Image {
            data: DocumentSourceKind::base64(b64),
            media_type: Some(mt),
            detail: None,
            native: None,
        }),
        ToolResultContent::json(json!({
            "ok": true,
            "app": args.app,
            "window_id": args.window_id,
            "screen": args.screen,
            "bytes": norm.len(),
            "save_path": saved_path_str,
            "save_path_relative": save_was_relative,
            "crop_applied": applied_crop,
            "tab_id": args.tab_id,
            "tab_bounds": tab_bounds,
            "inline": true,
            "note": note
        })),
    ];
    ToolOutput::content(content)
}
