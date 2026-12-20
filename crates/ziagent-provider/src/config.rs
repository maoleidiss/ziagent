use crate::params::ReasoningCapability;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const DEFAULT_CONTEXT_WINDOW: u32 = 400_000;
pub const DEFAULT_COMPACTION_SUMMARY_PERCENT: u8 = 95;
pub const DEFAULT_COMPACTION_KEEP_PERCENT: u8 = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    Gemini,
    #[default]
    OpenaiChat,
    OpenaiResponses,
    Anthropic,
}

impl Protocol {
    pub fn label(self) -> &'static str {
        match self {
            Self::Gemini => "Gemini",
            Self::OpenaiChat => "OpenAI Chat Completions",
            Self::OpenaiResponses => "OpenAI Responses",
            Self::Anthropic => "Anthropic",
        }
    }

    pub fn api(self) -> &'static str {
        match self {
            Self::Gemini => "gemini",
            Self::OpenaiChat => "openai_chat",
            Self::OpenaiResponses => "openai_responses",
            Self::Anthropic => "anthropic",
        }
    }
}

// 凭据不实现 Debug，也不随配置保存；只能从环境变量或本机受保护密钥文件读取。
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelConfig {
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub protocol: Protocol,
    #[serde(default = "timeout")]
    pub timeout_secs: u64,
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    #[serde(default = "default_context_window")]
    pub context_window: Option<u32>,
    #[serde(default)]
    pub image_input: Option<bool>,
    #[serde(default)]
    pub audio_input: Option<bool>,
    #[serde(default)]
    pub video_input: Option<bool>,
    #[serde(default)]
    pub pdf_input: Option<bool>,
    #[serde(default)]
    pub reasoning: ReasoningCapability,
    #[serde(default)]
    pub effort: Option<String>,
    // 缺字段才初始化全局偏好；用户清空后必须序列化为 null，重启时仍省略 effort。
    #[serde(default = "default_global_effort")]
    pub global_effort: Option<String>,
    #[serde(default)]
    pub cache: CacheCapability,
    #[serde(default)]
    pub auto_compact: Option<bool>,
    /// 已弃用兼容字段：运行期统一由自动压缩调度与紧急自愈处理，忽略主动阈值清理。
    #[serde(default)]
    pub compaction_clear_percent: Option<u8>,
    #[serde(default, deserialize_with = "read_summary_percent")]
    pub compaction_summary_percent: Option<u8>,
    #[serde(default)]
    pub compaction_keep_percent: Option<u8>,
    #[serde(default)]
    pub compaction_model: Option<String>,
    /// 可选的轻量快速辅助模型（供主代理按需传 `model="fast"` / `"worker"` 委派跑腿子代理，不强制路由）。
    #[serde(default)]
    pub worker_model: Option<String>,
    /// 可选的专用生图模型（1 对 1 路由 `generate_image` 工具，如 `gpt-image-2.6-flare` 或 `gemini-3.1-flash-image`）。
    #[serde(default)]
    pub image_model: Option<String>,
    #[serde(default)]
    pub pricing: Option<PricingConfig>,
    #[serde(default)]
    pub providers: BTreeMap<String, ProviderConfig>,
    #[serde(default)]
    pub models: BTreeMap<String, ModelEntry>,
    #[serde(skip)]
    pub display_name: Option<String>,
    #[serde(skip)]
    pub catalog_id: Option<String>,
    #[serde(skip)]
    pub(crate) env_api_key: Option<String>,
    #[serde(skip)]
    pub(crate) provider_api_key: Option<String>,
    #[serde(skip)]
    pub config_path: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PricingConfig {
    pub input: f64,
    pub output: f64,
    pub cache_read: Option<f64>,
    pub cache_write: Option<f64>,
    pub currency: Option<String>,
}

impl PricingConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        let valid_opt = |v: Option<f64>| v.is_none_or(|x| x.is_finite() && x >= 0.0);
        if !self.input.is_finite()
            || self.input < 0.0
            || !self.output.is_finite()
            || self.output < 0.0
            || !valid_opt(self.cache_read)
            || !valid_opt(self.cache_write)
        {
            return Err(ConfigError::Invalid(
                "pricing 单价必须为非负有限数字（每百万 Token）".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ProviderConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub base_url: String,
    #[serde(default)]
    pub protocol: Protocol,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub enabled: bool,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub reasoning: ReasoningCapability,
    #[serde(skip)]
    pub(crate) api_key: Option<String>,
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            name: None,
            base_url: String::new(),
            protocol: Protocol::default(),
            enabled: true,
            effort: None,
            reasoning: ReasoningCapability::default(),
            api_key: None,
        }
    }
}

fn default_true() -> bool {
    true
}

fn is_true(v: &bool) -> bool {
    *v
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ModelEntry {
    pub provider: String,
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    pub context_window: Option<u32>,
    pub max_output_tokens: Option<u32>,
    pub image_input: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_input: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_input: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pdf_input: Option<bool>,
    pub reasoning: Option<ReasoningCapability>,
    pub effort: Option<String>,
    pub cache: CacheCapability,
    pub pricing: Option<PricingConfig>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CacheCapability {
    pub supported: bool,
    pub prompt_cache_options: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_headers: Option<bool>,
}
impl Default for CacheCapability {
    fn default() -> Self {
        Self {
            supported: true,
            prompt_cache_options: false,
            session_headers: None,
        }
    }
}

fn timeout() -> u64 {
    300
}

fn default_context_window() -> Option<u32> {
    Some(DEFAULT_CONTEXT_WINDOW)
}

fn default_global_effort() -> Option<String> {
    Some("max".into())
}

// 旧版允许 101..=120；仅在读取旧配置时收敛，新写入仍严格校验。
fn read_summary_percent<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u8>, D::Error> {
    Ok(Option::<u8>::deserialize(d)?.map(|p| p.clamp(60, 100)))
}

fn parse_dotenv(content: &str) -> BTreeMap<String, String> {
    let mut vars = BTreeMap::new();
    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").map(str::trim_start).unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() || !key.starts_with("ZIAGENT_") {
            continue;
        }
        let mut value = value.trim();
        if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')))
        {
            value = &value[1..value.len() - 1];
        } else if let Some((head, _)) = value.split_once(" #") {
            value = head.trim_end();
        }
        vars.insert(key.to_owned(), value.to_owned());
    }
    vars
}

fn load_dotenv_file(path: &Path) -> BTreeMap<String, String> {
    std::fs::read_to_string(path)
        .map(|text| parse_dotenv(&text))
        .unwrap_or_default()
}

fn env_override(key: &str, dotenv: &BTreeMap<String, String>) -> Option<String> {
    std::env::var(key)
        .ok()
        .or_else(|| dotenv.get(key).cloned())
}

fn parse_context_window(raw: &str) -> Result<u32, ConfigError> {
    let text = raw.trim();
    let parsed = if let Some(k) = text.strip_suffix('k').or_else(|| text.strip_suffix('K')) {
        k.trim()
            .parse::<u32>()
            .ok()
            .and_then(|v| v.checked_mul(1_000))
    } else {
        text.parse::<u32>().ok()
    };
    parsed
        .filter(|&v| v > 0)
        .ok_or_else(|| ConfigError::Invalid("ZIAGENT_CONTEXT_WINDOW 须为大于零的整数或如 400K".into()))
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("模型配置无效：{0}")]
    Invalid(String),
    #[error("无法读取模型配置：{0}")]
    Read(std::io::Error),
    #[error("配置 JSON 格式不正确：{0}")]
    Json(serde_json::Error),
    #[error("没有模型配置。请设置 ZIAGENT_CONFIG，或创建 ~/.ziagent/config.json")]
    Missing,
    #[error("没有 API 凭据；请设置 ZIAGENT_API_KEY 或在设置中配置供应商密钥")]
    NoKey,
}

