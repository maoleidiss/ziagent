//! 模型供应商与模型目录持久化管理（支持零密钥泄露快照、`/models` 端点探测、私有凭据文件与热重载）。

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use ziagent_provider::{ModelConfig, ModelEntry, Protocol, ProviderConfig, validate_http_url};

use crate::daemon::SessionManager;
use crate::daemon_catalog::{
    load_probed_cache, persist_provider_probe_result, remove_probed_provider, write_local_pref,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AdminModelItem {
    pub id: String,
    pub provider_id: String,
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_length: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_model_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builtin_context_length: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builtin_max_output_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_input: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_input: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_input: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pdf_input: Option<bool>,
    #[serde(default)]
    pub supports_image: bool,
    #[serde(default)]
    pub supports_audio: bool,
    #[serde(default)]
    pub supports_video: bool,
    #[serde(default)]
    pub supports_pdf: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pricing: Option<ziagent_provider::PricingConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builtin_pricing: Option<ziagent_provider::PricingConfig>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelProviderSummary {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub protocol: Protocol,
    pub has_api_key: bool,
    pub api_key_source: String,
    #[serde(default = "default_enabled_summary")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    pub fetch_status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetch_latency_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetch_error: Option<String>,
    #[serde(default)]
    pub fetched_models: Vec<String>,
    #[serde(default)]
    pub models: Vec<AdminModelItem>,
}

impl std::fmt::Debug for ModelProviderSummary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModelProviderSummary")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("base_url", &self.base_url)
            .field("protocol", &self.protocol)
            .field("has_api_key", &self.has_api_key)
            .field("api_key_source", &self.api_key_source)
            .field("enabled", &self.enabled)
            .field("api_key", &self.api_key.as_ref().map(|_| "<redacted>"))
            .field("api_key_hint", &self.api_key_hint)
            .field("fetch_status", &self.fetch_status)
            .field("fetch_latency_ms", &self.fetch_latency_ms)
            .field("fetch_error", &self.fetch_error)
            .field("fetched_models", &self.fetched_models)
            .field("models", &self.models)
            .finish()
    }
}

