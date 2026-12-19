use super::ant_model::AnthropicModelCapabilities;
use crate::{Result, chat::ReasoningEffort};
use serde_json::{Map, Value, json};
use value_ext::JsonValueExt;

pub(in crate::adapter::adapters) fn insert_anthropic_reasoning(
    payload: &mut Value,
    output_config: &mut Map<String, Value>,
    cap: &AnthropicModelCapabilities,
    effort: &ReasoningEffort,
    capture: bool,
) -> Result<()> {
    match effort {
        ReasoningEffort::Zero => {
            payload.x_insert("thinking", json!({"type":"disabled"}))?;
        }
        ReasoningEffort::Budget(tokens) => {
            payload.x_insert("thinking", json!({"type":"enabled","budget_tokens":tokens}))?;
        }
        level => {
            let level = match level {
                ReasoningEffort::Minimal => "minimal",
                ReasoningEffort::Low => "low",
                ReasoningEffort::Medium => "medium",
                ReasoningEffort::High => "high",
                ReasoningEffort::XHigh => "xhigh",
                ReasoningEffort::Max => "max",
                ReasoningEffort::Ultra => "ultra",
                ReasoningEffort::Zero | ReasoningEffort::Budget(_) => unreachable!(),
            };
            output_config.insert("effort".into(), json!(level));
            if cap.supports_adaptive_thinking {
                let mut thinking = json!({"type":"adaptive"});
                if capture {
                    thinking["display"] = json!("summarized");
                }
                payload.x_insert("thinking", thinking)?;
            }
        }
    }
    Ok(())
}
