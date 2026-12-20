//! 唯一参数语义解析；能力来自配置/探测证据，不以模型名称猜测。
use crate::{ConfigError, Protocol};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
pub use ziagent_core::completion::{Effort, Reasoning};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReasoningCapability {
    pub levels: Vec<Effort>,
    pub budget: Option<[u32; 2]>,
    pub can_disable: bool,
    /// gemini_level、gemini_budget、anthropic_adaptive、anthropic_budget、openai。
    pub mode: Option<String>,
    pub source: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedEffort {
    pub value: Option<Reasoning>,
    pub source: String,
    pub original: Option<String>,
}

pub struct ParamResolver;
impl ParamResolver {
    pub fn parse(text: &str) -> Result<Option<Reasoning>, ConfigError> {
        let value = match text.trim().to_ascii_lowercase().as_str() {
            "unset" => None,
            "off" | "none" | "zero" => Some(Reasoning::Off),
            "minimal" => Some(Effort::Minimal.into()),
            "low" => Some(Effort::Low.into()),
            "medium" => Some(Effort::Medium.into()),
            "high" => Some(Effort::High.into()),
            "xhigh" | "super-high" | "super_high" | "very-high" => Some(Effort::XHigh.into()),
            "max" => Some(Effort::Max.into()),
            "ultra" => Some(Effort::Ultra.into()),
            value => Some(Reasoning::Budget {
                tokens: value
                    .strip_prefix("budget:")
                    .unwrap_or(value)
                    .parse()
                    .map_err(|_| {
                        ConfigError::Invalid(
                            "effort 需要 inherit、unset、none/zero、档位或 budget:数字".into(),
                        )
                    })?,
            }),
        };
        Ok(value)
    }
    pub fn resolve(
        layers: [Option<&str>; 4],
        capability: &ReasoningCapability,
    ) -> Result<ResolvedEffort, ConfigError> {
        for (source, text) in ["request", "session", "model_provider", "global"]
            .into_iter()
            .zip(layers)
        {
            let Some(text) = text.filter(|t| !matches!(t.trim(), "inherit" | "default")) else {
                continue;
            };
            let value = Self::parse(text)?;
            capability.validate(value)?;
            return Ok(ResolvedEffort {
                value,
                source: source.into(),
                original: Some(text.into()),
            });
        }
        Ok(ResolvedEffort {
            value: None,
            source: "omitted".into(),
            original: None,
        })
    }
}
fn wire_effort_rank(level: Effort) -> u8 {
    match level {
        Effort::Minimal => 0,
        Effort::Low => 1,
        Effort::Medium => 2,
        Effort::High => 3,
        Effort::XHigh => 4,
        Effort::Max => 5,
        Effort::Ultra => 6,
        _ => 6,
    }
}

/// 线缆安全投影：`ultra` 是产品内部最高档语义，除模型显式声明 ultra 外绝不直传
/// `"ultra"`/`"ULTRA"`（多数上游只认到 max，Gemini 只认到 high）；已声明时仍只降不升。
/// 未声明时投影到协议通用安全最高档（OpenAI/Anthropic=max、Gemini=high）。
fn clamp_wire_level(capability: &ReasoningCapability, protocol: Protocol, level: Effort) -> Effort {
    if capability.levels.contains(&level) {
        return level;
    }
    let declared = [
        Effort::Ultra,
        Effort::Max,
        Effort::XHigh,
        Effort::High,
        Effort::Medium,
        Effort::Low,
        Effort::Minimal,
    ]
    .into_iter()
    .find(|candidate| capability.levels.contains(candidate));
    if let Some(best) = declared {
        return if wire_effort_rank(best) < wire_effort_rank(level) { best } else { level };
    }
    match protocol {
        Protocol::Gemini => Effort::High,
        _ => Effort::Max,
    }
}

impl ReasoningCapability {
    pub fn validate(&self, value: Option<Reasoning>) -> Result<(), ConfigError> {
        match value {
            Some(Reasoning::Budget { tokens: 0 }) => {
                Err(ConfigError::Invalid("推理预算须为大于 0 的整数".into()))
            }
            _ => Ok(()),
        }
    }
    pub fn wire(&self, protocol: Protocol, value: Option<Reasoning>) -> Result<Value, ConfigError> {
        self.validate(value)?;
        let Some(value) = value else {
            return Ok(json!({}));
        };
        let value = match value {
            Reasoning::Effort(level) if matches!(level, Effort::Ultra | Effort::Max) => {
                Reasoning::Effort(clamp_wire_level(self, protocol, level))
            }
            other => other,
        };
        let mode = self.mode.as_deref().unwrap_or_default();
        let body = match (protocol, mode, value) {
            (
                Protocol::Gemini,
                "" | "gemini_level" | "gemini_budget",
                Reasoning::Effort(level),
            ) => {
                json!({"generationConfig":{"thinkingConfig":{"thinkingLevel":level.as_str().to_ascii_uppercase()}}})
            }
            (
                Protocol::Gemini,
                "" | "gemini_level" | "gemini_budget",
                Reasoning::Budget { tokens },
            ) => {
                json!({"generationConfig":{"thinkingConfig":{"thinkingBudget":tokens}}})
            }
            (Protocol::Gemini, "gemini_level", Reasoning::Off) => {
                json!({"generationConfig":{"thinkingConfig":{"thinkingLevel":"NONE"}}})
            }
            (Protocol::Gemini, "" | "gemini_budget", Reasoning::Off) => {
                json!({"generationConfig":{"thinkingConfig":{"thinkingBudget":0}}})
            }
            (
                Protocol::Anthropic,
                "" | "anthropic_adaptive" | "anthropic_budget",
                Reasoning::Effort(level),
            ) => {
                json!({"thinking":{"type":"adaptive","display":"summarized"},"output_config":{"effort":level.as_str()}})
            }
            (
                Protocol::Anthropic,
                "" | "anthropic_adaptive" | "anthropic_budget",
                Reasoning::Budget { tokens },
            ) => {
                json!({"thinking":{"type":"enabled","budget_tokens":tokens}})
            }
            (
                Protocol::Anthropic,
                "" | "anthropic_adaptive" | "anthropic_budget",
                Reasoning::Off,
            ) => {
                json!({"thinking":{"type":"disabled"}})
            }
            (Protocol::OpenaiChat, "" | "openai", Reasoning::Effort(level)) => {
                json!({"reasoning_effort":level.as_str()})
            }
            (Protocol::OpenaiResponses, "" | "openai", Reasoning::Effort(level)) => {
                json!({"reasoning":{"effort":level.as_str(),"summary":"auto"}})
            }
            (Protocol::OpenaiChat, "" | "openai", Reasoning::Off) => {
                json!({"reasoning_effort":"none"})
            }
            (Protocol::OpenaiResponses, "" | "openai", Reasoning::Off) => {
                json!({"reasoning":{"effort":"none"}})
            }
            _ => {
                return Err(ConfigError::Invalid(
                    "effort 与所配置协议/原生模式不兼容；请求未发送".into(),
                ));
            }
        };
        Ok(body)
    }
}