fn default_snapshot_context_window() -> u32 {
    ziagent_provider::DEFAULT_CONTEXT_WINDOW
}
fn default_enabled_summary() -> bool {
    true
}
fn default_snapshot_summary_percent() -> u8 {
    ziagent_provider::DEFAULT_COMPACTION_SUMMARY_PERCENT
}
fn default_snapshot_keep_percent() -> u8 {
    ziagent_provider::DEFAULT_COMPACTION_KEEP_PERCENT
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ModelAdminSnapshot {
    pub default_model: String,
    #[serde(default = "default_snapshot_context_window")]
    pub default_context_window: u32,
    #[serde(default = "default_snapshot_summary_percent")]
    pub compaction_summary_percent: u8,
    #[serde(default = "default_snapshot_keep_percent")]
    pub compaction_keep_percent: u8,
    #[serde(default)]
    pub global_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_model: Option<String>,
    #[serde(default)]
    pub models_dev_count: usize,
    #[serde(default)]
    pub models_dev_cached: bool,
    #[serde(default)]
    pub providers: Vec<ModelProviderSummary>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateModelPolicyRequest {
    pub default_context_window: Option<u32>,
    pub reset_context_window: bool,
    pub compaction_summary_percent: Option<u8>,
    pub compaction_keep_percent: Option<u8>,
    pub global_effort: Option<String>,
    pub image_model: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SaveProviderRequest {
    pub id: Option<String>,
    pub name: String,
    pub base_url: String,
    pub protocol: Protocol,
    pub api_key: Option<String>,
    pub clear_api_key: bool,
    #[serde(default)]
    pub enabled: Option<bool>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FetchProviderModelsRequest {
    pub provider_id: String,
    pub name: Option<String>,
    pub base_url: Option<String>,
    pub protocol: Option<Protocol>,
    pub api_key: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DetectProviderProtocolRequest {
    pub provider_id: Option<String>,
    pub base_url: String,
    pub api_key: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectProviderProtocolResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_protocol: Option<Protocol>,
    #[serde(default)]
    pub supported_protocols: Vec<Protocol>,
    #[serde(default)]
    pub probe_details: Vec<ziagent_provider::ProtocolProbeDetail>,
    #[serde(default)]
    pub discovered_models: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FetchProviderModelsResult {
    pub provider_id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_code: Option<u16>,
    pub fetch_status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latency_ms: Option<u64>,
    pub endpoint_url: String,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub snapshot: ModelAdminSnapshot,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UpsertProviderModelRequest {
    pub provider_id: String,
    pub model_id: Option<String>,
    pub request_id: String,
    pub display_name: Option<String>,
    pub context_length: Option<u32>,
    pub max_output_tokens: Option<u32>,
    pub image_input: Option<bool>,
    pub audio_input: Option<bool>,
    pub video_input: Option<bool>,
    pub pdf_input: Option<bool>,
    pub pricing: Option<ziagent_provider::PricingConfig>,
    pub clear_pricing: bool,
    pub reset_overrides: bool,
}

enum SecretUpdate {
    Set(String),
    Clear,
}

fn clean_opt(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn ensure_multi_provider(cfg: &mut ModelConfig) {
    if !cfg.providers.is_empty() {
        return;
    }
    if cfg.base_url.trim().is_empty() && cfg.model.trim().is_empty() {
        return;
    }
    let mut prov = ProviderConfig::default();
    prov.name = Some("default".into());
    prov.base_url = cfg.base_url.trim().trim_end_matches('/').to_owned();
    prov.protocol = cfg.protocol;
    prov.effort = cfg.effort.clone();
    prov.reasoning = cfg.reasoning.clone();
    cfg.providers.insert("default".into(), prov);

    let active = cfg
        .model
        .trim()
        .strip_prefix("configured/")
        .unwrap_or(cfg.model.trim())
        .to_owned();
    if !active.is_empty() {
        cfg.model = active.clone();
        cfg.models.entry(active.clone()).or_insert_with(|| ModelEntry {
            provider: "default".into(),
            model: Some(active),
            display_name: None,
            context_window: None,
            max_output_tokens: cfg.max_output_tokens,
            image_input: cfg.image_input,
            audio_input: cfg.audio_input,
            video_input: cfg.video_input,
            pdf_input: cfg.pdf_input,
            reasoning: Some(cfg.reasoning.clone()),
            effort: cfg.effort.clone(),
            cache: cfg.cache.clone(),
            pricing: cfg.pricing.clone(),
        });
    }
    cfg.base_url.clear();
    cfg.pricing = None;
}

fn generate_provider_id(name: &str, existing: &BTreeMap<String, ProviderConfig>) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if (ch == '-' || ch == '_' || ch.is_whitespace()) && !slug.is_empty() && !last_dash
        {
            slug.push('-');
            last_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-');
    let base = if trimmed.is_empty() || trimmed == "default" {
        "prov"
    } else {
        trimmed
    };
    if !existing.contains_key(base) {
        return base.to_owned();
    }
    for n in 2..1000 {
        let candidate = format!("{base}-{n}");
        if !existing.contains_key(&candidate) {
            return candidate;
        }
    }
    format!("prov-{}", uuid::Uuid::new_v4().simple())
}

fn allocate_model_id(
    provider_id: &str,
    request_id: &str,
    existing: &BTreeMap<String, ModelEntry>,
) -> String {
    if !existing.contains_key(request_id) {
        return request_id.to_owned();
    }
    let scoped = format!("{provider_id}__{request_id}");
    if !existing.contains_key(&scoped) {
        return scoped;
    }
    for n in 2..10_000 {
        let candidate = format!("{scoped}_{n}");
        if !existing.contains_key(&candidate) {
            return candidate;
        }
    }
    format!("{scoped}_{}", uuid::Uuid::new_v4().simple())
}

fn write_atomic_bytes(path: &Path, bytes: &[u8], private: bool) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("无效文件路径：{}", path.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("创建配置目录 {} 失败：{e}", parent.display()))?;
    let tmp = parent.join(format!(
        ".{}.{}.tmp",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("tmp"),
        uuid::Uuid::new_v4().simple()
    ));
    if private {
        write_private_bytes(&tmp, bytes)?;
    } else {
        std::fs::write(&tmp, bytes).map_err(|e| format!("写入临时文件失败：{e}"))?;
    }
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("保存 {} 失败：{err}", path.display()));
    }
    Ok(())
}

#[cfg(feature = "serve")]
fn write_private_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    crate::http::write_private_file(path, bytes)
        .map_err(|e| format!("写入受保护凭据文件失败：{e}"))
}

#[cfg(not(feature = "serve"))]
fn write_private_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(path)
            .map_err(|e| format!("创建受保护凭据文件失败：{e}"))?;
        file.write_all(bytes)
            .and_then(|_| file.sync_all())
            .map_err(|e| format!("写入受保护凭据文件失败：{e}"))
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, bytes).map_err(|e| format!("写入凭据文件失败：{e}"))
    }
}

pub(crate) fn save_model_config_to_disk(cfg: &mut ModelConfig) -> Result<(), String> {
    let path = cfg
        .config_path
        .clone()
        .or_else(ziagent_provider::default_config_path)
        .ok_or_else(|| "找不到 ~/.ziagent/config.json 路径".to_owned())?;
    cfg.config_path = Some(path.clone());
    let bytes = serde_json::to_vec_pretty(cfg)
        .map_err(|e| format!("序列化模型配置失败：{e}"))?;
    write_atomic_bytes(&path, &bytes, false)
}

fn update_provider_secret_file(provider_id: &str, op: SecretUpdate) -> Result<(), String> {
    let path = ziagent_provider::provider_secrets_path()
        .ok_or_else(|| "找不到 provider_secrets.json 路径".to_owned())?;
    let mut secrets: BTreeMap<String, String> = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    match op {
        SecretUpdate::Set(key) => {
            secrets.insert(provider_id.to_owned(), key);
        }
        SecretUpdate::Clear => {
            if secrets.remove(provider_id).is_none() && !path.exists() {
                return Ok(());
            }
        }
    }
    let bytes = serde_json::to_vec_pretty(&secrets)
        .map_err(|e| format!("序列化本机凭据失败：{e}"))?;
    write_atomic_bytes(&path, &bytes, true)
}

fn sync_default_model_pref(cfg: &ModelConfig) -> Result<(), String> {
    let trimmed = cfg
        .model
        .trim()
        .strip_prefix("configured/")
        .unwrap_or(cfg.model.trim());
    write_local_pref("default_model", (!trimmed.is_empty()).then_some(trimmed))
}

pub fn snapshot_from_config(raw: &ModelConfig) -> ModelAdminSnapshot {
    let mut cfg = raw.clone();
    ensure_multi_provider(&mut cfg);
    let probed = ziagent_core::paths::ziagent_home_dir()
        .map(|h| load_probed_cache(&h))
        .unwrap_or_default();
    let default_model = cfg
        .model
        .trim()
        .strip_prefix("configured/")
        .unwrap_or(cfg.model.trim())
        .to_owned();

    let mut providers = Vec::with_capacity(cfg.providers.len());
    for (pid, prov) in &cfg.providers {
        let name = clean_opt(prov.name.as_deref()).unwrap_or_else(|| pid.clone());
        let (has_api_key, key_source, api_key_hint) = cfg.provider_key_status(pid);
        let api_key = cfg.provider_api_key_full(pid);
        let probe = probed.get(pid).filter(|c| {
            c.base_url.trim().trim_end_matches('/')
                == prov.base_url.trim().trim_end_matches('/')
        });
        let fetch_status = probe
            .map(|c| c.status.trim())
            .filter(|s| matches!(*s, "ok" | "auth" | "error"))
            .unwrap_or("idle")
            .to_owned();
        let fetch_latency_ms = probe.and_then(|c| c.latency_ms);
        let fetch_error = probe.and_then(|c| c.error.clone());
        let fetched_models = probe.map(|c| c.ids.clone()).unwrap_or_default();

        let models: Vec<AdminModelItem> = cfg
            .models
            .iter()
            .filter(|(_, entry)| entry.provider == *pid)
            .map(|(id, entry)| {
                let request_id = entry
                    .model
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(id)
                    .to_owned();
                let builtin = ziagent_provider::models_dev::lookup(&request_id);
                let is_gemini = prov.protocol == Protocol::Gemini;
                AdminModelItem {
                    id: id.clone(),
                    provider_id: pid.clone(),
                    request_id,
                    display_name: clean_opt(entry.display_name.as_deref()),
                    context_length: entry.context_window,
                    max_output_tokens: entry.max_output_tokens,
                    matched_model_id: builtin.as_ref().map(|b| b.id.clone()),
                    matched_provider: builtin.as_ref().map(|b| b.provider.clone()),
                    builtin_context_length: builtin.as_ref().and_then(|b| b.context_window),
                    builtin_max_output_tokens: builtin.as_ref().and_then(|b| b.max_output_tokens),
                    image_input: entry.image_input,
                    audio_input: entry.audio_input,
                    video_input: entry.video_input,
                    pdf_input: entry.pdf_input,
                    supports_image: entry
                        .image_input
                        .or_else(|| builtin.as_ref().map(|b| b.modalities.image))
                        .unwrap_or(true),
                    supports_audio: entry
                        .audio_input
                        .or_else(|| builtin.as_ref().map(|b| b.modalities.audio))
                        .unwrap_or(is_gemini || prov.protocol == Protocol::OpenaiChat),
                    supports_video: entry
                        .video_input
                        .or_else(|| builtin.as_ref().map(|b| b.modalities.video))
                        .unwrap_or(is_gemini),
                    supports_pdf: entry
                        .pdf_input
                        .or_else(|| builtin.as_ref().map(|b| b.modalities.pdf))
                        .unwrap_or(true),
                    pricing: entry.pricing.clone(),
                    builtin_pricing: builtin.and_then(|b| b.pricing),
                }
            })
            .collect();

        providers.push(ModelProviderSummary {
            id: pid.clone(),
            name,
            base_url: prov.base_url.clone(),
            protocol: prov.protocol,
            has_api_key,
            api_key_source: key_source.to_owned(),
            enabled: prov.enabled,
            api_key_hint,
            api_key,
            fetch_status,
            fetch_latency_ms,
            fetch_error,
            fetched_models,
            models,
        });
    }
    let meta = ziagent_provider::models_dev::meta();
    let (compaction_summary_percent, compaction_keep_percent) = cfg.compaction_thresholds();
    ModelAdminSnapshot {
        default_model,
        default_context_window: cfg
            .context_window
            .unwrap_or(ziagent_provider::DEFAULT_CONTEXT_WINDOW),
        compaction_summary_percent,
        compaction_keep_percent,
        global_effort: clean_opt(cfg.global_effort.as_deref()),
        image_model: clean_opt(cfg.image_model.as_deref()),
        models_dev_count: meta.count,
        models_dev_cached: meta.cached,
        providers,
    }
}

impl SessionManager {
    pub fn model_admin_snapshot(&self) -> ModelAdminSnapshot {
        let cfg = self.current_default_config();
        snapshot_from_config(&cfg)
    }

    pub async fn reload_all_sessions(&self) {
        self.reload_all_sessions_with_policy_sync(None).await;
    }

    pub async fn reload_all_sessions_with_policy_sync(
        &self,
        clear_policy: Option<crate::worker::PolicySyncFlags>,
    ) {
        let cfg = self.current_default_config();
        let ports: Vec<crate::worker::CommandPort> = {
            let guard = self.sessions.read().await;
            guard.values().map(|m| m.worker.commands.clone()).collect()
        };
        for port in ports {
            let _ = port
                .reload_models_with_policy_sync(cfg.clone(), clear_policy)
                .await;
        }
    }

    pub async fn update_model_policy(
        &self,
        req: UpdateModelPolicyRequest,
    ) -> Result<ModelAdminSnapshot, String> {
        let clear_limit = req.reset_context_window || req.default_context_window.is_some();
        let clear_summary = req.compaction_summary_percent.is_some();
        let clear_keep = req.compaction_keep_percent.is_some();
        let clear_effort = req.global_effort.is_some();
        let has_image_model = req.image_model.is_some();
        if !clear_limit && !clear_summary && !clear_keep && !clear_effort && !has_image_model {
            return Ok(self.model_admin_snapshot());
        }
        {
            let mut cfg = self.default_config.write().unwrap_or_else(|e| e.into_inner());
            let mut next = cfg.clone();
            if req.reset_context_window {
                next.context_window = Some(ziagent_provider::DEFAULT_CONTEXT_WINDOW);
            } else if let Some(limit) = req.default_context_window {
                if limit == 0 {
                    return Err("默认上下文窗口上限必须大于 0".into());
                }
                next.context_window = Some(limit);
            }
            if let Some(summary) = req.compaction_summary_percent {
                next.compaction_summary_percent = Some(summary);
            }
            if let Some(keep) = req.compaction_keep_percent {
                next.compaction_keep_percent = Some(keep);
            }
            if let Some(raw_effort) = req.global_effort.as_deref() {
                let clean = raw_effort.trim().to_ascii_lowercase();
                if clean.is_empty() || matches!(clean.as_str(), "default" | "inherit" | "unset") {
                    next.global_effort = None;
                } else {
                    let parsed = ziagent_provider::params::ParamResolver::parse(&clean)
                        .map_err(|e| e.to_string())?;
                    next.global_effort = match parsed {
                        None => None,
                        Some(ziagent_provider::params::Reasoning::Off) => Some("none".to_owned()),
                        Some(ziagent_provider::params::Reasoning::Effort(e)) => {
                            Some(e.as_str().to_owned())
                        }
                        Some(ziagent_provider::params::Reasoning::Budget { tokens }) => {
                            Some(format!("budget:{tokens}"))
                        }
                        _ => Some(clean),
                    };
                }
            }
            if let Some(raw_img) = req.image_model.as_deref() {
                let clean = raw_img.trim();
                if clean.is_empty()
                    || matches!(
                        clean.to_ascii_lowercase().as_str(),
                        "default" | "unset" | "none" | "clear"
                    )
                {
                    next.image_model = None;
                } else {
                    let stripped = clean.strip_prefix("configured/").unwrap_or(clean).trim();
                    next.image_model = Some(stripped.to_owned());
                    next.resolved_image_model_config()
                        .map_err(|e| e.to_string())?;
                }
            }
            next.validate_global_policy().map_err(|e| e.to_string())?;
            if !next.is_unconfigured() {
                next.validate().map_err(|e| e.to_string())?;
            }
            save_model_config_to_disk(&mut next)?;
            *cfg = next;
        }
        self.reload_all_sessions_with_policy_sync(Some(crate::worker::PolicySyncFlags {
            clear_limit,
            clear_summary,
            clear_keep,
            clear_effort,
        }))
        .await;
        self.notify_models_changed();
        Ok(self.model_admin_snapshot())
    }

    pub async fn apply_default_model(&self, model: &str) -> Result<ModelAdminSnapshot, String> {
        let matched = self.set_default_model(model)?;
        let should_save = {
            let cfg = self.default_config.read().unwrap_or_else(|e| e.into_inner());
            cfg.config_path.is_some()
        };
        if should_save {
            let mut cfg_copy = self.current_default_config();
            cfg_copy.model = matched;
            save_model_config_to_disk(&mut cfg_copy)?;
        }
        self.reload_all_sessions().await;
        self.notify_models_changed();
        Ok(self.model_admin_snapshot())
    }

    pub async fn save_model_provider(
        &self,
        req: SaveProviderRequest,
    ) -> Result<(String, ModelAdminSnapshot), String> {
        let clean_name = req.name.trim().to_owned();
        if clean_name.is_empty() {
            return Err("供应商名称不能为空".into());
        }
        let clean_url = validate_http_url(&req.base_url).map_err(|e| e.to_string())?;
        let new_secret = clean_opt(req.api_key.as_deref());

        let (pid, url_changed) = self.mutate_model_config(false, false, |next| {
            let requested_id = clean_opt(req.id.as_deref());
            let (pid, url_changed) = match requested_id {
                Some(id) if next.providers.contains_key(&id) => {
                    let existing = next.providers.get_mut(&id).expect("checked contains_key");
                    let changed = existing.base_url.trim_end_matches('/') != clean_url;
                    existing.name = Some(clean_name);
                    existing.base_url = clean_url.clone();
                    existing.protocol = req.protocol;
                    if let Some(enabled) = req.enabled {
                        existing.enabled = enabled;
                    }
                    (id, changed)
                }
                other => {
                    let id = other.unwrap_or_else(|| generate_provider_id(&clean_name, &next.providers));
                    let mut prov = ProviderConfig::default();
                    prov.name = Some(clean_name);
                    prov.base_url = clean_url.clone();
                    prov.protocol = req.protocol;
                    prov.enabled = req.enabled.unwrap_or(true);
                    next.providers.insert(id.clone(), prov);
                    (id, false)
                }
            };

            if req.clear_api_key {
                update_provider_secret_file(&pid, SecretUpdate::Clear)?;
                next.set_provider_api_key(&pid, None);
            } else if let Some(key) = new_secret {
                update_provider_secret_file(&pid, SecretUpdate::Set(key.clone()))?;
                next.set_provider_api_key(&pid, Some(key));
            }
            // 停用默认模型所属供应商时，默认模型切换到首个启用供应商下的模型（无可用项则保留原值，配置仍可加载）。
            ensure_default_model_valid(next, None);
            Ok((pid, url_changed))
        })?;

        if url_changed {
            remove_probed_provider(&pid);
        }
        Ok((pid, self.reload_and_snapshot_models().await))
    }

    async fn reload_and_snapshot_models(&self) -> ModelAdminSnapshot {
        self.reload_all_sessions().await;
        self.notify_models_changed();
        self.model_admin_snapshot()
    }

    fn mutate_model_config<R>(
        &self,
        sync_default: bool,
        validate_always: bool,
        f: impl FnOnce(&mut ModelConfig) -> Result<R, String>,
    ) -> Result<R, String> {
        let mut cfg = self.default_config.write().unwrap_or_else(|e| e.into_inner());
        let mut next = cfg.clone();
        ensure_multi_provider(&mut next);
        let out = f(&mut next)?;
        if validate_always || !next.is_unconfigured() {
            next.validate().map_err(|e| e.to_string())?;
        }
        save_model_config_to_disk(&mut next)?;
        if sync_default {
            sync_default_model_pref(&next)?;
        }
        *cfg = next;
        Ok(out)
    }

    pub async fn delete_model_provider(
        &self,
        provider_id: &str,
    ) -> Result<ModelAdminSnapshot, String> {
        let pid = provider_id.trim();
        if pid.is_empty() {
            return Err("供应商 ID 不能为空".into());
        }
        self.mutate_model_config(true, false, |next| {
            if next.providers.remove(pid).is_none() {
                return Err(format!("找不到供应商：{pid}"));
            }
            next.models.retain(|_, entry| entry.provider != pid);
            if next.image_model.as_deref().is_some_and(|im| {
                let s = im.strip_prefix("configured/").unwrap_or(im).trim();
                s.starts_with(&format!("{pid}/")) || !next.models.contains_key(s) && next.resolved_image_model_config().is_err()
            }) {
                next.image_model = None;
            }
            ensure_default_model_valid(next, None);
            update_provider_secret_file(pid, SecretUpdate::Clear)?;
            Ok(())
        })?;
        remove_probed_provider(pid);
        Ok(self.reload_and_snapshot_models().await)
    }

    pub async fn detect_provider_protocol(
        &self,
        req: DetectProviderProtocolRequest,
    ) -> Result<DetectProviderProtocolResult, String> {
        let (base_url, api_key, hint_models, timeout_secs) = {
            let cfg = self.default_config.read().unwrap_or_else(|e| e.into_inner());
            let pid = clean_opt(req.provider_id.as_deref());
            let raw_url = if !req.base_url.trim().is_empty() {
                req.base_url.trim().to_owned()
            } else if let Some(ref pid) = pid {
                cfg.providers
                    .get(pid)
                    .map(|p| p.base_url.trim().to_owned())
                    .unwrap_or_default()
            } else {
                String::new()
            };
            let base_url = validate_http_url(&raw_url).map_err(|e| e.to_string())?;
            let api_key = clean_opt(req.api_key.as_deref())
                .or_else(|| pid.as_deref().and_then(|id| cfg.provider_api_key_value(id)));
            let hint_models: Vec<String> = pid
                .as_deref()
                .map(|id| {
                    cfg.models
                        .iter()
                        .filter(|(_, m)| m.provider == id)
                        .filter_map(|(k, m)| {
                            m.model
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .or(Some(k.as_str()))
                                .map(str::to_owned)
                        })
                        .collect()
                })
                .unwrap_or_default();
            (base_url, api_key, hint_models, cfg.timeout_secs)
        };
        let outcome = ziagent_harness::live::detect_provider_protocols(
            &base_url,
            api_key.as_deref(),
            &hint_models,
            timeout_secs,
        )
        .await;
        Ok(DetectProviderProtocolResult {
            ok: outcome.ok,
            recommended_protocol: outcome.recommended_protocol,
            supported_protocols: outcome.supported_protocols,
            probe_details: outcome.probe_details,
            discovered_models: outcome.discovered_models,
            error: outcome.error,
        })
    }

    pub async fn fetch_provider_models(
        &self,
        req: FetchProviderModelsRequest,
    ) -> Result<FetchProviderModelsResult, String> {
        let pid = req.provider_id.trim().to_owned();
        if pid.is_empty() {
            return Err("供应商 ID 不能为空".into());
        }
        let has_override = req.name.is_some()
            || req.base_url.is_some()
            || req.protocol.is_some()
            || clean_opt(req.api_key.as_deref()).is_some();

        let (base_url, protocol, api_key, timeout_secs, url_changed, mutated) = {
            let mut cfg = self.default_config.write().unwrap_or_else(|e| e.into_inner());
            let mut next = cfg.clone();
            ensure_multi_provider(&mut next);
            let Some(prov) = next.providers.get_mut(&pid) else {
                return Err(format!("找不到供应商：{pid}"));
            };
            let mut url_changed = false;
            if let Some(name) = clean_opt(req.name.as_deref()) {
                prov.name = Some(name);
            }
            if let Some(raw_url) = req.base_url.as_deref() {
                let valid = validate_http_url(raw_url).map_err(|e| e.to_string())?;
                url_changed = prov.base_url.trim_end_matches('/') != valid;
                prov.base_url = valid;
            }
            if let Some(proto) = req.protocol {
                prov.protocol = proto;
            }
            if let Some(key) = clean_opt(req.api_key.as_deref()) {
                update_provider_secret_file(&pid, SecretUpdate::Set(key.clone()))?;
                next.set_provider_api_key(&pid, Some(key));
            }
            let prov_ref = next.providers.get(&pid).expect("provider exists");
            let base_url = validate_http_url(&prov_ref.base_url).map_err(|e| e.to_string())?;
            let protocol = prov_ref.protocol;
            if has_override {
                if !next.is_unconfigured() {
                    next.validate().map_err(|e| e.to_string())?;
                }
                save_model_config_to_disk(&mut next)?;
                *cfg = next.clone();
            }
            let key = cfg.provider_api_key_value(&pid);
            (base_url, protocol, key, cfg.timeout_secs, url_changed, has_override)
        };

        if url_changed {
            remove_probed_provider(&pid);
        }
        if mutated {
            self.reload_all_sessions().await;
        }

        let outcome =
            ziagent_provider::catalog::probe_endpoint(&base_url, protocol, api_key.as_deref(), timeout_secs)
                .await;
        persist_provider_probe_result(
            pid.clone(),
            base_url,
            outcome.fetch_status.to_owned(),
            outcome.latency_ms,
            outcome.error.clone(),
            outcome.ok.then_some(outcome.models.as_slice()),
        );
        self.notify_models_changed();
        Ok(FetchProviderModelsResult {
            provider_id: pid,
            ok: outcome.ok,
            status_code: outcome.status_code,
            fetch_status: outcome.fetch_status.to_owned(),
            latency_ms: outcome.latency_ms,
            endpoint_url: outcome.endpoint_url,
            models: outcome.models,
            error: outcome.error,
            snapshot: self.model_admin_snapshot(),
        })
    }

    pub async fn upsert_provider_model(
        &self,
        req: UpsertProviderModelRequest,
    ) -> Result<ModelAdminSnapshot, String> {
        let pid = req.provider_id.trim().to_owned();
        let request_id = req.request_id.trim().to_owned();
        if pid.is_empty() {
            return Err("供应商 ID 不能为空".into());
        }
        if request_id.is_empty() {
            return Err("请求 ID 不能为空".into());
        }
        if req.context_length == Some(0) || req.max_output_tokens == Some(0) {
            return Err("上下文长度和最大输出 Token 必须大于 0".into());
        }
        if let Some(ref p) = req.pricing {
            p.validate().map_err(|e| e.to_string())?;
        }
        let display_name = clean_opt(req.display_name.as_deref());
        self.mutate_model_config(true, true, |next| {
            if !next.providers.contains_key(&pid) {
                return Err(format!("找不到供应商：{pid}"));
            }
            if let Some(mid) = clean_opt(req.model_id.as_deref()) {
                let Some(entry) = next.models.get_mut(&mid) else {
                    return Err(format!("找不到模型：{mid}"));
                };
                if entry.provider != pid {
                    return Err(format!("模型 {mid} 不属于供应商 {pid}"));
                }
                entry.model = Some(request_id);
                entry.display_name = display_name;
                if req.reset_overrides {
                    entry.context_window = None;
                    entry.max_output_tokens = None;
                    entry.image_input = None;
                    entry.audio_input = None;
                    entry.video_input = None;
                    entry.pdf_input = None;
                    entry.pricing = None;
                } else {
                    entry.context_window = req.context_length;
                    entry.max_output_tokens = req.max_output_tokens;
                    entry.image_input = req.image_input;
                    entry.audio_input = req.audio_input;
                    entry.video_input = req.video_input;
                    entry.pdf_input = req.pdf_input;
                    if req.clear_pricing {
                        entry.pricing = None;
                    } else if let Some(p) = req.pricing.clone() {
                        entry.pricing = Some(p);
                    }
                }
            } else {
                let model_id = allocate_model_id(&pid, &request_id, &next.models);
                let mut entry = make_model_entry(pid, request_id, display_name, req.context_length, req.max_output_tokens);
                entry.image_input = req.image_input;
                entry.audio_input = req.audio_input;
                entry.video_input = req.video_input;
                entry.pdf_input = req.pdf_input;
                entry.pricing = if req.clear_pricing { None } else { req.pricing };
                next.models.insert(model_id.clone(), entry);
                ensure_default_model_valid(next, Some(model_id));
            }
            Ok(())
        })?;
        Ok(self.reload_and_snapshot_models().await)
    }

    pub async fn sync_models_dev_catalog(
        &self,
    ) -> Result<(ziagent_provider::models_dev::ModelsDevMeta, ModelAdminSnapshot), String> {
        let meta = ziagent_provider::models_dev::sync_from_remote(30).await?;
        let snap = self.reload_and_snapshot_models().await;
        Ok((meta, snap))
    }

    pub async fn delete_provider_model(
        &self,
        provider_id: &str,
        model_id: &str,
    ) -> Result<ModelAdminSnapshot, String> {
        let pid = provider_id.trim();
        let mid = model_id.trim();
        if pid.is_empty() || mid.is_empty() {
            return Err("供应商 ID 和模型 ID 不能为空".into());
        }
        self.mutate_model_config(true, false, |next| {
            let Some(existing) = next.models.get(mid) else {
                return Err(format!("找不到模型：{mid}"));
            };
            if existing.provider != pid {
                return Err(format!("模型 {mid} 不属于供应商 {pid}"));
            }
            next.models.remove(mid);
            if next.image_model.as_deref().is_some_and(|im| {
                let s = im.strip_prefix("configured/").unwrap_or(im).trim();
                s == mid
            }) {
                next.image_model = None;
            }
            ensure_default_model_valid(next, None);
            Ok(())
        })?;
        Ok(self.reload_and_snapshot_models().await)
    }

    pub async fn add_fetched_models(
        &self,
        provider_id: &str,
        request_ids: &[String],
    ) -> Result<(usize, ModelAdminSnapshot), String> {
        let pid = provider_id.trim().to_owned();
        if pid.is_empty() {
            return Err("供应商 ID 不能为空".into());
        }
        let added = self.mutate_model_config(true, false, |next| {
            if !next.providers.contains_key(&pid) {
                return Err(format!("找不到供应商：{pid}"));
            }
            let mut existing_reqs: HashSet<String> = next
                .models
                .iter()
                .filter(|(_, e)| e.provider == pid)
                .map(|(k, e)| {
                    e.model
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(k)
                        .to_owned()
                })
                .collect();
            let mut count = 0usize;
            for raw in request_ids {
                let req_id = raw.trim();
                if req_id.is_empty() || !existing_reqs.insert(req_id.to_owned()) {
                    continue;
                }
                let model_id = allocate_model_id(&pid, req_id, &next.models);
                next.models.insert(
                    model_id.clone(),
                    make_model_entry(pid.clone(), req_id.to_owned(), None, None, None),
                );
                ensure_default_model_valid(next, Some(model_id));
                count += 1;
            }
            Ok(count)
        })?;
        let snap = if added > 0 {
            self.reload_and_snapshot_models().await
        } else {
            self.model_admin_snapshot()
        };
        Ok((added, snap))
    }
}

fn ensure_default_model_valid(next: &mut ModelConfig, preferred: Option<String>) {
    let cur = next
        .model
        .trim()
        .strip_prefix("configured/")
        .unwrap_or(next.model.trim())
        .to_owned();
    let cur_disabled = next
        .models
        .get(&cur)
        .and_then(|e| next.providers.get(&e.provider))
        .is_some_and(|p| !p.enabled);
    if cur.is_empty() || !next.models.contains_key(&cur) || cur_disabled {
        let first_enabled = next
            .models
            .iter()
            .find(|(_, e)| next.providers.get(&e.provider).is_some_and(|p| p.enabled))
            .map(|(k, _)| k.clone());
        next.model = preferred
            .or(first_enabled)
            .unwrap_or_else(|| next.models.keys().next().cloned().unwrap_or_default());
    }
}

fn make_model_entry(
    provider: String,
    request_id: String,
    display_name: Option<String>,
    context_window: Option<u32>,
    max_output_tokens: Option<u32>,
) -> ModelEntry {
    ModelEntry {
        provider,
        model: Some(request_id),
        display_name,
        context_window,
        max_output_tokens,
        image_input: None,
        audio_input: None,
        video_input: None,
        pdf_input: None,
        reasoning: Some(Default::default()),
        effort: None,
        cache: Default::default(),
        pricing: None,
    }
}
