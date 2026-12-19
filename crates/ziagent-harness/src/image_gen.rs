//! 原生延迟 `generate_image` 工具：1 对 1 路由到配置的生图模型（支持 OpenAI `/v1/images/{generations,edits}` 与 Gemini `:generateContent`）。

use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use base64::Engine as _;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use ziagent_core::completion::ToolAnnotations;
use ziagent_core::message::{DocumentSourceKind, Image, ImageMediaType, MimeType as _, ToolName, ToolResultContent};
use ziagent_core::tool::{
    DynamicTool, Scope, ToolContext, ToolExecutionError, ToolOutput, Touches, args_schema,
};
use ziagent_provider::ModelConfig;
use ziagent_provider::image_gen::{ImageGenInput, ImageGenRequest, generate_images};
use ziagent_runtime::prelude::*;

use crate::capabilities::{Capabilities, CapabilityDescriptor};
use crate::extensions::RuntimePaths;

#[derive(Clone, Default)]
pub(crate) struct ImageGenModelConfig(pub Arc<RwLock<Option<ModelConfig>>>);

#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct GenerateImageArgs {
    /// Detailed prompt describing the image to generate or how to edit the input images.
    prompt: String,
    /// Optional output size (e.g. "1024x1024", "1536x1024", "1024x1536", "auto").
    #[serde(default)]
    size: Option<String>,
    /// Optional aspect ratio (e.g. "1:1", "16:9", "9:16", "4:3", "3:4").
    #[serde(default)]
    aspect_ratio: Option<String>,
    /// Number of images to generate (1-4, default 1).
    #[serde(default)]
    #[schemars(range(min = 1, max = 4))]
    count: Option<u8>,
    /// Optional workspace-relative or local input image file paths for image editing / reference.
    #[serde(default)]
    input_images: Vec<String>,
    /// Optional workspace-relative file path to save the generated image (if requested by the user).
    #[serde(default)]
    save_path: Option<String>,
}

pub fn install(rt: &mut Runtime) {
    rt.store.init_resource::<ImageGenModelConfig>();
    let cfg_handle = rt.store.resource::<ImageGenModelConfig>().0.clone();
    let workspace = rt.store.resource::<RuntimePaths>().workspace.clone();

    let tool = DynamicTool::new_with_context(
        ToolName::new("generate_image").expect("static tool name"),
        "Generate or edit images using the configured image generation model (`image_model`). Supports text-to-image and image-to-image editing with `input_images`. Generated images are embedded inline in chat.",
        args_schema::<GenerateImageArgs>(),
        move |_ctx: &mut ToolContext, raw: Value| {
            let cfg_lock = cfg_handle.clone();
            let ws = workspace.clone();
            Box::pin(async move { run_generate_image(cfg_lock, ws, raw).await })
        },
    )
    .with_annotations(ToolAnnotations::default().with_read_only(false));

    let options = ToolOptions {
        dynamic: true,
        footprint: Some(Touches::Writes(Scope::Paths(vec![]))),
        metadata: Some(ToolMetadata {
            source: "capability:generate_image".into(),
            version: "1".into(),
            side_effect_scope: "external".into(),
            read_only: false,
            concurrency_safe: false,
            ..Default::default()
        }),
        deferred: Some(DeferredTool {
            capability: "generate_image".into(),
            version: "1".into(),
            load_hint: None,
        }),
        ..Default::default()
    };

    rt.tools.register_dynamic(tool, options);
    rt.store
        .resource_mut::<Capabilities>()
        .register_native(
            CapabilityDescriptor {
                name: "generate_image".into(),
                kind: "native".into(),
                description: "Generate or edit images via the configured 1-to-1 image generation model and render them inline in chat.".into(),
                source: "ziagent.builtin".into(),
            },
            "generate_image".into(),
        );
}

fn resolve_existing_file(workspace: &Path, raw: &str) -> Result<PathBuf, ToolExecutionError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(ToolExecutionError::invalid_args("input image path is empty or invalid"));
    }
    let p = Path::new(trimmed);
    let candidate = if p.is_absolute() {
        p.to_path_buf()
    } else {
        workspace.join(p)
    };
    if !candidate.is_file() {
        return Err(ToolExecutionError::invalid_args(format!(
            "input image file not found: {trimmed}"
        )));
    }
    Ok(candidate)
}