pub fn validate_http_url(raw: &str) -> Result<String, ConfigError> {
    let trimmed = raw.trim();
    let url = url::Url::parse(trimmed)
        .map_err(|_| ConfigError::Invalid("base_url 不是有效 URL".into()))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(ConfigError::Invalid(
            "base_url 只接受不含凭据、查询或 fragment 的 HTTP(S) URL".into(),
        ));
    }
    Ok(trimmed.trim_end_matches('/').to_owned())
}

pub fn provider_secrets_path() -> Option<PathBuf> {
    ziagent_core::paths::resolve_local_dir(None).map(|dir| dir.join("provider_secrets.json"))
}

fn load_provider_secrets() -> BTreeMap<String, String> {
    let Some(path) = provider_secrets_path() else {
        return BTreeMap::new();
    };
    std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<BTreeMap<String, String>>(&bytes).ok())
        .unwrap_or_default()
}

pub fn default_config_path() -> Option<PathBuf> {
    let stable = ziagent_core::paths::ziagent_home_dir().map(|home| home.join("config.json"));
    let legacy = std::env::var_os("APPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map(PathBuf::from))
        .or_else(|| ziagent_core::paths::user_home_dir().map(|p| p.join(".config")))
        .map(|p| p.join("ZiAgent/config.json"));
    select_default_config(stable, legacy)
}

fn select_default_config(stable: Option<PathBuf>, legacy: Option<PathBuf>) -> Option<PathBuf> {
    match stable {
        Some(path) if path.is_file() || !legacy.as_ref().is_some_and(|p| p.is_file()) => Some(path),
        _ => legacy,
    }
}

impl ModelConfig {
    pub fn empty_unconfigured(config_path: Option<PathBuf>) -> Self {
        Self {
            base_url: String::new(),
            model: String::new(),
            protocol: Protocol::OpenaiChat,
            timeout_secs: timeout(),
            max_output_tokens: None,
            context_window: default_context_window(),
            image_input: None,
            audio_input: None,
            video_input: None,
            pdf_input: None,
            reasoning: ReasoningCapability::default(),
            effort: None,
            global_effort: default_global_effort(),
            cache: CacheCapability::default(),
            auto_compact: None,
            compaction_clear_percent: None,
            compaction_summary_percent: Some(DEFAULT_COMPACTION_SUMMARY_PERCENT),
            compaction_keep_percent: Some(DEFAULT_COMPACTION_KEEP_PERCENT),
            compaction_model: None,
            worker_model: None,
            image_model: None,
            pricing: None,
            providers: BTreeMap::new(),
            models: BTreeMap::new(),
            display_name: None,
            catalog_id: None,
            env_api_key: None,
            provider_api_key: None,
            config_path,
        }
    }

    pub fn is_unconfigured(&self) -> bool {
        self.models.is_empty() && self.model.trim().is_empty()
    }

    pub fn set_provider_api_key(&mut self, provider_id: &str, api_key: Option<String>) {
        if let Some(prov) = self.providers.get_mut(provider_id) {
            prov.api_key = api_key.and_then(|v| {
                let t = v.trim();
                (!t.is_empty()).then(|| t.to_owned())
            });
        }
    }

    pub fn apply_provider_secrets(&mut self, secrets: &BTreeMap<String, String>) {
        for (pid, prov) in &mut self.providers {
            if let Some(secret) = secrets.get(pid)
                && !secret.trim().is_empty()
            {
                prov.api_key = Some(secret.trim().to_owned());
            }
        }
    }

    pub fn provider_api_key_value(&self, provider_id: &str) -> Option<String> {
        if let Some(prov) = self.providers.get(provider_id)
            && let Some(key) = prov.api_key.as_deref().map(str::trim).filter(|s| !s.is_empty())
        {
            return Some(key.to_owned());
        }
        if let Ok(key) = std::env::var("ZIAGENT_API_KEY")
            && !key.trim().is_empty()
        {
            return Some(key);
        }
        if let Some(key) = self.env_api_key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return Some(key.to_owned());
        }
        None
    }

    pub fn provider_key_status(&self, provider_id: &str) -> (bool, &'static str, Option<String>) {
        if let Some(prov) = self.providers.get(provider_id)
            && let Some(key) = prov.api_key.as_deref().map(str::trim).filter(|s| !s.is_empty())
        {
            return (true, "inline", Some(mask_api_key(key)));
        }
        if let Ok(key) = std::env::var("ZIAGENT_API_KEY")
            && !key.trim().is_empty()
        {
            return (true, "env", Some(mask_api_key(&key)));
        }
        if let Some(key) = self.env_api_key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return (true, "env", Some(mask_api_key(key)));
        }
        (false, "none", None)
    }

    /// 本机桌面端回显用完整密钥（与 provider_key_status 同源：内联优先，其次环境变量）。
    pub fn provider_api_key_full(&self, provider_id: &str) -> Option<String> {
        if let Some(prov) = self.providers.get(provider_id)
            && let Some(key) = prov
                .api_key
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            return Some(key.to_owned());
        }
        if let Ok(key) = std::env::var("ZIAGENT_API_KEY")
            && !key.trim().is_empty()
        {
            return Some(key.trim().to_owned());
        }
        self.env_api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    }

    pub fn load_for_daemon(path: Option<&Path>) -> Result<Self, ConfigError> {
        match Self::load_inner(path, true) {
            Ok(cfg) => Ok(cfg),
            Err(ConfigError::Missing) if path.is_none() => {
                Ok(Self::empty_unconfigured(default_config_path()))
            }
            Err(ConfigError::Read(ref e))
                if path.is_none() && e.kind() == std::io::ErrorKind::NotFound =>
            {
                Ok(Self::empty_unconfigured(default_config_path()))
            }
            Err(err) => Err(err),
        }
    }

    pub fn load(path: Option<&Path>) -> Result<Self, ConfigError> {
        Self::load_inner(path, false)
    }

    fn load_inner(path: Option<&Path>, allow_unconfigured: bool) -> Result<Self, ConfigError> {
        let cwd_dotenv = std::env::current_dir()
            .ok()
            .map(|dir| load_dotenv_file(&dir.join(".env")))
            .unwrap_or_default();
        let selected = path
            .map(Path::to_path_buf)
            .or_else(|| env_override("ZIAGENT_CONFIG", &cwd_dotenv).map(PathBuf::from))
            .or_else(default_config_path)
            .ok_or(ConfigError::Missing)?;
        let mut dotenv = selected
            .parent()
            .map(|dir| load_dotenv_file(&dir.join(".env")))
            .unwrap_or_default();
        dotenv.extend(cwd_dotenv);
        let bytes = std::fs::read(&selected).map_err(ConfigError::Read)?;
        let mut config: Self = serde_json::from_slice(&bytes).map_err(ConfigError::Json)?;
        config.config_path = Some(selected.clone());
        if let Some(value) = env_override("ZIAGENT_BASE_URL", &dotenv) {
            config.base_url = value;
        }
        if let Some(value) = env_override("ZIAGENT_MODEL", &dotenv) {
            config.model = value;
        }
        if let Some(value) = env_override("ZIAGENT_PROTOCOL", &dotenv) {
            config.protocol = serde_json::from_value(serde_json::Value::String(value))
                .map_err(ConfigError::Json)?;
        }
        if let Some(value) = env_override("ZIAGENT_CONTEXT_WINDOW", &dotenv) {
            let limit = parse_context_window(&value)?;
            config.context_window = Some(limit);
            let active = config
                .model
                .strip_prefix("configured/")
                .unwrap_or(&config.model)
                .to_owned();
            if let Some(entry) = config.models.get_mut(&active) {
                entry.context_window = Some(limit);
            }
        }
        if let Some(value) = env_override("ZIAGENT_API_KEY", &dotenv)
            && !value.trim().is_empty()
        {
            config.env_api_key = Some(value);
        }
        if let Some(value) = env_override("ZIAGENT_AUTO_COMPACT", &dotenv) {
            config.auto_compact = Some(match value.trim().to_ascii_lowercase().as_str() {
                "1" | "true" | "yes" | "on" => true,
                "0" | "false" | "no" | "off" => false,
                _ => {
                    return Err(ConfigError::Invalid(
                        "ZIAGENT_AUTO_COMPACT 须为 true/false 或 1/0".into(),
                    ));
                }
            });
        }
        if let Some(value) = env_override("ZIAGENT_COMPACTION_CLEAR_PERCENT", &dotenv) {
            config.compaction_clear_percent = Some(
                value
                    .trim()
                    .parse()
                    .map_err(|_| ConfigError::Invalid("ZIAGENT_COMPACTION_CLEAR_PERCENT 须为 10..=95 整数".into()))?,
            );
        }
        if let Some(value) = env_override("ZIAGENT_COMPACTION_SUMMARY_PERCENT", &dotenv) {
            config.compaction_summary_percent = Some(
                value
                    .trim()
                    .parse::<u8>()
                    .map_err(|_| ConfigError::Invalid("ZIAGENT_COMPACTION_SUMMARY_PERCENT 须为 60..=100 整数".into()))?
                    .clamp(60, 100),
            );
        }
        if let Some(value) = env_override("ZIAGENT_COMPACTION_KEEP_PERCENT", &dotenv) {
            config.compaction_keep_percent = Some(
                value
                    .trim()
                    .parse()
                    .map_err(|_| ConfigError::Invalid("ZIAGENT_COMPACTION_KEEP_PERCENT 须为 1..=40 整数".into()))?,
            );
        }
        if let Some(value) = env_override("ZIAGENT_COMPACTION_MODEL", &dotenv)
            && !value.trim().is_empty()
        {
            config.compaction_model = Some(value.trim().to_owned());
        }
        if let Some(value) = env_override("ZIAGENT_WORKER_MODEL", &dotenv)
            && !value.trim().is_empty()
        {
            config.worker_model = Some(value.trim().to_owned());
        }
        if let Some(value) = env_override("ZIAGENT_IMAGE_MODEL", &dotenv)
            && !value.trim().is_empty()
        {
            config.image_model = Some(value.trim().to_owned());
        }
        let secrets = load_provider_secrets();
        config.apply_provider_secrets(&secrets);
        if !(allow_unconfigured && config.is_unconfigured()) {
            config.validate()?;
        }
        Ok(config)
    }

    pub fn compaction_thresholds(&self) -> (u8, u8) {
        (
            self.compaction_summary_percent.unwrap_or(DEFAULT_COMPACTION_SUMMARY_PERCENT),
            self.compaction_keep_percent.unwrap_or(DEFAULT_COMPACTION_KEEP_PERCENT),
        )
    }

    pub fn validate_global_policy(&self) -> Result<(), ConfigError> {
        if self.context_window == Some(0) {
            return Err(ConfigError::Invalid("默认上下文窗口须大于零".into()));
        }
        let (summary, keep) = self.compaction_thresholds();
        if !(60..=100).contains(&summary) || !(1..=40).contains(&keep) {
            return Err(ConfigError::Invalid(
                "压缩阈值无效：需满足 60<=summary<=100 且 1<=keep<=40".into(),
            ));
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        self.validate_global_policy()?;
        if !self.models.is_empty() {
            // 校验走不查内置目录的展开（避免每次启动解析整份模型索引）；成员与逐模型校验语义不变。
            let models = self.resolved_models_inner(false)?;
            // 默认模型仅作目录成员校验：所属供应商被停用时配置仍可加载（模型选择器/解析会排除停用项），用户可在供应商页重新启用。
            let default_key = self
                .model
                .strip_prefix("configured/")
                .unwrap_or(&self.model);
            if !self.models.contains_key(default_key) && !models.contains_key(default_key) {
                return Err(ConfigError::Invalid("默认 model 不在 models 目录中".into()));
            }
            for model in models.values() {
                model.validate()?;
            }
            return Ok(());
        }
        validate_http_url(&self.base_url)?;
        if self.model.trim().is_empty()
            || self.timeout_secs == 0
            || self.max_output_tokens == Some(0)
        {
            return Err(ConfigError::Invalid(
                "model 不能为空，时间和输出预算须大于零".into(),
            ));
        }
        if self.context_window == Some(0)
            || self.reasoning.budget.is_some_and(|[a, b]| a == 0 || a > b)
        {
            return Err(ConfigError::Invalid(
                "窗口须大于零，预算范围须为递增正整数".into(),
            ));
        }
        for value in self
            .reasoning
            .levels
            .iter()
            .map(|v| ziagent_core::completion::Reasoning::Effort(*v))
        {
            self.reasoning.wire(self.protocol, Some(value))?;
        }
        if self.reasoning.can_disable {
            self.reasoning.wire(
                self.protocol,
                Some(ziagent_core::completion::Reasoning::Off),
            )?;
        }
        if let Some([min, _]) = self.reasoning.budget {
            self.reasoning.wire(
                self.protocol,
                Some(ziagent_core::completion::Reasoning::Budget { tokens: min }),
            )?;
        }
        if let Some(ref pricing) = self.pricing {
            pricing.validate()?;
        }
        Ok(())
    }

    pub fn resolved_models(&self) -> Result<BTreeMap<String, Self>, ConfigError> {
        self.resolved_models_inner(true)
    }

    /// `enrich_builtin=false` 时跳过内置目录查找（仅供校验，避免启动即解析整份索引）。
    fn resolved_models_inner(&self, enrich_builtin: bool) -> Result<BTreeMap<String, Self>, ConfigError> {
        if self.models.is_empty() {
            if self.model.trim().is_empty() {
                return Ok(BTreeMap::new());
            }
            let mut single = self.clone();
            if let Some(b) = enrich_builtin.then(|| crate::models_dev::lookup(&single.model)).flatten() {
                if single.context_window == Some(DEFAULT_CONTEXT_WINDOW) {
                    single.context_window = b.context_window.or(single.context_window);
                }
                single.max_output_tokens = single.max_output_tokens.or(b.max_output_tokens);
                single.image_input = single.image_input.or(Some(b.modalities.image));
                single.audio_input = single.audio_input.or(Some(b.modalities.audio));
                single.video_input = single.video_input.or(Some(b.modalities.video));
                single.pdf_input = single.pdf_input.or(Some(b.modalities.pdf));
                single.pricing = single.pricing.or(b.pricing);
            }
            return Ok(BTreeMap::from([(self.model.clone(), single)]));
        }
        self.models
            .iter()
            .filter_map(|(name, entry)| {
                let provider = match self.providers.get(&entry.provider) {
                    Some(p) => p,
                    None => {
                        return Some(Err(ConfigError::Invalid(format!(
                            "模型 {name} 引用了不存在的 provider"
                        ))))
                    }
                };
                if !provider.enabled {
                    return None;
                }
                let req_id = entry
                    .model
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(name);
                let builtin = enrich_builtin.then(|| crate::models_dev::lookup(req_id)).flatten();
                let context_window = if entry.context_window.is_some() {
                    entry.context_window
                } else if self.context_window != Some(DEFAULT_CONTEXT_WINDOW) {
                    self.context_window
                } else {
                    builtin
                        .as_ref()
                        .and_then(|b| b.context_window)
                        .or(self.context_window)
                };
                let resolved = Self {
                    base_url: provider.base_url.clone(),
                    protocol: provider.protocol,
                    model: entry.model.clone().unwrap_or_else(|| name.clone()),
                    display_name: entry.display_name.clone(),
                    catalog_id: Some(name.clone()),
                    providers: BTreeMap::new(),
                    models: BTreeMap::new(),
                    timeout_secs: self.timeout_secs,
                    context_window,
                    max_output_tokens: entry
                        .max_output_tokens
                        .or_else(|| builtin.as_ref().and_then(|b| b.max_output_tokens))
                        .or(self.max_output_tokens),
                    image_input: entry
                        .image_input
                        .or_else(|| builtin.as_ref().map(|b| b.modalities.image)),
                    audio_input: entry
                        .audio_input
                        .or_else(|| builtin.as_ref().map(|b| b.modalities.audio)),
                    video_input: entry
                        .video_input
                        .or_else(|| builtin.as_ref().map(|b| b.modalities.video)),
                    pdf_input: entry
                        .pdf_input
                        .or_else(|| builtin.as_ref().map(|b| b.modalities.pdf)),
                    reasoning: entry.reasoning.clone().unwrap_or_else(|| provider.reasoning.clone()),
                    effort: entry.effort.clone().or_else(|| provider.effort.clone()),
                    global_effort: self.global_effort.clone(),
                    cache: entry.cache.clone(),
                    compaction_clear_percent: self.compaction_clear_percent,
                    compaction_summary_percent: self.compaction_summary_percent,
                    compaction_keep_percent: self.compaction_keep_percent,
                    compaction_model: self.compaction_model.clone(),
                    worker_model: self.worker_model.clone(),
                    image_model: self.image_model.clone(),
                    pricing: entry
                        .pricing
                        .clone()
                        .or_else(|| builtin.as_ref().and_then(|b| b.pricing.clone()))
                        .or_else(|| self.pricing.clone()),
                    auto_compact: self.auto_compact,
                    env_api_key: self.env_api_key.clone(),
                    provider_api_key: provider.api_key.clone(),
                    config_path: self.config_path.clone(),
                };
                Some(Ok((name.clone(), resolved)))
            })
            .collect()
    }

    pub fn has_api_key(&self) -> bool {
        self.api_key().is_ok()
    }

    pub fn resolved_image_model_config(&self) -> Result<Option<(String, Self)>, ConfigError> {
        let Some(raw) = self
            .image_model
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Ok(None);
        };
        let stripped = raw.strip_prefix("configured/").unwrap_or(raw).trim();
        if stripped.is_empty() {
            return Ok(None);
        }
        if !self.models.is_empty() {
            let mut models = self.resolved_models()?;
            if let Some(cfg) = models.remove(stripped) {
                return Ok(Some((stripped.to_owned(), cfg)));
            }
            if let Some((k, cfg)) = models.into_iter().find(|(_, m)| {
                m.model.eq_ignore_ascii_case(stripped)
                    || m.display_name
                        .as_deref()
                        .is_some_and(|d| d.eq_ignore_ascii_case(stripped))
            }) {
                return Ok(Some((k, cfg)));
            }
        }
        if let Some((pid, mid)) = stripped.split_once('/')
            && let Some(prov) = self.providers.get(pid.trim())
            && prov.enabled
        {
            let clean_mid = mid.trim();
            if !clean_mid.is_empty() {
                return Ok(Some((
                    format!("{}/{clean_mid}", pid.trim()),
                    self.synthesize_provider_model(prov, clean_mid),
                )));
            }
        }
        if let Some((pid, prov)) = (self.providers.len() == 1)
            .then(|| self.providers.iter().next())
            .flatten()
            .or_else(|| {
                self.providers
                    .iter()
                    .find(|(_, p)| p.enabled && !p.base_url.trim().is_empty() && p.api_key.as_deref().is_some_and(|k| !k.trim().is_empty()))
            })
            .or_else(|| {
                self.providers
                    .iter()
                    .find(|(_, p)| p.enabled && !p.base_url.trim().is_empty())
            })
        {
            return Ok(Some((
                format!("{pid}/{stripped}"),
                self.synthesize_provider_model(prov, stripped),
            )));
        }
        if !self.base_url.trim().is_empty() {
            let mut cfg = self.clone();
            cfg.model = stripped.to_owned();
            cfg.providers.clear();
            cfg.models.clear();
            return Ok(Some((stripped.to_owned(), cfg)));
        }
        Err(ConfigError::Invalid(format!(
            "生图模型 `{stripped}` 找不到可用的供应商端点"
        )))
    }

    fn synthesize_provider_model(&self, prov: &ProviderConfig, model_id: &str) -> Self {
        let builtin = crate::models_dev::lookup(model_id);
        Self {
            base_url: prov.base_url.clone(),
            protocol: prov.protocol,
            model: model_id.to_owned(),
            display_name: None,
            catalog_id: None,
            providers: BTreeMap::new(),
            models: BTreeMap::new(),
            timeout_secs: self.timeout_secs,
            context_window: if self.context_window != Some(DEFAULT_CONTEXT_WINDOW) {
                self.context_window
            } else {
                builtin.as_ref().and_then(|b| b.context_window).or(self.context_window)
            },
            max_output_tokens: builtin.as_ref().and_then(|b| b.max_output_tokens).or(self.max_output_tokens),
            image_input: Some(true),
            audio_input: builtin.as_ref().map(|b| b.modalities.audio),
            video_input: builtin.as_ref().map(|b| b.modalities.video),
            pdf_input: builtin.as_ref().map(|b| b.modalities.pdf),
            reasoning: prov.reasoning.clone(),
            effort: None,
            global_effort: None,
            cache: CacheCapability::default(),
            auto_compact: self.auto_compact,
            compaction_clear_percent: self.compaction_clear_percent,
            compaction_summary_percent: self.compaction_summary_percent,
            compaction_keep_percent: self.compaction_keep_percent,
            compaction_model: self.compaction_model.clone(),
            worker_model: self.worker_model.clone(),
            image_model: self.image_model.clone(),
            pricing: builtin.and_then(|b| b.pricing).or_else(|| self.pricing.clone()),
            env_api_key: self.env_api_key.clone(),
            provider_api_key: prov.api_key.clone(),
            config_path: self.config_path.clone(),
        }
    }

    pub(crate) fn api_key(&self) -> Result<String, ConfigError> {
        if let Some(key) = &self.provider_api_key
            && !key.trim().is_empty()
        {
            return Ok(key.clone());
        }
        if let Ok(key) = std::env::var("ZIAGENT_API_KEY")
            && !key.trim().is_empty()
        {
            return Ok(key);
        }
        if let Some(key) = &self.env_api_key
            && !key.trim().is_empty()
        {
            return Ok(key.clone());
        }
        Err(ConfigError::NoKey)
    }

    pub(crate) fn endpoint(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        if crate::catalog::has_version_or_openai_suffix(base) {
            return format!("{base}/");
        }
        let suffix = if self.protocol == Protocol::Gemini {
            "/v1beta"
        } else {
            "/v1"
        };
        format!("{base}{suffix}/")
    }
}

fn mask_api_key(raw: &str) -> String {
    let chars: Vec<char> = raw.trim().chars().collect();
    if chars.len() <= 8 {
        return "••••••••".to_owned();
    }
    let prefix: String = chars.iter().take(4).collect();
    let suffix: String = chars.iter().skip(chars.len() - 4).collect();
    format!("{prefix}•••{suffix}")
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod policy_tests;