fn resolve_save_target(workspace: &Path, raw: &str) -> Result<PathBuf, ToolExecutionError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(ToolExecutionError::invalid_args("save_path is empty or invalid"));
    }
    let p = Path::new(trimmed);
    if p.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err(ToolExecutionError::invalid_args(
            "save_path must not contain `..` parent traversal",
        ));
    }
    Ok(if p.is_absolute() {
        p.to_path_buf()
    } else {
        workspace.join(p)
    })
}

async fn run_generate_image(
    cfg_lock: Arc<RwLock<Option<ModelConfig>>>,
    workspace: PathBuf,
    raw: Value,
) -> Result<ToolOutput, ToolExecutionError> {
    let args: GenerateImageArgs = ziagent_core::tool::decode_args(&raw)
        .map_err(|e| ToolExecutionError::invalid_args(format!("invalid generate_image args: {e}")))?;

    let cfg = cfg_lock
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
        .ok_or_else(|| ToolExecutionError::other("模型配置尚未初始化，请先连接或配置生图模型"))?;

    let mut inputs = Vec::with_capacity(args.input_images.len());
    for raw_path in &args.input_images {
        let path = resolve_existing_file(&workspace, raw_path)?;
        let meta = std::fs::metadata(&path)
            .map_err(|e| ToolExecutionError::other(format!("无法读取参考图 {}: {e}", path.display())))?;
        if meta.len() > 16 * 1024 * 1024 {
            return Err(ToolExecutionError::invalid_args(format!(
                "参考图超过 16MB 上限：{}",
                path.display()
            )));
        }
        let bytes = std::fs::read(&path)
            .map_err(|e| ToolExecutionError::other(format!("读取参考图失败 {}: {e}", path.display())))?;
        let (mt, norm) = ziagent_tools::normalize_image_bytes(None, bytes)
            .map_err(|e| ToolExecutionError::invalid_args(format!("参考图格式无效：{e}")))?;
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("input.png")
            .to_owned();
        inputs.push(ImageGenInput {
            bytes: norm,
            media_type: mt.to_mime_type().to_owned(),
            filename,
        });
    }

    let req = ImageGenRequest {
        prompt: args.prompt.clone(),
        size: args.size.clone(),
        aspect_ratio: args.aspect_ratio.clone(),
        count: args.count.unwrap_or(1).clamp(1, 4),
        input_images: inputs,
    };

    let response = generate_images(&cfg, req)
        .await
        .map_err(|e| ToolExecutionError::other(e.to_string()))?;

    let save_base = args
        .save_path
        .as_deref()
        .map(|s| resolve_save_target(&workspace, s))
        .transpose()?;

    let mut content = Vec::with_capacity(response.images.len() + 1);
    let mut meta_items = Vec::with_capacity(response.images.len());
    let total = response.images.len();

    for (idx, img) in response.images.into_iter().enumerate() {
        let mt = ImageMediaType::from_mime_type(&img.media_type)
            .or_else(|| ImageMediaType::sniff(&img.bytes))
            .unwrap_or(ImageMediaType::PNG);
        let ext = mt.extension();
        let mut saved_path_str = None;
        if let Some(ref base) = save_base {
            let target = if total == 1 {
                base.clone()
            } else {
                let stem = base.file_stem().and_then(|s| s.to_str()).unwrap_or("image");
                let parent = base.parent().unwrap_or(&workspace);
                parent.join(format!("{stem}_{}.{ext}", idx + 1))
            };
            if let Some(parent) = target.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            std::fs::write(&target, &img.bytes)
                .map_err(|e| ToolExecutionError::other(format!("保存生成图片失败 {}: {e}", target.display())))?;
            let disp = target.display().to_string();
            saved_path_str = Some(ziagent_tools::clean_path_str(&disp).to_owned());
        }

        let b64 = base64::engine::general_purpose::STANDARD.encode(&img.bytes);
        meta_items.push(json!({
            "index": idx,
            "media_type": mt.to_mime_type(),
            "bytes": img.bytes.len(),
            "saved_path": saved_path_str,
            "revised_prompt": img.revised_prompt,
        }));
        content.push(ToolResultContent::Image(Image {
            data: DocumentSourceKind::base64(b64),
            media_type: Some(mt),
            detail: None,
            native: None,
        }));
    }

    content.push(ToolResultContent::json(json!({
        "ok": true,
        "model": response.model,
        "count": meta_items.len(),
        "text": response.text,
        "images": meta_items,
        "note": "Generated images are already embedded and displayed inline to the user in the chat UI. Do not invent fake URLs or file paths."
    })));

    ToolOutput::content(content)
}
